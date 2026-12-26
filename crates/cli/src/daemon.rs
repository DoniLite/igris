//! `igris daemon run|start|stop|status|log`.

use ::daemon::lifecycle::{self, Status};
use ::daemon::runtime::Paths;
use igris::adapters::clock;
use igris::application::registry;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::option_value;

pub(super) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let places = super::locations(args)?;
    let registry_path = &places.registry;
    let paths = Paths::for_registry(registry_path)?;
    match command {
        "run" => {
            let port = match option_value(args, "--port") {
                Some(port) => port.parse().map_err(|_| format!("invalid port `{port}`"))?,
                None => registry::load_if_exists(registry_path)?
                    .map(|registry| registry.daemon_port())
                    .unwrap_or(0),
            };
            let doctor_args = args.to_vec();
            let doctor_state = places.state.clone();
            let doctor: ::daemon::server::Doctor = std::sync::Arc::new(move || {
                super::update::check_daily(&doctor_state);
                super::doctor::report(&doctor_args)
            });
            let executors = super::harnesses::ALL
                .iter()
                .filter_map(|harness| harness.executor.map(|executor| executor()))
                .collect();
            lifecycle::run(
                registry_path,
                &places.state,
                &places.policies,
                port,
                &clock::now(),
                Some(doctor),
                executors,
            )
        }
        "start" => {
            let exe = std::env::current_exe()
                .map_err(|error| format!("cannot find the igris executable: {error}"))?;
            start(&exe, &paths, &places)
        }
        "stop" => {
            if lifecycle::stop(&paths)? {
                println!("daemon stopped");
            } else {
                println!("no daemon was running");
            }
            Ok(())
        }
        "status" => {
            match lifecycle::status(&paths)? {
                Status::Running(info) => println!(
                    "running: pid {}, http://127.0.0.1:{}, version {}, since {}",
                    info.pid, info.port, info.version, info.started
                ),
                Status::Stale(info) => {
                    println!("not running (stale runtime file from pid {})", info.pid)
                }
                Status::NotRunning => println!("not running"),
            }
            for line in problem_lines(&places.state) {
                println!("{line}");
            }
            Ok(())
        }
        "log" => {
            let lines = match option_value(args, "--lines") {
                Some(count) => count
                    .parse()
                    .map_err(|_| format!("invalid line count `{count}`"))?,
                None => LOG_LINES,
            };
            for line in log_tail(&places.state, lines) {
                println!("{line}");
            }
            Ok(())
        }
        _ => Err(format!(
            "unknown daemon command `{command}`; use run, start, stop, status, or log"
        )),
    }
}

/// Starts `exe daemon run` detached from this terminal and waits until it
/// answers.
pub(super) fn start(
    exe: &std::path::Path,
    paths: &Paths,
    places: &super::Locations,
) -> Result<(), String> {
    println!("{}", launch(exe, paths, places)?);
    Ok(())
}

/// Starts the daemon detached, unless it runs already; answers what it
/// did, printing nothing (the MCP server's output is its protocol).
pub(super) fn launch(
    exe: &std::path::Path,
    paths: &Paths,
    places: &super::Locations,
) -> Result<String, String> {
    if let Status::Running(info) = lifecycle::status(paths)? {
        return Ok(format!(
            "already running: pid {}, http://127.0.0.1:{}",
            info.pid, info.port
        ));
    }
    let mut command = Command::new(exe);
    command
        .args(start_args(places))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut command);
    spawn_detached(&mut command).map_err(|error| format!("cannot start the daemon: {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Status::Running(info) = lifecycle::status(paths)? {
            return Ok(format!(
                "started: pid {}, http://127.0.0.1:{}",
                info.pid, info.port
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("the daemon did not answer within 10 seconds; run `igris daemon run` to see why".to_owned())
}

/// The arguments `daemon start` passes to the detached `daemon run`.
fn start_args(places: &super::Locations) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = ["daemon", "run", "--path"]
        .into_iter()
        .map(std::ffi::OsString::from)
        .collect();
    args.push(places.registry.clone().into_os_string());
    args.push("--state".into());
    args.push(places.state.clone().into_os_string());
    args.push("--policies".into());
    args.push(places.policies.clone().into_os_string());
    args
}

#[cfg(windows)]
pub(super) fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    // A hidden console rather than none: harness CLIs the daemon runs (for
    // doctor) inherit it instead of opening windows of their own.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
}

/// Spawns `command` so it keeps none of this process's standard handles.
/// On Windows a child inherits every inheritable handle, not only its own
/// standard streams: a caller reading our output through a pipe would wait
/// for the daemon to exit. The standard handles stop being inheritable
/// while the child starts.
#[cfg(windows)]
fn spawn_detached(command: &mut Command) -> std::io::Result<std::process::Child> {
    use windows_sys::Win32::Foundation::{
        GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
        SetHandleInformation,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    let mut cleared: Vec<HANDLE> = Vec::new();
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: plain Win32 calls on this process's own standard handles;
        // a null or invalid handle is skipped.
        unsafe {
            let handle = GetStdHandle(which);
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                continue;
            }
            let mut flags = 0u32;
            if GetHandleInformation(handle, &mut flags) != 0
                && flags & HANDLE_FLAG_INHERIT != 0
                && SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) != 0
            {
                cleared.push(handle);
            }
        }
    }
    let child = command.spawn();
    for handle in cleared {
        // SAFETY: restores the flag cleared above on the same handle.
        unsafe {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        }
    }
    child
}

#[cfg(not(windows))]
fn spawn_detached(command: &mut Command) -> std::io::Result<std::process::Child> {
    command.spawn()
}

#[cfg(unix)]
pub(super) fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(not(any(windows, unix)))]
pub(super) fn detach(_command: &mut Command) {}

/// The problems the daemon keeps, under a `problems:` heading; nothing
/// when there are none.
fn problem_lines(state: &std::path::Path) -> Vec<String> {
    let found = igris::application::problems::load(state);
    if found.is_empty() {
        return Vec::new();
    }
    std::iter::once("problems:".to_owned())
        .chain(
            found
                .iter()
                .map(|problem| format!("  - {}", problem.line())),
        )
        .collect()
}

/// The last `lines` lines of the activity log.
fn log_tail(state: &std::path::Path, lines: usize) -> Vec<String> {
    // The daemon keeps the log under 256 KB: reading it whole is bounded.
    let Ok(text) = std::fs::read_to_string(::daemon::activity_log(state)) else {
        return vec!["no activity yet".to_owned()];
    };
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|line| (*line).to_owned())
        .collect()
}

/// Lines `igris daemon log` prints without `--lines`.
const LOG_LINES: usize = 40;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_the_daemon_passes_state_and_policies() {
        let places = super::super::Locations {
            registry: std::path::PathBuf::from("C:/cfg/registry.toml"),
            state: std::path::PathBuf::from("C:/custom/state"),
            policies: std::path::PathBuf::from("C:/custom/policies"),
        };
        let args: Vec<String> = start_args(&places)
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "daemon",
                "run",
                "--path",
                "C:/cfg/registry.toml",
                "--state",
                "C:/custom/state",
                "--policies",
                "C:/custom/policies",
            ]
        );
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("igris-cli-daemon-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn status_lists_the_problems_on_record_with_their_fix() {
        use igris::application::problems::{self, Problem};
        let state = scratch("problems");
        assert!(problem_lines(&state).is_empty());
        problems::replace(
            &state,
            "workspace:",
            vec![Problem::new(
                "workspace:round",
                "a conflict",
                "run `igris space sync`",
            )],
            "2026-12-26T10:00:00Z",
        )
        .expect("problems");
        assert_eq!(
            problem_lines(&state),
            [
                "problems:",
                "  - a conflict; run `igris space sync` (since 2026-12-26T10:00:00Z)"
            ]
        );
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn the_log_prints_its_last_lines() {
        let state = scratch("log");
        assert_eq!(log_tail(&state, 3), ["no activity yet"]);
        let text: String = (1..=50).map(|n| format!("line {n}\n")).collect();
        std::fs::write(::daemon::activity_log(&state), text).expect("log");
        assert_eq!(log_tail(&state, 3), ["line 48", "line 49", "line 50"]);
        assert_eq!(log_tail(&state, 0).len(), 0);
        let _ = std::fs::remove_dir_all(&state);
    }
}
