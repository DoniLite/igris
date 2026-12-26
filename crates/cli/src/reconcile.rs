//! `igris setup --reconcile [--json]` (spec 0025 R2): what the daemon runs
//! after the workspace commit changes, and once at start. It keeps in step
//! only what the person already set up: the entries Igris owns in the
//! harnesses already connected (the MCP servers of the workspace, its
//! hooks and MCP entry when the Igris program moved) and the MCP servers
//! in the project files of registered checkouts. A harness installed
//! since, or lines Igris cannot write (Hermes), become problems with
//! their fix; connecting a harness stays `igris setup`.

use harness::setup::{self, RegistrationAction};
use igris::application::problems::Problem;
use std::env;
use std::path::{Path, PathBuf};

use super::{harnesses, locations, option_value};

/// What a reconcile changed, and what it could not do.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    pub changed: Vec<String>,
    pub problems: Vec<Problem>,
}

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let outcome = reconcile(args)?;
    if args.iter().any(|arg| arg == "--json") {
        println!(
            "{}",
            serde_json::json!({"changed": outcome.changed, "problems": outcome.problems})
        );
        return Ok(());
    }
    if outcome.changed.is_empty() {
        println!("the connected harnesses are up to date");
    }
    for line in &outcome.changed {
        println!("changed: {line}");
    }
    for problem in &outcome.problems {
        println!("problem: {}; {}", problem.message, problem.fix);
    }
    Ok(())
}

pub(super) fn reconcile(args: &[String]) -> Result<Outcome, String> {
    let places = locations(args)?;
    let state = places.state;
    let exe = match option_value(args, "--exe") {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()
            .map_err(|error| format!("cannot find the igris executable: {error}"))?,
    };
    let exe = exe.display().to_string().replace('\\', "/");
    let home = option_value(args, "--home").map(PathBuf::from);
    let servers = super::mcp_install::user_servers(args)?;
    let mut outcome = Outcome::default();
    for known in harnesses::ALL.iter() {
        let dir = known.config_dir(home.as_deref(), &|name| env::var(name).ok())?;
        if !connected(&state, known.name) {
            if dir.exists() {
                outcome.problems.push(Problem::new(
                    format!("setup:connect:{}", known.name),
                    format!("{} is installed but not connected to Igris", known.name),
                    format!(
                        "connect it with `igris setup --harness {} --apply`",
                        known.name
                    ),
                ));
            }
            continue;
        }
        let mut harness_setup = (known.setup)(&exe, &dir);
        if let Some(format) = &known.mcp {
            harness::mcp::extend_setup(&mut harness_setup, format, &dir, &exe, &servers, &state);
        }
        for file in setup::prepare(&harness_setup, &state, false)? {
            let plan = &file.plan;
            if !plan.changes_nothing() {
                outcome.changed.push(format!(
                    "{}: {} ({} added, {} removed)",
                    known.name,
                    file.path.display().to_string().replace('\\', "/"),
                    plan.added.len(),
                    plan.removed.len()
                ));
            }
            setup::write(&file)?;
        }
        // Registrations run the harness's own CLI, which writes the real
        // configuration whatever `--home` says: not with `--home`.
        if home.is_none() && !harness_setup.registrations.is_empty() {
            let run = super::setup::cli_runner();
            for item in setup::prepare_registrations(&harness_setup, &state, false, &run)? {
                if matches!(
                    item.action,
                    RegistrationAction::Add | RegistrationAction::Replace
                ) {
                    setup::write_registration(&item, &run)?;
                    outcome.changed.push(format!(
                        "{}: {} registered again",
                        known.name, item.registration.name
                    ));
                }
            }
        }
        if let Some(problem) = manual_problem(&state, known.name, &harness_setup.manual) {
            outcome.problems.push(problem);
        }
    }
    outcome
        .changed
        .extend(super::mcp_install::reconcile_projects(args, &exe)?);
    outcome
        .changed
        .extend(super::skill_install::reconcile(args)?);
    Ok(outcome)
}

/// A harness setup has written to before (its state folder exists).
fn connected(state: &Path, harness: &str) -> bool {
    state.join("setup").join(harness).is_dir()
}

/// Where setup records the steps it printed for the person.
pub(super) fn manual_record(state: &Path, harness: &str) -> PathBuf {
    state.join("setup").join(harness).join("manual.txt")
}

/// Steps a harness needs by hand that changed since setup last showed
/// them, such as new MCP servers for Hermes's `config.yaml`.
fn manual_problem(state: &Path, harness: &str, manual: &[String]) -> Option<Problem> {
    if manual.is_empty() {
        return None;
    }
    let wanted = manual.join("\n\n");
    let seen = std::fs::read_to_string(manual_record(state, harness)).unwrap_or_default();
    (seen != wanted).then(|| {
        Problem::new(
            format!("setup:manual:{harness}"),
            format!(
                "{harness} needs lines Igris does not write itself: {}",
                wanted.replace('\n', " / ")
            ),
            format!(
                "add them, then run `igris setup --harness {harness} --apply` to mark them done"
            ),
        )
    })
}

#[cfg(test)]
mod tests;
