//! Tasks: launching, listing, stopping, protecting, confirming, resuming,
//! and the reports hooks send about sessions started by hand.

use super::{Answer, AppState, Failure, blocking, error, load, relayed_query};
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use igris::application::registry;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/tasks", get(list_tasks).post(create_task))
        .route("/v1/tasks/{id}", get(one_task).delete(cancel_task))
        .route("/v1/tasks/{id}/confirm", post(confirm_task))
        .route("/v1/tasks/{id}/resume", post(resume_task))
        .route("/v1/tasks/{id}/protect", post(protect_task))
        .route("/v1/tasks/{id}/messages", post(message_task))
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

fn cancelled(entry: &crate::tasks::Entry, outcome: crate::tasks::Cancelled) -> Value {
    use crate::tasks::Cancelled;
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
    let seen: crate::tasks::Observation = serde_json::from_slice(&body).map_err(|problem| {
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

async fn create_task(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    if params.get("node").map(String::as_str) == Some("auto") {
        return super::fleet::spawn_auto(state, params.get("session").cloned(), body).await;
    }
    if let Some(node) = params.get("node") {
        let body = String::from_utf8_lossy(&body).into_owned();
        let group = serde_json::from_str::<crate::tasks::Request>(&body)
            .ok()
            .and_then(|request| request.group);
        let registry_path = state.config.registry_path.clone();
        let known = registry::load_if_exists(&registry_path).ok().flatten();
        let body = with_remote(known.as_ref(), &body);
        let response = super::peers::forward(
            state,
            node.clone(),
            params.get("session").cloned(),
            "POST",
            "/peer/v1/tasks".to_owned(),
            Some(body),
        )
        .await;
        if response.status() != StatusCode::CREATED || group.is_none() {
            return response;
        }
        // The peer's answer names the task's organization: the board's.
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, 4 * 1024 * 1024)
            .await
            .unwrap_or_default();
        let task: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        crate::groups::launched(
            &registry_path,
            task["organization"].as_str(),
            group.as_deref(),
            node,
        );
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    }
    let request: crate::tasks::Request = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(problem) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("invalid request: {problem}"),
            );
        }
    };
    let started = tokio::task::spawn_blocking(move || start_here(&state, request)).await;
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
) -> Response {
    if let Some(node) = params.get("node") {
        let path = format!(
            "/peer/v1/tasks{}",
            relayed_query(&params, &["organization", "by"])
        );
        return super::peers::forward(
            state,
            node.clone(),
            params.get("session").cloned(),
            "GET",
            path,
            None,
        )
        .await;
    }
    let tasks: Vec<Value> = state
        .tasks
        .list(scope(&params))
        .iter()
        .map(|entry| entry.describe(false))
        .collect();
    Json(json!({ "tasks": tasks })).into_response()
}

async fn one_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if let Err(failure) = valid_id(&id) {
        return failure.into_response();
    }
    if let Some(node) = params.get("node") {
        let path = format!(
            "/peer/v1/tasks/{id}{}",
            relayed_query(&params, &["organization", "by"])
        );
        return super::peers::forward(
            state,
            node.clone(),
            params.get("session").cloned(),
            "GET",
            path,
            None,
        )
        .await;
    }
    state
        .tasks
        .get(&id, scope(&params))
        .map(|entry| Json(entry.describe(true)).into_response())
        .unwrap_or_else(|| error(StatusCode::NOT_FOUND, &format!("no task `{id}`")))
}

async fn cancel_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if let Err(failure) = valid_id(&id) {
        return failure.into_response();
    }
    if let Some(node) = params.get("node") {
        let path = format!(
            "/peer/v1/tasks/{id}{}",
            relayed_query(&params, &["organization", "by"])
        );
        return super::peers::forward(
            state,
            node.clone(),
            params.get("session").cloned(),
            "DELETE",
            path,
            None,
        )
        .await;
    }
    state
        .tasks
        .cancel(&id, scope(&params), &actor(&params))
        .map(|(entry, outcome)| Json(cancelled(&entry, outcome)).into_response())
        .unwrap_or_else(|| error(StatusCode::NOT_FOUND, &format!("no task `{id}`")))
}

/// The body of a message request.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MessageBody {
    pub(crate) text: String,
}

/// The answer to a message request, shared with the peer endpoint.
pub(crate) fn message_answer(
    outcome: Result<crate::tasks::Messaged, crate::tasks::Refused>,
    id: &str,
) -> Response {
    use crate::tasks::Refused;
    match outcome {
        Ok(sent) => {
            let mut value = json!({"to": sent.to, "queued": true});
            if let Some(note) = sent.note {
                value["note"] = json!(note);
            }
            (StatusCode::ACCEPTED, Json(value)).into_response()
        }
        Err(Refused::NotFound) => error(StatusCode::NOT_FOUND, &format!("no task `{id}`")),
        Err(Refused::Invalid(message)) => error(StatusCode::BAD_REQUEST, &message),
        Err(Refused::Conflict(message)) => error(StatusCode::CONFLICT, &message),
    }
}

/// Queues a message for a task here, or on `node`.
async fn message_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    if let Err(failure) = valid_id(&id) {
        return failure.into_response();
    }
    if let Some(node) = params.get("node") {
        let path = format!(
            "/peer/v1/tasks/{id}/messages{}",
            relayed_query(&params, &["organization", "by"])
        );
        let body = String::from_utf8_lossy(&body).into_owned();
        return super::peers::forward(
            state,
            node.clone(),
            params.get("session").cloned(),
            "POST",
            path,
            Some(body),
        )
        .await;
    }
    let request: MessageBody = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(problem) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("invalid message: {problem}"),
            );
        }
    };
    let outcome = state
        .tasks
        .message(&id, scope(&params), &actor(&params), &request.text);
    message_answer(outcome, &id)
}

/// Starts `request` on this node: the task, described.
pub(super) fn start_here(
    state: &AppState,
    request: crate::tasks::Request,
) -> Result<Value, Failure> {
    use crate::tasks::{Refusal, prepare_with_shared};
    let registry = registry::load_if_exists(&state.config.registry_path)
        .map_err(|message| Failure(StatusCode::INTERNAL_SERVER_ERROR, message))?
        .ok_or_else(|| Failure(StatusCode::NOT_FOUND, "no registry".to_owned()))?;
    let mut random = [0u8; 2];
    getrandom::fill(&mut random)
        .map_err(|problem| Failure::from(format!("cannot draw a task id: {problem}")))?;
    let registry_path = state.config.registry_path.clone();
    let mut launch = prepare_with_shared(
        &registry,
        state.tasks.dir(),
        &state.config.policies_dir,
        &state.config.executors,
        request,
        u16::from_be_bytes(random),
        &|project| crate::peer::shared_models(&registry_path, project),
    )
    .map_err(|refusal| match refusal {
        Refusal::Invalid(message) => Failure(StatusCode::BAD_REQUEST, message),
        Refusal::NotFound(message) => Failure(StatusCode::NOT_FOUND, message),
        Refusal::Failed(message) => Failure(StatusCode::INTERNAL_SERVER_ERROR, message),
    })?;
    // This node's own secrets, for its own task: never the requester's.
    crate::tasks::give_secrets(
        &mut launch,
        &registry,
        &state.config.state_dir,
        state.config.keystore.as_ref(),
    );
    let entry = state.tasks.start(launch)?;
    Ok(entry.describe(false))
}

#[cfg(test)]
mod tests {
    use crate::api::fixture::Fixture;
    use serde_json::json;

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
    fn a_message_is_queued_for_a_running_session_of_the_organization() {
        let fixture = Fixture::start("task-message", None);
        let cwd = fixture
            .dir
            .join("app")
            .display()
            .to_string()
            .replace('\\', "/");
        let report =
            json!({"harness":"claude-code","session":"s1","cwd":cwd,"event":"SessionStart"});
        let (_, task) = fixture.call("POST", "/v1/observe", Some(&report.to_string()));
        let id = task["id"].as_str().expect("id").to_owned();
        let path = format!("/v1/tasks/{id}/messages?organization=Gurren&by=session:x");
        let (status, body) =
            fixture.call("POST", &path, Some(r#"{"text":"rebase on main first"}"#));
        assert_eq!(status, 202, "{body}");
        assert_eq!(body["to"], id.as_str());
        let queued = std::fs::read_to_string(fixture.dir.join(format!("messages/{id}.jsonl")))
            .expect("queued");
        assert!(queued.contains("\"from\":\"session:x\""), "{queued}");
        let other = format!("/v1/tasks/{id}/messages?organization=Other");
        assert_eq!(
            fixture.call("POST", &other, Some(r#"{"text":"hi"}"#)).0,
            404
        );
        assert_eq!(fixture.call("POST", &path, Some(r#"{"text":"  "}"#)).0, 400);
        assert_eq!(fixture.call("POST", &path, Some(r#"{"txt":"hi"}"#)).0, 400);
        assert_eq!(
            fixture
                .call("POST", "/v1/tasks/t-9/messages", Some(r#"{"text":"hi"}"#))
                .0,
            404
        );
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

/// The task request with the project's remote as this node knows it, so the
/// peer can refuse a project id that is another repository there.
pub(super) fn with_remote(
    registry: Option<&igris::domain::registry::Registry>,
    body: &str,
) -> String {
    let Ok(Value::Object(mut request)) = serde_json::from_str::<Value>(body) else {
        return body.to_owned();
    };
    let remote = registry.and_then(|registry| {
        let project = request.get("project")?.as_str()?;
        registry
            .projects
            .iter()
            .find(|known| known.id == project)
            .map(|known| known.remote.clone())
    });
    match remote {
        Some(remote) if !remote.is_empty() && !request.contains_key("remote") => {
            request.insert("remote".to_owned(), Value::String(remote));
            Value::Object(request).to_string()
        }
        _ => body.to_owned(),
    }
}

#[cfg(test)]
mod remote_tests {
    use super::*;

    #[test]
    fn a_forwarded_task_names_the_project_remote_known_here() {
        let dir = std::env::temp_dir().join(format!("igris-with-remote-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("registry.toml");
        std::fs::write(
            &path,
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"test\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"app\"\norganization = \"acme\"\nremote = \"https://example.com/acme/app.git\"\nrevision = \"main\"\npath = 'x'\n",
        )
        .expect("write");
        let registry = registry::load(&path).expect("registry");
        let _ = std::fs::remove_dir_all(&dir);
        let body = r#"{"harness":"fake","project":"app","title":"T","instruction":"go"}"#;
        let sent: Value = serde_json::from_str(&with_remote(Some(&registry), body)).expect("json");
        assert_eq!(sent["remote"], "https://example.com/acme/app.git");
        assert_eq!(sent["instruction"], "go");
        let unknown = r#"{"project":"other"}"#;
        assert_eq!(with_remote(Some(&registry), unknown), unknown);
        assert_eq!(with_remote(None, body), body);
        let broken = "not json";
        assert_eq!(with_remote(Some(&registry), broken), broken);
    }
}
