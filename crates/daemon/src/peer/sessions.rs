//! Session records a peer may read here, with the `context` grant for the
//! project's organization (and the requester's `organization` scope, when
//! given). A peer without it learns nothing of the project: 404.

use super::{PeerState, error};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use igris::application::session;
use igris::domain::peer::{Capability, Peer, is_plain_name};
use igris::domain::registry::{Project, Registry};
use serde_json::json;
use std::collections::HashMap;

/// The newest records a peer gets in a list.
const SHARED_SESSIONS: usize = 5;

pub(super) fn routes() -> Router<PeerState> {
    Router::new()
        .route("/peer/v1/projects/{id}/sessions", get(list))
        .route("/peer/v1/projects/{id}/sessions/{session}", get(read))
}

fn not_found(what: &str) -> Response {
    error(StatusCode::NOT_FOUND, &format!("no {what}"))
}

/// The project `id`, when the peer may read its context.
fn granted(
    state: &PeerState,
    peer: &Peer,
    id: &str,
    params: &HashMap<String, String>,
) -> Result<(Registry, Project), Response> {
    super::granted_project(
        state,
        peer,
        id,
        Capability::Context,
        params.get("organization"),
    )
}

async fn list(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let (registry, project) = granted(&state, &peer, &id, &params)?;
        let root = session::memory_root(&registry, &state.registry_path);
        let mut records = session::list(&root, &project.organization, &project.id)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?;
        records.truncate(SHARED_SESSIONS);
        Ok::<_, Response>(Json(json!({ "sessions": records })).into_response())
    })
    .await;
    match answer {
        Ok(Ok(response) | Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

async fn read(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path((id, session_id)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let (registry, project) = granted(&state, &peer, &id, &params)?;
        let missing = || not_found(&format!("session `{session_id}`"));
        if !is_plain_name(&session_id) {
            return Err(missing());
        }
        let root = session::memory_root(&registry, &state.registry_path);
        let record = session::read(&root, &project.organization, &project.id, &session_id)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
            .ok_or_else(missing)?;
        Ok::<_, Response>(Json(json!(record)).into_response())
    })
    .await;
    match answer {
        Ok(Ok(response) | Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}
