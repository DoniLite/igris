//! Read endpoints of API v1: thin translations of HTTP to core operations.
//! The registry is read again on every request, so edits show up at once.

use crate::jobs::{Started, Work};
use crate::server::{AppState, error};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use igris::application::{context, memory, policy, registry, session};
use igris::domain::policy::{Action, Decision};
use igris::domain::registry::{Project, Registry};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/projects", get(projects))
        .route("/v1/projects/{id}/context", get(project_context))
        .route("/v1/projects/{id}/sessions", get(sessions))
        .route("/v1/projects/{id}/sessions/{session}", get(one_session))
        .route("/v1/decide", post(decide))
        .route("/v1/doctor", get(doctor))
        .route("/v1/jobs", get(list_jobs).post(create_job))
        .route("/v1/jobs/{id}", get(one_job).delete(cancel_job))
        .route("/v1/memory/search", get(search))
        .route("/v1/tasks", get(list_tasks).post(create_task))
        .route("/v1/tasks/{id}", get(one_task).delete(cancel_task))
        .route("/v1/tasks/{id}/confirm", post(confirm_task))
        .route("/v1/tasks/{id}/resume", post(resume_task))
        .route("/v1/tasks/{id}/protect", post(protect_task))
        .route("/v1/observe", post(observe))
}

/// Who acts, for the audit log: `by`, or the scope, or the person.
fn actor(params: &HashMap<String, String>) -> String {
    match (params.get("by"), scope(params)) {
        (Some(by), _) => by.chars().take(120).collect(),
        (None, Some(organization)) => format!("agent of {organization}"),
        (None, None) => "person".to_owned(),
    }
}

fn valid_id(id: &str) -> Result<(), Failure> {
    if igris::domain::task::is_task_id(id) {
        Ok(())
    } else {
        Err(Failure(
            StatusCode::BAD_REQUEST,
            format!("invalid task id `{id}`"),
        ))
    }
}

/// Person-only actions refuse requests scoped to an organization, which is
/// how agents call.
fn person_only(params: &HashMap<String, String>, action: &str) -> Result<(), Failure> {
    if scope(params).is_some() {
        return Err(Failure(
            StatusCode::FORBIDDEN,
            format!("only a person can {action}: use the igris CLI"),
        ));
    }
    Ok(())
}

fn cancelled(entry: &crate::tasks::Entry, outcome: crate::control::Cancelled) -> Value {
    use crate::control::Cancelled;
    let mut value = entry.describe(false);
    let (state, note) = match outcome {
        Cancelled::Requested => ("stopping", None),
        Cancelled::Pending => (
            "pending",
            Some("the task is protected: it keeps running until a person confirms with `igris task cancel <id> --confirm`".to_owned()),
        ),
        Cancelled::Signalled { note } => ("signalled", note),
        Cancelled::Finished => ("finished", None),
    };
    value["cancel"] = json!(state);
    if let Some(note) = note {
        value["note"] = json!(note);
    }
    value
}

async fn confirm_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    valid_id(&id)?;
    person_only(&params, "confirm a cancellation")?;
    let (entry, outcome) = state
        .tasks
        .confirm(&id, &actor(&params))
        .map_err(|message| Failure(StatusCode::NOT_FOUND, message))?;
    Ok(Json(cancelled(&entry, outcome)))
}

async fn resume_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    valid_id(&id)?;
    person_only(&params, "lift a stop")?;
    let entry = state
        .tasks
        .resume(&id, &actor(&params))
        .map_err(|message| Failure(StatusCode::CONFLICT, message))?;
    Ok(Json(entry.describe(false)))
}

async fn protect_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    valid_id(&id)?;
    state
        .tasks
        .protect(&id, scope(&params), &actor(&params))
        .map(|entry| Json(entry.describe(false)))
        .ok_or_else(|| Failure(StatusCode::NOT_FOUND, format!("no task `{id}`")))
}

/// Hooks report what they see; never scoped, never blocking a hook.
async fn observe(State(state): State<AppState>, body: axum::body::Bytes) -> Answer {
    let seen: crate::control::Observation = serde_json::from_slice(&body).map_err(|problem| {
        Failure(
            StatusCode::BAD_REQUEST,
            format!("invalid report: {problem}"),
        )
    })?;
    blocking(move || {
        let registry = load(&state)?;
        let entry = state
            .tasks
            .observe(&seen, registry.as_ref())
            .map_err(|message| Failure(StatusCode::BAD_REQUEST, message))?;
        Ok(Json(entry.describe(false)))
    })
    .await
}

/// `organization`, when given, limits a request to that organization's
/// tasks: agents pass their own.
fn scope(params: &HashMap<String, String>) -> Option<&str> {
    params.get("organization").map(String::as_str)
}

async fn create_task(State(state): State<AppState>, body: axum::body::Bytes) -> Response {
    let request: crate::tasks::Request = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(problem) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("invalid request: {problem}"),
            );
        }
    };
    let started = tokio::task::spawn_blocking(move || {
        use crate::tasks::{Refusal, prepare};
        let registry = registry::load_if_exists(&state.config.registry_path)
            .map_err(|message| Failure(StatusCode::INTERNAL_SERVER_ERROR, message))?
            .ok_or_else(|| Failure(StatusCode::NOT_FOUND, "no registry".to_owned()))?;
        let mut random = [0u8; 2];
        getrandom::fill(&mut random)
            .map_err(|problem| Failure::from(format!("cannot draw a task id: {problem}")))?;
        let launch = prepare(
            &registry,
            state.tasks.dir(),
            &state.config.executors,
            request,
            u16::from_be_bytes(random),
        )
        .map_err(|refusal| match refusal {
            Refusal::Invalid(message) => Failure(StatusCode::BAD_REQUEST, message),
            Refusal::NotFound(message) => Failure(StatusCode::NOT_FOUND, message),
            Refusal::Failed(message) => Failure(StatusCode::INTERNAL_SERVER_ERROR, message),
        })?;
        let entry = state.tasks.start(launch)?;
        Ok::<_, Failure>(entry.describe(false))
    })
    .await;
    match started {
        Ok(Ok(task)) => (StatusCode::CREATED, Json(task)).into_response(),
        Ok(Err(failure)) => failure.into_response(),
        Err(problem) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("request failed: {problem}"),
        ),
    }
}

async fn list_tasks(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    let tasks: Vec<Value> = state
        .tasks
        .list(scope(&params))
        .iter()
        .map(|entry| entry.describe(false))
        .collect();
    Ok(Json(json!({ "tasks": tasks })))
}

async fn one_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    state
        .tasks
        .get(&id, scope(&params))
        .map(|entry| Json(entry.describe(true)))
        .ok_or_else(|| Failure(StatusCode::NOT_FOUND, format!("no task `{id}`")))
}

async fn cancel_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    valid_id(&id)?;
    state
        .tasks
        .cancel(&id, scope(&params), &actor(&params))
        .map(|(entry, outcome)| Json(cancelled(&entry, outcome)))
        .ok_or_else(|| Failure(StatusCode::NOT_FOUND, format!("no task `{id}`")))
}

/// The job kind that brings the memory index up to date.
pub(crate) const MEMORY_REINDEX: &str = "memory-reindex";
const JOB_KINDS: &[&str] = &[MEMORY_REINDEX];

/// Starts a job of `kind`; the existing one when that kind already runs.
pub(crate) fn start_job(state: &AppState, kind: &str) -> Result<Started, String> {
    let work: Work = match kind {
        MEMORY_REINDEX => {
            let registry_path = state.config.registry_path.clone();
            Box::new(move |job| {
                let registry = registry::load(&registry_path)?;
                let summary = memory::reindex(
                    &registry,
                    &registry_path,
                    &|| job.cancelled(),
                    &mut |line| job.log(line),
                )?;
                Ok(json!(summary))
            })
        }
        _ => return Err(format!("unknown job kind `{kind}`")),
    };
    state.jobs.start(kind, work)
}

async fn list_jobs(State(state): State<AppState>) -> Answer {
    let jobs: Vec<Value> = state
        .jobs
        .list()
        .iter()
        .map(|job| job.describe(false))
        .collect();
    Ok(Json(json!({ "jobs": jobs })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobRequest {
    kind: String,
}

async fn create_job(State(state): State<AppState>, body: axum::body::Bytes) -> Response {
    let request: JobRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(problem) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("invalid request: {problem}"),
            );
        }
    };
    if !JOB_KINDS.contains(&request.kind.as_str()) {
        return error(
            StatusCode::BAD_REQUEST,
            &format!(
                "unknown job kind `{}`; known: {}",
                request.kind,
                JOB_KINDS.join(", ")
            ),
        );
    }
    match start_job(&state, &request.kind) {
        Ok(Started::New(job)) => (StatusCode::ACCEPTED, Json(job.describe(false))).into_response(),
        Ok(Started::Existing(job)) => {
            (StatusCode::CONFLICT, Json(job.describe(false))).into_response()
        }
        Err(message) => error(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn one_job(State(state): State<AppState>, Path(id): Path<String>) -> Answer {
    state
        .jobs
        .get(&id)
        .map(|job| Json(job.describe(true)))
        .ok_or_else(|| Failure(StatusCode::NOT_FOUND, format!("no job `{id}`")))
}

async fn cancel_job(State(state): State<AppState>, Path(id): Path<String>) -> Answer {
    state
        .jobs
        .cancel(&id)
        .map(|job| Json(job.describe(false)))
        .ok_or_else(|| Failure(StatusCode::NOT_FOUND, format!("no job `{id}`")))
}

/// Search over every scope, or one organization's and the shared scope.
async fn search(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    let query = params.get("q").cloned().unwrap_or_default();
    if query.trim().is_empty() {
        return Err(Failure(StatusCode::BAD_REQUEST, "q is required".to_owned()));
    }
    let limit = match params.get("limit") {
        Some(limit) => limit
            .parse::<usize>()
            .ok()
            .filter(|limit| *limit > 0)
            .ok_or_else(|| Failure(StatusCode::BAD_REQUEST, format!("invalid limit `{limit}`")))?,
        None => memory::DEFAULT_LIMIT,
    };
    let scopes = params
        .get("organization")
        .map(|org| memory::scopes_for(org));
    blocking(move || {
        let Some(registry) = load(&state)? else {
            return Ok(Json(json!({ "hits": [] })));
        };
        let hits = memory::search(
            &registry,
            &state.config.registry_path,
            &query,
            scopes.as_deref(),
            limit,
        )?;
        Ok(Json(json!({ "hits": hits })))
    })
    .await
}

/// A failure an endpoint answers with.
struct Failure(StatusCode, String);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        error(self.0, &self.1)
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

type Answer = Result<Json<Value>, Failure>;

/// Runs file-bound work off the async workers.
async fn blocking(work: impl FnOnce() -> Answer + Send + 'static) -> Answer {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Failure::from(format!("request failed: {error}")))?
}

fn load(state: &AppState) -> Result<Option<Registry>, Failure> {
    Ok(registry::load_if_exists(&state.config.registry_path)?)
}

fn find(state: &AppState, id: &str) -> Result<(Registry, Project), Failure> {
    let registry = load(state)?;
    let project = registry
        .as_ref()
        .and_then(|registry| registry.projects.iter().find(|project| project.id == id))
        .cloned();
    match (registry, project) {
        (Some(registry), Some(project)) => Ok((registry, project)),
        _ => Err(Failure(
            StatusCode::NOT_FOUND,
            format!("no registered project `{id}`"),
        )),
    }
}

async fn projects(State(state): State<AppState>) -> Answer {
    blocking(move || {
        let projects = load(&state)?
            .map(|registry| registry.projects)
            .unwrap_or_default();
        Ok(Json(json!({ "projects": projects })))
    })
    .await
}

/// The package `igris context resolve --json` prints from the project root.
async fn project_context(State(state): State<AppState>, Path(id): Path<String>) -> Answer {
    blocking(move || {
        let (registry, project) = find(&state, &id)?;
        let package = context::resolve(&context::Inputs {
            memory_root: &session::memory_root(&registry, &state.config.registry_path),
            policies_dir: &state.config.policies_dir,
            project: &project,
            cwd: std::path::Path::new(&project.path),
            current_session: None,
        })?;
        Ok(Json(json!({
            "project": project.id,
            "organization": project.organization,
            "sections": package.sections,
        })))
    })
    .await
}

async fn sessions(State(state): State<AppState>, Path(id): Path<String>) -> Answer {
    blocking(move || {
        let (registry, project) = find(&state, &id)?;
        let root = session::memory_root(&registry, &state.config.registry_path);
        let records = session::list(&root, &project.organization, &project.id)?;
        Ok(Json(json!({ "sessions": records })))
    })
    .await
}

async fn one_session(
    State(state): State<AppState>,
    Path((id, session_id)): Path<(String, String)>,
) -> Answer {
    blocking(move || {
        let (registry, project) = find(&state, &id)?;
        let missing = || Failure(StatusCode::NOT_FOUND, format!("no session `{session_id}`"));
        if !plain_name(&session_id) {
            return Err(missing());
        }
        let root = session::memory_root(&registry, &state.config.registry_path);
        match session::read(&root, &project.organization, &project.id, &session_id)? {
            Some(record) => Ok(Json(json!(record))),
            None => Err(missing()),
        }
    })
    .await
}

/// A name that cannot leave its folder.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideRequest {
    cwd: String,
    actions: Vec<RequestedAction>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
enum RequestedAction {
    Read(String),
    Write(String),
    Command(String),
}

/// The policy decision on the actions of one tool call: what hooks get.
async fn decide(State(state): State<AppState>, body: axum::body::Bytes) -> Answer {
    let request: DecideRequest = serde_json::from_slice(&body)
        .map_err(|error| Failure(StatusCode::BAD_REQUEST, format!("invalid request: {error}")))?;
    blocking(move || {
        let Some(registry) = load(&state)? else {
            return Ok(Json(json!({ "decision": "no_objection" })));
        };
        let actions: Vec<Action<'_>> = request
            .actions
            .iter()
            .map(|action| match action {
                RequestedAction::Read(path) => Action::Read(path),
                RequestedAction::Write(path) => Action::Write(path),
                RequestedAction::Command(command) => Action::Command(command),
            })
            .collect();
        let decision = policy::decide_all(
            &registry,
            &state.config.policies_dir,
            &request.cwd,
            &actions,
        )?;
        Ok(Json(match decision {
            Decision::NoObjection => json!({ "decision": "no_objection" }),
            Decision::Ask(reason) => json!({ "decision": "ask", "reason": reason }),
            Decision::Deny(reason) => json!({ "decision": "deny", "reason": reason }),
        }))
    })
    .await
}

async fn doctor(State(state): State<AppState>) -> Answer {
    let Some(check) = state.config.doctor.clone() else {
        return Err(Failure(
            StatusCode::NOT_IMPLEMENTED,
            "this daemon has no doctor".to_owned(),
        ));
    };
    blocking(move || Ok(Json(check()?))).await
}

#[cfg(test)]
mod tests {
    use crate::client::request;
    use crate::server::{Config, Doctor, bind, serve};
    use igris::application::session::ActiveSession;
    use igris::domain::registry::Project;
    use igris::domain::session::SessionUpdate;
    use serde_json::{Value, json};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::thread;

    const TOKEN: &str = "api-token";

    struct Fixture {
        dir: PathBuf,
        port: u16,
        handle: Option<thread::JoinHandle<Result<(), String>>>,
    }

    impl Fixture {
        /// A registry with project `app` of organization `Gurren`, one
        /// policy, and a running server.
        fn start(name: &str, doctor: Option<Doctor>) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("igris-daemon-api-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let checkout = dir.join("app");
            fs::create_dir_all(&checkout).expect("checkout");
            fs::create_dir_all(dir.join("policies")).expect("policies");
            let checkout_text = checkout.display().to_string().replace('\\', "/");
            let docs = dir.join("docs/0002-index");
            fs::create_dir_all(&docs).expect("docs");
            fs::write(
                docs.join("DECISION.md"),
                "# Derived index\n\nThe memory index is rebuilt from its sources.\n",
            )
            .expect("decision");
            let docs_text = dir.join("docs").display().to_string().replace('\\', "/");
            fs::write(
                dir.join("registry.toml"),
                format!(
                    "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"app\"\norganization = \"Gurren\"\nremote = \"r\"\nrevision = \"main\"\npath = \"{checkout_text}\"\n[[memory.docs]]\npath = \"{docs_text}\"\nscope = \"shared\"\n"
                ),
            )
            .expect("registry");
            fs::write(
                dir.join("policies/Gurren.toml"),
                "schema_version = 1\n[paths]\ndeny = [\"**/.env*\"]\n[commands]\nask = [\"git push*\"]\n",
            )
            .expect("policy");
            let (listener, address) = bind(0).expect("bind");
            let config = Config {
                registry_path: dir.join("registry.toml"),
                policies_dir: dir.join("policies"),
                token: TOKEN.to_owned(),
                doctor,
                reindex_on_start: false,
                peers: None,
                executors: vec![],
            };
            let handle = thread::spawn(move || serve(listener, config));
            Fixture {
                dir,
                port: address.port(),
                handle: Some(handle),
            }
        }

        fn project(&self) -> Project {
            Project {
                id: "app".to_owned(),
                organization: "Gurren".to_owned(),
                remote: "r".to_owned(),
                revision: "main".to_owned(),
                path: self
                    .dir
                    .join("app")
                    .display()
                    .to_string()
                    .replace('\\', "/"),
                active: false,
            }
        }

        fn get(&self, path: &str) -> (u16, Value) {
            self.call("GET", path, None)
        }

        fn call(&self, method: &str, path: &str, body: Option<&str>) -> (u16, Value) {
            let (status, body) =
                request(self.port, method, path, Some(TOKEN), body).expect("request");
            (status, serde_json::from_str(&body).expect("json body"))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = request(self.port, "POST", "/v1/shutdown", Some(TOKEN), None);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn projects_lists_the_registry() {
        let fixture = Fixture::start("projects", None);
        let (status, body) = fixture.get("/v1/projects");
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["projects"][0]["id"], "app");
        assert_eq!(body["projects"][0]["organization"], "Gurren");
    }

    #[test]
    fn context_is_the_package_of_the_project_root() {
        let fixture = Fixture::start("context", None);
        let (status, body) = fixture.get("/v1/projects/app/context");
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["project"], "app");
        assert_eq!(body["organization"], "Gurren");
        assert!(body["sections"].as_array().is_some_and(|s| !s.is_empty()));
        assert_eq!(fixture.get("/v1/projects/nope/context").0, 404);
    }

    #[test]
    fn sessions_are_listed_and_read() {
        let fixture = Fixture::start("sessions", None);
        let session = ActiveSession::new(
            &fixture.dir.join("memory"),
            &fixture.project(),
            "codex",
            None,
        );
        let record = session
            .save(&SessionUpdate {
                title: Some("Daemon API".to_owned()),
                ..SessionUpdate::default()
            })
            .expect("save");
        let (status, body) = fixture.get("/v1/projects/app/sessions");
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["sessions"][0]["id"], record.id.as_str());
        let (status, body) = fixture.get(&format!("/v1/projects/app/sessions/{}", record.id));
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["title"], "Daemon API");
        assert_eq!(fixture.get("/v1/projects/app/sessions/none").0, 404);
        assert_eq!(fixture.get("/v1/projects/app/sessions/..").0, 404);
    }

    #[test]
    fn decide_applies_the_working_context_policy() {
        let fixture = Fixture::start("decide", None);
        let cwd = fixture.project().path;
        let ask = json!({"cwd": cwd, "actions": [{"read": "src/main.rs"}, {"command": "git push origin"}]});
        let (status, body) = fixture.call("POST", "/v1/decide", Some(&ask.to_string()));
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["decision"], "ask");
        let deny = json!({"cwd": cwd, "actions": [{"command": "git push"}, {"write": ".env"}]});
        assert_eq!(
            fixture
                .call("POST", "/v1/decide", Some(&deny.to_string()))
                .1["decision"],
            "deny"
        );
        let fine = json!({"cwd": cwd, "actions": [{"read": "README.md"}]});
        assert_eq!(
            fixture
                .call("POST", "/v1/decide", Some(&fine.to_string()))
                .1["decision"],
            "no_objection"
        );
        assert_eq!(
            fixture.call("POST", "/v1/decide", Some("{\"cwd\": 1}")).0,
            400
        );
    }

    fn wait_for_job(fixture: &Fixture, id: &str) -> Value {
        for _ in 0..500 {
            let (status, body) = fixture.get(&format!("/v1/jobs/{id}"));
            assert_eq!(status, 200, "{body}");
            if !matches!(body["status"].as_str(), Some("queued" | "running")) {
                return body;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("job {id} did not finish");
    }

    #[test]
    fn a_reindex_job_makes_records_and_decisions_searchable() {
        let fixture = Fixture::start("reindex", None);
        let session = ActiveSession::new(
            &fixture.dir.join("memory"),
            &fixture.project(),
            "codex",
            None,
        );
        session
            .save(&SessionUpdate {
                title: Some("Search slice".to_owned()),
                decisions: vec!["Scope hits by organization".to_owned()],
                ..SessionUpdate::default()
            })
            .expect("save");
        let (status, job) = fixture.call("POST", "/v1/jobs", Some(r#"{"kind":"memory-reindex"}"#));
        assert_eq!(status, 202, "{job}");
        let id = job["id"].as_str().expect("id").to_owned();
        let done = wait_for_job(&fixture, &id);
        assert_eq!(done["status"], "succeeded", "{done}");
        assert_eq!(done["result"]["added"], 2, "{done}");
        assert!(done["log"].as_array().is_some_and(|log| !log.is_empty()));
        let (status, jobs) = fixture.get("/v1/jobs");
        assert_eq!(status, 200);
        assert_eq!(jobs["jobs"][0]["id"], id.as_str());

        let (status, found) = fixture.get("/v1/memory/search?q=organization");
        assert_eq!(status, 200, "{found}");
        assert_eq!(found["hits"][0]["kind"], "session");
        assert_eq!(found["hits"][0]["title"], "Search slice");
        let (_, found) = fixture.get("/v1/memory/search?q=rebuilt&organization=Gurren");
        assert_eq!(found["hits"][0]["title"], "Derived index");
        let (_, found) = fixture.get("/v1/memory/search?q=organization&organization=OBAAS");
        assert_eq!(found["hits"].as_array().map(Vec::len), Some(0), "{found}");
    }

    #[test]
    fn job_and_search_requests_are_checked() {
        let fixture = Fixture::start("job-errors", None);
        assert_eq!(
            fixture
                .call("POST", "/v1/jobs", Some(r#"{"kind":"nope"}"#))
                .0,
            400
        );
        assert_eq!(fixture.call("POST", "/v1/jobs", Some("{}")).0, 400);
        assert_eq!(fixture.get("/v1/jobs/job-99").0, 404);
        assert_eq!(fixture.call("DELETE", "/v1/jobs/job-99", None).0, 404);
        assert_eq!(fixture.get("/v1/memory/search").0, 400);
        assert_eq!(fixture.get("/v1/memory/search?q=x&limit=0").0, 400);
    }

    #[test]
    fn doctor_answers_with_the_report_it_was_given() {
        let fixture = Fixture::start("no-doctor", None);
        assert_eq!(fixture.get("/v1/doctor").0, 501);
        drop(fixture);
        let doctor: Doctor = Arc::new(|| Ok(json!({"problems": 0, "findings": []})));
        let fixture = Fixture::start("doctor", Some(doctor));
        let (status, body) = fixture.get("/v1/doctor");
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["problems"], 0);
    }

    #[test]
    fn task_requests_are_checked_and_scoped() {
        let fixture = Fixture::start("task-errors", None);
        let (status, body) = fixture.get("/v1/tasks");
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["tasks"], json!([]));
        assert_eq!(fixture.call("POST", "/v1/tasks", Some("{}")).0, 400);
        let unknown = r#"{"harness":"nope","project":"app","title":"t","instruction":"x"}"#;
        let (status, body) = fixture.call("POST", "/v1/tasks", Some(unknown));
        assert_eq!(status, 400, "{body}");
        let elsewhere = r#"{"harness":"nope","project":"app","title":"t","instruction":"x","organization":"Other"}"#;
        assert_eq!(fixture.call("POST", "/v1/tasks", Some(elsewhere)).0, 404);
        let missing = r#"{"harness":"nope","project":"zzz","title":"t","instruction":"x"}"#;
        assert_eq!(fixture.call("POST", "/v1/tasks", Some(missing)).0, 404);
        assert_eq!(fixture.get("/v1/tasks/t-1").0, 404);
        assert_eq!(fixture.call("DELETE", "/v1/tasks/t-1", None).0, 404);
    }

    #[test]
    fn only_a_person_confirms_or_lifts_a_stop() {
        let fixture = Fixture::start("task-control", None);
        let cwd = fixture
            .dir
            .join("app")
            .display()
            .to_string()
            .replace('\\', "/");
        let report =
            json!({"harness":"claude-code","session":"s1","cwd":cwd,"event":"SessionStart"});
        let (status, task) = fixture.call("POST", "/v1/observe", Some(&report.to_string()));
        assert_eq!(status, 200, "{task}");
        assert_eq!(task["organization"], "Gurren");
        let id = task["id"].as_str().expect("id").to_owned();
        let (status, _) = fixture.call(
            "POST",
            &format!("/v1/tasks/{id}/protect?organization=Gurren"),
            None,
        );
        assert_eq!(status, 200);
        let (status, body) = fixture.call(
            "DELETE",
            &format!("/v1/tasks/{id}?organization=Gurren&by=session:x"),
            None,
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["cancel"], "pending");
        assert_eq!(body["cancel_request"]["by"], "session:x");
        let (status, _) = fixture.call(
            "POST",
            &format!("/v1/tasks/{id}/confirm?organization=Gurren"),
            None,
        );
        assert_eq!(status, 403, "an agent confirmed a cancellation");
        let (status, body) = fixture.call("POST", &format!("/v1/tasks/{id}/confirm"), None);
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["cancel"], "signalled");
        assert!(fixture.dir.join(format!("signals/{id}.json")).is_file());
        assert_eq!(
            fixture
                .call(
                    "POST",
                    &format!("/v1/tasks/{id}/resume?organization=Gurren"),
                    None
                )
                .0,
            403
        );
        assert_eq!(
            fixture
                .call("POST", &format!("/v1/tasks/{id}/resume"), None)
                .0,
            200
        );
        assert!(!fixture.dir.join(format!("signals/{id}.json")).exists());
        assert_eq!(fixture.call("DELETE", "/v1/tasks/..%2Fx", None).0, 400);
        assert_eq!(
            fixture
                .call(
                    "POST",
                    "/v1/observe",
                    Some(r#"{"harness":"codex","session":""}"#)
                )
                .0,
            400
        );
    }
}
