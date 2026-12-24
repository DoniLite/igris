//! Running, finding, and stopping a registry's daemon.

use crate::peer::Identity;
use crate::runtime::{self, Info, Paths};
use crate::{client, server};
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    NotRunning,
    Running(Info),
    /// `daemon.json` exists but nothing answers on its port.
    Stale(Info),
}

/// Whether the daemon of `paths` runs and answers.
pub fn status(paths: &Paths) -> Result<Status, String> {
    let Some(info) = runtime::read_info(paths)? else {
        return Ok(Status::NotRunning);
    };
    let healthy = matches!(
        client::request(info.port, "GET", "/v1/health", None, None),
        Ok((200, _))
    );
    Ok(if healthy {
        Status::Running(info)
    } else {
        Status::Stale(info)
    })
}

/// Sends one request to the running daemon of `paths` with its token.
pub fn call(
    paths: &Paths,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let Status::Running(info) = status(paths)? else {
        return Err("the daemon is not running; start it with `igris daemon start`".to_owned());
    };
    let token = runtime::read_token(paths)?;
    client::request(info.port, method, path, Some(&token), body)
}

/// Sends a report to the daemon of `paths`, if one runs, within `limit`.
/// For hooks: no health check first, and any failure is only returned.
pub fn notify(
    paths: &Paths,
    path: &str,
    body: &str,
    limit: std::time::Duration,
) -> Result<(u16, String), String> {
    let info = runtime::read_info(paths)?.ok_or("the daemon is not running")?;
    let token = runtime::read_token(paths)?;
    client::request_within(info.port, "POST", path, Some(&token), Some(body), limit)
}

/// Runs the daemon in this process until it is asked to stop. `port` 0
/// lets the system choose.
pub fn run(
    registry_path: &Path,
    state_dir: &Path,
    policies_dir: &Path,
    port: u16,
    started: &str,
    doctor: Option<server::Doctor>,
    executors: Vec<igris::domain::task::Executor>,
) -> Result<(), String> {
    let paths = Paths::for_registry(registry_path)?;
    if let Status::Running(info) = status(&paths)? {
        return Err(format!(
            "a daemon is already running for this registry (pid {}, port {})",
            info.pid, info.port
        ));
    }
    let token = runtime::new_token()?;
    let peers = peer_listener(registry_path)?;
    let (listener, address) = server::bind(port)?;
    let info = Info {
        pid: std::process::id(),
        port: address.port(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        started: started.to_owned(),
        peer_address: peers
            .as_ref()
            .and_then(|peers| peers.listener.local_addr().ok())
            .map(|address| address.to_string()),
        state_dir: Some(state_dir.to_path_buf()),
        policies_dir: Some(policies_dir.to_path_buf()),
    };
    runtime::write(&paths, &info, &token)?;
    let result = server::serve(
        listener,
        server::Config {
            registry_path: registry_path.to_path_buf(),
            state_dir: state_dir.to_path_buf(),
            policies_dir: policies_dir.to_path_buf(),
            token,
            doctor,
            reindex_on_start: true,
            peers,
            executors,
            keystore: std::sync::Arc::new(igris::adapters::keystore::Os::for_registry(
                registry_path,
            )),
        },
    );
    runtime::remove(&paths);
    result
}

/// The peer listener of `[node] listen`, bound, with this node's identity.
/// Nothing when the registry sets no listener.
fn peer_listener(registry_path: &Path) -> Result<Option<server::PeerListener>, String> {
    let Some(node) = igris::application::registry::load_if_exists(registry_path)?
        .and_then(|registry| registry.node)
    else {
        return Ok(None);
    };
    let Some(listen) = node.listen else {
        return Ok(None);
    };
    let identity = Identity::load(&Identity::dir(registry_path)?)?;
    let listener = std::net::TcpListener::bind(&listen)
        .map_err(|error| format!("cannot listen for peers on {listen}: {error}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    Ok(Some(server::PeerListener {
        listener: std::sync::Arc::new(listener),
        tls: crate::peer::server_config(&identity, registry_path)?,
        node: node.id,
    }))
}

/// Asks a running daemon to stop.
/// `false` when no daemon was running; a stale `daemon.json` is removed.
pub fn stop(paths: &Paths) -> Result<bool, String> {
    match status(paths)? {
        Status::NotRunning => Ok(false),
        Status::Stale(_) => {
            runtime::remove(paths);
            Ok(false)
        }
        Status::Running(info) => {
            let token = runtime::read_token(paths)?;
            let (code, body) =
                client::request(info.port, "POST", "/v1/shutdown", Some(&token), None)?;
            if code != 200 {
                return Err(format!("the daemon refused to stop ({code}): {body}"));
            }
            for _ in 0..100 {
                if !paths.info().exists() {
                    return Ok(true);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err("the daemon did not stop within 5 seconds".to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use std::{fs, thread};

    fn wait_for(paths: &Paths, running: bool) -> Status {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let current = status(paths).expect("status");
            if matches!(current, Status::Running(_)) == running || Instant::now() > deadline {
                return current;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_daemon_runs_reports_and_stops_cleaning_its_files() {
        let dir = std::env::temp_dir().join(format!("igris-lifecycle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let registry = dir.join("registry.toml");
        let paths = Paths::for_registry(&registry).expect("paths");
        assert_eq!(status(&paths).expect("status"), Status::NotRunning);

        let state = dir.join("state");
        let policies = dir.join("policies");
        let handle = {
            let (registry, state, policies) = (registry.clone(), state.clone(), policies.clone());
            thread::spawn(move || {
                run(
                    &registry,
                    &state,
                    &policies,
                    0,
                    "2026-12-22T00:00:00Z",
                    None,
                    vec![],
                )
            })
        };
        let Status::Running(info) = wait_for(&paths, true) else {
            panic!("daemon did not start");
        };
        assert_eq!(info.pid, std::process::id());
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.state_dir, Some(dir.join("state")));
        assert_eq!(info.policies_dir, Some(dir.join("policies")));
        assert!(
            run(
                &registry,
                &dir.join("state"),
                &dir.join("policies"),
                0,
                "t",
                None,
                vec![]
            )
            .expect_err("second instance")
            .contains("already running")
        );

        assert!(stop(&paths).expect("stop"));
        handle.join().expect("join").expect("clean exit");
        assert_eq!(status(&paths).expect("status"), Status::NotRunning);
        assert!(!paths.token().exists() && !paths.info().exists());
        assert!(!stop(&paths).expect("stop again"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_node_daemon_answers_a_paired_peer_and_still_stops() {
        let dir = std::env::temp_dir().join(format!("igris-lifecycle-peer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let server = Identity::create(&dir.join("node"), "server").expect("identity");
        let client = Identity::create(&dir.join("client"), "client").expect("identity");
        let port = {
            let (listener, address) = server::bind(0).expect("free port");
            drop(listener);
            address.port()
        };
        let registry = dir.join("registry.toml");
        fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[node]\nid = \"server\"\nlisten = \"127.0.0.1:{port}\"\n[[peers]]\nid = \"client\"\naddress = \"127.0.0.1:1\"\nfingerprint = \"{}\"\n",
                client.fingerprint()
            ),
        )
        .expect("registry");
        let paths = Paths::for_registry(&registry).expect("paths");
        let state = dir.join("state");
        let policies = dir.join("policies");
        let handle = {
            let (registry, state, policies) = (registry.clone(), state.clone(), policies.clone());
            thread::spawn(move || run(&registry, &state, &policies, 0, "t", None, vec![]))
        };
        let Status::Running(info) = wait_for(&paths, true) else {
            panic!("daemon did not start");
        };
        assert_eq!(info.peer_address, Some(format!("127.0.0.1:{port}")));
        let target = igris::domain::peer::Peer {
            id: "server".to_owned(),
            address: format!("127.0.0.1:{port}"),
            fingerprint: server.fingerprint(),
            grants: Vec::new(),
        };
        let (status_code, body) =
            crate::peer::request(&client, &target, "GET", "/peer/v1/health", None)
                .expect("peer request");
        assert_eq!(status_code, 200, "{body}");
        assert!(body.contains("\"node\":\"server\""), "{body}");
        assert!(stop(&paths).expect("stop"));
        handle.join().expect("join").expect("clean exit");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_leftover_info_file_is_stale() {
        let dir =
            std::env::temp_dir().join(format!("igris-lifecycle-stale-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = Paths::for_registry(&dir.join("registry.toml")).expect("paths");
        let (listener, address) = server::bind(0).expect("free port");
        drop(listener);
        let info = Info {
            pid: 1,
            port: address.port(),
            version: "0.0.0".into(),
            started: "t".into(),
            peer_address: None,
            state_dir: None,
            policies_dir: None,
        };
        runtime::write(&paths, &info, "token").expect("write");
        assert_eq!(status(&paths).expect("status"), Status::Stale(info));
        let _ = fs::remove_dir_all(&dir);
    }
}
