//! `igris daemon run|start|stop|status`.

use ::daemon::lifecycle::{self, Status};
use ::daemon::runtime::Paths;
use igris::adapters::clock;
use igris::application::registry;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{option_value, parse_path};

pub(super) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let paths = Paths::for_registry(&registry_path)?;
    match command {
        "run" => {
            let port = match option_value(args, "--port") {
                Some(port) => port.parse().map_err(|_| format!("invalid port `{port}`"))?,
                None => registry::load_if_exists(&registry_path)?
                    .map(|registry| registry.daemon_port())
                    .unwrap_or(0),
            };
            let doctor_args = args.to_vec();
            let doctor: ::daemon::server::Doctor =
                std::sync::Arc::new(move || super::doctor::report(&doctor_args));
            let executors = super::harnesses::ALL
                .iter()
                .filter_map(|harness| harness.executor.map(|executor| executor()))
                .collect();
            lifecycle::run(&registry_path, port, &clock::now(), Some(doctor), executors)
        }
        "start" => {
            let exe = std::env::current_exe()
                .map_err(|error| format!("cannot find the igris executable: {error}"))?;
            start(&exe, &paths, &registry_path)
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
            Ok(())
        }
        _ => Err(format!(
            "unknown daemon command `{command}`; use run, start, stop, or status"
        )),
    }
}

/// Starts `exe daemon run` detached from this terminal and waits until it
/// answers.
pub(super) fn start(
    exe: &std::path::Path,
    paths: &Paths,
    registry_path: &std::path::Path,
) -> Result<(), String> {
    if let Status::Running(info) = lifecycle::status(paths)? {
        println!(
            "already running: pid {}, http://127.0.0.1:{}",
            info.pid, info.port
        );
        return Ok(());
    }
    let mut command = Command::new(exe);
    command
        .args(["daemon", "run", "--path"])
        .arg(registry_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut command);
    command
        .spawn()
        .map_err(|error| format!("cannot start the daemon: {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Status::Running(info) = lifecycle::status(paths)? {
            println!("started: pid {}, http://127.0.0.1:{}", info.pid, info.port);
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("the daemon did not answer within 10 seconds; run `igris daemon run` to see why".to_owned())
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    // A hidden console rather than none: harness CLIs the daemon runs (for
    // doctor) inherit it instead of opening windows of their own.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(not(any(windows, unix)))]
fn detach(_command: &mut Command) {}
