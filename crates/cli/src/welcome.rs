//! `igris` alone in a terminal (spec 0021 U2): the banner, where this
//! machine stands, and the usual actions to choose from.

use crate::style::Style;
use std::process::ExitCode;

/// Where this machine stands, as far as cheap local checks tell.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct State {
    /// None when it could not be told.
    pub daemon: Option<bool>,
    pub running: usize,
    pub waiting: usize,
    /// Grants waiting for a person.
    pub pending: usize,
    /// Files changed in the workspace and not synced; None without one.
    pub unsynced: Option<usize>,
}

/// The actions the welcome offers, each the command it runs.
pub(crate) const ACTIONS: &[(&str, &[&str])] = &[
    ("Follow tasks and nodes", &["fleet"]),
    ("Start a task", &["task", "spawn"]),
    ("Add a skill", &["skill", "add"]),
    ("Add an MCP server", &["mcp", "add"]),
    ("Set up the harnesses", &["setup"]),
    ("Check this machine", &["doctor"]),
    ("Sync the workspace", &["space", "sync"]),
    ("Give Igris a secret", &["secret", "set"]),
    ("Help", &["help"]),
];

/// One line saying where this machine stands.
pub(crate) fn status_line(style: &Style, state: &State) -> String {
    let mut parts = Vec::new();
    match state.daemon {
        Some(true) => parts.push(format!("{} daemon running", style.good(style.done()))),
        Some(false) => parts.push(format!("{} daemon stopped", style.act(style.wait()))),
        None => {}
    }
    if state.running + state.waiting > 0 {
        parts.push(format!(
            "{} {} running, {} waiting",
            style.done(),
            state.running,
            state.waiting
        ));
    }
    match state.unsynced {
        Some(0) => parts.push(format!("{} workspace synced", style.good(style.done()))),
        Some(count) => parts.push(format!(
            "{} {count} workspace change{} to sync",
            style.act(style.wait()),
            if count == 1 { "" } else { "s" }
        )),
        None => parts.push(format!("{} no workspace yet", style.act(style.wait()))),
    }
    if state.pending > 0 {
        parts.push(format!(
            "{} {} grant{} waiting for you (igris node pending)",
            style.act(style.wait()),
            state.pending,
            if state.pending == 1 { "" } else { "s" }
        ));
    }
    parts.join("   ")
}

/// Reads the state from the default registry, never failing.
fn gather() -> State {
    let mut state = State::default();
    let Ok(registry_path) = crate::parse_path(&[]) else {
        return state;
    };
    if let Ok(paths) = ::daemon::runtime::Paths::for_registry(&registry_path) {
        let running = matches!(
            ::daemon::lifecycle::status(&paths),
            Ok(::daemon::lifecycle::Status::Running(_))
        );
        state.daemon = Some(running);
        if running && let Ok(value) = crate::task::send(&paths, "GET", "/v1/tasks", None) {
            for task in value["tasks"].as_array().into_iter().flatten() {
                match task["status"].as_str() {
                    Some("running" | "stopping") => state.running += 1,
                    Some("queued") => state.waiting += 1,
                    _ => {}
                }
            }
        }
    }
    state.pending = igris::application::pending_grants::list(&registry_path)
        .map(|list| list.len())
        .unwrap_or(0);
    state.unsynced = crate::space::root(&registry_path, &[]).ok().map(|root| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["status", "--porcelain"])
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).lines().count())
            .unwrap_or(0)
    });
    state
}

/// Shows the welcome and runs the action the person picks.
pub(crate) fn run() -> ExitCode {
    let style = crate::style::current();
    print!(
        "{}",
        crate::style::banner(&style, env!("CARGO_PKG_VERSION"))
    );
    println!("\n{}\n", status_line(&style, &gather()));
    let labels: Vec<String> = ACTIONS
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect();
    let chosen = match crate::prompt::select("What do you want to do?", labels) {
        Ok(chosen) => chosen,
        Err(error) => {
            eprintln!("igris: {error}");
            return ExitCode::from(130);
        }
    };
    let Some((_, words)) = ACTIONS.iter().find(|(label, _)| *label == chosen) else {
        return ExitCode::FAILURE;
    };
    let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    if crate::fill::missing(&args).is_empty() {
        println!("{} igris {}", style.arrow(), args.join(" "));
    }
    let code = crate::run(args.clone());
    // A setup preview is one question away from being written.
    if args == ["setup"]
        && code == ExitCode::SUCCESS
        && let Ok(true) = crate::prompt::confirm("Write these changes?", false)
    {
        println!("{} igris setup --apply", style.arrow());
        return crate::run(vec!["setup".to_owned(), "--apply".to_owned()]);
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_line_says_what_needs_a_person() {
        let plain = Style::plain();
        let state = State {
            daemon: Some(true),
            running: 2,
            waiting: 1,
            pending: 1,
            unsynced: Some(3),
        };
        let line = status_line(&plain, &state);
        assert!(line.contains("* daemon running"), "{line}");
        assert!(line.contains("2 running, 1 waiting"), "{line}");
        assert!(line.contains("o 3 workspace changes to sync"), "{line}");
        assert!(
            line.contains("1 grant waiting for you (igris node pending)"),
            "{line}"
        );
        let quiet = status_line(
            &plain,
            &State {
                daemon: Some(false),
                unsynced: Some(0),
                ..State::default()
            },
        );
        assert_eq!(quiet, "o daemon stopped   * workspace synced");
        let fresh = status_line(&plain, &State::default());
        assert_eq!(fresh, "o no workspace yet");
    }

    #[test]
    fn every_action_is_a_known_command() {
        for (label, words) in ACTIONS {
            let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            assert_eq!(crate::help::unknown_command(&args), None, "{label}");
        }
    }
}
