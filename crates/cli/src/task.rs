//! `igris task spawn|list|show|cancel|resume|protect|message`: tasks of this node,
//! through its daemon.

use ::daemon::lifecycle;
use ::daemon::runtime::Paths;
use serde_json::{Value, json};
use std::io::{IsTerminal, Read};

use super::{option_value, parse_path};

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let paths = Paths::for_registry(&parse_path(args)?)?;
    let as_json = args.iter().any(|arg| arg == "--json");
    // `--node ID`: the task lives on that peer, reached through this node.
    let node = option_value(args, "--node");
    // Inside a kit, tasks stay in the caller's organization and name the
    // kits that asked (spec 0009 K4).
    let scope = super::kit_scope()?;
    let by = scope
        .as_ref()
        .map_or_else(|| "person".to_owned(), |(chain, _)| format!("kit:{chain}"));
    let on = |node: Option<&str>, path: &str| {
        let mut path = path.to_owned();
        let mut add = |pair: String| {
            let separator = if path.contains('?') { '&' } else { '?' };
            path = format!("{path}{separator}{pair}");
        };
        if let Some(node) = node.filter(|node| *node != "here") {
            add(format!("node={node}"));
        }
        if let Some((_, organization)) = &scope {
            add(format!("organization={organization}"));
        }
        path
    };
    let on_node = |path: &str| on(node.as_deref(), path);
    let answer = match command {
        "spawn" => {
            let required = |option: &str| {
                option_value(args, option).ok_or_else(|| format!("task spawn needs {option}"))
            };
            let instruction = match (
                option_value(args, "--instruction"),
                option_value(args, "--instruction-file"),
            ) {
                (Some(text), None) => text,
                (None, Some(file)) => std::fs::read_to_string(&file)
                    .map_err(|error| format!("cannot read {file}: {error}"))?,
                (None, None) => {
                    let mut text = String::new();
                    std::io::stdin()
                        .read_to_string(&mut text)
                        .map_err(|error| format!("cannot read the instruction: {error}"))?;
                    text
                }
                (Some(_), Some(_)) => {
                    return Err("give --instruction or --instruction-file, not both".to_owned());
                }
            };
            let mut body = json!({
                "harness": required("--harness")?,
                "title": required("--title")?,
                "instruction": instruction,
            });
            // A project, or a context of the workspace (spec 0027 C3).
            match (
                option_value(args, "--project"),
                option_value(args, "--context"),
            ) {
                (Some(project), None) => body["project"] = json!(project),
                (None, Some(context)) => body["context"] = json!(context),
                (Some(_), Some(_)) => {
                    return Err("task spawn takes --project or --context, not both".to_owned());
                }
                (None, None) => return Err("task spawn needs --project or --context".to_owned()),
            }
            if let Some(base) = option_value(args, "--base") {
                body["base"] = json!(base);
            }
            if args.iter().any(|arg| arg == "--protected") {
                body["protected"] = json!(true);
            }
            if let Some(model) = option_value(args, "--model") {
                body["model"] = json!(model);
            }
            if let Some((chain, organization)) = &scope {
                body["organization"] = json!(organization);
                body["created_by"] = json!(format!("kit:{chain}"));
            }
            // Several nodes: one task on each, gathered in one group
            // (spec 0014 M1); `auto` lets the daemon choose, `here` is this node.
            let nodes = spawn_nodes(args);
            let mut group = option_value(args, "--group");
            if group.is_none() && nodes.len() > 1 {
                let named = igris::domain::task::group_name(
                    &igris::adapters::clock::now(),
                    igris::adapters::clock::random_u16(),
                );
                println!("group {named}");
                group = Some(named);
            }
            if let Some(group) = &group {
                body["group"] = json!(group);
            }
            if nodes.len() <= 1 {
                send(
                    &paths,
                    "POST",
                    &on(nodes.first().map(String::as_str), "/v1/tasks"),
                    Some(&body.to_string()),
                )?
            } else {
                let mut started = Vec::new();
                let mut failed = Vec::new();
                for node in &nodes {
                    match send(
                        &paths,
                        "POST",
                        &on(Some(node), "/v1/tasks"),
                        Some(&body.to_string()),
                    ) {
                        Ok(task) => started.push(task),
                        Err(problem) => failed.push(format!("{node}: {problem}")),
                    }
                }
                if !as_json {
                    for task in &started {
                        println!("started: {}", line(task));
                    }
                    for problem in &failed {
                        println!("not started on {problem}");
                    }
                    if let Some(group) = &group {
                        println!("follow them with `igris fleet --group {group} --follow`");
                    }
                    return if started.is_empty() {
                        Err("no task started".to_owned())
                    } else {
                        Ok(())
                    };
                }
                json!({ "group": group, "tasks": started, "failed": failed })
            }
        }
        "list" => send(&paths, "GET", &on_node("/v1/tasks"), None)?,
        "message" => {
            let (id, text) = match (args.first(), args.get(1)) {
                (Some(id), Some(text)) if !id.starts_with("--") && !text.starts_with("--") => {
                    (id, text)
                }
                _ => return Err(
                    "task message needs a task id and a text: igris task message <id> \"<text>\""
                        .to_owned(),
                ),
            };
            let body = json!({ "text": text }).to_string();
            send(
                &paths,
                "POST",
                &on_node(&format!("/v1/tasks/{id}/messages?by={by}")),
                Some(&body),
            )?
        }
        "show" | "cancel" | "resume" | "protect" => {
            let id = args
                .first()
                .filter(|id| !id.starts_with("--"))
                .ok_or_else(|| format!("task {command} needs a task id"))?;
            match command {
                "show" => send(&paths, "GET", &on_node(&format!("/v1/tasks/{id}")), None)?,
                _ if node.is_some() && command != "cancel" => {
                    return Err(format!(
                        "task {command} acts on this node only: run it on the node that owns the task"
                    ));
                }
                "cancel" if args.iter().any(|arg| arg == "--confirm") => {
                    if node.is_some() {
                        return Err("a cancellation is confirmed on the node that owns the task, by a person there".to_owned());
                    }
                    confirm_in_person(id)?;
                    send(
                        &paths,
                        "POST",
                        &format!("/v1/tasks/{id}/confirm?by=person"),
                        None,
                    )?
                }
                "cancel" => send(
                    &paths,
                    "DELETE",
                    &on_node(&format!(
                        "/v1/tasks/{id}?by={}",
                        if scope.is_some() { by.as_str() } else { "cli" }
                    )),
                    None,
                )?,
                _ => send(
                    &paths,
                    "POST",
                    &format!("/v1/tasks/{id}/{command}?by=person"),
                    None,
                )?,
            }
        }
        _ => {
            return Err(format!(
                "unknown task command `{command}`; use spawn, list, show, cancel, resume, protect, or message"
            ));
        }
    };
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&answer).map_err(|error| error.to_string())?
        );
        return Ok(());
    }
    match command {
        "list" => {
            let tasks = answer["tasks"].as_array().cloned().unwrap_or_default();
            if tasks.is_empty() {
                println!("no tasks");
            }
            for task in tasks {
                println!("{}", line(&task));
            }
        }
        "show" => print!("{}", details(&answer)),
        "cancel" => {
            let state = match answer["cancel"].as_str() {
                Some("pending") => "cancellation pending",
                Some("finished") => "already finished",
                Some("signalled") => "stop signal written",
                _ => "cancellation requested",
            };
            println!("{state}: {}", line(&answer));
            if let Some(note) = answer["note"].as_str() {
                println!("{note}");
            }
        }
        "resume" => println!("stop lifted: {}", line(&answer)),
        "message" => {
            println!(
                "message queued for {}: delivered with its next Igris tool result or context package",
                answer["to"].as_str().unwrap_or("?")
            );
            if let Some(note) = answer["note"].as_str() {
                println!("{note}");
            }
        }
        "protect" => println!("protected: {}", line(&answer)),
        _ => {
            println!("started: {}", line(&answer));
            if let Some(route) = answer["route"].as_str() {
                println!("  {route}");
            }
        }
    }
    Ok(())
}

/// Confirming a protected task's cancellation is a person's act: it needs
/// an interactive terminal and the task id typed back. An agent's shell
/// has no terminal.
fn confirm_in_person(id: &str) -> Result<(), String> {
    if !std::io::stdin().is_terminal() {
        return Err(
            "confirming a cancellation needs an interactive terminal: run it yourself".to_owned(),
        );
    }
    // Typing the id is the safeguard: it stays typed, not a yes/no.
    let typed = super::prompt::text("Type the task id to confirm its cancellation:", None)?;
    if typed.trim() != id {
        return Err("the id did not match; nothing was cancelled".to_owned());
    }
    Ok(())
}

pub(crate) fn send(
    paths: &Paths,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<Value, String> {
    let (status, text) = lifecycle::call(paths, method, path, body)?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("unexpected daemon answer ({status}): {error}"))?;
    if (200..300).contains(&status) {
        Ok(value)
    } else {
        Err(value["error"].as_str().unwrap_or(&text).to_owned())
    }
}

/// The nodes a spawn targets: each `--node`, and `--nodes a,b`, in order.
fn spawn_nodes(args: &[String]) -> Vec<String> {
    let mut nodes = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--node" => nodes.extend(words.next().cloned()),
            "--nodes" => nodes.extend(
                words
                    .next()
                    .into_iter()
                    .flat_map(|list| list.split(','))
                    .map(str::trim)
                    .filter(|node| !node.is_empty())
                    .map(str::to_owned),
            ),
            _ => {}
        }
    }
    nodes
}

pub(crate) fn text<'a>(task: &'a Value, field: &str) -> &'a str {
    task[field].as_str().unwrap_or("-")
}

/// The harness, with the model profile it runs with when one was named.
pub(crate) fn harness_of(task: &Value) -> String {
    match task["model"].as_str() {
        Some(model) => format!("{} ({model})", text(task, "harness")),
        None => text(task, "harness").to_owned(),
    }
}

pub(crate) fn line(task: &Value) -> String {
    let id = match task["node"].as_str() {
        Some(node) => format!("{node}/{}", text(task, "id")),
        None => text(task, "id").to_owned(),
    };
    // A task from a peer is shown without the control characters it
    // could carry.
    let style = super::style::current();
    let mark = style.mark(
        super::style::task_mark(text(task, "status")),
        super::style::terminal(),
    );
    mark + &igris::domain::task::printable(&format!(
        "{}  {}  {}  {}  {}",
        id,
        text(task, "status"),
        harness_of(task),
        text(task, "project"),
        text(task, "title")
    ))
}

fn details(task: &Value) -> String {
    let mut out = format!("{}\n", line(task));
    if task["protected"] == true {
        out.push_str("protected: yes\n");
    }
    if let Some(by) = task["cancel_request"]["by"].as_str() {
        out.push_str(&format!(
            "cancel requested by {by}: confirm with `igris task cancel {} --confirm`\n",
            text(task, "id")
        ));
    }
    for field in [
        "kind",
        "parent",
        "organization",
        "branch",
        "worktree",
        "created",
        "started",
        "ended",
        "error",
    ] {
        if let Some(value) = task[field].as_str() {
            out.push_str(&format!("{field}: {value}\n"));
        }
    }
    if let Some(code) = task["exit_code"].as_i64() {
        out.push_str(&format!("exit code: {code}\n"));
    }
    if let Some(result) = task["result"].as_str() {
        out.push_str(&format!("result:\n{result}\n"));
    }
    if let Some(log) = task["log"].as_array().filter(|log| !log.is_empty()) {
        out.push_str("log:\n");
        for entry in log.iter().skip(log.len().saturating_sub(20)) {
            out.push_str(&format!("  {}\n", entry.as_str().unwrap_or("")));
        }
    }
    // A task from a peer is shown without the control characters it could
    // carry; line breaks stay.
    out.lines()
        .map(|line| format!("{}\n", igris::domain::task::printable(line)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_line_names_the_model_profile_it_runs_with() {
        let task = json!({"id": "t-1", "status": "running", "harness": "opencode", "model": "kimi", "project": "app", "title": "Refactor"});
        assert!(line(&task).contains("opencode (kimi)"), "{}", line(&task));
        let plain = json!({"id": "t-2", "status": "running", "harness": "opencode", "project": "app", "title": "T"});
        assert!(!line(&plain).contains('('), "{}", line(&plain));
    }

    #[test]
    fn details_from_a_peer_reach_the_terminal_without_control_characters() {
        let escape = "\u{1b}]0;owned\u{7}\u{1b}[2J";
        let task = serde_json::json!({
            "id": "t-1", "node": "vps", "status": "failed", "title": "t",
            "branch": format!("igris/task/t-1{escape}"),
            "error": format!("boom{escape}"),
            "result": format!("line one{escape}\nline two"),
            "log": [format!("log{escape}")],
        });
        let shown = details(&task);
        assert!(
            !shown.contains('\u{1b}') && !shown.contains('\u{7}'),
            "{shown:?}"
        );
        assert!(
            shown.contains("line one") && shown.contains("\nline two"),
            "{shown:?}"
        );
    }

    #[test]
    fn a_spawn_targets_every_named_node_in_order() {
        let args: Vec<String> = [
            "--title",
            "t",
            "--node",
            "here",
            "--nodes",
            "cloud, vps,",
            "--node",
            "auto",
        ]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
        assert_eq!(spawn_nodes(&args), ["here", "cloud", "vps", "auto"]);
        assert!(spawn_nodes(&["--title".to_owned(), "t".to_owned()]).is_empty());
    }

    #[test]
    fn details_show_the_outcome_and_the_end_of_the_log() {
        let log: Vec<String> = (0..30).map(|line| format!("l{line}")).collect();
        let task = json!({
            "id": "t-1", "status": "failed", "harness": "codex", "project": "app",
            "title": "Fix", "branch": "igris/task/t-1", "error": "exited with code 2",
            "exit_code": 2, "result": "Partly done", "log": log,
        });
        let text = details(&task);
        assert!(text.starts_with("t-1  failed  codex  app  Fix\n"));
        assert!(text.contains("branch: igris/task/t-1\n"));
        assert!(text.contains("exit code: 2\n"));
        assert!(text.contains("result:\nPartly done\n"));
        assert!(text.contains("  l29\n") && text.contains("  l10\n") && !text.contains("  l9\n"));
    }
}
