//! `igris fleet [--group G] [--follow] [--json]`: this node and its peers,
//! with the tasks each lets this node see (spec 0014 M1), through the
//! daemon. `--follow` prints what changes until the tasks are done.
//! `--clear HARNESS` forgets this machine's last failure of a harness
//! (spec 0026 F2), once its login or install is fixed.

use ::daemon::lifecycle;
use ::daemon::runtime::Paths;
use igris::domain::task::printable;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

use super::{option_value, parse_path};

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    if let Some(harness) = option_value(args, "--clear") {
        println!("{}", clear(&parse_path(args)?, &harness)?);
        return Ok(());
    }
    let paths = Paths::for_registry(&parse_path(args)?)?;
    let mut query = Vec::new();
    if let Some(group) = option_value(args, "--group") {
        query.push(format!("group={group}"));
    }
    // Inside a kit, the view stays in the caller's organization.
    if let Some((_, organization)) = super::kit_scope()? {
        query.push(format!("organization={organization}"));
    }
    let path = if query.is_empty() {
        "/v1/fleet".to_owned()
    } else {
        format!("/v1/fleet?{}", query.join("&"))
    };
    let fetch = || -> Result<Value, String> {
        let (status, text) = lifecycle::call(&paths, "GET", &path, None)?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("unexpected daemon answer ({status}): {error}"))?;
        if (200..300).contains(&status) {
            Ok(value)
        } else {
            Err(value["error"].as_str().unwrap_or(&text).to_owned())
        }
    };
    let fleet = fetch()?;
    if args.iter().any(|arg| arg == "--json") && !args.iter().any(|arg| arg == "--follow") {
        println!(
            "{}",
            serde_json::to_string_pretty(&fleet).map_err(|error| error.to_string())?
        );
        return Ok(());
    }
    print!("{}", render(&fleet));
    if !args.iter().any(|arg| arg == "--follow") {
        return Ok(());
    }
    let mut seen = snapshot(&fleet);
    let mut previous = fleet;
    while previous["active"].as_u64().unwrap_or(0) > 0 {
        std::thread::sleep(Duration::from_secs(2));
        let fleet = match fetch() {
            Ok(fleet) => fleet,
            Err(problem) => {
                println!("the daemon did not answer: {problem}");
                continue;
            }
        };
        let now = snapshot(&fleet);
        for line in changes(&seen, &now, &previous, &fleet) {
            println!("{line}");
        }
        seen = now;
        previous = fleet;
    }
    println!("no task left running");
    Ok(())
}

/// Each task's state and last line, by `node/id`.
fn snapshot(fleet: &Value) -> HashMap<String, (String, String)> {
    tasks(fleet)
        .map(|task| {
            (
                key(&task),
                (
                    super::task::text(&task, "status").to_owned(),
                    task["last_line"].as_str().unwrap_or_default().to_owned(),
                ),
            )
        })
        .collect()
}

fn tasks(fleet: &Value) -> impl Iterator<Item = Value> + '_ {
    fleet["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|node| node["tasks"].as_array().cloned().unwrap_or_default())
}

fn key(task: &Value) -> String {
    format!(
        "{}/{}",
        super::task::text(task, "node"),
        super::task::text(task, "id")
    )
}

/// What changed between two views: new tasks, new states, new last lines,
/// and nodes that stopped or started answering.
fn changes(
    seen: &HashMap<String, (String, String)>,
    now: &HashMap<String, (String, String)>,
    previous: &Value,
    fleet: &Value,
) -> Vec<String> {
    let mut lines = Vec::new();
    let reachable = |fleet: &Value| -> HashMap<String, bool> {
        fleet["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|node| {
                (
                    node["id"].as_str().unwrap_or("?").to_owned(),
                    node["reachable"] == true,
                )
            })
            .collect()
    };
    let before = reachable(previous);
    for (id, up) in reachable(fleet) {
        if before.get(&id).is_some_and(|was| *was != up) {
            lines.push(if up {
                format!("{id}: answers again")
            } else {
                format!("{id}: unreachable; its tasks go on there")
            });
        }
    }
    for task in tasks(fleet) {
        let id = key(&task);
        let Some((status, last)) = now.get(&id) else {
            continue;
        };
        match seen.get(&id) {
            None => lines.push(format!("+ {}", super::task::line(&task))),
            Some((was, was_last)) => {
                if was != status {
                    lines.push(format!("{id}: {was} -> {status}"));
                }
                if was_last != last && !last.is_empty() {
                    lines.push(format!("{id}: {last}"));
                }
            }
        }
    }
    // Titles, lines, and errors come from other nodes: no control
    // characters reach the terminal.
    lines.iter().map(|line| printable(line)).collect()
}

/// The fleet as text: each node, then its tasks, without the control
/// characters another node could send.
fn render(fleet: &Value) -> String {
    render_raw(&calm(fleet))
}

/// `value` with every string made printable.
fn calm(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(printable(text)),
        Value::Array(items) => Value::Array(items.iter().map(calm).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), calm(value)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn render_raw(fleet: &Value) -> String {
    let mut out = String::new();
    let own = fleet["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|node| node["here"] == true)
        .and_then(|node| node["version"].as_str())
        .and_then(igris::domain::peer_version::parse);
    if let Some(group) = fleet["group"].as_str() {
        out.push_str(&format!("group {group}\n"));
    }
    for node in fleet["nodes"].as_array().into_iter().flatten() {
        let id = node["id"].as_str().unwrap_or("?");
        if node["reachable"] != true {
            out.push_str(&format!(
                "{id}: unreachable ({})\n",
                node["error"].as_str().unwrap_or("no answer")
            ));
            continue;
        }
        let here = if node["here"] == true { "here, " } else { "" };
        let version = node["version"].as_str().unwrap_or("?");
        let theirs = igris::domain::peer_version::parse(version);
        let mark = match (own, theirs) {
            (Some(own), Some(theirs)) if node["here"] != true => {
                match (theirs.major, theirs.minor).cmp(&(own.major, own.minor)) {
                    std::cmp::Ordering::Less => " · older",
                    std::cmp::Ordering::Greater => " · newer",
                    std::cmp::Ordering::Equal => "",
                }
            }
            _ => "",
        };
        let relation = match node["relation"].as_str() {
            Some("mine") => " · yours",
            Some("foreign") => " · foreign",
            _ => "",
        };
        out.push_str(&format!("{id} ({here}{version}{mark}{relation})\n"));
        if node["relation"] == "foreign" && node["listed"] == true {
            out.push_str(&format!(
                "  listed in your workspace but follows another workspace: check it, or `igris node disown {id}`\n"
            ));
        }
        if let Some(runs) = runs(&node["offers"]) {
            out.push_str(&format!("  runs: {runs}\n"));
        }
        for line in igris::application::harness_health::lines(&node["health"]) {
            out.push_str(&format!("  {line}\n"));
        }
        if let Some(problem) = node["error"].as_str() {
            if node["compatible"] == false {
                out.push_str(&format!("  update needed: {problem}\n"));
            } else {
                out.push_str(&format!("  tasks unavailable: {problem}\n"));
            }
        }
        let tasks = node["tasks"].as_array().cloned().unwrap_or_default();
        if tasks.is_empty() {
            out.push_str("  no tasks\n");
        }
        for task in tasks {
            out.push_str(&format!("  {}", super::task::line(&task)));
            if let Some(branch) = task["branch"].as_str() {
                out.push_str(&format!("  {branch}"));
            }
            out.push('\n');
            if let Some(last) = task["last_line"].as_str() {
                out.push_str(&format!("    {last}\n"));
            }
        }
        if let Some(omitted) = node["omitted"].as_u64().filter(|n| *n > 0) {
            out.push_str(&format!("  ({omitted} older finished tasks not shown)\n"));
        }
    }
    out
}

/// Forgets this machine's recorded failure of `harness`: the daemon reads
/// the file on each placement, so it needs no restart.
fn clear(registry: &std::path::Path, harness: &str) -> Result<String, String> {
    let file = igris::application::harness_health::beside(registry);
    Ok(
        if igris::application::harness_health::clear(&file, harness)? {
            format!("{harness}: its last failure is cleared; `--node auto` may pick it again")
        } else {
            format!("{harness}: no failure on record on this machine")
        },
    )
}

/// The harnesses a node runs, each with the model profiles it offers.
fn runs(offers: &Value) -> Option<String> {
    let offers = offers.as_object()?;
    let each: Vec<String> = offers
        .iter()
        .map(|(harness, profiles)| {
            let profiles: Vec<&str> = profiles
                .as_array()
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if profiles.is_empty() {
                harness.clone()
            } else {
                format!("{harness} ({})", profiles.join(", "))
            }
        })
        .collect();
    Some(igris::domain::task::printable(&each.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(status: &str, last: &str, cloud_up: bool) -> Value {
        json!({
            "group": "g1",
            "active": 1,
            "nodes": [
                {"id": "m", "here": true, "reachable": true, "version": "0.1.0", "tasks": [
                    {"id": "t-1", "node": "m", "status": status, "harness": "codex", "project": "app", "title": "Build", "branch": "igris/task/t-1", "last_line": last}
                ]},
                {"id": "cloud", "here": false, "reachable": cloud_up, "error": if cloud_up { Value::Null } else { json!("refused") }, "tasks": []}
            ]
        })
    }

    #[test]
    fn the_fleet_names_each_node_and_follow_prints_only_what_changed() {
        let first = view("running", "compiling", true);
        let text = render(&first);
        assert!(text.contains("m (here, 0.1.0)"), "{text}");
        assert!(text.contains("m/t-1  running"), "{text}");
        assert!(text.contains("    compiling"), "{text}");
        let second = view("succeeded", "done", false);
        let lines = changes(&snapshot(&first), &snapshot(&second), &first, &second);
        assert!(
            lines.contains(&"m/t-1: running -> succeeded".to_owned()),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("cloud: unreachable")),
            "{lines:?}"
        );
        // The final line is shown with the new state, not lost.
        assert!(lines.contains(&"m/t-1: done".to_owned()), "{lines:?}");
        assert!(changes(&snapshot(&second), &snapshot(&second), &second, &second).is_empty());
        assert!(render(&second).contains("cloud: unreachable (refused)"));
    }

    #[test]
    fn each_node_says_which_harnesses_it_runs_and_with_which_profiles() {
        let mut fleet = view("running", "x", true);
        fleet["nodes"][1]["offers"] = json!({"claude-code": [], "opencode": ["kimi", "sonnet"]});
        let text = render(&fleet);
        assert!(
            text.contains("  runs: claude-code, opencode (kimi, sonnet)\n"),
            "{text}"
        );
        fleet["nodes"][1]["offers"] = json!(null);
        assert!(!render(&fleet).contains("runs:"), "{}", render(&fleet));
    }

    #[test]
    fn clearing_a_harness_lets_auto_placement_pick_it_again() {
        use igris::application::harness_health;
        use igris::domain::harness_health::Failure;
        let dir = std::env::temp_dir().join(format!("igris-fleet-clear-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let registry = dir.join("registry.toml");
        let file = harness_health::beside(&registry);
        harness_health::record(
            &file,
            "claude-code",
            None,
            Some((Failure::Auth, "Failed to authenticate".to_owned())),
            "2026-12-25T21:45:00Z",
        )
        .expect("record");
        assert_eq!(
            clear(&registry, "claude-code").expect("clear"),
            "claude-code: its last failure is cleared; `--node auto` may pick it again"
        );
        assert!(harness_health::load(&file).is_empty());
        assert_eq!(
            clear(&registry, "claude-code").expect("clear"),
            "claude-code: no failure on record on this machine"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_harness_that_cannot_run_is_shown_with_what_to_do() {
        let mut fleet = view("running", "x", true);
        fleet["nodes"][1]["health"] = json!([
            {"harness": "claude-code", "failure": "auth", "at": "2026-12-25T21:45:00Z",
             "message": "Failed to authenticate", "hint": "sign in again: `claude auth login`"},
            {"harness": "codex", "model": "quick", "failure": "model", "at": "2026-12-25T20:45:00Z",
             "message": "model_not_found", "hint": "change that profile"},
            {"harness": "hermes", "failure": "other", "at": "t", "message": "tests failed", "hint": ""}
        ]);
        let text = render(&fleet);
        assert!(
            text.contains("  claude-code: last run failed, login missing or expired (2026-12-25T21:45:00Z): Failed to authenticate; sign in again: `claude auth login`\n"),
            "{text}"
        );
        assert!(
            text.contains("  codex with `quick`: last run failed, model refused by the account (2026-12-25T20:45:00Z): model_not_found; change that profile\n"),
            "{text}"
        );
        assert!(
            !text.contains("hermes:"),
            "an ordinary failure is not a harness problem: {text}"
        );
    }

    #[test]
    fn a_peer_says_whether_it_is_yours_and_a_listed_stranger_is_flagged() {
        let mut fleet = view("running", "x", true);
        fleet["nodes"][1]["version"] = json!("0.1.4");
        fleet["nodes"][1]["relation"] = json!("mine");
        assert!(
            render(&fleet).contains("cloud (0.1.4 · yours)\n"),
            "{}",
            render(&fleet)
        );
        fleet["nodes"][1]["relation"] = json!("foreign");
        let text = render(&fleet);
        assert!(text.contains("cloud (0.1.4 · foreign)\n"), "{text}");
        assert!(!text.contains("disown"), "{text}");
        fleet["nodes"][1]["listed"] = json!(true);
        let text = render(&fleet);
        assert!(
            text.contains("listed in your workspace but follows another workspace")
                && text.contains("igris node disown cloud"),
            "{text}"
        );
    }

    #[test]
    fn a_peer_of_another_version_is_marked_and_one_too_far_says_what_to_update() {
        let mut fleet = view("running", "x", true);
        fleet["nodes"][1]["version"] = json!("0.0.3");
        fleet["nodes"][1]["compatible"] = json!(true);
        let text = render(&fleet);
        assert!(text.contains("cloud (0.0.3 · older)"), "{text}");
        fleet["nodes"][1]["version"] = json!("0.1.4");
        assert!(
            render(&fleet).contains("cloud (0.1.4)\n"),
            "same minor: no mark"
        );
        fleet["nodes"][1]["version"] = json!("0.3.0");
        fleet["nodes"][1]["compatible"] = json!(false);
        fleet["nodes"][1]["error"] = json!(
            "peer cloud runs 0.3.0 and this node runs 0.1.0: update this node to 0.2.0 or later (`igris update`)"
        );
        let text = render(&fleet);
        assert!(text.contains("cloud (0.3.0 · newer)"), "{text}");
        assert!(
            text.contains("  update needed: peer cloud runs 0.3.0")
                && !text.contains("tasks unavailable"),
            "{text}"
        );
    }

    #[test]
    fn what_a_node_sent_reaches_the_terminal_without_control_sequences() {
        let mut hostile = view("running", "ok\u{1b}[2J\u{1b}]0;owned\u{7}", true);
        hostile["nodes"][0]["tasks"][0]["title"] = json!("Build\u{1b}[31m\nfake: line");
        hostile["nodes"][1]["error"] = json!("down\u{1b}[1A");
        hostile["nodes"][1]["reachable"] = json!(false);
        let text = render(&hostile);
        assert!(
            !text.contains('\u{1b}') && !text.contains('\u{7}'),
            "{text:?}"
        );
        assert!(!text.contains("\nfake"), "{text:?}");
        let calm = view("running", "x", true);
        let lines = changes(&snapshot(&calm), &snapshot(&hostile), &calm, &hostile);
        assert!(
            lines.iter().all(|line| !line.contains('\u{1b}')),
            "{lines:?}"
        );
    }
}
