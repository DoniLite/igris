use harness::doctor::{self, Severity};
use igris::application::registry;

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
    findings.extend(daemon_findings(args, &registry_path, &state_dir)?);
    findings.extend(super::skill_install::findings(args)?);
    findings.push(install_finding());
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

/// The bounded headless diagnosis: executable presence only (never a
/// harness configuration or credential), and missing workspace checkouts.
pub(super) fn headless_report(registry_path: &Path) -> Result<(), String> {
    let registry = registry::load(registry_path)?;
    println!("\nHeadless doctor");
    println!("Harness commands (presence only; login state is not inspected):");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned());
    let mut missing = 0;
    for known in &harnesses::ALL {
        let available = known.executor.is_some_and(|executor| {
            igris::adapters::program::find_in(&executor().program, &path, &extensions).is_some()
        });
        if available {
            println!("  {}: command found", known.name);
        } else {
            println!("  {}: command missing", known.name);
            missing += 1;
        }
    }
    if missing == 0 {
        println!("  all supported harness commands are present; no login was tested");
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
