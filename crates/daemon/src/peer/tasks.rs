//! Tasks a peer may launch, list, read, and cancel here. Launching, listing,
//! and reading need the `tasks` grant for the task's organization;
//! cancelling and messaging need `control`. A peer without `tasks` for an organization
//! learns nothing of it: those requests answer 404. Confirming a protected
//! task's cancellation is never possible from a peer.

use super::{PeerState, error};
use crate::tasks::{Cancelled, Refusal, Request, prepare};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use igris::adapters::clock;
use igris::application::registry;
use igris::domain::peer::{Capability, Peer};
use igris::domain::task::is_task_id;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn routes() -> Router<PeerState> {
    Router::new()
        .route("/peer/v1/tasks", get(list).post(spawn))
        .route("/peer/v1/tasks/{id}", get(read).delete(cancel))
        .route("/peer/v1/tasks/{id}/messages", axum::routing::post(message))
}

fn not_found(what: &str) -> Response {
    error(StatusCode::NOT_FOUND, &format!("no {what}"))
}

/// The tasks service, when this node runs one.
fn service(state: &PeerState) -> Result<&crate::tasks::Tasks, Response> {
    state
        .tasks
        .as_deref()
        .ok_or_else(|| error(StatusCode::NOT_IMPLEMENTED, "this node runs no tasks"))
}

async fn spawn(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    body: axum::body::Bytes,
) -> Response {
    let mut request: Request = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(problem) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("invalid request: {problem}"),
            );
        }
    };
    let outcome = tokio::task::spawn_blocking(move || {
        let tasks = service(&state)?;
        let registry = registry::load_if_exists(&state.registry_path)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
            .ok_or_else(|| not_found("registry"))?;
        let organization = registry
            .projects
            .iter()
            .find(|project| project.id == request.project)
            .map(|project| project.organization.clone())
            .filter(|organization| {
                peer.allows(
                    organization,
                    &request.project,
                    Capability::Tasks,
                    &clock::now(),
                )
            })
            .ok_or_else(|| not_found(&format!("project `{}`", request.project)))?;
        // The requester may narrow the scope to its agent's organization;
        // what it may reach is decided here, by the grant.
        if request
            .organization
            .as_ref()
            .is_some_and(|scope| scope != &organization)
        {
            return Err(not_found(&format!("project `{}`", request.project)));
        }
        request.organization = Some(organization);
        request.created_by = Some(match &request.created_by {
            Some(by) => format!("peer:{}/{}", peer.id, clip(by)),
            None => format!("peer:{}", peer.id),
        });
        let mut random = [0u8; 2];
        getrandom::fill(&mut random)
            .map_err(|problem| error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()))?;
        let mut launch = prepare(
            &registry,
            tasks.dir(),
            &state.policies_dir,
            &state.executors,
            request,
            u16::from_be_bytes(random),
        )
        .map_err(|refusal| match refusal {
            Refusal::Invalid(message) => error(StatusCode::BAD_REQUEST, &message),
            Refusal::NotFound(message) => error(StatusCode::NOT_FOUND, &message),
            Refusal::Failed(message) => error(StatusCode::INTERNAL_SERVER_ERROR, &message),
        })?;
        // This node's own secrets, for its own task: never the requester's.
        crate::tasks::give_secrets(
            &mut launch,
            &registry,
            &state.registry_path,
            state.keystore.as_ref(),
        );
        let entry = tasks
            .start(launch)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?;
        Ok::<_, Response>(entry.describe(false))
    })
    .await;
    match outcome {
        Ok(Ok(task)) => (StatusCode::CREATED, Json(task)).into_response(),
        Ok(Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

/// Tasks of the organizations the peer holds `tasks` for, narrowed to
/// `organization` when given.
async fn list(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let tasks = match service(&state) {
        Ok(tasks) => tasks,
        Err(response) => return response,
    };
    let scope = params.get("organization");
    let visible: Vec<Value> = tasks
        .list(None)
        .iter()
        .filter(|entry| {
            let task = entry.task();
            peer.allows(
                &task.organization,
                &task.project,
                Capability::Tasks,
                &clock::now(),
            ) && scope.is_none_or(|scope| scope == &task.organization)
        })
        .map(|entry| entry.describe(false))
        .collect();
    Json(json!({ "tasks": visible })).into_response()
}

/// The task, when the peer may see it.
fn visible(
    state: &PeerState,
    peer: &Peer,
    id: &str,
    scope: Option<&String>,
) -> Result<std::sync::Arc<crate::tasks::Entry>, Response> {
    if !is_task_id(id) {
        return Err(error(StatusCode::BAD_REQUEST, "invalid task id"));
    }
    let entry = service(state)?
        .get(id, None)
        .filter(|entry| {
            let task = entry.task();
            peer.allows(
                &task.organization,
                &task.project,
                Capability::Tasks,
                &clock::now(),
            ) && scope.is_none_or(|scope| scope == &task.organization)
        })
        .ok_or_else(|| not_found(&format!("task `{id}`")))?;
    Ok(entry)
}

async fn read(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    match visible(&state, &peer, &id, params.get("organization")) {
        Ok(entry) => Json(entry.describe(true)).into_response(),
        Err(response) => response,
    }
}

async fn cancel(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let entry = match visible(&state, &peer, &id, params.get("organization")) {
        Ok(entry) => entry,
        Err(response) => return response,
    };
    let task = entry.task();
    if let Err(response) = super::require(
        &peer,
        &task.organization,
        &task.project,
        Capability::Control,
    ) {
        return response;
    }
    let by = sender(&peer, &params);
    let Ok(tasks) = service(&state) else {
        return error(StatusCode::NOT_IMPLEMENTED, "this node runs no tasks");
    };
    match tasks.cancel(&id, Some(&task.organization), &by) {
        Some((entry, outcome)) => {
            let mut value = entry.describe(false);
            value["cancel"] = json!(match outcome {
                Cancelled::Requested => "stopping",
                Cancelled::Pending => "pending",
                Cancelled::Signalled { .. } => "signalled",
                Cancelled::Finished => "finished",
            });
            if let Cancelled::Signalled { note: Some(note) } = outcome {
                value["note"] = json!(note);
            }
            Json(value).into_response()
        }
        None => not_found(&format!("task `{id}`")),
    }
}

/// Queues a message for a task here; the sender is the peer and the agent
/// it names.
async fn message(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let entry = match visible(&state, &peer, &id, params.get("organization")) {
        Ok(entry) => entry,
        Err(response) => return response,
    };
    let task = entry.task();
    if let Err(response) = super::require(
        &peer,
        &task.organization,
        &task.project,
        Capability::Control,
    ) {
        return response;
    }
    let request: crate::api::MessageBody = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(problem) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("invalid message: {problem}"),
            );
        }
    };
    let Ok(tasks) = service(&state) else {
        return error(StatusCode::NOT_IMPLEMENTED, "this node runs no tasks");
    };
    let outcome = tasks.message(
        &id,
        Some(&task.organization),
        &sender(&peer, &params),
        &request.text,
    );
    crate::api::message_answer(outcome, &id)
}

/// `peer:<node>`, followed by the agent the peer names in `by`.
fn sender(peer: &Peer, params: &HashMap<String, String>) -> String {
    match params.get("by") {
        Some(by) => format!("peer:{}/{}", peer.id, clip(by)),
        None => format!("peer:{}", peer.id),
    }
}

fn clip(text: &str) -> String {
    text.chars().take(120).collect()
}
