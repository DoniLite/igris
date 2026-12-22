//! Read endpoints of API v1: thin translations of HTTP to core operations.
//! The registry is read again on every request, so edits show up at once.

use crate::server::{AppState, error};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use igris_core::application::{context, policy, registry, session};
use igris_core::domain::policy::{Action, Decision};
use igris_core::domain::registry::{Project, Registry};
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/projects", get(projects))
        .route("/v1/projects/{id}/context", get(project_context))
        .route("/v1/projects/{id}/sessions", get(sessions))
        .route("/v1/projects/{id}/sessions/{session}", get(one_session))
        .route("/v1/decide", post(decide))
        .route("/v1/doctor", get(doctor))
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
    use igris_core::application::session::ActiveSession;
    use igris_core::domain::registry::Project;
    use igris_core::domain::session::SessionUpdate;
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
            fs::write(
                dir.join("registry.toml"),
                format!(
                    "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"app\"\norganization = \"Gurren\"\nremote = \"r\"\nrevision = \"main\"\npath = \"{checkout_text}\"\n"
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
}
