//! A peer's project checkout, reached through this node's identity: list,
//! search, and read. Only relayed: agents work on a local checkout with
//! their own tools, so these endpoints require `node`.

use super::{AppState, error, peers, projects::plain_name, relayed_query};
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use std::collections::HashMap;

/// The query keys a peer's workspace endpoints take.
const KEYS: &[&str] = &[
    "organization",
    "path",
    "glob",
    "limit",
    "query",
    "regex",
    "offset",
    "lines",
];

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/projects/{id}/files", get(files))
        .route("/v1/projects/{id}/search", get(search))
        .route("/v1/projects/{id}/file", get(file))
}

async fn relay(
    state: AppState,
    id: String,
    params: HashMap<String, String>,
    endpoint: &str,
) -> Response {
    let Some(node) = params.get("node").cloned() else {
        return error(
            StatusCode::BAD_REQUEST,
            "`node` is required: these endpoints reach a peer's checkout; a local checkout is read with the harness's own tools",
        );
    };
    if !plain_name(&id) {
        return error(StatusCode::NOT_FOUND, &format!("no project `{id}`"));
    }
    let path = format!(
        "/peer/v1/projects/{id}/{endpoint}{}",
        relayed_query(&params, KEYS)
    );
    peers::forward(
        state,
        node,
        params.get("session").cloned(),
        "GET",
        path,
        None,
    )
    .await
}

async fn files(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    relay(state, id, params, "files").await
}

async fn search(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    relay(state, id, params, "search").await
}

async fn file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    relay(state, id, params, "file").await
}
