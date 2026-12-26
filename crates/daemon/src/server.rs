//! The loopback HTTP server.

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Notify;

pub const API_VERSION: &str = "v1";

/// Checks the harness setup, as `igris doctor` does. The caller provides
/// it: harness integrations stay out of the daemon.
pub type Doctor = Arc<dyn Fn() -> Result<serde_json::Value, String> + Send + Sync>;

/// What a running server needs.
#[derive(Clone)]
pub struct Config {
    pub registry_path: PathBuf,
    /// This machine's state folder, where secrets and tasks' values live.
    pub state_dir: PathBuf,
    pub policies_dir: PathBuf,
    pub token: String,
    pub doctor: Option<Doctor>,
    /// Queues a `memory-reindex` job as the server starts.
    pub reindex_on_start: bool,
    /// The peer listener, when this node accepts peers.
    pub peers: Option<PeerListener>,
    /// How each harness runs a task; given by the caller, because the
    /// daemon does not depend on harness crates.
    pub executors: Vec<igris::domain::task::Executor>,
    /// Where this node's secret values are kept: the system's store for
    /// the registry, or one in memory in tests.
    pub keystore: std::sync::Arc<dyn igris::application::secrets::Keystore + Send + Sync>,
}

/// A bound peer listener and what it serves with.
#[derive(Clone)]
pub struct PeerListener {
    pub listener: Arc<TcpListener>,
    pub tls: Arc<rustls::ServerConfig>,
    pub node: String,
}

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) config: Arc<Config>,
    pub(crate) jobs: Arc<crate::jobs::Jobs>,
    pub(crate) tasks: Arc<crate::tasks::Tasks>,
    port: u16,
    shutdown: Arc<Notify>,
}

/// Binds 127.0.0.1 on `port` (0: any free port).
pub fn bind(port: u16) -> Result<(TcpListener, SocketAddr), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|error| format!("cannot listen on 127.0.0.1:{port}: {error}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    Ok((listener, address))
}

/// Serves until `POST /v1/shutdown` or Ctrl+C. Blocks.
pub fn serve(listener: TcpListener, config: Config) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start the async runtime: {error}"))?;
    runtime.block_on(async move {
        let port = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .port();
        let listener =
            tokio::net::TcpListener::from_std(listener).map_err(|error| error.to_string())?;
        let shutdown = Arc::new(Notify::new());
        let tasks_dir = config
            .registry_path
            .parent()
            .ok_or_else(|| "registry path has no parent directory".to_owned())?
            .join("tasks");
        let tasks = crate::tasks::Tasks::open(
            tasks_dir,
            igris::adapters::signals::dir(&config.registry_path),
        )?;
        let registry_path = config.registry_path.clone();
        tasks.on_end(Arc::new(move |id: &str| {
            // A trust ends with its session (spec 0010 G3).
            crate::api::end_trust(&registry_path, id);
            crate::peer::announce_end(registry_path.clone(), id.to_owned());
        }));
        let state = AppState {
            jobs: Arc::default(),
            tasks: Arc::new(tasks),
            config: Arc::new(config),
            port,
            shutdown: shutdown.clone(),
        };
        let peers_stop = Arc::new(Notify::new());
        if let Some(peers) = &state.config.peers {
            // A duplicated socket does not keep non-blocking mode on
            // Windows, which tokio requires: set it again.
            let listener = peers
                .listener
                .try_clone()
                .and_then(|listener| listener.set_nonblocking(true).map(|()| listener))
                .map_err(|error| error.to_string())
                .and_then(|listener| {
                    tokio::net::TcpListener::from_std(listener).map_err(|error| error.to_string())
                })?;
            let mut peer_state = crate::peer::PeerState::new(
                state.config.registry_path.clone(),
                peers.node.clone(),
                crate::peer::Identity::dir(&state.config.registry_path)?.join("audit.log"),
                Some(state.tasks.clone()),
                state.config.executors.clone(),
            );
            peer_state.policies_dir = state.config.policies_dir.clone();
            peer_state.state_dir = state.config.state_dir.clone();
            peer_state.keystore = state.config.keystore.clone();
            let app = crate::peer::router(peer_state);
            tokio::spawn(crate::peer::serve(
                listener,
                peers.tls.clone(),
                app,
                peers_stop.clone(),
            ));
        }
        if state.config.reindex_on_start {
            crate::api::start_job(&state, crate::api::MEMORY_REINDEX)?;
        }
        tokio::spawn(follow_workspace(
            state.config.registry_path.clone(),
            state.config.state_dir.clone(),
            state.config.doctor.clone(),
        ));
        tokio::spawn(keep_boards(state.clone()));
        axum::serve(listener, router(state))
            .with_graceful_shutdown(async move {
                tokio::select! {
                    _ = shutdown.notified() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
            })
            .await
            .map_err(|error| format!("server error: {error}"))?;
        peers_stop.notify_one();
        Ok(())
    })
}

/// Follows the owner's workspace (spec 0025 R1, after spec 0008 W3):
/// local changes are committed and pushed once they settle, the remote's
/// commits are taken every two minutes, and documents stay on the remote
/// until asked for. `[workspace] auto_sync = false` leaves local changes to
/// `igris space sync`. Never prompts; failures wait for the next round and
/// are written to the activity log. Whenever the workspace's commit
/// changes, and once at start, it has the CLI install the workspace's
/// skills again (spec 0018 S2); the installing itself is the CLI's.
async fn follow_workspace(
    registry_path: std::path::PathBuf,
    state_dir: std::path::PathBuf,
    doctor: Option<Doctor>,
) {
    use crate::workspace::{WATCH_EVERY, Watch};
    let mut watch = Watch::new(std::time::Instant::now());
    let mut installed_for: Option<String> = None;
    let mut checked = false;
    loop {
        tokio::time::sleep(WATCH_EVERY).await;
        let (path, state, doctor) = (registry_path.clone(), state_dir.clone(), doctor.clone());
        let done = tokio::task::spawn_blocking(move || {
            let before = installed_for.clone();
            let installed = follow_step(&mut watch, &path, &state, installed_for);
            // The doctor runs in the background at start and after each
            // reconcile; hooks only read its result (spec 0025 R4).
            if needs_doctor(checked, before.as_deref(), installed.as_deref()) {
                if let Some(doctor) = &doctor {
                    background_doctor(doctor, &state);
                }
                checked = true;
            }
            (watch, installed, checked)
        })
        .await;
        match done {
            Ok((kept, installed, done)) => {
                watch = kept;
                installed_for = installed;
                checked = done;
            }
            // A panicking step loses its memory; the next one starts over.
            Err(_) => {
                watch = Watch::new(std::time::Instant::now());
                installed_for = None;
            }
        }
    }
}

/// One look at the workspace; the commit skills are installed for.
fn follow_step(
    watch: &mut crate::workspace::Watch,
    registry_path: &std::path::Path,
    state_dir: &std::path::Path,
    installed_for: Option<String>,
) -> Option<String> {
    use crate::workspace::{Action, note, round_lines};
    use igris::application::space_sync;
    let Some(registry) = igris::application::registry::load_if_exists(registry_path)
        .ok()
        .flatten()
    else {
        return installed_for;
    };
    let Some(root) = registry.space_root().map(std::path::Path::to_path_buf) else {
        return installed_for;
    };
    let settings = registry.workspace.as_ref();
    let auto = settings.and_then(|workspace| workspace.auto_sync) != Some(false);
    let now = std::time::Instant::now();
    if watch.decide(&space_sync::status(&root), now, auto) == Action::Wait {
        return installed_for;
    }
    if auto {
        match space_sync::auto_round(&root, &registry.machine.id) {
            Ok(round) => {
                round_lines(&round)
                    .iter()
                    .for_each(|line| note(state_dir, line));
                crate::workspace::keep_round_problems(
                    state_dir,
                    &round,
                    &igris::adapters::clock::now(),
                );
            }
            Err(error) => note(state_dir, &format!("workspace: the round failed: {error}")),
        }
    } else if space_sync::background_fetch(&root).unwrap_or(false) {
        note(state_dir, "workspace: took the remote's changes");
    }
    // Files fetched on demand and left unread go back (spec 0025 R0).
    let keep_days = settings
        .and_then(|workspace| workspace.keep_days)
        .unwrap_or(igris::domain::registry::KEEP_DAYS);
    for path in space_sync::forget_unread(&root, keep_days, igris::adapters::clock::unix_now())
        .unwrap_or_default()
    {
        note(
            state_dir,
            &format!("workspace: {path} went back to the remote, unread for {keep_days} days"),
        );
    }
    watch.ran(&space_sync::status(&root), std::time::Instant::now());
    let head = igris::adapters::git::head(&root);
    if !needs_skill_sync(installed_for.as_deref(), head.as_deref()) {
        return installed_for;
    }
    let Ok(exe) = std::env::current_exe() else {
        return installed_for;
    };
    let installed = skill_sync_command(&exe, registry_path, state_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    // Then the harnesses already connected (spec 0025 R2).
    let reconciled = reconcile_command(&exe, registry_path, state_dir)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && crate::workspace::take_reconcile(
                    state_dir,
                    &String::from_utf8_lossy(&output.stdout),
                    &igris::adapters::clock::now(),
                )
        });
    // A failed install or reconcile is tried again next round.
    if installed && reconciled {
        head
    } else {
        installed_for
    }
}

/// Skills are installed again when the workspace has a commit they were
/// not installed for.
fn needs_skill_sync(installed_for: Option<&str>, head: Option<&str>) -> bool {
    head.is_some() && head != installed_for
}

/// The background doctor runs at the first step and after each reconcile
/// (the reconciled head changed).
fn needs_doctor(checked: bool, before: Option<&str>, after: Option<&str>) -> bool {
    !checked || before != after
}

/// Runs the doctor and keeps its report for the session-start hooks.
fn background_doctor(doctor: &Doctor, state_dir: &std::path::Path) {
    let kept =
        doctor().and_then(|report| igris::application::notices::save_doctor(state_dir, &report));
    if let Err(error) = kept {
        crate::workspace::note(
            state_dir,
            &format!("doctor: the background run failed: {error}"),
        );
    }
}

fn reconcile_command(
    exe: &std::path::Path,
    registry_path: &std::path::Path,
    state_dir: &std::path::Path,
) -> std::process::Command {
    let mut command = std::process::Command::new(exe);
    command
        .args(["setup", "--reconcile", "--json", "--path"])
        .arg(registry_path)
        .arg("--state")
        .arg(state_dir);
    command
}

fn skill_sync_command(
    exe: &std::path::Path,
    registry_path: &std::path::Path,
    state_dir: &std::path::Path,
) -> std::process::Command {
    let mut command = std::process::Command::new(exe);
    command
        .args(["skill", "sync", "--apply", "--path"])
        .arg(registry_path)
        .arg("--state")
        .arg(state_dir);
    command
}

/// Keeps the boards of groups this node launched on peers in step with
/// them (spec 0014 M2), while a task of the group is active somewhere.
async fn keep_boards(state: AppState) {
    loop {
        tokio::time::sleep(crate::groups::ROUND).await;
        let state = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            crate::groups::round(&state.config.registry_path, |organization, group| {
                state.tasks.list(Some(organization)).iter().any(|entry| {
                    let task = entry.task();
                    task.group.as_deref() == Some(group) && !task.status.finished()
                })
            });
        })
        .await;
    }
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/shutdown", post(shutdown))
        .merge(crate::api::routes())
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

/// Refuses foreign `Host` headers, then requires the token everywhere but
/// health.
async fn guard(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let allowed = [
        format!("127.0.0.1:{}", state.port),
        format!("localhost:{}", state.port),
    ];
    if !allowed.iter().any(|candidate| candidate == host) {
        return error(
            StatusCode::FORBIDDEN,
            "requests must address the loopback interface",
        );
    }
    if request.uri().path() != "/v1/health" {
        let presented = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or("");
        if !same(presented.as_bytes(), state.config.token.as_bytes()) {
            return error(StatusCode::UNAUTHORIZED, "missing or wrong bearer token");
        }
    }
    next.run(request).await
}

/// Compares in time independent of where the inputs differ.
fn same(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

pub(crate) fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({"status": "ok", "version": env!("CARGO_PKG_VERSION"), "api": API_VERSION}))
}

async fn shutdown(State(state): State<AppState>) -> Json<serde_json::Value> {
    state.shutdown.notify_one();
    Json(json!({"status": "stopping"}))
}

async fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "no such endpoint")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::thread;
    use std::time::Duration;

    const TOKEN: &str = "test-token";

    #[test]
    fn skills_are_installed_again_only_when_the_workspace_moved() {
        assert!(needs_skill_sync(None, Some("abc")));
        assert!(!needs_skill_sync(Some("abc"), Some("abc")));
        assert!(needs_skill_sync(Some("abc"), Some("def")));
        assert!(!needs_skill_sync(None, None));
    }

    #[test]
    fn the_skill_sync_command_names_the_registry_and_state() {
        let command = skill_sync_command(
            std::path::Path::new("igris"),
            std::path::Path::new("r.toml"),
            std::path::Path::new("st"),
        );
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "skill", "sync", "--apply", "--path", "r.toml", "--state", "st"
            ]
        );
    }

    #[test]
    fn the_doctor_runs_at_start_and_after_each_reconcile() {
        assert!(needs_doctor(false, None, None), "first step");
        assert!(
            !needs_doctor(true, Some("a"), Some("a")),
            "nothing reconciled"
        );
        assert!(needs_doctor(true, Some("a"), Some("b")), "reconciled");
    }

    #[test]
    fn the_background_doctor_keeps_its_report_or_logs_why_not() {
        let state = std::env::temp_dir().join(format!("igris-bg-doctor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let report = serde_json::json!({"findings": [{"severity": "notice", "scope": "daemon", "message": "m"}]});
        let given = report.clone();
        let doctor: Doctor = Arc::new(move || Ok(given.clone()));
        background_doctor(&doctor, &state);
        let kept: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(igris::application::notices::doctor_path(&state))
                .expect("kept"),
        )
        .expect("json");
        assert_eq!(kept, report);
        let failing: Doctor = Arc::new(|| Err("no registry".to_owned()));
        background_doctor(&failing, &state);
        let log = std::fs::read_to_string(crate::workspace::activity_log(&state)).expect("log");
        assert!(
            log.contains("doctor: the background run failed: no registry"),
            "{log}"
        );
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn the_reconcile_command_asks_the_cli_for_json() {
        let command = reconcile_command(
            std::path::Path::new("igris"),
            std::path::Path::new("r.toml"),
            std::path::Path::new("st"),
        );
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "setup",
                "--reconcile",
                "--json",
                "--path",
                "r.toml",
                "--state",
                "st"
            ]
        );
    }

    struct Server {
        address: SocketAddr,
        handle: Option<thread::JoinHandle<Result<(), String>>>,
    }

    impl Server {
        fn start() -> Self {
            let (listener, address) = bind(0).expect("bind");
            let missing = std::env::temp_dir().join("igris-daemon-test-missing");
            let config = Config {
                registry_path: missing.join("registry.toml"),
                state_dir: missing.join("state"),
                policies_dir: missing.join("policies"),
                token: TOKEN.to_owned(),
                doctor: None,
                reindex_on_start: false,
                peers: None,
                executors: vec![],
                keystore: std::sync::Arc::new(igris::adapters::keystore::Os::for_registry(
                    &missing.join("registry.toml"),
                )),
            };
            let handle = thread::spawn(move || serve(listener, config));
            Server {
                address,
                handle: Some(handle),
            }
        }

        /// Sends a raw request; returns the status code and body.
        fn request(
            &self,
            method: &str,
            path: &str,
            host: Option<&str>,
            token: Option<&str>,
        ) -> (u16, String) {
            let mut stream = TcpStream::connect(self.address).expect("connect");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("timeout");
            let host = host
                .map(str::to_owned)
                .unwrap_or_else(|| self.address.to_string());
            let mut request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Length: 0\r\n"
            );
            if let Some(token) = token {
                request.push_str(&format!("Authorization: Bearer {token}\r\n"));
            }
            request.push_str("\r\n");
            stream.write_all(request.as_bytes()).expect("write");
            let mut response = String::new();
            stream.read_to_string(&mut response).expect("read");
            let status = response
                .split_whitespace()
                .nth(1)
                .and_then(|code| code.parse().ok())
                .unwrap_or(0);
            let body = response
                .split_once("\r\n\r\n")
                .map(|(_, body)| body.to_owned())
                .unwrap_or_default();
            (status, body)
        }

        fn stop(mut self) -> Result<(), String> {
            let (status, _) = self.request("POST", "/v1/shutdown", None, Some(TOKEN));
            assert_eq!(status, 200);
            self.handle.take().expect("handle").join().expect("join")
        }
    }

    #[test]
    fn health_needs_no_token_and_reports_the_version() {
        let server = Server::start();
        let (status, body) = server.request("GET", "/v1/health", None, None);
        assert_eq!(status, 200, "{body}");
        let value: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!(value["status"], "ok");
        assert_eq!(value["api"], "v1");
        assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
        server.stop().expect("clean stop");
    }

    #[test]
    fn other_endpoints_need_the_token() {
        let server = Server::start();
        assert_eq!(server.request("POST", "/v1/shutdown", None, None).0, 401);
        assert_eq!(
            server
                .request("POST", "/v1/shutdown", None, Some("wrong"))
                .0,
            401
        );
        server.stop().expect("clean stop");
    }

    #[test]
    fn a_foreign_host_is_refused_even_with_the_token() {
        let server = Server::start();
        assert_eq!(
            server
                .request("GET", "/v1/health", Some("evil.example:80"), None)
                .0,
            403
        );
        assert_eq!(
            server
                .request("POST", "/v1/shutdown", Some("evil.example"), Some(TOKEN))
                .0,
            403
        );
        let localhost = format!("localhost:{}", server.address.port());
        assert_eq!(
            server
                .request("GET", "/v1/health", Some(&localhost), None)
                .0,
            200
        );
        server.stop().expect("clean stop");
    }

    #[test]
    fn unknown_paths_are_not_found_as_json() {
        let server = Server::start();
        let (status, body) = server.request("GET", "/v1/nothing", None, Some(TOKEN));
        assert_eq!(status, 404);
        assert!(body.contains("error"), "{body}");
        server.stop().expect("clean stop");
    }

    #[test]
    fn the_server_binds_loopback_only() {
        let (_, address) = bind(0).expect("bind");
        assert!(address.ip().is_loopback());
    }
}
