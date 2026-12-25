//! TLS 1.3 with mutual authentication: each side pins the other's
//! certificate fingerprint; a client is admitted only when the registry
//! lists its fingerprint, or, on a node serving an organization, to send a
//! join request.

use super::identity::{Identity, fingerprint};
use igris::application::registry;
use igris::domain::peer::Peer;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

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
        // A node serving an organization lets unknown nodes in to send a
        // join request, and nothing else (see `admit`).
        let joining = !known
            && igris::application::org::serving(&igris::application::org::state_dir(
                &self.registry_path,
            ))
            .is_some();
        if known || joining {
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
    request_as(identity, peer, method, path, body, None)
}

/// `request` made for one task or session of this node: the peer applies
/// the grants it gave that session, as well as the node's.
pub fn request_as(
    identity: &Identity,
    peer: &Peer,
    method: &str,
    path: &str,
    body: Option<&str>,
    session: Option<&str>,
) -> Result<(u16, String), String> {
    exchange(
        identity,
        peer,
        method,
        path,
        body,
        session,
        (
            Duration::from_secs(5),
            Duration::from_secs(30),
            Duration::from_secs(120),
        ),
    )
}

/// `request` where connecting, and each read or write, stops after
/// `limit`, and the whole exchange after twice that.
pub fn request_within(
    identity: &Identity,
    peer: &Peer,
    method: &str,
    path: &str,
    body: Option<&str>,
    limit: Duration,
) -> Result<(u16, String), String> {
    exchange(
        identity,
        peer,
        method,
        path,
        body,
        None,
        (limit, limit, limit * 2),
    )
}

/// A connection whose reads and writes each wait at most `io`, and all of
/// them together until a deadline: a peer that answers one byte at a time
/// cannot hold a request open.
pub(crate) struct Deadline {
    tcp: TcpStream,
    io: Duration,
    end: std::time::Instant,
}

impl Deadline {
    pub(crate) fn new(tcp: TcpStream, io: Duration, total: Duration) -> std::io::Result<Self> {
        Ok(Self {
            tcp,
            io,
            end: std::time::Instant::now() + total,
        })
    }

    /// The wait left for the next read or write.
    fn wait(&self) -> std::io::Result<Duration> {
        let left = self
            .end
            .saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the peer took too long to answer",
            ));
        }
        Ok(left.min(self.io))
    }
}

/// A socket timeout, which Unix reports as `WouldBlock`, as `TimedOut`.
fn timed_out(error: std::io::Error) -> std::io::Error {
    if error.kind() == std::io::ErrorKind::WouldBlock {
        std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "the peer took too long to answer",
        )
    } else {
        error
    }
}

impl std::io::Read for Deadline {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let wait = self.wait()?;
        self.tcp.set_read_timeout(Some(wait))?;
        self.tcp.read(buffer).map_err(timed_out)
    }
}

impl std::io::Write for Deadline {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let wait = self.wait()?;
        self.tcp.set_write_timeout(Some(wait))?;
        self.tcp.write(buffer).map_err(timed_out)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

/// One exchange that says this build's version and refuses an answer from
/// a node too far away, or explains a missing endpoint of an older one.
fn exchange(
    identity: &Identity,
    peer: &Peer,
    method: &str,
    path: &str,
    body: Option<&str>,
    session: Option<&str>,
    limits: (Duration, Duration, Duration),
) -> Result<(u16, String), String> {
    let own = env!("CARGO_PKG_VERSION");
    let (status, body, said) = exchange_with(
        identity,
        peer,
        method,
        path,
        body,
        session,
        limits,
        Some(own),
    )?;
    checked(&peer.id, own, path, status, body, said.as_deref())
}

/// The answer, unless the peer that gave it is too far from `own`.
fn checked(
    peer: &str,
    own: &str,
    path: &str,
    status: u16,
    body: String,
    said: Option<&str>,
) -> Result<(u16, String), String> {
    use igris::domain::peer_version::{parse, refusal};
    if path == "/peer/v1/health" {
        return Ok((status, body));
    }
    if let Some(message) = refusal(peer, own, said) {
        return Err(message);
    }
    let missing = status == 404
        && serde_json::from_str::<serde_json::Value>(&body)
            .is_ok_and(|value| value["error"] == "no such endpoint");
    let triple = |version: igris::domain::peer_version::Version| {
        (version.major, version.minor, version.patch)
    };
    let older = match (said.and_then(parse), parse(own)) {
        (Some(theirs), Some(ours)) => triple(theirs) < triple(ours),
        (None, _) => true,
        (Some(_), None) => false,
    };
    if missing && older {
        let runs = said
            .filter(|text| parse(text).is_some())
            .unwrap_or("0.1.2 or earlier");
        return Err(format!(
            "peer {peer} ({runs}) does not offer this yet; update it to {own} or later (`igris update` on {peer})"
        ));
    }
    Ok((status, body))
}

/// One exchange saying `version`, when given; returns the version the
/// answer said. Tests use it to play a node of another version.
#[cfg(test)]
pub(crate) fn exchange_raw(
    identity: &Identity,
    peer: &Peer,
    method: &str,
    path: &str,
    body: Option<&str>,
    version: Option<&str>,
) -> Result<(u16, String, Option<String>), String> {
    exchange_with(
        identity,
        peer,
        method,
        path,
        body,
        None,
        (
            Duration::from_secs(5),
            Duration::from_secs(30),
            Duration::from_secs(120),
        ),
        version,
    )
}

#[allow(clippy::too_many_arguments)]
fn exchange_with(
    identity: &Identity,
    peer: &Peer,
    method: &str,
    path: &str,
    body: Option<&str>,
    session: Option<&str>,
    (connect, io, total): (Duration, Duration, Duration),
    version: Option<&str>,
) -> Result<(u16, String, Option<String>), String> {
    let config = client_config(identity, &peer.fingerprint)?;
    let name = ServerName::try_from("peer.igris")
        .map_err(|error| error.to_string())?
        .to_owned();
    let connection = rustls::ClientConnection::new(config, name)
        .map_err(|error| format!("TLS setup failed: {error}"))?;
    let addresses = peer.address.to_socket_addrs().map_err(|_| {
        format!(
            "peer {} address `{}` is not host:port",
            peer.id, peer.address
        )
    })?;
    let mut tcp = None;
    let mut connect_error = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, connect) {
            Ok(stream) => {
                tcp = Some(stream);
                break;
            }
            Err(error) => connect_error = Some(error),
        }
    }
    let tcp = tcp.ok_or_else(|| {
        format!(
            "cannot reach peer {} at {}: {}",
            peer.id,
            peer.address,
            connect_error
                .map(|error| error.to_string())
                .unwrap_or_else(|| "no addresses found".to_owned())
        )
    })?;
    let tcp = Deadline::new(tcp, io, total).map_err(|error| error.to_string())?;
    let mut stream = rustls::StreamOwned::new(connection, tcp);
    crate::client::exchange_versioned(
        &mut stream,
        &peer.address,
        method,
        path,
        None,
        session,
        version,
        identity.workspace.as_deref(),
        body,
    )
    .map_err(|error| format!("peer {}: {error}", peer.id))
}

#[cfg(test)]
mod tests {
    use super::Deadline;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    #[test]
    fn a_peer_that_drips_its_answer_is_cut_at_the_total_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            // One byte every 50 ms for 3 s: each read waits less than the
            // per-read limit, so only a total deadline ends it.
            for _ in 0..60 {
                if stream.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let tcp = TcpStream::connect(address).expect("connect");
        let mut stream = Deadline::new(tcp, Duration::from_millis(200), Duration::from_millis(400))
            .expect("deadline");
        let started = Instant::now();
        let mut answer = Vec::new();
        let result = stream.read_to_end(&mut answer);
        let error = result.expect_err("no end");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut, "{error}");
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "{:?}",
            started.elapsed()
        );
        drop(stream);
        server.join().expect("server");
    }
}
