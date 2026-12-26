//! Scratch projects and fake harnesses for the task tests: scripts with
//! absolute paths, never a real harness CLI.

use super::{Entry, Request};
use igris::application::registry;
use igris::domain::registry::Registry;
use igris::domain::task::{Executor, Input, Output, Task};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub(crate) struct Scratch {
    pub(crate) dir: PathBuf,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A Git repository registered as project `app` of organization `acme`,
/// with owner settings for the `fake` executor.
pub(crate) fn scratch(name: &str, executors: &str) -> (Scratch, Registry) {
    let dir = std::env::temp_dir().join(format!("igris-tasks-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).expect("repo");
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .expect("git");
        assert!(output.status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "start",
    ]);
    let path = dir.join("registry.toml");
    fs::write(
        &path,
        format!(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"test\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"app\"\norganization = \"acme\"\nremote = \"r\"\nrevision = \"main\"\npath = '{}'\n{executors}",
            repo.display()
        ),
    )
    .expect("registry");
    let registry = registry::load(&path).expect("valid registry");
    (Scratch { dir }, registry)
}

/// A fake harness: a script with an absolute path, never a real CLI.
pub(crate) fn fake(dir: &Path, windows: &str, unix: &str, output: Output) -> Executor {
    let (name, body) = if cfg!(windows) {
        (
            "fake.cmd",
            format!("@echo off\r\n{}\r\n", windows.replace('\n', "\r\n")),
        )
    } else {
        ("fake.sh", format!("#!/bin/sh\n{unix}\n"))
    };
    let script = dir.join(name);
    fs::write(&script, body).expect("script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("mode");
    }
    Executor {
        harness: "fake".to_owned(),
        program: script.display().to_string(),
        args: vec![],
        input: Input::Stdin,
        output,
        aliases: Vec::new(),
        refused: Vec::new(),
        policy_args: None,
        model_flag: None,
    }
}

pub(crate) fn request(organization: Option<&str>) -> Request {
    Request {
        harness: "fake".to_owned(),
        project: "app".to_owned(),
        title: "Try it".to_owned(),
        instruction: "say hello".to_owned(),
        base: None,
        organization: organization.map(str::to_owned),
        created_by: None,
        protected: false,
        group: None,
        route: None,
        remote: None,
        model: None,
        context: None,
    }
}

pub(crate) fn wait(entry: &Entry, done: impl Fn(&Task) -> bool, seconds: u64) -> Task {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        let task = entry.task();
        if done(&task) {
            return task;
        }
        assert!(Instant::now() < deadline, "task stuck: {task:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
