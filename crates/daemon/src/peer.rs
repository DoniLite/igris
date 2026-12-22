//! The peer listener and client: TLS 1.3 with mutual authentication, each
//! side pinning the other's certificate fingerprint. A client is admitted
//! only when its fingerprint belongs to a peer in the registry; what it may
//! do then depends on that peer's grants.

use crate::identity::{Identity, fingerprint};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use igris::application::registry;
use igris::domain::peer::{Capability, Peer};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const PEER_API: &str = "peer/v1";
/// Audit log size before it is rotated to `audit.log.1`.
const AUDIT_LIMIT: u64 = 1024 * 1024;

/// ring, not aws-lc-rs: it builds on every release target without NASM or
/// CMake. It lacks post-quantum key exchange, hence the deprecation.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn algorithms(provider: &CryptoProvider) -> WebPkiSupportedAlgorithms {
    provider.signature_verification_algorithms
}

/// Admits clients whose certificate belongs to a peer of the registry,
/// read at each handshake so pairing and unpairing apply at once.
#[derive(Debug)]
struct PinnedPeers {
    registry_path: PathBuf,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for PinnedPeers {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        let known = registry::load_if_exists(&self.registry_path)
            .ok()
            .flatten()
            .is_some_and(|registry| {
                registry
                    .peer_with_fingerprint(&fingerprint(end_entity))
                    .is_some()
            });
        if known {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(rustls::Error::General("not a paired peer".to_owned()))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not accepted".to_owned()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Accepts exactly one server certificate: the pinned one.
#[derive(Debug)]
struct PinnedServer {
    fingerprint: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedServer {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if fingerprint(end_entity) == self.fingerprint {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the peer's certificate does not match its pinned fingerprint".to_owned(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not accepted".to_owned()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// The server side of the peer listener.
pub fn server_config(
    identity: &Identity,
    registry_path: &Path,
) -> Result<Arc<rustls::ServerConfig>, String> {
    let provider = provider();
    let verifier = PinnedPeers {
        registry_path: registry_path.to_path_buf(),
        algorithms: algorithms(&provider),
    };
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| format!("TLS setup failed: {error}"))?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_single_cert(vec![identity.certificate.clone()], identity.key.clone_key())
        .map_err(|error| format!("TLS setup failed: {error}"))?;
    Ok(Arc::new(config))
}

fn client_config(identity: &Identity, pinned: &str) -> Result<Arc<rustls::ClientConfig>, String> {
    let provider = provider();
    let verifier = PinnedServer {
        fingerprint: pinned.to_owned(),
        algorithms: algorithms(&provider),
    };
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| format!("TLS setup failed: {error}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(vec![identity.certificate.clone()], identity.key.clone_key())
        .map_err(|error| format!("TLS setup failed: {error}"))?;
    Ok(Arc::new(config))
}

/// Sends one request to `peer`, authenticating with `identity` and pinning
/// the peer's fingerprint. Returns status and body.
pub fn request(
    identity: &Identity,
    peer: &Peer,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let config = client_config(identity, &peer.fingerprint)?;
    let name = ServerName::try_from("peer.igris")
        .map_err(|error| error.to_string())?
        .to_owned();
    let connection = rustls::ClientConnection::new(config, name)
        .map_err(|error| format!("TLS setup failed: {error}"))?;
    let address = peer.address.parse::<std::net::SocketAddr>().map_err(|_| {
        format!(
            "peer {} address `{}` is not host:port",
            peer.id, peer.address
        )
    })?;
    let tcp = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .map_err(|error| format!("cannot reach peer {} at {}: {error}", peer.id, peer.address))?;
    let timeout = Some(Duration::from_secs(30));
    tcp.set_read_timeout(timeout)
        .map_err(|error| error.to_string())?;
    tcp.set_write_timeout(timeout)
        .map_err(|error| error.to_string())?;
    let mut stream = rustls::StreamOwned::new(connection, tcp);
    crate::client::exchange(&mut stream, &peer.address, method, path, None, body)
        .map_err(|error| format!("peer {}: {error}", peer.id))
}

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
