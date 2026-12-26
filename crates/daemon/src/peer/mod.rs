//! The peer listener and client: TLS 1.3 with mutual authentication, each
//! side pinning the other's certificate fingerprint. A client is admitted
//! only when its fingerprint belongs to a peer in the registry; what it may
//! do then depends on that peer's grants.

mod admin;
mod groups;
mod identity;
mod org;
mod sessions;
mod tasks;
#[cfg(test)]
pub(crate) mod testing;
mod tls;
mod workspace;

pub use identity::{Identity, fingerprint, verification_code};
pub use org::{
    KeptPolicy, KitOffers, ModelOffers, ServerOffers, SharedSkills, kept_policies, kit_offers,
    model_offers, organization_shares, server_offers, shared_kit_files, shared_models,
    shared_policies, shared_skills,
};
pub use tls::{request, request_as, request_within, server_config};

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use igris::adapters::clock;
use igris::application::registry;
use igris::domain::peer::{Capability, Peer};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PEER_API: &str = "peer/v1";
/// Audit log size before it is rotated to `audit.log.1`.
const AUDIT_LIMIT: u64 = 1024 * 1024;
/// Largest request body a peer may send.
const BODY_LIMIT: usize = 256 * 1024;
/// Requests one peer may send per minute.
const RATE_LIMIT: u32 = 120;
/// Longest a peer connection may stay open.
const CONNECTION_LIMIT: Duration = Duration::from_secs(120);
/// The most connections served at once, handshakes included: more are
/// closed as soon as they are accepted.
const OPEN_CONNECTIONS: usize = 128;

/// What the peer API knows about a request: the node it serves and the
/// peer that sent it.
#[derive(Clone)]
pub(crate) struct PeerState {
    pub registry_path: PathBuf,
    /// This machine's state folder, where secrets and tasks' values live.
    pub state_dir: PathBuf,
    /// Context policies, whose denied paths workspace answers leave out.
    pub policies_dir: PathBuf,
    pub node: String,
    /// The version this node says to peers; tests play other versions.
    pub version: String,
    pub audit: PathBuf,
    /// This node's tasks, when it runs them.
    pub tasks: Option<Arc<crate::tasks::Tasks>>,
    pub executors: Arc<Vec<igris::domain::task::Executor>>,
    /// Requests per peer in the current minute.
    pub rate: Arc<Mutex<HashMap<String, (Instant, u32)>>>,
    /// Where this node's secret values are kept, as for the loopback API.
    pub keystore: Arc<dyn igris::application::secrets::Keystore + Send + Sync>,
    /// The workspace identity and the listed keys, read again after
    /// [`OWNERSHIP_TTL`] so a sync that adopts or disowns a node applies.
    pub ownership: Arc<Mutex<Option<(Instant, Ownership)>>>,
}

/// How long the workspace's identity and node list are kept in memory.
const OWNERSHIP_TTL: Duration = Duration::from_secs(30);

/// What makes a peer one of the owner's machines (spec 0022).
#[derive(Clone, Default)]
pub(crate) struct Ownership {
    /// The identity of the workspace this node follows.
    pub identity: Option<String>,
    /// The keys listed in its `nodes/`.
    pub listed: Vec<String>,
}

impl PeerState {
    pub(crate) fn new(
        registry_path: PathBuf,
        node: String,
        audit: PathBuf,
        tasks: Option<Arc<crate::tasks::Tasks>>,
        executors: Vec<igris::domain::task::Executor>,
    ) -> PeerState {
        let policies_dir = registry_path
            .parent()
            .map(|dir| dir.join("policies"))
            .unwrap_or_else(|| PathBuf::from("policies"));
        let state_dir = registry_path
            .parent()
            .map(|dir| dir.join("state"))
            .unwrap_or_else(|| PathBuf::from("state"));
        PeerState {
            policies_dir,
            state_dir,
            node,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            audit,
            tasks,
            keystore: Arc::new(igris::adapters::keystore::Os::for_registry(&registry_path)),
            executors: Arc::new(executors),
            rate: Arc::default(),
            ownership: Arc::default(),
            registry_path,
        }
    }

    /// This node's workspace identity and listed keys, read at most every
    /// [`OWNERSHIP_TTL`].
    pub(crate) fn ownership(&self) -> Ownership {
        let mut cached = self
            .ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((read, ownership)) = cached.as_ref()
            && read.elapsed() < OWNERSHIP_TTL
        {
            return ownership.clone();
        }
        let workspace = registry::load_if_exists(&self.registry_path)
            .ok()
            .flatten()
            .and_then(|registry| registry.workspace)
            .map(|workspace| PathBuf::from(workspace.path));
        let ownership = match workspace {
            Some(root) => Ownership {
                identity: igris::application::nodes::identity(&root).ok(),
                listed: igris::application::nodes::members(&root)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|member| member.fingerprint)
                    .collect(),
            },
            None => Ownership::default(),
        };
        *cached = Some((Instant::now(), ownership.clone()));
        ownership
    }

    /// Counts one request from `peer`; false past the rate limit.
    fn admit_rate(&self, peer: &str) -> bool {
        let mut rate = self
            .rate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        let slot = rate.entry(peer.to_owned()).or_insert((now, 0));
        if now.duration_since(slot.0) >= Duration::from_secs(60) {
            *slot = (now, 0);
        }
        slot.1 += 1;
        slot.1 <= RATE_LIMIT
    }
}

/// The fingerprint the TLS handshake authenticated.
#[derive(Clone)]
pub(crate) struct Caller(pub String);

pub(crate) fn router(state: PeerState) -> Router {
    Router::new()
        .route("/peer/v1/health", get(health))
        .route("/peer/v1/ended", axum::routing::post(ended))
        .merge(tasks::routes())
        .merge(groups::routes())
        .merge(admin::routes())
        .merge(sessions::routes())
        .merge(workspace::routes())
        .merge(org::routes())
        .layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT))
        .fallback(|| async { error(StatusCode::NOT_FOUND, "no such endpoint") })
        .layer(middleware::from_fn_with_state(state.clone(), admit))
        .with_state(state)
}

/// Resolves the caller to its peer entry, which later handlers check
/// grants against, and records the request in the audit log.
async fn admit(State(state): State<PeerState>, request: Request, next: Next) -> Response {
    let mut response = admit_versioned(state.clone(), request, next).await;
    if let Ok(value) = axum::http::HeaderValue::from_str(&state.version) {
        response
            .headers_mut()
            .insert(igris::domain::peer_version::HEADER, value);
    }
    if let Some(identity) = state.ownership().identity
        && let Ok(value) = axum::http::HeaderValue::from_str(&identity)
    {
        response
            .headers_mut()
            .insert(igris::domain::peer::WORKSPACE_HEADER, value);
    }
    response
}

/// A 409 for a node too far from this one in version, naming who updates
/// to what (spec 0020); the health check answers whatever the gap.
fn version_refusal(state: &PeerState, peer: &str, request: &Request) -> Option<Response> {
    use igris::domain::peer_version::{HEADER, gap, parse, refusal};
    if request.uri().path() == "/peer/v1/health" {
        return None;
    }
    let said = request
        .headers()
        .get(HEADER)
        .and_then(|value| value.to_str().ok());
    let message = refusal(peer, &state.version, said)?;
    let gap = gap(parse(&state.version)?, said.and_then(parse))?;
    let to = format!("{}.{}.{}", gap.to.major, gap.to.minor, gap.to.patch);
    let node = if gap.update_peer {
        peer
    } else {
        state.node.as_str()
    };
    Some(
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error": message,
                "version": state.version,
                "update": { "node": node, "to": to },
            })),
        )
            .into_response(),
    )
}

async fn admit_versioned(state: PeerState, mut request: Request, next: Next) -> Response {
    let caller = request.extensions().get::<Caller>().cloned();
    let peer = caller.and_then(|Caller(fingerprint)| {
        registry::load_if_exists(&state.registry_path)
            .ok()
            .flatten()
            .and_then(|registry| registry.peer_with_fingerprint(&fingerprint).cloned())
    });
    let target = format!("{} {}", request.method(), request.uri().path());
    let Some(peer) = peer else {
        // An unknown node reaches only the join endpoint of a node serving
        // an organization, within one shared request budget.
        let joining = request.method() == axum::http::Method::POST
            && request.uri().path() == "/peer/v1/join"
            && igris::application::org::serving(&org::org_state(&state)).is_some();
        if !joining {
            audit(&state.audit, "unknown", &target, 403);
            return error(StatusCode::FORBIDDEN, "not a paired peer");
        }
        if let Some(refused) = version_refusal(&state, "the joining node", &request) {
            audit(&state.audit, "unknown", &target, 409);
            return refused;
        }
        if !state.admit_rate("(joining)") {
            audit(&state.audit, "unknown", &target, 429);
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                "too many join requests; retry in a minute",
            );
        }
        let response = next.run(request).await;
        audit(&state.audit, "unknown", &target, response.status().as_u16());
        return response;
    };
    // Grants given to one of the peer's sessions apply only to requests
    // made for that session.
    let session = match request.headers().get(crate::client::SESSION_HEADER) {
        None => None,
        Some(value) => match value.to_str() {
            Ok(session) if igris::domain::task::is_task_id(session) => Some(session.to_owned()),
            _ => {
                audit(&state.audit, &peer.id, &target, 400);
                return error(StatusCode::BAD_REQUEST, "invalid session header");
            }
        },
    };
    let peer = peer.for_session(session.as_deref());
    // One of the owner's machines holds every capability, computed for
    // this request from the workspace and never stored (spec 0022).
    let ownership = state.ownership();
    let said = request
        .headers()
        .get(igris::domain::peer::WORKSPACE_HEADER)
        .and_then(|value| value.to_str().ok());
    let relation = igris::domain::peer::relation(
        ownership.identity.as_deref(),
        &ownership.listed,
        &peer.fingerprint,
        said,
    );
    let peer = if relation == igris::domain::peer::Relation::Mine {
        let mut organizations: Vec<String> = registry::load_if_exists(&state.registry_path)
            .ok()
            .flatten()
            .map(|registry| {
                registry
                    .projects
                    .iter()
                    .map(|project| project.organization.clone())
                    .collect()
            })
            .unwrap_or_default();
        organizations.sort();
        organizations.dedup();
        let names: Vec<&str> = organizations.iter().map(String::as_str).collect();
        peer.as_mine(&names)
    } else {
        peer
    };
    request.extensions_mut().insert(relation);
    let id = peer.id.clone();
    if let Some(refused) = version_refusal(&state, &id, &request) {
        audit(&state.audit, &id, &target, 409);
        return refused;
    }
    if !state.admit_rate(&id) {
        audit(&state.audit, &id, &target, 429);
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "too many requests; retry in a minute",
        );
    }
    request.extensions_mut().insert(peer);
    let response = next.run(request).await;
    write_audit(
        &state.audit,
        json!({
            "time": clock::now(),
            "peer": id,
            "relation": relation.as_str(),
            "request": target,
            "status": response.status().as_u16(),
        }),
    );
    response
}

/// Project `id` with the registry, when `peer` holds `capability` for it
/// and the requester's organization `scope`, if any, is the project's.
/// Otherwise 404: a peer learns nothing of what it may not use.
pub(crate) fn granted_project(
    state: &PeerState,
    peer: &Peer,
    id: &str,
    capability: Capability,
    scope: Option<&String>,
) -> Result<
    (
        igris::domain::registry::Registry,
        igris::domain::registry::Project,
    ),
    Response,
> {
    let not_found = || error(StatusCode::NOT_FOUND, &format!("no project `{id}`"));
    let registry = registry::load_if_exists(&state.registry_path)
        .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
        .ok_or_else(not_found)?;
    let project = registry
        .projects
        .iter()
        .find(|project| project.id == id)
        .filter(|project| {
            peer.allows(
                &project.organization,
                &project.id,
                capability,
                &clock::now(),
            ) && scope.is_none_or(|scope| scope == &project.organization)
        })
        .cloned()
        .ok_or_else(not_found)?;
    Ok((registry, project))
}

/// Refuses unless `peer` holds `capability` for `organization`.
pub(crate) fn require(
    peer: &Peer,
    organization: &str,
    project: &str,
    capability: Capability,
) -> Result<(), Response> {
    if peer.allows(organization, project, capability, &clock::now()) {
        Ok(())
    } else {
        Err(error(
            StatusCode::FORBIDDEN,
            &format!(
                "peer {} has no `{}` grant for {organization}",
                peer.id,
                capability.name()
            ),
        ))
    }
}

/// The peer says one of its tasks or sessions ended: the grants given to
/// that session end too. Needs no grant: it only takes access away.
async fn ended(
    State(state): State<PeerState>,
    axum::Extension(peer): axum::Extension<Peer>,
    Json(body): Json<Value>,
) -> Response {
    let Some(session) = body["session"]
        .as_str()
        .filter(|session| igris::domain::task::is_task_id(session))
        .map(str::to_owned)
    else {
        return error(
            StatusCode::BAD_REQUEST,
            "`session` must be a task or session id",
        );
    };
    let registry_path = state.registry_path.clone();
    let removed = tokio::task::spawn_blocking(move || {
        igris::application::node::end_session(&registry_path, &peer.id, &session)
    })
    .await;
    match removed {
        Ok(Ok(removed)) => Json(json!({ "removed": removed })).into_response(),
        Ok(Err(message)) => error(StatusCode::INTERNAL_SERVER_ERROR, &message),
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

/// Tells every peer that this node's task or session `session` ended, so
/// grants they gave it end; in the background, best effort: a peer that
/// does not hear it lets the grant run to its expiry.
pub(crate) fn announce_end(registry_path: PathBuf, session: String) {
    if !igris::domain::task::is_task_id(&session) {
        return;
    }
    std::thread::spawn(move || {
        let Ok(Some(registry)) = registry::load_if_exists(&registry_path) else {
            return;
        };
        if registry.peers.is_empty() {
            return;
        }
        let Ok(identity) = Identity::of_registry(&registry_path) else {
            return;
        };
        let body = json!({ "session": session }).to_string();
        for peer in &registry.peers {
            let _ = request(&identity, peer, "POST", "/peer/v1/ended", Some(&body));
        }
    });
}

async fn health(
    State(state): State<PeerState>,
    axum::Extension(peer): axum::Extension<Peer>,
    relation: Option<axum::Extension<igris::domain::peer::Relation>>,
) -> Json<Value> {
    let now = clock::now();
    let grants: Vec<Value> = peer
        .grants
        .iter()
        .filter(|grant| grant.active(&now))
        .map(|grant| {
            json!({
                "organization": grant.organization,
                "capabilities": grant.capabilities,
                "expires": grant.expires,
            })
        })
        .collect();
    Json(json!({
        "status": "ok",
        "node": state.node,
        "version": state.version,
        "api": PEER_API,
        "peer": peer.id,
        "grants": grants,
        "relation": relation.map_or("foreign", |axum::Extension(relation)| relation.as_str()),
        "workspace": state.ownership().identity,
        "offers": offers_for(&state, &peer, &now),
        "health": health_for(&state, &peer, &now),
    }))
}

/// What this node runs, for a peer that may launch tasks somewhere here
/// (spec 0023): harnesses and the model profiles each offers; `null`
/// otherwise, so a peer without `tasks` learns nothing of it.
fn offers_for(state: &PeerState, peer: &Peer, now: &str) -> Value {
    let launches = peer
        .grants
        .iter()
        .any(|grant| grant.active(now) && grant.capabilities.contains(&Capability::Tasks));
    if !launches {
        return Value::Null;
    }
    let Ok(registry) = registry::load(&state.registry_path) else {
        return Value::Null;
    };
    let found = |program: &str| igris::adapters::program::find(program).is_some();
    json!(igris::application::harness_health::usable(
        crate::tasks::offers(&registry, &state.executors, &found),
        &igris::application::harness_health::load(&health_file(state)),
    ))
}

/// The failures on record for this node's harnesses, for a peer that may
/// launch tasks here; `null` otherwise, like the offers.
fn health_for(state: &PeerState, peer: &Peer, now: &str) -> Value {
    if offers_for(state, peer, now).is_null() {
        return Value::Null;
    }
    json!(igris::application::harness_health::load(&health_file(
        state
    )))
}

fn health_file(state: &PeerState) -> PathBuf {
    igris::application::harness_health::beside(&state.registry_path)
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// Appends one line to the audit log, rotating it past its size limit.
fn audit(path: &Path, peer: &str, target: &str, status: u16) {
    write_audit(
        path,
        json!({
            "time": clock::now(),
            "peer": peer,
            "request": target,
            "status": status,
        }),
    );
}

/// Records a grant or revocation made from chat or confirmed in a terminal,
/// so `igris node audit` shows who asked and how a person confirmed it.
pub fn audit_change(path: &Path, peer: &str, request: &str, requested_by: &str, confirmed: &str) {
    write_audit(
        path,
        json!({
            "time": clock::now(),
            "peer": peer,
            "request": request,
            "status": 200,
            "requested_by": requested_by,
            "confirmed": confirmed,
        }),
    );
}

/// Records a request this node sent to manage `peer` (spec 0014 M3),
/// with the peer's answer: `status`, or 0 when it did not answer.
pub fn audit_sent(path: &Path, peer: &str, request: &str, status: u16, outcome: &str) {
    write_audit(
        path,
        json!({
            "time": clock::now(),
            "peer": peer,
            "request": request,
            "status": status,
            "requested_by": "person",
            "confirmed": outcome,
        }),
    );
}

fn write_audit(path: &Path, line: Value) {
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() > AUDIT_LIMIT) {
        let _ = fs::rename(path, path.with_extension("log.1"));
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

/// Serves the peer API on `listener` until `shutdown` fires.
pub(crate) async fn serve(
    listener: tokio::net::TcpListener,
    tls: Arc<rustls::ServerConfig>,
    app: Router,
    shutdown: Arc<tokio::sync::Notify>,
) {
    let acceptor = tokio_rustls::TlsAcceptor::from(tls);
    let slots = Arc::new(tokio::sync::Semaphore::new(OPEN_CONNECTIONS));
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            _ = shutdown.notified() => break,
        };
        let Ok((tcp, _)) = accepted else {
            continue;
        };
        // Dropping the stream closes it: stalled connections cannot pile up.
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let acceptor = acceptor.clone();
        let app = app.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let Ok(Ok(stream)) =
                tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await
            else {
                return;
            };
            let Some(caller) = stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|certificates| certificates.first())
                .map(|certificate| Caller(fingerprint(certificate)))
            else {
                return;
            };
            let service =
                hyper::service::service_fn(move |mut request: Request<hyper::body::Incoming>| {
                    request.extensions_mut().insert(caller.clone());
                    let app = app.clone();
                    async move {
                        use tower::ServiceExt;
                        app.oneshot(request.map(axum::body::Body::new)).await
                    }
                });
            let connection = hyper::server::conn::http1::Builder::new()
                .serve_connection(hyper_util::rt::TokioIo::new(stream), service);
            let _ = tokio::time::timeout(CONNECTION_LIMIT, connection).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Serving, serve_state};
    use super::*;
    use igris::domain::peer::Grant;

    struct Node {
        dir: PathBuf,
        identity: Identity,
    }

    impl Node {
        fn new(name: &str) -> Node {
            let dir =
                std::env::temp_dir().join(format!("igris-peer-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let identity = Identity::create(&dir.join("node"), name).expect("identity");
            Node { dir, identity }
        }

        fn as_peer(&self, id: &str, address: &str, grants: Vec<Grant>) -> Peer {
            Peer {
                id: id.to_owned(),
                address: address.to_owned(),
                fingerprint: self.identity.fingerprint(),
                grants,
            }
        }

        fn write_registry(&self, peers: &[Peer]) {
            let mut text = "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n".to_owned();
            for peer in peers {
                text.push_str(&format!(
                    "[[peers]]\nid = \"{}\"\naddress = \"{}\"\nfingerprint = \"{}\"\n",
                    peer.id, peer.address, peer.fingerprint
                ));
                for grant in &peer.grants {
                    let capabilities: Vec<String> = grant
                        .capabilities
                        .iter()
                        .map(|c| format!("\"{}\"", c.name()))
                        .collect();
                    text.push_str(&format!(
                        "[[peers.grants]]\norganization = \"{}\"\ncapabilities = [{}]\n",
                        grant.organization,
                        capabilities.join(", ")
                    ));
                }
            }
            fs::write(self.dir.join("registry.toml"), text).expect("registry");
        }
    }

    impl Drop for Node {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// Serves `server`'s peer API on a free loopback port in a background
    /// runtime; returns the address and the shutdown handle.
    fn serve_node(
        server: &Node,
    ) -> (
        String,
        Arc<tokio::sync::Notify>,
        std::thread::JoinHandle<()>,
    ) {
        let registry_path = server.dir.join("registry.toml");
        let state = PeerState::new(
            registry_path.clone(),
            "server".to_owned(),
            server.dir.join("node/audit.log"),
            None,
            Vec::new(),
        );
        serve_state(&server.identity, &registry_path, state)
    }

    #[test]
    fn connections_beyond_the_limit_are_closed_at_once() {
        use std::io::Read;
        let server = Node::new("crowd");
        server.write_registry(&[]);
        let (address, shutdown, handle) = serve_node(&server);
        // Connections that never start a handshake hold every slot.
        let held: Vec<std::net::TcpStream> = (0..OPEN_CONNECTIONS)
            .map(|_| std::net::TcpStream::connect(&address).expect("connect"))
            .collect();
        std::thread::sleep(Duration::from_millis(300));
        let mut extra = std::net::TcpStream::connect(&address).expect("connect");
        extra
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        let mut byte = [0u8; 1];
        let read = extra.read(&mut byte);
        assert!(
            matches!(read, Ok(0))
                || matches!(&read, Err(error) if error.kind() != std::io::ErrorKind::WouldBlock && error.kind() != std::io::ErrorKind::TimedOut),
            "the connection beyond the limit stayed open: {read:?}"
        );
        drop(held);
        shutdown.notify_one();
        handle.join().expect("server");
    }

    #[test]
    fn a_paired_peer_is_admitted_and_sees_its_grants() {
        let server = Node::new("server-a");
        let client = Node::new("client-a");
        let grants = vec![Grant {
            context: false,
            organization: "Gurren".to_owned(),
            capabilities: vec![Capability::Context],
            expires: None,
            projects: Vec::new(),
            shares: Vec::new(),
            session: None,
        }];
        server.write_registry(&[client.as_peer("laptop", "127.0.0.1:1", grants)]);
        let (address, shutdown, handle) = serve_node(&server);
        let target = server.as_peer("server", &address, Vec::new());
        let (status, body) =
            request(&client.identity, &target, "GET", "/peer/v1/health", None).expect("request");
        assert_eq!(status, 200, "{body}");
        let value: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(value["peer"], "laptop");
        assert_eq!(value["grants"][0]["organization"], "Gurren");
        assert_eq!(value["grants"][0]["capabilities"][0], "context");
        let audit = fs::read_to_string(server.dir.join("node/audit.log")).expect("audit");
        assert!(
            audit.contains("\"peer\":\"laptop\"") && audit.contains("/peer/v1/health"),
            "{audit}"
        );
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn a_hostname_address_reaches_a_paired_peer() {
        let server = Node::new("server-hostname");
        let client = Node::new("client-hostname");
        server.write_registry(&[client.as_peer("laptop", "127.0.0.1:1", Vec::new())]);
        let (address, shutdown, handle) = serve_node(&server);
        let port = address.rsplit_once(':').expect("host:port").1;
        let target = server.as_peer("server", &format!("localhost:{port}"), Vec::new());
        let (status, body) =
            request(&client.identity, &target, "GET", "/peer/v1/health", None).expect("request");
        assert_eq!(status, 200, "{body}");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn an_unpaired_client_is_refused_at_the_handshake() {
        let server = Node::new("server-b");
        let stranger = Node::new("stranger-b");
        server.write_registry(&[]);
        let (address, shutdown, handle) = serve_node(&server);
        let target = server.as_peer("server", &address, Vec::new());
        assert!(request(&stranger.identity, &target, "GET", "/peer/v1/health", None).is_err());
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn a_server_with_another_certificate_is_refused_by_the_client() {
        let server = Node::new("server-c");
        let client = Node::new("client-c");
        let impostor = Node::new("impostor-c");
        server.write_registry(&[client.as_peer("laptop", "127.0.0.1:1", Vec::new())]);
        let (address, shutdown, handle) = serve_node(&server);
        let pinned_elsewhere = impostor.as_peer("server", &address, Vec::new());
        let error = request(
            &client.identity,
            &pinned_elsewhere,
            "GET",
            "/peer/v1/health",
            None,
        )
        .expect_err("pinning must fail");
        assert!(error.contains("peer server"), "{error}");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn grants_are_checked_per_organization_and_capability() {
        let peer = Peer {
            id: "cloud-1".to_owned(),
            address: "x".to_owned(),
            fingerprint: String::new(),
            grants: vec![Grant {
                context: false,
                organization: "Gurren".to_owned(),
                capabilities: vec![Capability::Tasks],
                expires: None,
                projects: Vec::new(),
                shares: Vec::new(),
                session: None,
            }],
        };
        assert!(require(&peer, "Gurren", "app", Capability::Tasks).is_ok());
        let refused = require(&peer, "OBAAS", "app", Capability::Tasks).expect_err("refused");
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        let mut expired = peer.clone();
        expired.grants[0].expires = Some("2020-01-01T00:00:00Z".to_owned());
        let refused = require(&expired, "Gurren", "app", Capability::Tasks).expect_err("expired");
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    }

    /// A node with project `app` of `acme` and a fake executor, serving its
    /// peer API to `client` with `capabilities` for `acme`.
    fn task_node(
        name: &str,
        client: &Node,
        capabilities: &str,
    ) -> (crate::tasks::testing::Scratch, Identity, Serving) {
        use crate::tasks::testing::{fake, scratch};
        let peers = format!(
            "[[peers]]\nid = \"laptop\"\naddress = \"127.0.0.1:1\"\nfingerprint = \"{}\"\n[[peers.grants]]\norganization = \"acme\"\ncapabilities = [{capabilities}]\n",
            client.identity.fingerprint()
        );
        let (scratch, _) = scratch(name, &peers);
        let identity = Identity::create(&scratch.dir.join("node"), "server").expect("identity");
        let executor = fake(
            &scratch.dir,
            ":loop\nping -n 2 127.0.0.1 >nul\ngoto loop",
            "while true; do sleep 0.2; done",
            igris::domain::task::Output::Text,
        );
        let mut executor = executor;
        executor.harness = "fake".to_owned();
        let registry_path = scratch.dir.join("registry.toml");
        let tasks =
            crate::tasks::Tasks::open(scratch.dir.join("tasks"), scratch.dir.join("signals"))
                .expect("tasks");
        let state = PeerState::new(
            registry_path.clone(),
            "server".to_owned(),
            scratch.dir.join("node/audit.log"),
            Some(Arc::new(tasks)),
            vec![executor],
        );
        let serving = serve_state(&identity, &registry_path, state);
        (scratch, identity, serving)
    }

    fn call(
        client: &Node,
        server: &Peer,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> (u16, Value) {
        let (status, body) =
            request(&client.identity, server, method, path, body).expect("request");
        (status, serde_json::from_str(&body).expect("json"))
    }

    /// Saves a session record of project `app` on `scratch`'s node.
    fn save_session(scratch: &crate::tasks::testing::Scratch, title: &str) -> String {
        use igris::application::session::{ActiveSession, memory_root};
        let path = scratch.dir.join("registry.toml");
        let registry = registry::load(&path).expect("registry");
        let root = memory_root(&registry, &path);
        let update = igris::domain::session::SessionUpdate {
            title: Some(title.to_owned()),
            ..Default::default()
        };
        ActiveSession::new(&root, &registry.projects[0], "codex", None)
            .save(&update)
            .expect("save")
            .id
    }

    #[test]
    fn a_peer_with_context_reads_session_records_and_one_without_sees_nothing() {
        let client = Node::new("client-s");
        for (capabilities, granted) in [("\"context\"", true), ("\"tasks\"", false)] {
            let name = format!("peer-sessions-{granted}");
            let (scratch, identity, (address, shutdown, handle)) =
                task_node(&name, &client, capabilities);
            let id = save_session(&scratch, "Shared work");
            let server = Peer {
                id: "server".to_owned(),
                address,
                fingerprint: identity.fingerprint(),
                grants: Vec::new(),
            };
            let (status, listed) = call(
                &client,
                &server,
                "GET",
                "/peer/v1/projects/app/sessions",
                None,
            );
            let one = format!("/peer/v1/projects/app/sessions/{id}");
            let (read_status, record) = call(&client, &server, "GET", &one, None);
            if granted {
                assert_eq!(status, 200, "{listed}");
                assert_eq!(listed["sessions"][0]["id"], id.as_str());
                assert_eq!(read_status, 200, "{record}");
                assert_eq!(record["title"], "Shared work");
                let missing = "/peer/v1/projects/app/sessions/nope";
                assert_eq!(call(&client, &server, "GET", missing, None).0, 404);
                let unknown = "/peer/v1/projects/other/sessions";
                assert_eq!(call(&client, &server, "GET", unknown, None).0, 404);
                // Each node's secrets are created on that node: never here.
                assert_eq!(call(&client, &server, "GET", "/v1/secrets", None).0, 404);
                let value = Some("{\"value\":\"p33r-v4lue\",\"env\":\"X\"}");
                assert_eq!(
                    call(&client, &server, "POST", "/v1/secrets/a.b", value).0,
                    404
                );
                assert_eq!(
                    call(&client, &server, "GET", "/peer/v1/secrets", None).0,
                    404
                );
            } else {
                assert_eq!(status, 404, "listed without a context grant: {listed}");
                assert_eq!(read_status, 404, "read without a context grant: {record}");
            }
            shutdown.notify_one();
            handle.join().expect("join");
        }
    }

    #[test]
    fn a_peer_with_workspace_searches_the_checkout_but_never_secrets_or_denied_paths() {
        let client = Node::new("client-w");
        let cases = [
            ("\"workspace\"", true),
            ("\"tasks\"", false),
            ("\"workspace\"]\nprojects = [\"other\"", false),
        ];
        for (index, (capabilities, granted)) in cases.into_iter().enumerate() {
            let (scratch, identity, (address, shutdown, handle)) =
                task_node(&format!("peer-workspace-{index}"), &client, capabilities);
            let repo = scratch.dir.join("repo");
            fs::create_dir_all(repo.join("src")).expect("src");
            fs::create_dir_all(repo.join("private")).expect("private");
            fs::write(repo.join("src/lib.rs"), "fn needle() {}\n").expect("lib");
            fs::write(repo.join(".env"), "NEEDLE=secret\n").expect("env");
            fs::write(repo.join("private/notes.md"), "needle notes\n").expect("notes");
            fs::create_dir_all(scratch.dir.join("policies")).expect("policies");
            fs::write(
                scratch.dir.join("policies/acme.toml"),
                "schema_version = 1\n[paths]\ndeny = [\"private/**\"]\n",
            )
            .expect("policy");
            let server = Peer {
                id: "server".to_owned(),
                address,
                fingerprint: identity.fingerprint(),
                grants: Vec::new(),
            };
            let get = |path: &str| call(&client, &server, "GET", path, None);
            let (status, listed) = get("/peer/v1/projects/app/files");
            if granted {
                assert_eq!(status, 200, "{listed}");
                assert_eq!(listed["files"], json!(["src/lib.rs"]));
                let (status, found) = get("/peer/v1/projects/app/search?query=needle");
                assert_eq!(status, 200, "{found}");
                assert_eq!(found["hits"].as_array().map(Vec::len), Some(1), "{found}");
                assert_eq!(found["hits"][0]["path"], "src/lib.rs");
                let (status, excerpt) = get("/peer/v1/projects/app/file?path=src/lib.rs");
                assert_eq!(
                    (status, excerpt["text"].as_str()),
                    (200, Some("fn needle() {}\n"))
                );
                for refused in [".env", "private/notes.md", "../registry.toml"] {
                    let (status, body) = get(&format!("/peer/v1/projects/app/file?path={refused}"));
                    assert_eq!(status, 400, "{refused}: {body}");
                }
                let scoped = get("/peer/v1/projects/app/files?organization=OBAAS");
                assert_eq!(scoped.0, 404, "another organization reached the checkout");
            } else {
                assert_eq!(status, 404, "listed without a workspace grant: {listed}");
                assert_eq!(get("/peer/v1/projects/app/search?query=needle").0, 404);
            }
            shutdown.notify_one();
            handle.join().expect("join");
        }
    }

    #[test]
    fn a_session_grant_serves_only_that_session_and_ends_with_it() {
        let client = Node::new("client-s");
        let session = "t-20261224-100000-hermes-3f2a";
        let capabilities = format!("\"workspace\"]\nsession = \"{session}\"\n#[");
        let (scratch, identity, (address, shutdown, handle)) =
            task_node("peer-session-grant", &client, &capabilities);
        let repo = scratch.dir.join("repo");
        fs::create_dir_all(repo.join("src")).expect("src");
        fs::write(repo.join("src/lib.rs"), "fn needle() {}\n").expect("lib");
        let server = Peer {
            id: "server".to_owned(),
            address,
            fingerprint: identity.fingerprint(),
            grants: Vec::new(),
        };
        let files = |as_session: Option<&str>| {
            request_as(
                &client.identity,
                &server,
                "GET",
                "/peer/v1/projects/app/files",
                None,
                as_session,
            )
            .expect("request")
            .0
        };
        assert_eq!(files(Some(session)), 200, "the session its grant names");
        assert_eq!(
            files(Some("t-20261224-100000-hermes-9999")),
            404,
            "another session"
        );
        assert_eq!(files(None), 404, "the node itself");

        let ended = format!(r#"{{"session":"{session}"}}"#);
        let (status, answer) = call(&client, &server, "POST", "/peer/v1/ended", Some(&ended));
        assert_eq!((status, &answer["removed"]), (200, &json!(1)), "{answer}");
        assert_eq!(files(Some(session)), 404, "the grant outlived its session");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    const SPAWN: &str = r#"{"harness":"fake","project":"app","title":"Remote","instruction":"go"}"#;

    #[test]
    fn a_foreign_peer_sees_only_its_own_tasks_and_names_the_right_repository() {
        use crate::tasks::testing::{fake, scratch};
        let first = Node::new("foreign-a");
        let second = Node::new("foreign-b");
        let grant = "[[peers.grants]]\norganization = \"acme\"\ncapabilities = [\"tasks\"]\n";
        let peers = format!(
            "[[peers]]\nid = \"laptop\"\naddress = \"127.0.0.1:1\"\nfingerprint = \"{}\"\n{grant}[[peers]]\nid = \"desk\"\naddress = \"127.0.0.1:2\"\nfingerprint = \"{}\"\n{grant}",
            first.identity.fingerprint(),
            second.identity.fingerprint()
        );
        let (scratch, _) = scratch("foreign-tasks", &peers);
        let identity = Identity::create(&scratch.dir.join("node"), "server").expect("identity");
        let mut executor = fake(
            &scratch.dir,
            ":loop\nping -n 2 127.0.0.1 >nul\ngoto loop",
            "while true; do sleep 0.2; done",
            igris::domain::task::Output::Text,
        );
        executor.harness = "fake".to_owned();
        let registry_path = scratch.dir.join("registry.toml");
        let tasks =
            crate::tasks::Tasks::open(scratch.dir.join("tasks"), scratch.dir.join("signals"))
                .expect("tasks");
        let state = PeerState::new(
            registry_path.clone(),
            "server".to_owned(),
            scratch.dir.join("node/audit.log"),
            Some(Arc::new(tasks)),
            vec![executor],
        );
        let (address, shutdown, handle) = serve_state(&identity, &registry_path, state);
        let server = Peer {
            id: "server".to_owned(),
            address,
            fingerprint: identity.fingerprint(),
            grants: Vec::new(),
        };
        let elsewhere = r#"{"harness":"fake","project":"app","title":"T","instruction":"go","remote":"https://example.com/other/app.git"}"#;
        let (status, refused) = call(&first, &server, "POST", "/peer/v1/tasks", Some(elsewhere));
        assert_eq!(status, 409, "{refused}");
        assert!(
            refused["error"]
                .as_str()
                .unwrap_or_default()
                .contains("another repository"),
            "{refused}"
        );
        let same =
            r#"{"harness":"fake","project":"app","title":"T","instruction":"go","remote":"r"}"#;
        let (status, task) = call(&first, &server, "POST", "/peer/v1/tasks", Some(same));
        assert_eq!(status, 201, "{task}");
        let id = task["id"].as_str().expect("id").to_owned();
        assert_eq!(
            call(&first, &server, "GET", "/peer/v1/tasks", None).1["tasks"][0]["id"],
            id.as_str()
        );
        assert_eq!(
            call(&second, &server, "GET", "/peer/v1/tasks", None).1["tasks"],
            json!([]),
            "another foreign peer's task"
        );
        assert_eq!(
            call(
                &second,
                &server,
                "GET",
                &format!("/peer/v1/tasks/{id}"),
                None
            )
            .0,
            404
        );
        let audit = fs::read_to_string(scratch.dir.join("node/audit.log")).expect("audit");
        assert!(audit.contains("\"relation\":\"foreign\""), "{audit}");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn context_tasks_come_from_my_machines_and_from_foreign_peers_granted_them() {
        use igris::domain::peer::Relation;
        let bare = Peer {
            id: "vps".to_owned(),
            address: "127.0.0.1:1".to_owned(),
            fingerprint: format!("sha256:{}", "a".repeat(64)),
            grants: Vec::new(),
        };
        assert!(tasks::context_allowed(&bare, Relation::Mine, "acme"));
        assert!(!tasks::context_allowed(&bare, Relation::Foreign, "acme"));
    }

    #[test]
    fn secrets_go_to_my_machines_and_to_foreign_peers_only_where_allowed() {
        let dir = std::env::temp_dir().join(format!("igris-peer-gift-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        use igris::domain::peer::Relation;
        assert!(tasks::secrets_allowed(
            &dir,
            "laptop",
            Relation::Mine,
            "app"
        ));
        assert!(!tasks::secrets_allowed(
            &dir,
            "vps",
            Relation::Foreign,
            "app"
        ));
        igris::application::peer_secrets::allow(&dir, "vps", &["app".to_owned()]).expect("allow");
        assert!(tasks::secrets_allowed(
            &dir,
            "vps",
            Relation::Foreign,
            "app"
        ));
        assert!(!tasks::secrets_allowed(
            &dir,
            "vps",
            Relation::Foreign,
            "web"
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_foreign_peer_starts_context_tasks_only_where_its_grant_says_so() {
        let client = Node::new("client-ctx");
        let (scratch, identity, (address, shutdown, handle)) =
            task_node("peer-context", &client, "\"tasks\"");
        let space = scratch.dir.join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("space");
        let folder = space.join("contexts/acme");
        fs::create_dir_all(&folder).expect("folder");
        fs::write(
            folder.join("context.toml"),
            "type = \"context\"\nschema = 1\nid = \"acme\"\nkind = \"client\"\n",
        )
        .expect("context");
        igris::application::space::check(&space).expect("check");
        let registry_path = scratch.dir.join("registry.toml");
        let text = fs::read_to_string(&registry_path).expect("registry");
        fs::write(
            &registry_path,
            format!("{text}[workspace]\npath = '{}'\n", space.display()),
        )
        .expect("workspace");
        let server = Peer {
            id: "server".to_owned(),
            address,
            fingerprint: identity.fingerprint(),
            grants: Vec::new(),
        };
        let for_context = r#"{"harness":"fake","context":"acme","title":"t","instruction":"go"}"#;
        let (status, body) = call(
            &client,
            &server,
            "POST",
            "/peer/v1/tasks",
            Some(for_context),
        );
        assert_eq!(status, 404, "a tasks grant without context: {body}");
        let text = fs::read_to_string(&registry_path).expect("registry");
        fs::write(
            &registry_path,
            text.replace(
                "capabilities = [\"tasks\"]\n",
                "capabilities = [\"tasks\"]\ncontext = true\n",
            ),
        )
        .expect("context grant");
        let (status, task) = call(
            &client,
            &server,
            "POST",
            "/peer/v1/tasks",
            Some(for_context),
        );
        assert_eq!(status, 201, "{task}");
        assert_eq!(task["project"], igris::domain::context::CONTEXT_PLACE);
        assert_eq!(task["organization"], "acme");
        let other = for_context.replace("acme", "nobody");
        assert_eq!(
            call(&client, &server, "POST", "/peer/v1/tasks", Some(&other)).0,
            404
        );
        let id = task["id"].as_str().expect("id").to_owned();
        let _ = call(
            &client,
            &server,
            "DELETE",
            &format!("/peer/v1/tasks/{id}"),
            None,
        );
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn a_peer_with_tasks_launches_and_reads_but_needs_control_to_cancel() {
        let client = Node::new("client-t");
        let (_scratch, identity, (address, shutdown, handle)) =
            task_node("peer-tasks", &client, "\"tasks\"");
        let server = Peer {
            id: "server".to_owned(),
            address,
            fingerprint: identity.fingerprint(),
            grants: Vec::new(),
        };
        let (status, task) = call(&client, &server, "POST", "/peer/v1/tasks", Some(SPAWN));
        assert_eq!(status, 201, "{task}");
        assert_eq!(task["created_by"], "peer:laptop");
        let id = task["id"].as_str().expect("id").to_owned();
        let (status, listed) = call(&client, &server, "GET", "/peer/v1/tasks", None);
        assert_eq!(status, 200);
        assert_eq!(listed["tasks"][0]["id"], id.as_str());
        assert_eq!(
            call(
                &client,
                &server,
                "GET",
                &format!("/peer/v1/tasks/{id}"),
                None
            )
            .0,
            200
        );
        let (status, _) = call(
            &client,
            &server,
            "DELETE",
            &format!("/peer/v1/tasks/{id}"),
            None,
        );
        assert_eq!(status, 403, "cancelled without a control grant");
        let (status, _) = call(
            &client,
            &server,
            "POST",
            &format!("/peer/v1/tasks/{id}/messages"),
            Some(r#"{"text":"hi"}"#),
        );
        assert_eq!(status, 403, "messaged without a control grant");
        let elsewhere = SPAWN.replace("\"go\"", "\"go\",\"organization\":\"OBAAS\"");
        assert_eq!(
            call(&client, &server, "POST", "/peer/v1/tasks", Some(&elsewhere)).0,
            404
        );
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn a_peer_with_control_cancels_and_one_without_a_grant_sees_nothing() {
        let client = Node::new("client-c2");
        let (_scratch, identity, (address, shutdown, handle)) =
            task_node("peer-control", &client, "\"tasks\", \"control\"");
        let server = Peer {
            id: "server".to_owned(),
            address,
            fingerprint: identity.fingerprint(),
            grants: Vec::new(),
        };
        let (_, task) = call(&client, &server, "POST", "/peer/v1/tasks", Some(SPAWN));
        let id = task["id"].as_str().expect("id").to_owned();
        let (status, answer) = call(
            &client,
            &server,
            "POST",
            &format!("/peer/v1/tasks/{id}/messages?by=session:x"),
            Some(r#"{"text":"look at the failing test first"}"#),
        );
        assert_eq!(status, 202, "{answer}");
        assert_eq!(answer["to"], id.as_str());
        let queued = igris::adapters::inbox::take(&_scratch.dir.join("messages"), &id);
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].from, "peer:laptop/session:x");
        assert_eq!(
            call(
                &client,
                &server,
                "POST",
                &format!("/peer/v1/tasks/{id}/messages?organization=OBAAS"),
                Some(r#"{"text":"hi"}"#),
            )
            .0,
            404
        );
        let (status, answer) = call(
            &client,
            &server,
            "DELETE",
            &format!("/peer/v1/tasks/{id}?by=session:x"),
            None,
        );
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["cancel"], "stopping");
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let (_, task) = call(
                &client,
                &server,
                "GET",
                &format!("/peer/v1/tasks/{id}"),
                None,
            );
            if task["status"] == "cancelled" {
                break;
            }
            assert!(Instant::now() < deadline, "not cancelled: {task}");
            std::thread::sleep(Duration::from_millis(100));
        }
        shutdown.notify_one();
        handle.join().expect("join");
        drop(_scratch);
        let outsider = Node::new("client-o");
        let (_scratch, identity, (address, shutdown, handle)) =
            task_node("peer-none", &client, "\"context\"");
        let server = Peer {
            id: "server".to_owned(),
            address,
            fingerprint: identity.fingerprint(),
            grants: Vec::new(),
        };
        assert_eq!(
            call(&client, &server, "POST", "/peer/v1/tasks", Some(SPAWN)).0,
            404
        );
        let (_, listed) = call(&client, &server, "GET", "/peer/v1/tasks", None);
        assert_eq!(listed["tasks"], json!([]));
        assert!(request(&outsider.identity, &server, "GET", "/peer/v1/tasks", None).is_err());
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn each_peer_has_its_own_request_budget_per_minute() {
        let state = PeerState::new(
            PathBuf::new(),
            "n".to_owned(),
            PathBuf::new(),
            None,
            Vec::new(),
        );
        for _ in 0..RATE_LIMIT {
            assert!(state.admit_rate("laptop"));
        }
        assert!(!state.admit_rate("laptop"), "the budget was not enforced");
        assert!(
            state.admit_rate("cloud-1"),
            "one peer's budget limited another"
        );
    }

    /// Serves `server` as a node running `version`.
    fn serve_version(server: &Node, version: &str) -> Serving {
        let registry_path = server.dir.join("registry.toml");
        let mut state = PeerState::new(
            registry_path.clone(),
            "server".to_owned(),
            server.dir.join("node/audit.log"),
            None,
            Vec::new(),
        );
        state.version = version.to_owned();
        serve_state(&server.identity, &registry_path, state)
    }

    /// A version one minor below this build's, which works with it.
    fn one_minor_older() -> String {
        let own = igris::domain::peer_version::parse(env!("CARGO_PKG_VERSION")).expect("own");
        format!("{}.{}.0", own.major, own.minor.saturating_sub(1))
    }

    /// A committed workspace in `dir/space` listing `keys`, attached to
    /// the registry in `dir` with one project of organization Gurren.
    fn own_workspace(dir: &Path, keys: &[(&str, String)]) -> String {
        let root = dir.join("space");
        igris::application::space::init(
            &root,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        igris::application::space_sync::init_repo(&root).expect("repo");
        for args in [
            &["add", "-A"][..],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-m",
                "s",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&root)
                    .args(args)
                    .status()
                    .expect("git")
                    .success()
            );
        }
        for (id, key) in keys {
            igris::application::nodes::adopt(&root, id, key, None, "m").expect("adopt");
        }
        let registry = dir.join("registry.toml");
        let text = fs::read_to_string(&registry).expect("registry");
        fs::write(
            &registry,
            format!(
                "{text}[workspace]\npath = \"{}\"\n[[projects]]\nid = \"app\"\norganization = \"Gurren\"\nremote = \"r\"\nrevision = \"main\"\npath = \"{}\"\n",
                root.display().to_string().replace('\\', "/"),
                dir.join("app").display().to_string().replace('\\', "/"),
            ),
        )
        .expect("registry");
        igris::application::nodes::identity(&root).expect("identity")
    }

    #[test]
    fn a_listed_peer_on_the_same_workspace_is_mine_and_holds_every_capability() {
        let server = Node::new("own");
        let mut client = Node::new("own-client");
        let stranger = Node::new("own-stranger");
        server.write_registry(&[
            client.as_peer("laptop", "127.0.0.1:1", Vec::new()),
            stranger.as_peer("vps", "127.0.0.1:2", Vec::new()),
        ]);
        let identity = own_workspace(
            &server.dir,
            &[
                ("laptop", client.identity.fingerprint()),
                ("vps", stranger.identity.fingerprint()),
            ],
        );
        let (address, shutdown, handle) = serve_node(&server);
        let target = server.as_peer("server", &address, Vec::new());
        let health = |node: &Identity| {
            let (status, body) =
                request(node, &target, "GET", "/peer/v1/health", None).expect("health");
            assert_eq!(status, 200, "{body}");
            serde_json::from_str::<Value>(&body).expect("json")
        };
        let plain = health(&client.identity);
        assert_eq!(plain["relation"], "foreign", "no workspace said: {plain}");
        assert_eq!(plain["grants"], json!([]));
        assert_eq!(plain["workspace"], identity.as_str());
        assert!(
            plain["offers"].is_null(),
            "no tasks grant, nothing of what runs here: {plain}"
        );
        client.identity.workspace = Some(identity.clone());
        let mine = health(&client.identity);
        assert_eq!(mine["relation"], "mine", "{mine}");
        assert!(
            mine["offers"].is_object(),
            "my machine may launch tasks: {mine}"
        );
        let organizations: Vec<&str> = mine["grants"]
            .as_array()
            .expect("grants")
            .iter()
            .filter_map(|grant| grant["organization"].as_str())
            .collect();
        assert!(
            organizations.contains(&"Gurren") && organizations.contains(&"all"),
            "{mine}"
        );
        let mut other = stranger.identity.clone();
        other.workspace = Some("0".repeat(40));
        assert_eq!(health(&other)["relation"], "foreign", "another workspace");
        let (_, _, said) = tls::exchange_raw(
            &client.identity,
            &target,
            "GET",
            "/peer/v1/health",
            None,
            None,
        )
        .expect("exchange");
        assert!(said.is_some());
        assert!(
            fs::read_to_string(server.dir.join("registry.toml"))
                .expect("registry")
                .matches("[[peers.grants]]")
                .next()
                .is_none(),
            "nothing stored"
        );
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn every_answer_carries_this_node_s_version() {
        let server = Node::new("stamp");
        let client = Node::new("stamp-client");
        server.write_registry(&[client.as_peer("laptop", "127.0.0.1:1", Vec::new())]);
        let (address, shutdown, handle) = serve_version(&server, "9.3.1");
        let target = server.as_peer("server", &address, Vec::new());
        for path in ["/peer/v1/health", "/peer/v1/nothing"] {
            let (_, _, said) =
                tls::exchange_raw(&client.identity, &target, "GET", path, None, Some("9.3.0"))
                    .expect("exchange");
            assert_eq!(said.as_deref(), Some("9.3.1"), "{path}");
        }
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn a_node_too_far_away_is_refused_before_any_handler() {
        let server = Node::new("far");
        let client = Node::new("far-client");
        server.write_registry(&[client.as_peer("laptop", "127.0.0.1:1", Vec::new())]);
        let (address, shutdown, handle) = serve_version(&server, "0.3.0");
        let target = server.as_peer("server", &address, Vec::new());
        for said in [Some("0.1.4"), None] {
            let (status, body, _) = tls::exchange_raw(
                &client.identity,
                &target,
                "GET",
                "/peer/v1/tasks",
                None,
                said,
            )
            .expect("exchange");
            assert_eq!(status, 409, "{said:?}: {body}");
            let value: Value = serde_json::from_str(&body).expect("json");
            assert_eq!(value["version"], "0.3.0");
            assert_eq!(value["update"]["node"], "laptop");
            assert_eq!(value["update"]["to"], "0.2.0");
            assert!(
                value["error"]
                    .as_str()
                    .is_some_and(|error| error.contains("update laptop to 0.2.0")),
                "{body}"
            );
        }
        // Close enough, and the health check whatever the gap, still answer.
        let (status, _, _) = tls::exchange_raw(
            &client.identity,
            &target,
            "GET",
            "/peer/v1/tasks",
            None,
            Some("0.2.9"),
        )
        .expect("exchange");
        assert_ne!(status, 409);
        let (status, _, _) = tls::exchange_raw(
            &client.identity,
            &target,
            "GET",
            "/peer/v1/health",
            None,
            Some("0.1.0"),
        )
        .expect("exchange");
        assert_eq!(status, 200);
        let audit = fs::read_to_string(server.dir.join("node/audit.log")).expect("audit");
        assert!(audit.contains("409"), "{audit}");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn a_client_says_which_node_to_update_when_the_answer_is_too_far() {
        let server = Node::new("ahead");
        let client = Node::new("ahead-client");
        server.write_registry(&[client.as_peer("laptop", "127.0.0.1:1", Vec::new())]);
        let (address, shutdown, handle) = serve_version(&server, "9.0.0");
        let target = server.as_peer("server", &address, Vec::new());
        let error =
            request(&client.identity, &target, "GET", "/peer/v1/tasks", None).expect_err("too far");
        assert!(
            error.contains("peer server runs 9.0.0")
                && error.contains("update this node to 9.0.0 or later"),
            "{error}"
        );
        // The health check still answers, so fleet can show the version.
        let (status, _) =
            request(&client.identity, &target, "GET", "/peer/v1/health", None).expect("health");
        assert_eq!(status, 200);
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn an_older_peer_without_an_endpoint_is_named_for_update() {
        let server = Node::new("behind");
        let client = Node::new("behind-client");
        server.write_registry(&[client.as_peer("laptop", "127.0.0.1:1", Vec::new())]);
        let older = one_minor_older();
        let (address, shutdown, handle) = serve_version(&server, &older);
        let target = server.as_peer("server", &address, Vec::new());
        let error = request(&client.identity, &target, "GET", "/peer/v1/nothing", None)
            .expect_err("missing endpoint");
        assert_eq!(
            error,
            format!(
                "peer server ({older}) does not offer this yet; update it to {} or later (`igris update` on server)",
                env!("CARGO_PKG_VERSION")
            )
        );
        // A hidden project stays a plain 404: it is not a missing feature.
        let (status, _) = request(
            &client.identity,
            &target,
            "GET",
            "/peer/v1/projects/app/files",
            None,
        )
        .expect("answer");
        assert_eq!(status, 404);
        shutdown.notify_one();
        handle.join().expect("join");
    }
}
