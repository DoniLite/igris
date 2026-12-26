//! `igris daemon start` run by a caller that reads its output through a
//! pipe (an agent, a script) must return: the detached daemon must not
//! keep that pipe open (spec 0026 F4).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const IGRIS: &str = env!("CARGO_BIN_EXE_igris");

fn igris(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(IGRIS);
    command
        .args(args)
        .arg("--path")
        .arg(dir.join("registry.toml"))
        .arg("--state")
        .arg(dir.join("state"))
        .env("IGRIS_NO_UPDATE_CHECK", "1");
    command
}

#[test]
fn daemon_start_through_a_pipe_returns() {
    let dir = std::env::temp_dir().join(format!("igris-daemon-start-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let init = Command::new(IGRIS)
        .args(["registry", "init", "--apply", "--path"])
        .arg(dir.join("registry.toml"))
        .output()
        .expect("registry init");
    assert!(init.status.success(), "{init:?}");

    let mut start = igris(&dir, &["daemon", "start", "--policies"])
        .arg(dir.join("policies"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("daemon start");
    let mut stdout = start.stdout.take().expect("stdout");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        let _ = sender.send(text);
    });
    let read = receiver.recv_timeout(Duration::from_secs(20));
    let _ = start.wait();
    let stop = igris(&dir, &["daemon", "stop"]).output();
    let _ = std::fs::remove_dir_all(&dir);
    let text = read.expect("the caller's read of `daemon start` never ended");
    assert!(text.contains("started"), "{text}");
    assert!(stop.is_ok_and(|output| output.status.success()));
}
