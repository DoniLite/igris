use igris_core::application::registry;
use igris_integration_shared::doctor::{self, Severity};

use super::policy::{ADAPTERS, locations};
use super::{autostart, option_value, setup};
use igris_daemon::lifecycle::{self, Status};
use igris_daemon::runtime::Paths;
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
            } else if setup::HARNESSES.contains(&finding.project.as_str()) {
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
        match finding.harness {
            Some(harness) => println!("  [{harness}] {label}: {}", finding.message),
            None => println!("  {label}: {}", finding.message),
        }
    }
    let problems = findings
        .iter()
        .filter(|finding| finding.severity == Severity::Problem)
        .count();
    if problems > 0 {
        return Err(format!("{problems} problem(s) found"));
    }
    println!("no problems found");
    Ok(())
}

fn findings(args: &[String]) -> Result<(PathBuf, Vec<doctor::Finding>), String> {
    let (registry_path, policies_dir, state_dir) = locations(args)?;
    let registry = registry::load(&registry_path)?;
    let mut findings = doctor::check(&ADAPTERS, &registry, &policies_dir, &state_dir);
    findings.extend(setup_findings(args, &state_dir)?);
    findings.extend(daemon_findings(args, &registry_path, &state_dir)?);
    Ok((registry_path, findings))
}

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
        let runner: Option<igris_integration_shared::setup::Runner<'_>> =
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
    let mut findings = Vec::new();
    for harness in setup::HARNESSES {
        let dir = setup::harness_dir(harness, home.as_deref(), &|name| std::env::var(name).ok())?;
        if !dir.exists() && !state_dir.join("setup").join(harness).exists() {
            continue;
        }
        let harness_setup = setup::harness_setup(harness, &exe, &dir);
        let runner: Option<igris_integration_shared::setup::Runner<'_>> =
            if home.is_none() { Some(&run) } else { None };
        findings.extend(doctor::check_setup(&harness_setup, state_dir, runner));
    }
    Ok(findings)
}
