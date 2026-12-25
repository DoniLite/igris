//! MCP servers of the workspace in harness configuration (spec 0018 S3).
//! A stdio server's entry runs `<igris> mcp run <id>`, which adds the
//! server's secrets itself: no secret is ever written here. A remote
//! server's entry is its URL; the harness handles any sign-in.

use crate::setup::{Registration, Setup};
use crate::{ManagedKey, key_path};
use serde_json::{Value, json};
use std::path::Path;

/// How a harness writes an MCP server entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpStyle {
    /// `{command, args}` or `{type: "http", url}`.
    Claude,
    /// `{command, args}` or `{url}`.
    Codex,
    /// `{type: "local", command: [..]}` or `{type: "remote", url}`.
    OpenCode,
    /// `{command, args}` or `{serverUrl}`.
    Antigravity,
    /// YAML the person adds by hand.
    Hermes,
}

/// Where and how a harness keeps MCP servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpFormat {
    pub style: McpStyle,
    /// The user file, under the configuration directory, holding servers;
    /// none when the harness's own CLI registers them (Claude Code, whose
    /// `~/.claude.json` Igris never reads) or the person does (Hermes).
    pub user_file: Option<&'static str>,
    /// The project file, in a checkout, when the harness reads one.
    pub project_file: Option<&'static str>,
    /// The keys holding servers, from the document root.
    pub key: &'static [&'static str],
}

/// A workspace server, as harness entries need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub id: String,
    /// A remote server's URL; none for a stdio server.
    pub url: Option<String>,
}

/// The entry for `server`; `project` pins a stdio server to the project
/// whose file holds the entry.
pub fn entry(style: McpStyle, exe: &str, server: &Server, project: Option<&str>) -> Value {
    if let Some(url) = &server.url {
        return match style {
            McpStyle::Claude => json!({"type": "http", "url": url}),
            McpStyle::OpenCode => json!({"type": "remote", "url": url}),
            McpStyle::Antigravity => json!({"serverUrl": url}),
            McpStyle::Codex | McpStyle::Hermes => json!({"url": url}),
        };
    }
    let mut args = vec!["mcp".to_owned(), "run".to_owned(), server.id.clone()];
    if let Some(project) = project {
        args.extend(["--project".to_owned(), project.to_owned()]);
    }
    match style {
        McpStyle::OpenCode => {
            let mut command = vec![exe.to_owned()];
            command.extend(args);
            json!({"type": "local", "command": command})
        }
        _ => json!({"command": exe, "args": args}),
    }
}

/// The state name of a server registered through a harness's CLI.
/// Igris's own server is registered as `mcp-server`, without a suffix.
fn registration_name(id: &str) -> String {
    format!("mcp-server-{id}")
}

/// Adds the `all`-scope `servers` to the harness's user setup: keys in its
/// own file, registrations through its CLI, or a snippet for the person.
/// Servers Igris registered before and no longer wants are retired.
pub fn extend_setup(
    setup: &mut Setup,
    format: &McpFormat,
    config_dir: &Path,
    exe: &str,
    servers: &[Server],
    state_dir: &Path,
) {
    match (format.style, format.user_file) {
        (McpStyle::Hermes, _) => {
            if !servers.is_empty() {
                setup.manual.push(hermes_snippet(config_dir, exe, servers));
            }
        }
        (McpStyle::Claude, _) => claude_registrations(setup, exe, servers, state_dir),
        (style, Some(file)) => {
            let path = config_dir.join(file);
            let keys = servers.iter().map(|server| {
                let mut key = key_path(format.key);
                key.push(server.id.clone());
                ManagedKey {
                    path: key,
                    value: entry(style, exe, server, None),
                }
            });
            if let Some(found) = setup.files.iter_mut().find(|known| known.path == path) {
                found.keys.extend(keys);
            }
        }
        (_, None) => {}
    }
}

fn claude_registrations(setup: &mut Setup, exe: &str, servers: &[Server], state_dir: &Path) {
    let words = |list: &[&str]| {
        list.iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };
    let registration = |id: &str, value: Value, retired: bool| Registration {
        name: registration_name(id),
        program: "claude",
        check: words(&["mcp", "get", id]),
        add: words(&["mcp", "add-json", "--scope", "user", id, &value.to_string()]),
        remove: words(&["mcp", "remove", "--scope", "user", id]),
        value,
        retired,
    };
    for server in servers {
        let value = entry(McpStyle::Claude, exe, server, None);
        setup
            .registrations
            .push(registration(&server.id, value, false));
    }
    let recorded = state_dir.join("setup").join(setup.harness);
    let Ok(read) = std::fs::read_dir(&recorded) else {
        return;
    };
    let mut retired: Vec<String> = read
        .flatten()
        .filter_map(|item| {
            let name = item.file_name().to_string_lossy().into_owned();
            let id = name
                .strip_prefix("mcp-server-")?
                .strip_suffix(".registration.json")?
                .to_owned();
            (!servers.iter().any(|server| server.id == id)).then_some(id)
        })
        .collect();
    retired.sort();
    for id in retired {
        setup
            .registrations
            .push(registration(&id, Value::Null, true));
    }
}

fn hermes_snippet(config_dir: &Path, exe: &str, servers: &[Server]) -> String {
    let mut text = format!(
        "Add your workspace's MCP servers to {} under mcp_servers:",
        config_dir.join("config.yaml").display()
    );
    for server in servers {
        match &server.url {
            Some(url) => text.push_str(&format!("\n  {}:\n    url: \"{url}\"", server.id)),
            None => text.push_str(&format!(
                "\n  {}:\n    command: \"{exe}\"\n    args: [\"mcp\", \"run\", \"{}\"]",
                server.id, server.id
            )),
        }
    }
    text
}

#[cfg(test)]
mod tests;
