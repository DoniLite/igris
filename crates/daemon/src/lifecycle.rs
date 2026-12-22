//! Running, finding, and stopping a registry's daemon.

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

/// Runs the daemon in this process until it is asked to stop. `port` 0
/// lets the system choose.
pub fn run(
    registry_path: &Path,
    port: u16,
    started: &str,
    doctor: Option<server::Doctor>,
) -> Result<(), String> {
    let paths = Paths::for_registry(registry_path)?;
    if let Status::Running(info) = status(&paths)? {
        return Err(format!(
            "a daemon is already running for this registry (pid {}, port {})",
            info.pid, info.port
        ));
    }
    let token = runtime::new_token()?;
    let (listener, address) = server::bind(port)?;
    let info = Info {
        pid: std::process::id(),
        port: address.port(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        started: started.to_owned(),
    };
    runtime::write(&paths, &info, &token)?;
    let result = server::serve(
        listener,
        server::Config {
            registry_path: registry_path.to_path_buf(),
            policies_dir: registry_path
                .parent()
                .ok_or_else(|| "registry path has no parent directory".to_owned())?
                .join("policies"),
            token,
            doctor,
            reindex_on_start: true,
        },
    );
    runtime::remove(&paths);
    result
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

        let handle = {
            let registry = registry.clone();
            thread::spawn(move || run(&registry, 0, "2026-12-22T00:00:00Z", None))
        };
        let Status::Running(info) = wait_for(&paths, true) else {
            panic!("daemon did not start");
        };
        assert_eq!(info.pid, std::process::id());
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert!(
            run(&registry, 0, "t", None)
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
        };
        runtime::write(&paths, &info, "token").expect("write");
        assert_eq!(status(&paths).expect("status"), Status::Stale(info));
        let _ = fs::remove_dir_all(&dir);
    }
}
