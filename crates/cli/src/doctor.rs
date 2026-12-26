use harness::doctor::{self, Severity};
use igris::application::{harness_health, registry};

use super::{autostart, harnesses, locations, option_value, setup};
use ::daemon::lifecycle::{self, Status};
use ::daemon::runtime::Paths;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Reports generated harness configuration that no longer matches the
/// context policies. Exits with status 1 when a problem is found.
/// With `--json`, prints the report the daemon serves at `/v1/doctor`.
pub(super) fn run(args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--json") {
        let report = report(args)?;
        println!("{report}");
        return match report["problems"].as_u64() {
            Some(0) => Ok(()),
            _ => Err(format!("{} problem(s) found", report["problems"])),
        };
    }
    let (registry_path, findings) = findings(args)?;
    println!("registry: {}", registry_path.display());
    let mut current = None;
    for finding in &findings {
        if current != Some(&finding.project) {
            if finding.project == autostart::TARGET {
                println!("daemon");
            } else if finding.project == INSTALL {
                println!("install");
            } else if finding.project == HARNESSES {
                println!("harnesses");
            } else if finding.project == SECRETS {
                println!("secrets");
            } else if finding.project == BACKGROUND {
                println!("found in the background");
            } else if finding.project == super::skill_install::DOCTOR_GROUP {
                println!("skills");
            } else if harnesses::find(&finding.project).is_some() {
                println!("setup {}", finding.project);
            } else {
                println!("project {}", finding.project);
            }
            current = Some(&finding.project);
        }
        let label = match finding.severity {
            Severity::Gap => "not enforced",
            severity => label(severity),
        };
        let style = super::style::current();
        let mark = style.mark(
            match finding.severity {
                Severity::Problem => super::style::Mark::Fail,
                Severity::Ok => super::style::Mark::Done,
                _ => super::style::Mark::Wait,
            },
            super::style::terminal(),
        );
        match finding.harness {
            Some(harness) => println!("  {mark}[{harness}] {label}: {}", finding.message),
            None => println!("  {mark}{label}: {}", finding.message),
        }
    }
    let problems = findings
        .iter()
        .filter(|finding| finding.severity == Severity::Problem)
        .count();
    if problems > 0 {
        return Err(format!("{problems} problem(s) found"));
    }
    let style = super::style::current();
    println!(
        "{}no problems found",
        style.mark(super::style::Mark::Done, super::style::terminal())
    );
    Ok(())
}

fn findings(args: &[String]) -> Result<(PathBuf, Vec<doctor::Finding>), String> {
    let places = locations(args)?;
    let (registry_path, state_dir) = (places.registry, places.state);
    let registry = registry::load(&registry_path)?;
    let mut findings = doctor::check(
        &harnesses::adapters(),
        &registry,
        &places.policies,
        &state_dir,
    );
    findings.extend(setup_findings(args, &state_dir)?);
    // With `--home`, harness CLIs are not run (see `setup_findings`).
    if option_value(args, "--home").is_none() {
        findings.extend(launch_findings());
    }
    findings.extend(record_findings(&harness_health::load(
        &harness_health::beside(&registry_path),
    )));
    findings.extend(daemon_findings(args, &registry_path, &state_dir)?);
    findings.extend(background_findings(&igris::application::problems::load(
        &state_dir,
    )));
    findings.extend(super::skill_install::findings(args)?);
    findings.push(install_finding());
    findings.extend(update_finding(&state_dir, env!("CARGO_PKG_VERSION")));
    if let Some(root) = registry.space_root() {
        let os = igris::adapters::keystore::Os::for_registry(&registry_path);
        findings.extend(secret_findings(
            &igris::application::secrets::list(root, &state_dir, &os).unwrap_or_default(),
        ));
    }
    Ok((registry_path, findings))
}

/// What is installed: the channel updates follow and what a rollback
/// goes back to (spec 0015 E1).
fn install_finding() -> doctor::Finding {
    let exe = std::env::current_exe().unwrap_or_default();
    let (severity, message) = match ::update::install::load(&::update::install::path(&exe)) {
        Ok(install) => (
            Severity::Ok,
            super::update::status_text(&install).replace('\n', "; "),
        ),
        Err(problem) => (Severity::Problem, problem),
    };
    doctor::Finding {
        severity,
        project: INSTALL.to_owned(),
        harness: None,
        message,
    }
}

/// The doctor group of what the daemon found in the background (spec
/// 0025 R3).
const BACKGROUND: &str = "background";

/// The daemon's problems: the workspace's stop the sync, so they are
/// problems; a harness to connect or lines to paste are notices.
fn background_findings(found: &[igris::application::problems::Problem]) -> Vec<doctor::Finding> {
    found
        .iter()
        .map(|problem| doctor::Finding {
            severity: if problem.id.starts_with("workspace:") {
                Severity::Problem
            } else {
                Severity::Notice
            },
            project: BACKGROUND.to_owned(),
            harness: None,
            message: problem.line(),
        })
        .collect()
}

/// A newer release the daemon's daily check found (spec 0025 R4): the
/// doctor only reads what the check kept, it never asks the network.
fn update_finding(state_dir: &Path, current: &str) -> Option<doctor::Finding> {
    let latest = super::update::checked_latest(state_dir)?;
    ::update::is_newer(&latest, current).then(|| doctor::Finding {
        severity: Severity::Notice,
        project: INSTALL.to_owned(),
        harness: None,
        message: format!("igris {latest} is available (installed: {current}): `igris update`"),
    })
}

/// The doctor group of secrets described in the workspace.
const SECRETS: &str = "secrets";

/// Secrets the workspace describes whose value this machine lacks.
fn secret_findings(listed: &[igris::application::secrets::Listed]) -> Vec<doctor::Finding> {
    listed
        .iter()
        .filter(|secret| secret.state == igris::application::secrets::State::Missing)
        .map(|secret| doctor::Finding {
            severity: Severity::Notice,
            project: SECRETS.to_owned(),
            harness: None,
            message: format!(
                "secret {} (scope {}) has no value on this machine: `igris secret set {}`",
                secret.id, secret.scope, secret.id
            ),
        })
        .collect()
}

/// The doctor group of the install state.
const INSTALL: &str = "install";

fn label(severity: Severity) -> &'static str {
    match severity {
        Severity::Problem => "problem",
        Severity::Gap => "gap",
        Severity::Notice => "notice",
        Severity::Ok => "ok",
    }
}

/// The doctor report as JSON: `registry`, `problems`, and `findings` with
/// `severity` (problem, gap, notice, ok), `scope` (a project or a harness
/// setup), `harness`, and `message`.
pub(super) fn report(args: &[String]) -> Result<Value, String> {
    let (registry_path, findings) = findings(args)?;
    let problems = findings
        .iter()
        .filter(|finding| finding.severity == Severity::Problem)
        .count();
    let findings: Vec<Value> = findings
        .iter()
        .map(|finding| {
            json!({
                "severity": label(finding.severity),
                "scope": finding.project,
                "harness": finding.harness,
                "message": finding.message,
            })
        })
        .collect();
    Ok(json!({
        "registry": registry_path.display().to_string(),
        "problems": problems,
        "findings": findings,
    }))
}

/// Whether the daemon runs the CLI's version, and whether its start at
/// logon, once set up, still holds.
fn daemon_findings(
    args: &[String],
    registry_path: &Path,
    state_dir: &Path,
) -> Result<Vec<doctor::Finding>, String> {
    let finding = |severity, message: String| doctor::Finding {
        severity,
        project: autostart::TARGET.to_owned(),
        harness: None,
        message,
    };
    let version = env!("CARGO_PKG_VERSION");
    let paths = Paths::for_registry(registry_path)?;
    let mut findings = vec![match lifecycle::status(&paths)? {
        Status::Running(info) if info.version == version => finding(
            Severity::Ok,
            format!("running {version} (pid {}, port {})", info.pid, info.port),
        ),
        Status::Running(info) => finding(
            Severity::Problem,
            format!(
                "running {} while the CLI is {version}; restart it with `igris daemon stop` then `igris daemon start`",
                info.version
            ),
        ),
        Status::Stale(info) => finding(
            Severity::Notice,
            format!(
                "not running (pid {} left its runtime file); `igris daemon start` starts it",
                info.pid
            ),
        ),
        Status::NotRunning => finding(
            Severity::Notice,
            "not running; `igris daemon start` starts it".to_owned(),
        ),
    }];
    if state_dir.join("setup").join(autostart::TARGET).exists() {
        let home = option_value(args, "--home").map(PathBuf::from);
        let exe = executable(args)?;
        let daemon_setup = setup::daemon_setup(&exe, registry_path, home.as_deref())?;
        let run = setup::cli_runner();
        let runner: Option<harness::setup::Runner<'_>> =
            if home.is_none() { Some(&run) } else { None };
        findings.extend(doctor::check_setup(&daemon_setup, state_dir, runner));
    }
    Ok(findings)
}

fn executable(args: &[String]) -> Result<String, String> {
    let exe = match option_value(args, "--exe") {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe()
            .map_err(|error| format!("cannot find the igris executable: {error}"))?,
    };
    Ok(exe.display().to_string().replace('\\', "/"))
}

/// Setup checks for each harness found, or set up by Igris before. With
/// `--home`, harness CLIs are not run: they read the real configuration.
fn setup_findings(args: &[String], state_dir: &Path) -> Result<Vec<doctor::Finding>, String> {
    let home = option_value(args, "--home").map(PathBuf::from);
    let exe = executable(args)?;
    let run = setup::cli_runner();
    let servers = super::mcp_install::user_servers(args)?;
    let mut findings = Vec::new();
    for known in harnesses::ALL.iter() {
        let harness = known.name;
        let dir = known.config_dir(home.as_deref(), &|name| std::env::var(name).ok())?;
        if !dir.exists() && !state_dir.join("setup").join(harness).exists() {
            continue;
        }
        let mut harness_setup = (known.setup)(&exe, &dir);
        if let Some(format) = &known.mcp {
            harness::mcp::extend_setup(&mut harness_setup, format, &dir, &exe, &servers, state_dir);
        }
        let runner: Option<harness::setup::Runner<'_>> =
            if home.is_none() { Some(&run) } else { None };
        findings.extend(doctor::check_setup(&harness_setup, state_dir, runner));
    }
    Ok(findings)
}

/// The doctor group of harness launch checks and recorded failures.
const HARNESSES: &str = "harnesses";

/// Each harness command found on PATH, started with `--version` at the
/// same time as the others, so the whole check stays within one limit.
fn launch_findings() -> Vec<doctor::Finding> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned());
    let found: Vec<(&'static str, String, PathBuf)> = harnesses::ALL
        .iter()
        .filter_map(|known| {
            let program = (known.executor?)().program;
            let executable = igris::adapters::program::find_in(&program, &path, &extensions)?;
            Some((known.name, program, executable))
        })
        .collect();
    std::thread::scope(|scope| {
        let checks: Vec<_> = found
            .iter()
            .map(|(name, program, executable)| {
                let check = scope.spawn(move || version_check(executable, VERSION_LIMIT));
                (*name, program, check)
            })
            .collect();
        checks
            .into_iter()
            .map(|(name, program, check)| {
                let outcome = check
                    .join()
                    .unwrap_or_else(|_| Err("the check stopped".to_owned()));
                let (severity, message) = match outcome {
                    Ok(version) => (Severity::Ok, format!("`{program} --version`: {version}")),
                    Err(problem) => (
                        Severity::Problem,
                        format!("`{program} --version` {problem}"),
                    ),
                };
                doctor::Finding {
                    severity,
                    project: HARNESSES.to_owned(),
                    harness: Some(name),
                    message,
                }
            })
            .collect()
    })
}

/// This machine's recorded failures of its last runs: a problem when it
/// keeps the harness (or profile) out of `--node auto`, a notice for a
/// quota; an ordinary failed run says nothing about the harness.
fn record_findings(records: &[harness_health::Record]) -> Vec<doctor::Finding> {
    records
        .iter()
        .filter(|record| record.failure != igris::domain::harness_health::Failure::Other)
        .map(|record| {
            let mut message = harness_health::line(record);
            let severity = if record.failure.blocks() {
                message.push_str(&format!(
                    "; `--node auto` skips it until a run succeeds or `igris fleet --clear {}`",
                    record.harness
                ));
                Severity::Problem
            } else {
                Severity::Notice
            };
            doctor::Finding {
                severity,
                project: HARNESSES.to_owned(),
                harness: None,
                message,
            }
        })
        .collect()
}

/// The time a harness gets to print its version.
const VERSION_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Runs `<executable> --version` (spec 0026 F2): the first line it prints,
/// or why it did not start. Nothing of Igris is passed to it: no secret,
/// no prompt, no configuration.
fn version_check(executable: &Path, limit: std::time::Duration) -> Result<String, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut command = Command::new(executable);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    ::daemon::tasks::tree::prepare(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| format!("does not start: {error}"))?;
    let group = ::daemon::tasks::tree::contain(&child);
    let pipe = |source: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = source.take(64 * 1024).read_to_end(&mut text);
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let stdout = child.stdout.take().map(|out| pipe(Box::new(out)));
    let stderr = child.stderr.take().map(|err| pipe(Box::new(err)));
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= deadline => {
                if let Ok(group) = &group {
                    group.terminate();
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer within {} s", limit.as_secs()));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(error) => return Err(format!("cannot wait for it: {error}")),
        }
    };
    let read = |reader: Option<std::thread::JoinHandle<String>>| {
        reader
            .and_then(|reader| reader.join().ok())
            .unwrap_or_default()
    };
    let (stdout, stderr) = (read(stdout), read(stderr));
    let lines = |text: &str| -> Vec<String> {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| line.chars().take(200).collect())
            .collect()
    };
    if status.success() {
        return Ok(lines(&stdout).into_iter().next().unwrap_or_default());
    }
    // The line that names the error: a traceback starts with a header and
    // ends with it.
    let output = [lines(&stderr), lines(&stdout)].concat();
    let line = output
        .iter()
        .find(|line| {
            let lower = line.to_lowercase();
            lower.contains("error") && !lower.starts_with("traceback")
        })
        .or(output.last())
        .cloned()
        .unwrap_or_default();
    let code = status
        .code()
        .map_or("a signal".to_owned(), |code| format!("exit code {code}"));
    Err(if line.is_empty() {
        format!("failed ({code})")
    } else {
        format!("failed ({code}): {line}")
    })
}

/// The bounded headless diagnosis: executable presence only (never a
/// harness configuration or credential), and missing workspace checkouts.
pub(super) fn headless_report(registry_path: &Path) -> Result<(), String> {
    let registry = registry::load(registry_path)?;
    println!("\nHeadless doctor");
    println!("Harness commands (started with `--version`; no login is read or tested):");
    let launched = launch_findings();
    for known in &harnesses::ALL {
        match launched
            .iter()
            .find(|finding| finding.harness == Some(known.name))
        {
            Some(finding) => println!("  {}: {}", known.name, finding.message),
            None => println!("  {}: command missing", known.name),
        }
    }
    let recorded = record_findings(&harness_health::load(&harness_health::beside(
        registry_path,
    )));
    if !recorded.is_empty() {
        println!("Last runs:");
        for finding in recorded {
            println!("  {}", finding.message);
        }
    }

    if let Some(workspace) = &registry.workspace {
        let root = PathBuf::from(&workspace.path);
        let is_workspace_dir = std::fs::symlink_metadata(&root)
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
        if !is_workspace_dir {
            println!(
                "Project checkouts: workspace is not available at {}",
                root.display()
            );
        } else {
            let checkouts: std::collections::BTreeSet<&str> = registry
                .checkouts
                .iter()
                .map(|checkout| checkout.project.as_str())
                .collect();
            let projects = igris::application::space::entries(&root)?;
            let absent: Vec<String> = projects
                .into_iter()
                .filter(|entry| entry.file_type == igris::domain::space::FileType::Project)
                .filter_map(|entry| entry.id)
                .filter(|id| !checkouts.contains(id.as_str()))
                .collect();
            if absent.is_empty() {
                println!("Project checkouts: none missing");
            } else {
                println!("Missing project checkouts:");
                for id in absent {
                    println!(
                        "  {id}: run `igris project clone {id} --path {}`",
                        registry_path.display()
                    );
                }
            }
        }
    } else {
        println!("Project checkouts: no workspace is attached to this registry");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A stand-in harness command in its own folder.
    fn stand_in(name: &str, windows: &str, unix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("igris-doctor-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        if cfg!(windows) {
            let path = dir.join(format!("{name}.cmd"));
            std::fs::write(&path, format!("@echo off\r\n{windows}\r\n")).expect("write");
            path
        } else {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{unix}\n")).expect("write");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                    .expect("chmod");
            }
            path
        }
    }

    #[test]
    fn a_version_command_that_crashes_is_reported_with_its_first_error_line() {
        let fine = stand_in("fine", "echo fake 1.2.3", "echo fake 1.2.3");
        assert_eq!(
            version_check(&fine, Duration::from_secs(10)),
            Ok("fake 1.2.3".to_owned())
        );
        let broken = stand_in(
            "broken",
            "echo Traceback (most recent call last): 1>&2\r\necho ModuleNotFoundError: No module named 'yaml' 1>&2\r\nexit /b 1",
            "echo 'Traceback (most recent call last):' >&2\necho \"ModuleNotFoundError: No module named 'yaml'\" >&2\nexit 1",
        );
        let problem = version_check(&broken, Duration::from_secs(10)).expect_err("crash");
        assert!(problem.contains("exit code 1"), "{problem}");
        assert!(
            problem.contains("ModuleNotFoundError: No module named 'yaml'"),
            "the line that names the error, not the traceback header: {problem}"
        );
    }

    #[test]
    fn a_newer_release_kept_by_the_daily_check_is_a_notice() {
        let state =
            std::env::temp_dir().join(format!("igris-doctor-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        assert!(update_finding(&state, "0.2.0").is_none(), "never checked");
        super::super::update::keep_checked(&state, "0.3.0", 1).expect("keep");
        let finding = update_finding(&state, "0.2.0").expect("newer");
        assert_eq!(finding.severity, Severity::Notice);
        assert_eq!(
            finding.message,
            "igris 0.3.0 is available (installed: 0.2.0): `igris update`"
        );
        assert!(update_finding(&state, "0.3.0").is_none(), "up to date");
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn a_described_secret_without_a_value_here_is_a_notice() {
        use igris::application::secrets::{Listed, State};
        let secret = |id: &str, state| Listed {
            id: id.to_owned(),
            scope: "project:app".to_owned(),
            env: None,
            description: None,
            path: format!("secrets/{id}.toml"),
            state,
            kind: None,
            fingerprint: None,
        };
        let findings = secret_findings(&[
            secret("token", State::Missing),
            secret("key", State::Present),
        ]);
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].message,
            "secret token (scope project:app) has no value on this machine: `igris secret set token`"
        );
    }

    #[test]
    fn what_the_daemon_found_in_the_background_is_its_own_group() {
        use igris::application::problems::Problem;
        let mut conflict = Problem::new("workspace:round", "a conflict", "run `igris space sync`");
        conflict.at = "t".to_owned();
        let connect = Problem::new(
            "setup:connect:opencode",
            "opencode is not connected",
            "igris setup",
        );
        let findings = background_findings(&[conflict, connect]);
        let seen: Vec<(Severity, &str)> = findings
            .iter()
            .map(|finding| (finding.severity, finding.message.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    Severity::Problem,
                    "a conflict; run `igris space sync` (since t)"
                ),
                (Severity::Notice, "opencode is not connected; igris setup"),
            ]
        );
        assert!(findings.iter().all(|finding| finding.project == BACKGROUND));
    }

    #[test]
    fn a_recorded_failure_is_a_problem_when_it_keeps_the_harness_out() {
        use igris::application::harness_health::Record;
        use igris::domain::harness_health::Failure;
        let record = |failure| Record {
            harness: "claude-code".to_owned(),
            model: None,
            failure,
            at: "2026-12-25T21:45:00Z".to_owned(),
            message: "Failed to authenticate".to_owned(),
            hint: "sign in again: `claude auth login`".to_owned(),
        };
        let findings = record_findings(&[
            record(Failure::Auth),
            record(Failure::Quota),
            record(Failure::Other),
        ]);
        let seen: Vec<(Severity, &str)> = findings
            .iter()
            .map(|finding| (finding.severity, finding.message.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    Severity::Problem,
                    "claude-code: last run failed, login missing or expired (2026-12-25T21:45:00Z): Failed to authenticate; sign in again: `claude auth login`; `--node auto` skips it until a run succeeds or `igris fleet --clear claude-code`"
                ),
                (
                    Severity::Notice,
                    "claude-code: last run failed, quota or rate limit reached (2026-12-25T21:45:00Z): Failed to authenticate; sign in again: `claude auth login`"
                ),
            ]
        );
        assert!(findings.iter().all(|finding| finding.project == HARNESSES));
    }

    #[test]
    fn a_version_command_that_hangs_is_ended_at_its_limit() {
        let slow = stand_in("slow", "ping -n 8 127.0.0.1 >nul", "sleep 8");
        let started = std::time::Instant::now();
        let problem = version_check(&slow, Duration::from_secs(1)).expect_err("hang");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(problem.contains("no answer within 1 s"), "{problem}");
    }
}
