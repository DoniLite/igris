//! The peer listener and client: TLS 1.3 with mutual authentication, each
//! side pinning the other's certificate fingerprint. A client is admitted
//! only when its fingerprint belongs to a peer in the registry; what it may
//! do then depends on that peer's grants.

mod identity;
mod tls;

pub use identity::{Identity, fingerprint};
pub use tls::{request, server_config};

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use igris::application::registry;
use igris::domain::peer::{Capability, Peer};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const PEER_API: &str = "peer/v1";
/// Audit log size before it is rotated to `audit.log.1`.
const AUDIT_LIMIT: u64 = 1024 * 1024;

/// What the peer API knows about a request: the node it serves and the
/// peer that sent it.
#[derive(Clone)]
pub(crate) struct PeerState {
    pub registry_path: PathBuf,
    pub node: String,
    pub audit: PathBuf,
}

/// The fingerprint the TLS handshake authenticated.
#[derive(Clone)]
pub(crate) struct Caller(pub String);

pub(crate) fn router(state: PeerState) -> Router {
    Router::new()
        .route("/peer/v1/health", get(health))
        .fallback(|| async { error(StatusCode::NOT_FOUND, "no such endpoint") })
        .layer(middleware::from_fn_with_state(state.clone(), admit))
        .with_state(state)
}

/// Resolves the caller to its peer entry, which later handlers check
/// grants against, and records the request in the audit log.
async fn admit(State(state): State<PeerState>, mut request: Request, next: Next) -> Response {
    let caller = request.extensions().get::<Caller>().cloned();
    let peer = caller.and_then(|Caller(fingerprint)| {
        registry::load_if_exists(&state.registry_path)
            .ok()
            .flatten()
            .and_then(|registry| registry.peer_with_fingerprint(&fingerprint).cloned())
    });
    let target = format!("{} {}", request.method(), request.uri().path());
    let Some(peer) = peer else {
        audit(&state.audit, "unknown", &target, 403);
        return error(StatusCode::FORBIDDEN, "not a paired peer");
    };
    let id = peer.id.clone();
    request.extensions_mut().insert(peer);
    let response = next.run(request).await;
    audit(&state.audit, &id, &target, response.status().as_u16());
    response
}

/// Refuses unless `peer` holds `capability` for `organization`.
#[allow(dead_code)] // used by the endpoints of the next slices
pub(crate) fn require(
    peer: &Peer,
    organization: &str,
    capability: Capability,
) -> Result<(), Response> {
    if peer.allows(organization, capability) {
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

async fn health(
    State(state): State<PeerState>,
    axum::Extension(peer): axum::Extension<Peer>,
) -> Json<Value> {
    let grants: Vec<Value> = peer
        .grants
        .iter()
        .map(
            |grant| json!({"organization": grant.organization, "capabilities": grant.capabilities}),
        )
        .collect();
    Json(json!({
        "status": "ok",
        "node": state.node,
        "version": env!("CARGO_PKG_VERSION"),
        "api": PEER_API,
        "peer": peer.id,
        "grants": grants,
    }))
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// Appends one line to the audit log, rotating it past its size limit.
fn audit(path: &Path, peer: &str, target: &str, status: u16) {
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() > AUDIT_LIMIT) {
        let _ = fs::rename(path, path.with_extension("log.1"));
    }
    let line = json!({
        "time": igris::adapters::clock::now(),
        "peer": peer,
        "request": target,
        "status": status,
    });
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
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            _ = shutdown.notified() => break,
        };
        let Ok((tcp, _)) = accepted else {
            continue;
        };
        let acceptor = acceptor.clone();
        let app = app.clone();
        tokio::spawn(async move {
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
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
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
        let tls = server_config(&server.identity, &registry_path).expect("tls");
        let state = PeerState {
            registry_path,
            node: "server".to_owned(),
            audit: server.dir.join("node/audit.log"),
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let address = listener.local_addr().expect("address").to_string();
        let shutdown = Arc::new(tokio::sync::Notify::new());
        let stop = shutdown.clone();
        let handle = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("runtime");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
                serve(listener, tls, router(state), stop).await;
            });
        });
        (address, shutdown, handle)
    }

    #[test]
    fn a_paired_peer_is_admitted_and_sees_its_grants() {
        let server = Node::new("server-a");
        let client = Node::new("client-a");
        let grants = vec![Grant {
            organization: "Gurren".to_owned(),
            capabilities: vec![Capability::Context],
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
                organization: "Gurren".to_owned(),
                capabilities: vec![Capability::Tasks],
            }],
        };
        assert!(require(&peer, "Gurren", Capability::Tasks).is_ok());
        let refused = require(&peer, "OBAAS", Capability::Tasks).expect_err("refused");
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    }
}
