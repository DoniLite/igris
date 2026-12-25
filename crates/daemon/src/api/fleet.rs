//! The fleet (spec 0014 M1): this node and every paired peer, each with
//! the tasks it lets this node see, gathered from the nodes that answer
//! within a short time; the others are reported unreachable. Nothing is
//! copied: each node keeps its own tasks.

use super::{AppState, error};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use igris::application::registry;
use igris::domain::peer::Peer;
use igris::domain::registry::Registry;
use igris::domain::task::is_group_name;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

/// How long the fleet view waits for each peer.
const PEER_TIMEOUT: Duration = Duration::from_secs(3);

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/v1/fleet", get(fleet))
}

/// This node's id in the fleet: its node id, else its machine id.
pub(super) fn node_id(registry: &Registry) -> String {
    registry
        .node
        .as_ref()
        .map(|node| node.id.clone())
        .unwrap_or_else(|| registry.machine.id.clone())
}

/// What one peer answered: its version and the tasks it lets this node
/// see, or why it did not answer.
pub(super) struct PeerView {
    pub id: String,
    pub reachable: bool,
    pub version: Option<String>,
    pub error: Option<String>,
    pub tasks: Vec<Value>,
    /// Mine or foreign, from its answer (spec 0022); `None` unreachable.
    pub relation: Option<&'static str>,
    /// Whether its key is listed in this node's workspace.
    pub listed: bool,
}

/// Asks every peer at once for its health and tasks (narrowed to
/// `organization` when given), each within `PEER_TIMEOUT`.
pub(super) fn peer_views(
    state: &AppState,
    registry: &Registry,
    organization: Option<&str>,
) -> Vec<PeerView> {
    let identity = crate::peer::Identity::of_registry(&state.config.registry_path).ok();
    let listed_keys: Vec<String> = registry
        .workspace
        .as_ref()
        .and_then(|workspace| {
            igris::application::nodes::members(std::path::Path::new(&workspace.path)).ok()
        })
        .unwrap_or_default()
        .into_iter()
        .map(|member| member.fingerprint)
        .collect();
    let path = match organization {
        Some(organization) => format!(
            "/peer/v1/tasks?organization={}",
            super::encode(organization)
        ),
        None => "/peer/v1/tasks".to_owned(),
    };
    let asks: Vec<_> = registry
        .peers
        .iter()
        .cloned()
        .map(|peer: Peer| {
            let identity = identity.clone();
            let path = path.clone();
            let listed_keys = listed_keys.clone();
            std::thread::spawn(move || {
                let listed = listed_keys.contains(&peer.fingerprint);
                let Some(identity) = identity else {
                    return PeerView {
                        id: peer.id,
                        reachable: false,
                        version: None,
                        error: Some("this machine has no node identity".to_owned()),
                        tasks: Vec::new(),
                        relation: None,
                        listed,
                    };
                };
                let ask = |path: &str| {
                    crate::peer::request_within(&identity, &peer, "GET", path, None, PEER_TIMEOUT)
                };
                let (version, relation) = match ask("/peer/v1/health") {
                    Ok((200, body)) => {
                        let health = serde_json::from_str::<Value>(&body).unwrap_or_default();
                        let relation = igris::domain::peer::relation(
                            identity.workspace.as_deref(),
                            &listed_keys,
                            &peer.fingerprint,
                            health["workspace"].as_str(),
                        );
                        (
                            health["version"].as_str().map(str::to_owned),
                            Some(relation.as_str()),
                        )
                    }
                    Ok((status, _)) => {
                        return PeerView {
                            id: peer.id,
                            reachable: false,
                            version: None,
                            error: Some(format!("it answered {status}")),
                            tasks: Vec::new(),
                            relation: None,
                            listed,
                        };
                    }
                    Err(problem) => {
                        return PeerView {
                            id: peer.id,
                            reachable: false,
                            version: None,
                            error: Some(problem),
                            tasks: Vec::new(),
                            relation: None,
                            listed,
                        };
                    }
                };
                let (tasks, error) = match ask(&path) {
                    Ok((200, body)) => (
                        serde_json::from_str::<Value>(&body)
                            .ok()
                            .and_then(|value| value["tasks"].as_array().cloned())
                            .unwrap_or_default(),
                        None,
                    ),
                    Ok((status, _)) => (Vec::new(), Some(format!("its tasks answered {status}"))),
                    Err(problem) => (Vec::new(), Some(problem)),
                };
                PeerView {
                    id: peer.id,
                    reachable: true,
                    version,
                    error,
                    tasks,
                    relation,
                    listed,
                }
            })
        })
        .collect();
    asks.into_iter().filter_map(|ask| ask.join().ok()).collect()
}

/// Whether a described task is still queued, running, or stopping.
pub(super) fn is_active(task: &Value) -> bool {
    matches!(
        task["status"].as_str(),
        Some("queued" | "running" | "stopping")
    )
}

/// Most tasks one node shows in the fleet.
const TASKS_PER_NODE: usize = 200;

/// A node's tasks, oldest first, cut to `TASKS_PER_NODE`: the active ones
/// stay, then the newest; with how many were left out.
fn bounded(tasks: Vec<Value>) -> (Vec<Value>, usize) {
    let total = tasks.len();
    if total <= TASKS_PER_NODE {
        return (tasks, 0);
    }
    let active = tasks.iter().filter(|task| is_active(task)).count();
    let mut skip = (total - active).saturating_sub(TASKS_PER_NODE.saturating_sub(active));
    let mut kept: Vec<Value> = tasks
        .into_iter()
        .filter(|task| {
            if is_active(task) || skip == 0 {
                true
            } else {
                skip -= 1;
                false
            }
        })
        .collect();
    if kept.len() > TASKS_PER_NODE {
        kept.drain(..kept.len() - TASKS_PER_NODE);
    }
    let omitted = total - kept.len();
    (kept, omitted)
}

async fn fleet(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let group = params.get("group").cloned();
    if let Some(group) = &group
        && !is_group_name(group)
    {
        return error(StatusCode::BAD_REQUEST, "invalid group name");
    }
    let organization = params.get("organization").cloned();
    let answer = tokio::task::spawn_blocking(move || {
        let registry = registry::load_if_exists(&state.config.registry_path)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "no registry"))?;
        let in_group = |task: &Value| {
            group
                .as_deref()
                .is_none_or(|group| task["group"].as_str() == Some(group))
        };
        let here = node_id(&registry);
        let local: Vec<Value> = state
            .tasks
            .list(organization.as_deref())
            .iter()
            .map(|entry| entry.describe(false))
            .filter(|task| in_group(task))
            .map(|mut task| {
                task["node"] = json!(here);
                task
            })
            .collect();
        let (local, omitted) = bounded(local);
        let mut nodes = vec![json!({
            "id": here,
            "here": true,
            "reachable": true,
            "version": env!("CARGO_PKG_VERSION"),
            "tasks": local,
            "omitted": omitted,
        })];
        for view in peer_views(&state, &registry, organization.as_deref()) {
            let tasks: Vec<Value> = view
                .tasks
                .into_iter()
                .filter(|task| in_group(task))
                .map(|mut task| {
                    task["node"] = json!(view.id);
                    task
                })
                .collect();
            let (tasks, omitted) = bounded(tasks);
            let compatible = view.version.as_deref().map(|version| {
                igris::domain::peer_version::refusal(
                    &view.id,
                    env!("CARGO_PKG_VERSION"),
                    Some(version),
                )
                .is_none()
            });
            nodes.push(json!({
                "id": view.id,
                "here": false,
                "reachable": view.reachable,
                "version": view.version,
                "compatible": compatible,
                "relation": view.relation,
                "listed": view.listed,
                "error": view.error,
                "tasks": tasks,
                "omitted": omitted,
            }));
        }
        let active = nodes
            .iter()
            .flat_map(|node| node["tasks"].as_array().cloned().unwrap_or_default())
            .filter(is_active)
            .count();
        Ok::<_, Response>(Json(json!({
            "group": group,
            "nodes": nodes,
            "active": active,
            "time": igris::adapters::clock::now(),
        })))
    })
    .await;
    match answer {
        Ok(Ok(json)) => json.into_response(),
        Ok(Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

/// Starts a task on the node `--node auto` picks: among this node (when
/// the project has a checkout here) and the peers that answer, the one
/// with the fewest queued or running tasks it lets this node see, this
/// node first on a tie; a node that refuses (no such project, harness, or
/// grant) passes to the next. The choice and why are recorded on the task.
pub(super) async fn spawn_auto(
    state: AppState,
    session: Option<String>,
    body: axum::body::Bytes,
) -> Response {
    let request: crate::tasks::Request = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(problem) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("invalid request: {problem}"),
            );
        }
    };
    if let Some(session) = &session
        && !igris::domain::task::is_task_id(session)
    {
        return error(
            StatusCode::BAD_REQUEST,
            "`session` must be a task or session id",
        );
    }
    let answer = tokio::task::spawn_blocking(move || {
        let registry = registry::load_if_exists(&state.config.registry_path)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "no registry"))?;
        let here = node_id(&registry);
        // (node, active tasks, this node)
        let mut candidates: Vec<(String, usize, bool)> = Vec::new();
        if registry
            .projects
            .iter()
            .any(|project| project.id == request.project)
        {
            // Only the caller's organization counts: the route it reads
            // tells nothing of another organization's work.
            let active = state
                .tasks
                .list(request.organization.as_deref())
                .iter()
                .filter(|entry| is_active(&entry.describe(false)))
                .count();
            candidates.push((here.clone(), active, true));
        }
        let mut unreachable = Vec::new();
        for view in peer_views(&state, &registry, request.organization.as_deref()) {
            if view.reachable && view.error.is_none() {
                let active = view.tasks.iter().filter(|task| is_active(task)).count();
                candidates.push((view.id, active, false));
            } else {
                unreachable.push(view.id);
            }
        }
        candidates.sort_by(|a, b| a.1.cmp(&b.1).then(b.2.cmp(&a.2)));
        let considered: Vec<String> = candidates
            .iter()
            .map(|(id, active, _)| format!("{id} ({active} active)"))
            .chain(unreachable.iter().map(|id| format!("{id} (unreachable)")))
            .collect();
        let mut refusals: Vec<String> = Vec::new();
        for (id, active, local) in &candidates {
            let mut attempt = request.clone();
            let passed = if refusals.is_empty() {
                String::new()
            } else {
                format!("; refused first: {}", refusals.join(", "))
            };
            attempt.route = Some(format!(
                "auto: {id}, fewest active tasks ({active}) among {}{passed}",
                considered.join(", ")
            ));
            if *local {
                match super::tasks::start_here(&state, attempt) {
                    Ok(task) => {
                        return Ok::<_, Response>(
                            (StatusCode::CREATED, Json(task)).into_response(),
                        );
                    }
                    Err(failure) => refusals.push(format!("{id}: {}", first_line(&failure.1))),
                }
                continue;
            }
            let Some(peer) = registry.peer(id).cloned() else {
                continue;
            };
            let identity = crate::peer::Identity::of_registry(&state.config.registry_path)
                .map_err(|message| error(StatusCode::CONFLICT, &message))?;
            let body = serde_json::to_string(&attempt).map_err(|problem| {
                error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string())
            })?;
            let body = super::tasks::with_remote(Some(&registry), &body);
            match crate::peer::request_as(
                &identity,
                &peer,
                "POST",
                "/peer/v1/tasks",
                Some(&body),
                session.as_deref(),
            ) {
                Ok((201, text)) => {
                    let mut task: Value = serde_json::from_str(&text).unwrap_or_default();
                    crate::groups::launched(
                        &state.config.registry_path,
                        task["organization"].as_str(),
                        attempt.group.as_deref(),
                        id,
                    );
                    task["node"] = json!(id);
                    return Ok((StatusCode::CREATED, Json(task)).into_response());
                }
                Ok((status, text)) => {
                    let message = serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|value| value["error"].as_str().map(str::to_owned))
                        .unwrap_or_else(|| format!("answered {status}"));
                    refusals.push(format!("{id}: {}", first_line(&message)));
                }
                Err(problem) => refusals.push(format!("{id}: {}", first_line(&problem))),
            }
        }
        Err(error(
            StatusCode::CONFLICT,
            &format!(
                "no node took the task; considered {}{}",
                if considered.is_empty() {
                    "none".to_owned()
                } else {
                    considered.join(", ")
                },
                if refusals.is_empty() {
                    String::new()
                } else {
                    format!("; refused: {}", refusals.join("; "))
                }
            ),
        ))
    })
    .await;
    match answer {
        Ok(Ok(response) | Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

fn first_line(text: &str) -> String {
    igris::domain::task::clip_note(text.lines().next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::super::fixture::Fixture;
    use crate::peer::testing::serve_state;
    use crate::peer::{Identity, PeerState};
    use crate::tasks::testing::{fake, scratch};
    use std::fs::OpenOptions;
    use std::io::Write as _;
    use std::sync::Arc;

    #[test]
    fn a_stopping_task_is_still_active_and_a_node_shows_a_bounded_list() {
        use serde_json::json;
        assert!(super::is_active(&json!({"status": "stopping"})));
        assert!(!super::is_active(&json!({"status": "cancelled"})));
        let mut tasks: Vec<serde_json::Value> = (0..250)
            .map(|n| json!({"id": format!("t-{n}"), "status": "succeeded"}))
            .collect();
        tasks[3]["status"] = json!("running");
        let (kept, omitted) = super::bounded(tasks);
        assert_eq!(kept.len(), super::TASKS_PER_NODE);
        assert_eq!(omitted, 250 - super::TASKS_PER_NODE);
        assert_eq!(kept[0]["id"], "t-3", "the running task stays");
        assert_eq!(kept.last().expect("last")["id"], "t-249", "the newest stay");
        let (few, none) = super::bounded(vec![json!({"status": "queued"})]);
        assert_eq!((few.len(), none), (1, 0));
    }

    #[test]
    fn auto_routes_past_a_refusing_node_and_the_fleet_names_the_silent_one() {
        let fixture = Fixture::start("fleet", None);
        let local = Identity::create(&fixture.dir.join("node"), "m").expect("identity");
        // A peer with project `app` of `acme` and a `fake` harness, giving
        // this node `tasks` there.
        let peers = format!(
            "[[peers]]\nid = \"m\"\naddress = \"127.0.0.1:1\"\nfingerprint = \"{}\"\n[[peers.grants]]\norganization = \"acme\"\ncapabilities = [\"tasks\"]\n",
            local.fingerprint()
        );
        let (cloud, _) = scratch("fleet-cloud", &peers);
        let cloud_identity = Identity::create(&cloud.dir.join("node"), "cloud").expect("identity");
        let mut executor = fake(
            &cloud.dir,
            "echo done",
            "echo done",
            igris::domain::task::Output::Text,
        );
        executor.harness = "fake".to_owned();
        let tasks = crate::tasks::Tasks::open(cloud.dir.join("tasks"), cloud.dir.join("signals"))
            .expect("tasks");
        let cloud_registry = cloud.dir.join("registry.toml");
        let state = PeerState::new(
            cloud_registry.clone(),
            "cloud".to_owned(),
            cloud.dir.join("node/audit.log"),
            Some(Arc::new(tasks)),
            vec![executor],
        );
        let (address, shutdown, handle) = serve_state(&cloud_identity, &cloud_registry, state);
        let gone = Identity::create(&cloud.dir.join("gone"), "gone").expect("identity");
        let mut registry = OpenOptions::new()
            .append(true)
            .open(fixture.dir.join("registry.toml"))
            .expect("registry");
        write!(
            registry,
            "[[peers]]\nid = \"cloud\"\naddress = \"{address}\"\nfingerprint = \"{}\"\n[[peers]]\nid = \"gone\"\naddress = \"127.0.0.1:1\"\nfingerprint = \"{}\"\n",
            cloud_identity.fingerprint(),
            gone.fingerprint()
        )
        .expect("peers");
        drop(registry);

        // This node has `app` but no `fake` harness: it refuses, the peer takes it.
        let body =
            r#"{"harness":"fake","project":"app","title":"Build","instruction":"go","group":"g1"}"#;
        let (status, task) = fixture.call("POST", "/v1/tasks?node=auto", Some(body));
        assert_eq!(status, 201, "{task}");
        assert_eq!(task["node"], "cloud", "{task}");
        assert_eq!(task["group"], "g1");
        let route = task["route"].as_str().expect("route");
        assert!(route.starts_with("auto: cloud"), "{route}");
        assert!(route.contains("gone (unreachable)"), "{route}");
        assert!(route.contains("refused first: m"), "{route}");

        let (status, fleet) = fixture.get("/v1/fleet?group=g1");
        assert_eq!(status, 200, "{fleet}");
        let nodes = fleet["nodes"].as_array().expect("nodes");
        let node = |id: &str| {
            nodes
                .iter()
                .find(|node| node["id"] == id)
                .expect("node")
                .clone()
        };
        assert_eq!(node("m")["here"], true);
        assert_eq!(node("m")["tasks"].as_array().map(Vec::len), Some(0));
        assert_eq!(node("cloud")["reachable"], true);
        assert_eq!(node("cloud")["compatible"], true);
        assert_eq!(
            node("cloud")["relation"],
            "foreign",
            "no workspace on either side"
        );
        assert_eq!(node("cloud")["listed"], false);
        assert!(node("gone")["relation"].is_null(), "unreachable: unknown");
        assert!(
            node("gone")["compatible"].is_null(),
            "unknown when unreachable"
        );
        assert_eq!(node("cloud")["tasks"][0]["id"], task["id"]);
        assert_eq!(node("cloud")["tasks"][0]["node"], "cloud");
        assert_eq!(node("gone")["reachable"], false);
        assert!(node("gone")["error"].is_string());
        let (_, other) = fixture.get("/v1/fleet?group=g2");
        assert!(
            other["nodes"]
                .as_array()
                .expect("nodes")
                .iter()
                .all(|node| node["tasks"].as_array().is_none_or(Vec::is_empty))
        );
        assert_eq!(fixture.get("/v1/fleet?group=bad%20name").0, 400);

        shutdown.notify_one();
        handle.join().expect("join");
    }
}
