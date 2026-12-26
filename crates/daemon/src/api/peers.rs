//! Peers seen from this node: which answer, and what they let this node do;
//! and requests relayed to a peer's API with this node's identity.

use super::{AppState, error};
use crate::peer::{self, Identity};
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use igris::application::registry;
use igris::domain::context::PeerSession;
use igris::domain::peer::Peer;
use igris::domain::session::SessionRecord;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long the context package waits for each peer's sessions.
const SESSIONS_WAIT: Duration = Duration::from_secs(1);
/// Sessions of one peer listed in the context package.
const SESSIONS_PER_PEER: usize = 3;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/peers", get(list))
        .route("/v1/projects/{id}/peer-sessions", get(peer_sessions))
        .route("/v1/projects/{id}/organization", get(organization))
}

/// The latest sessions of project `id` that peers share with this node,
/// and the peers that did not answer within `SESSIONS_WAIT`. Peers that
/// do not grant `context` for the project answer 404 and are left out.
pub(super) fn shared_sessions(state: &AppState, id: &str) -> (Vec<PeerSession>, Vec<String>) {
    if !super::projects::plain_name(id) {
        return (Vec::new(), Vec::new());
    }
    let peers = registry::load_if_exists(&state.config.registry_path)
        .ok()
        .flatten()
        .map(|registry| registry.peers)
        .unwrap_or_default();
    let Some(identity) = Identity::of_registry(&state.config.registry_path).ok() else {
        return (Vec::new(), Vec::new());
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    let path = format!("/peer/v1/projects/{id}/sessions");
    for peer in &peers {
        let (sender, identity, peer, path) =
            (sender.clone(), identity.clone(), peer.clone(), path.clone());
        std::thread::spawn(move || {
            let answer = peer::request_within(&identity, &peer, "GET", &path, None, SESSIONS_WAIT);
            let _ = sender.send((peer.id, answer));
        });
    }
    drop(sender);
    let deadline = Instant::now() + SESSIONS_WAIT;
    let mut answered = Vec::new();
    let mut sessions = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok((node, answer)) = receiver.recv_timeout(left) else {
            break;
        };
        match answer {
            Ok((200, body)) => {
                let records = serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|value| value.get("sessions").cloned())
                    .and_then(|list| serde_json::from_value::<Vec<SessionRecord>>(list).ok());
                if let Some(records) = records {
                    sessions.extend(
                        records
                            .iter()
                            .take(SESSIONS_PER_PEER)
                            .map(|record| PeerSession::of(&node, record)),
                    );
                    answered.push(node);
                }
            }
            Ok((404, _)) => answered.push(node),
            _ => {}
        }
    }
    let silent = peers
        .into_iter()
        .map(|peer| peer.id)
        .filter(|id| !answered.contains(id))
        .collect();
    sessions.sort_by(|a, b| b.updated.cmp(&a.updated));
    (sessions, silent)
}

async fn peer_sessions(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let (sessions, silent) = shared_sessions(&state, &id);
        Json(json!({ "sessions": sessions, "silent": silent })).into_response()
    })
    .await;
    answer.unwrap_or_else(|problem| error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()))
}

/// What the organization node named by the project's `.igris/` serves
/// it, for the MCP server's package: `null` when it names none or one the
/// person has not accepted.
async fn organization(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let shares = organization_of(&state, &id);
        Json(json!({ "organization": shares })).into_response()
    })
    .await;
    answer.unwrap_or_else(|problem| error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()))
}

/// The organization context of the registered project `id`.
pub(crate) fn organization_of(
    state: &AppState,
    id: &str,
) -> Option<igris::domain::context::OrganizationShares> {
    let registry = registry::load_if_exists(&state.config.registry_path)
        .ok()
        .flatten()?;
    let project = registry.projects.iter().find(|project| project.id == id)?;
    crate::peer::organization_shares(
        &state.config.registry_path,
        std::path::Path::new(&project.path),
    )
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
    let identity = Identity::of_registry(&state.config.registry_path)
        .map_err(|message| error(StatusCode::CONFLICT, &message))?;
    Ok((identity, peer))
}

/// Marks what came from `node`: an agent reads it as data from elsewhere.
fn mark(value: &mut Value, node: &str) {
    let list = ["tasks", "sessions"]
        .into_iter()
        .find(|key| value.get(*key).is_some_and(Value::is_array));
    if let Some(key) = list {
        for item in value[key].as_array_mut().into_iter().flatten() {
            item["node"] = json!(node);
        }
    } else if let Some(fields) = value.as_object_mut() {
        fields.insert("node".to_owned(), json!(node));
    }
}

/// Sends a request to the peer `node` and answers with what it answered;
/// `session`, the task or session of this node the request is made for,
/// lets the peer apply grants it gave that session.
pub(super) async fn forward(
    state: AppState,
    node: String,
    session: Option<String>,
    method: &'static str,
    path: String,
    body: Option<String>,
) -> Response {
    if let Some(session) = &session
        && !igris::domain::task::is_task_id(session)
    {
        return error(
            StatusCode::BAD_REQUEST,
            "`session` must be a task or session id",
        );
    }
    let answer = tokio::task::spawn_blocking(move || {
        let (identity, peer) = peer_and_identity(&state, &node)?;
        let (status, text) = peer::request_as(
            &identity,
            &peer,
            method,
            &path,
            body.as_deref(),
            session.as_deref(),
        )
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
        let identity = Identity::of_registry(&state.config.registry_path).ok();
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
            let answer: Value = match &health {
                Some(Ok((200, body))) => serde_json::from_str::<Value>(body).unwrap_or_default(),
                _ => Value::Null,
            };
            let given = if answer["grants"].is_array() {
                answer["grants"].clone()
            } else {
                json!([])
            };
            // How the peer sees this node (spec 0022): one of its owner's
            // machines, or another person's node.
            let relation = answer["relation"].as_str().map(str::to_owned);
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
                "relation": relation,
                // What it runs for this node's tasks (spec 0023).
                "offers": answer.get("offers").filter(|offers| offers.is_object()),
                // Which harness its last runs found unable to run (spec 0026 F2).
                "health": answer.get("health").filter(|health| health.is_array()),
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

#[cfg(test)]
mod tests {
    use crate::api::fixture::Fixture;
    use crate::peer::testing::serve_state;
    use crate::peer::{Identity, PeerState};
    use crate::tasks::testing::scratch;
    use igris::application::session::{ActiveSession, memory_root};
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::time::Instant;

    #[test]
    fn context_lists_what_peers_share_and_names_the_silent_ones() {
        let fixture = Fixture::start("peer-sessions", None);
        let local = Identity::create(&fixture.dir.join("node"), "laptop").expect("identity");
        // A peer that grants this node `context` for its project `app`.
        let grant = format!(
            "[[peers]]\nid = \"laptop\"\naddress = \"127.0.0.1:1\"\nfingerprint = \"{}\"\n[[peers.grants]]\norganization = \"acme\"\ncapabilities = [\"context\"]\n",
            local.fingerprint()
        );
        let (cloud, cloud_registry) = scratch("api-peer-sessions", &grant);
        let cloud_path = cloud.dir.join("registry.toml");
        let update = igris::domain::session::SessionUpdate {
            title: Some("Cloud work".to_owned()),
            ..Default::default()
        };
        let saved = ActiveSession::new(
            &memory_root(&cloud_registry, &cloud_path),
            &cloud_registry.projects[0],
            "hermes",
            None,
        )
        .save(&update)
        .expect("save");
        let cloud_identity = Identity::create(&cloud.dir.join("node"), "cloud").expect("identity");
        let state = PeerState::new(
            cloud_path.clone(),
            "cloud".to_owned(),
            cloud.dir.join("node/audit.log"),
            None,
            Vec::new(),
        );
        let (address, shutdown, handle) = serve_state(&cloud_identity, &cloud_path, state);
        // A peer that accepts connections and never answers.
        let mute = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let mute_address = mute.local_addr().expect("address");
        let other = format!("sha256:{}", "ab".repeat(32));
        let mut registry = OpenOptions::new()
            .append(true)
            .open(fixture.dir.join("registry.toml"))
            .expect("registry");
        write!(
            registry,
            "[[peers]]\nid = \"cloud\"\naddress = \"{address}\"\nfingerprint = \"{}\"\n[[peers]]\nid = \"mute\"\naddress = \"{mute_address}\"\nfingerprint = \"{other}\"\n",
            cloud_identity.fingerprint()
        )
        .expect("peers");
        drop(registry);

        let started = Instant::now();
        let (status, body) = fixture.get("/v1/projects/app/peer-sessions");
        assert!(
            started.elapsed().as_secs_f64() < 3.0,
            "{:?}",
            started.elapsed()
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["sessions"][0]["node"], "cloud");
        assert_eq!(body["sessions"][0]["id"], saved.id.as_str());
        assert_eq!(body["sessions"][0]["title"], "Cloud work");
        assert_eq!(body["silent"], serde_json::json!(["mute"]));

        let (status, context) = fixture.get("/v1/projects/app/context");
        assert_eq!(status, 200, "{context}");
        let text = context["sections"].to_string();
        assert!(text.contains("remote content"), "{text}");
        assert!(text.contains(&saved.id), "{text}");

        let (status, relayed) = fixture.get("/v1/projects/app/sessions?node=cloud");
        assert_eq!(status, 200, "{relayed}");
        assert_eq!(relayed["sessions"][0]["node"], "cloud");
        let one = format!("/v1/projects/app/sessions/{}?node=cloud", saved.id);
        let (status, record) = fixture.get(&one);
        assert_eq!(status, 200, "{record}");
        assert_eq!(
            (record["title"].as_str(), record["node"].as_str()),
            (Some("Cloud work"), Some("cloud"))
        );
        assert_eq!(
            fixture.get("/v1/projects/a%2F..%2Fb/sessions?node=cloud").0,
            404
        );

        shutdown.notify_one();
        handle.join().expect("join");
        drop(mute);
    }

    #[test]
    fn a_relayed_request_names_its_session_for_session_grants() {
        let fixture = Fixture::start("peer-session-relay", None);
        let local = Identity::create(&fixture.dir.join("node"), "laptop").expect("identity");
        let session = "t-20261224-100000-codex-3f2a";
        let grant = format!(
            "[[peers]]\nid = \"laptop\"\naddress = \"127.0.0.1:1\"\nfingerprint = \"{}\"\n[[peers.grants]]\norganization = \"acme\"\ncapabilities = [\"context\"]\nsession = \"{session}\"\n",
            local.fingerprint()
        );
        let (cloud, _) = scratch("api-peer-session-relay", &grant);
        let cloud_path = cloud.dir.join("registry.toml");
        let cloud_identity = Identity::create(&cloud.dir.join("node"), "cloud").expect("identity");
        let state = PeerState::new(
            cloud_path.clone(),
            "cloud".to_owned(),
            cloud.dir.join("node/audit.log"),
            None,
            Vec::new(),
        );
        let (address, shutdown, handle) = serve_state(&cloud_identity, &cloud_path, state);
        let mut registry = OpenOptions::new()
            .append(true)
            .open(fixture.dir.join("registry.toml"))
            .expect("registry");
        write!(
            registry,
            "[[peers]]\nid = \"cloud\"\naddress = \"{address}\"\nfingerprint = \"{}\"\n",
            cloud_identity.fingerprint()
        )
        .expect("peers");
        drop(registry);

        let named = format!("/v1/projects/app/sessions?node=cloud&session={session}");
        assert_eq!(fixture.get(&named).0, 200, "the session the grant names");
        assert_eq!(fixture.get("/v1/projects/app/sessions?node=cloud").0, 404);
        let other = "/v1/projects/app/sessions?node=cloud&session=t-20261224-100000-codex-9999";
        assert_eq!(fixture.get(other).0, 404, "another session");
        let forged = "/v1/projects/app/sessions?node=cloud&session=t-a%0d%0aX-Evil:%201";
        assert_eq!(fixture.get(forged).0, 400, "a session that is not an id");

        shutdown.notify_one();
        handle.join().expect("join");
    }
}
