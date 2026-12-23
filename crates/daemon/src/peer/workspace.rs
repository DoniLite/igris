//! A project checkout a peer may list, search, and read, with the
//! `workspace` grant for the project (and the requester's `organization`
//! scope, when given). Answers leave out secret-like files and the context
//! policy's denied paths, and are bounded; see `igris::application::workspace`.

use super::{PeerState, error, granted_project};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use igris::application::policy;
use igris::application::workspace::{self, Workspace};
use igris::domain::peer::{Capability, Peer};
use serde_json::json;
use std::collections::HashMap;

pub(super) fn routes() -> Router<PeerState> {
    Router::new()
        .route("/peer/v1/projects/{id}/files", get(files))
        .route("/peer/v1/projects/{id}/search", get(search))
        .route("/peer/v1/projects/{id}/file", get(read))
}

type Params = HashMap<String, String>;

/// Runs `answer` on the checkout of project `id`, when the peer may reach it.
async fn on_checkout<F>(
    state: PeerState,
    peer: Peer,
    id: String,
    params: Params,
    answer: F,
) -> Response
where
    F: FnOnce(&Workspace, &Params) -> Result<serde_json::Value, String> + Send + 'static,
{
    let outcome = tokio::task::spawn_blocking(move || {
        let (_, project) = granted_project(
            &state,
            &peer,
            &id,
            Capability::Workspace,
            params.get("organization"),
        )?;
        let rules = policy::load(&state.policies_dir, &project.organization)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?;
        let checkout = Workspace::open(std::path::Path::new(&project.path), rules)
            .map_err(|message| error(StatusCode::CONFLICT, &message))?;
        let value = answer(&checkout, &params)
            .map_err(|message| error(StatusCode::BAD_REQUEST, &message))?;
        Ok::<_, Response>(Json(value).into_response())
    })
    .await;
    match outcome {
        Ok(Ok(response) | Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

fn number(params: &Params, key: &str, default: usize) -> Result<usize, String> {
    match params.get(key) {
        None => Ok(default),
        Some(text) => text
            .parse()
            .map_err(|_| format!("`{key}` must be a number")),
    }
}

async fn files(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path(id): Path<String>,
    Query(params): Query<Params>,
) -> Response {
    on_checkout(state, peer, id, params, |checkout, params| {
        let listing = checkout.files(
            params.get("path").map(String::as_str),
            params.get("glob").map(String::as_str),
            number(params, "limit", 100)?,
        )?;
        Ok(json!(listing))
    })
    .await
}

async fn search(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path(id): Path<String>,
    Query(params): Query<Params>,
) -> Response {
    on_checkout(state, peer, id, params, |checkout, params| {
        let matches = checkout.search(&workspace::Query {
            text: params.get("query").map(String::as_str).unwrap_or(""),
            regex: params.get("regex").is_some_and(|value| value == "true"),
            glob: params.get("glob").map(String::as_str),
            limit: number(params, "limit", 50)?,
        })?;
        Ok(json!(matches))
    })
    .await
}

async fn read(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path(id): Path<String>,
    Query(params): Query<Params>,
) -> Response {
    on_checkout(state, peer, id, params, |checkout, params| {
        let path = params.get("path").ok_or("`path` is required")?;
        let excerpt = checkout.read(
            path,
            number(params, "offset", 1)?,
            number(params, "lines", 200)?,
        )?;
        Ok(json!(excerpt))
    })
    .await
}
