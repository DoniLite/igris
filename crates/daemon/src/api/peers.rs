//! Peers seen from this node: which answer, and what they let this node do;
//! and requests relayed to a peer's API with this node's identity.

use super::{AppState, error};
use crate::peer::{self, Identity};
use axum::Json;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use igris::application::registry;
use igris::domain::peer::Peer;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/v1/peers", get(list))
}

/// This node's identity and the peer named `node`.
fn peer_and_identity(state: &AppState, node: &str) -> Result<(Identity, Peer), Response> {
    let registry = registry::load_if_exists(&state.config.registry_path)
        .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "no registry"))?;
    let peer = registry
        .peer(node)
        .cloned()
        .ok_or_else(|| error(StatusCode::NOT_FOUND, &format!("no peer `{node}`")))?;
    let identity = Identity::dir(&state.config.registry_path)
        .and_then(|dir| Identity::load(&dir))
        .map_err(|message| error(StatusCode::CONFLICT, &message))?;
    Ok((identity, peer))
}

/// Marks what came from `node`: an agent reads it as data from elsewhere.
fn mark(value: &mut Value, node: &str) {
    if let Some(tasks) = value.get_mut("tasks").and_then(Value::as_array_mut) {
        for task in tasks {
            task["node"] = json!(node);
        }
    } else if value.get("id").is_some() {
        value["node"] = json!(node);
    }
}

/// Sends a request to the peer `node` and answers with what it answered.
pub(super) async fn forward(
    state: AppState,
    node: String,
    method: &'static str,
    path: String,
    body: Option<String>,
) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let (identity, peer) = peer_and_identity(&state, &node)?;
        let (status, text) = peer::request(&identity, &peer, method, &path, body.as_deref())
            .map_err(|message| error(StatusCode::BAD_GATEWAY, &message))?;
        let mut value: Value = serde_json::from_str(&text).map_err(|_| {
            error(
                StatusCode::BAD_GATEWAY,
                &format!("peer {node} answered something that is not JSON"),
            )
        })?;
        mark(&mut value, &node);
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
        Ok::<_, Response>((status, Json(value)).into_response())
    })
    .await;
    match answer {
        Ok(Ok(response) | Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

/// Every peer with whether it answers and the grants it gives this node;
/// with `organization`, only that organization's grants.
async fn list(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let scope = params.get("organization").cloned();
    let answer = tokio::task::spawn_blocking(move || {
        let registry = registry::load_if_exists(&state.config.registry_path)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?;
        let peers = registry.map(|registry| registry.peers).unwrap_or_default();
        let identity = Identity::dir(&state.config.registry_path)
            .and_then(|dir| Identity::load(&dir))
            .ok();
        let checks: Vec<_> = peers
            .into_iter()
            .map(|peer| {
                let identity = identity.clone();
                std::thread::spawn(move || {
                    let health = identity.as_ref().map(|identity| {
                        peer::request(identity, &peer, "GET", "/peer/v1/health", None)
                    });
                    (peer, health)
                })
            })
            .collect();
        let mut listed = Vec::new();
        for check in checks {
            let Ok((peer, health)) = check.join() else {
                continue;
            };
            let given: Value = match &health {
                Some(Ok((200, body))) => serde_json::from_str::<Value>(body)
                    .map(|value| value["grants"].clone())
                    .unwrap_or(json!([])),
                _ => json!([]),
            };
            let given: Vec<Value> = given
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|grant| {
                    scope
                        .as_ref()
                        .is_none_or(|scope| grant["organization"] == scope.as_str())
                })
                .collect();
            listed.push(json!({
                "id": peer.id,
                "reachable": matches!(health, Some(Ok((200, _)))),
                "grants_given": given,
            }));
        }
        Ok::<_, Response>(Json(json!({ "peers": listed })).into_response())
    })
    .await;
    match answer {
        Ok(Ok(response) | Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}
