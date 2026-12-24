//! A group's board in one organization, exchanged with the peer that
//! launched the group's tasks of that organization here (spec 0014 M2).
//! Only that peer may read or add to it, and only while its `tasks` grant
//! still covers one of those tasks; any other peer learns nothing (404).

use super::{PeerState, error};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use igris::adapters::{board, clock};
use igris::domain::board::{BOARD_LIMIT, Entry};
use igris::domain::peer::{Capability, Peer};
use igris::domain::task::is_group_name;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

pub(super) fn routes() -> Router<PeerState> {
    Router::new().route("/peer/v1/groups/{group}/notes", get(read).post(add))
}

/// How many of the group's tasks here `peer` launched, under a grant it
/// still holds, and how many of those are active; `None` when it may not
/// see the group.
fn launched_by(
    state: &PeerState,
    peer: &Peer,
    organization: &str,
    group: &str,
) -> Option<(usize, usize)> {
    if !is_group_name(group) {
        return None;
    }
    let tasks = state.tasks.as_deref()?;
    let own = format!("peer:{}", peer.id);
    let now = clock::now();
    let mut seen = 0;
    let mut active = 0;
    for entry in tasks.list(None) {
        let task = entry.task();
        let by_peer = task.created_by == own || task.created_by.starts_with(&format!("{own}/"));
        if task.group.as_deref() == Some(group)
            && task.organization == organization
            && by_peer
            && peer.allows(&task.organization, &task.project, Capability::Tasks, &now)
        {
            seen += 1;
            if !task.status.finished() {
                active += 1;
            }
        }
    }
    (seen > 0).then_some((seen, active))
}

/// The board folder of the organization a request names, if the peer may
/// use the group's board there, with its active task count.
fn reachable(
    state: &PeerState,
    peer: &Peer,
    params: &HashMap<String, String>,
    group: &str,
) -> Result<(std::path::PathBuf, usize), Response> {
    let not_found = || error(StatusCode::NOT_FOUND, "no group");
    let organization = params.get("organization").ok_or_else(not_found)?;
    let (_, active) = launched_by(state, peer, organization, group).ok_or_else(not_found)?;
    let dir = board::dir(&state.registry_path, organization).map_err(|_| not_found())?;
    Ok((dir, active))
}

async fn read(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path(group): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let (dir, active) = reachable(&state, &peer, &params, &group)?;
        let entries = board::load(&dir, &group);
        Ok::<_, Response>(Json(
            json!({ "group": group, "active": active, "entries": entries }),
        ))
    })
    .await;
    match answer {
        Ok(Ok(json)) => json.into_response(),
        Ok(Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Incoming {
    entries: Vec<Entry>,
}

async fn add(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Path(group): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let incoming: Incoming = match serde_json::from_slice(&body) {
        Ok(incoming) => incoming,
        Err(problem) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("invalid entries: {problem}"),
            );
        }
    };
    if incoming.entries.len() > BOARD_LIMIT {
        return error(StatusCode::BAD_REQUEST, "too many entries");
    }
    let answer = tokio::task::spawn_blocking(move || {
        let (dir, _) = reachable(&state, &peer, &params, &group)?;
        let added = board::merge(&dir, &group, incoming.entries)
            .map_err(|message| error(StatusCode::BAD_REQUEST, &message))?;
        Ok::<_, Response>(Json(json!({ "added": added })))
    })
    .await;
    match answer {
        Ok(Ok(json)) => json.into_response(),
        Ok(Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}
