//! Claude Code adapter: translates Igris policies into Claude Code
//! permission rules in a project's `.claude/settings.local.json`.
//!
//! Claude Code merges permission arrays across settings files and lets no
//! allow rule lift a deny, so Igris only ever adds deny and ask rules.

pub mod rules;

use harness::Harness;
use harness::setup::{Format, Registration, Setup, SetupFile};
use harness::{Adapter, ManagedList, Output, Rendered};
use igris::domain::policy::PolicyRules;
use igris::domain::task::{self, Executor, Input};
use serde_json::Value;
use serde_json::json;
use std::path::Path;

/// This harness, for the CLI's table of harnesses.
pub const HARNESS: Harness = Harness {
    name: "claude-code",
    aliases: &[],
    config_var: Some("CLAUDE_CONFIG_DIR"),
    config_home: &[".claude"],
    windows_local_data: None,
    setup,
    executor: Some(executor),
    adapter: Some(ADAPTER),
    skill_commands: None,
    skills: Some(harness::SkillFolders {
        user: "skills",
        legacy_user: None,
        project: Some(".claude/skills"),
    }),
    mcp: Some(harness::mcp::McpFormat {
        style: harness::mcp::McpStyle::Claude,
        user_file: None,
        project_file: Some(".mcp.json"),
        key: &["mcpServers"],
    }),
};

pub const ADAPTER: Adapter = Adapter {
    name: "claude-code",
    config_file: |root| root.join(".claude").join("settings.local.json"),
    render,
};

fn render(policy: &PolicyRules) -> Result<Rendered, String> {
    let rules = rules::render(policy)?;
    Ok(Rendered {
        output: Output::JsonLists(vec![
            ManagedList {
                path: vec!["permissions", "deny"],
                entries: rules.deny.into_iter().map(Value::String).collect(),
            },
            ManagedList {
                path: vec!["permissions", "ask"],
                entries: rules.ask.into_iter().map(Value::String).collect(),
            },
        ]),
        gaps: Vec::new(),
    })
}

/// User-level setup: the Igris pre-tool, session-start, and observation hooks in `settings.json`, and the MCP server registered through the `claude` CLI.
pub fn setup(exe: &str, home: &Path) -> Setup {
    // Exec form (`command` plus `args`) runs without a shell, so a path
    // with spaces needs no quoting on any platform.
    let hook = |matcher: &str, event: &str| {
        json!({
            "matcher": matcher,
            "hooks": [{"type": "command", "command": exe, "args": ["hook", event, "--harness", "claude-code"]}]
        })
    };
    let observe = || {
        json!({
            "hooks": [{"type": "command", "command": exe, "args": ["hook", "observe", "--harness", "claude-code"]}]
        })
    };
    let server = json!({"command": exe, "args": ["mcp", "serve"]});
    let words = |list: &[&str]| {
        list.iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };
    Setup {
        harness: "claude-code",
        gaps: Vec::new(),
        files: vec![SetupFile {
            format: Format::Json,
            path: home.join("settings.json"),
            lists: vec![
                ManagedList {
                    path: vec!["hooks", "PreToolUse"],
                    // Every tool, so a stop signal holds at the next call of
                    // any kind; policies ignore tools they do not know.
                    entries: vec![hook("*", "pre-tool-use")],
                },
                ManagedList {
                    path: vec!["hooks", "SessionStart"],
                    entries: vec![hook("startup|resume|clear|compact", "session-start")],
                },
                ManagedList {
                    path: vec!["hooks", "SubagentStart"],
                    entries: vec![observe()],
                },
                ManagedList {
                    path: vec!["hooks", "SubagentStop"],
                    entries: vec![observe()],
                },
                ManagedList {
                    path: vec!["hooks", "SessionEnd"],
                    entries: vec![observe()],
                },
                // A grant or an activation asked from the chat waits for the
                // person; ask outranks any allow the user has for Igris's
                // tools.
                ManagedList {
                    path: vec!["permissions", "ask"],
                    entries: vec![
                        json!("mcp__igris__igris_node_grant"),
                        json!("mcp__igris__igris_trust_session"),
                        json!("mcp__igris__igris_evolve_activate"),
                    ],
                },
            ],
            keys: Vec::new(),
        }],
        // User-scope MCP servers live in ~/.claude.json, which Claude Code
        // rewrites itself; its CLI is the documented way to add one.
        registrations: vec![Registration {
            name: "mcp-server".to_owned(),
            program: "claude",
            check: words(&["mcp", "get", "igris"]),
            add: words(&[
                "mcp",
                "add-json",
                "--scope",
                "user",
                "igris",
                &server.to_string(),
            ]),
            remove: words(&["mcp", "remove", "--scope", "user", "igris"]),
            value: server,
            retired: false,
        }],
        manual: Vec::new(),
        notes: Vec::new(),
    }
}

/// Headless Claude Code: the instruction on standard input, stream JSON
/// out, the final `result` event read back.
pub fn executor() -> Executor {
    Executor {
        harness: "claude-code".to_owned(),
        program: "claude".to_owned(),
        args: ["-p", "--output-format", "stream-json", "--verbose"]
            .map(str::to_owned)
            .to_vec(),
        input: Input::Stdin,
        output: task::Output::ResultEvent,
        aliases: Vec::new(),
        refused: Vec::new(),
        policy_args: None,
        model_flag: Some("--model".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_profile_reaches_the_harness_with_its_documented_flag() {
        // Source: `claude --help` (2026-12-25): --model <model>.
        assert_eq!(executor().model_flag.as_deref(), Some("--model"));
    }
    use igris::domain::policy::{CommandRules, PathRules, SCHEMA_VERSION};
    use std::path::Path;

    #[test]
    fn the_adapter_writes_project_local_settings() {
        assert_eq!(
            (ADAPTER.config_file)(Path::new("/p")),
            Path::new("/p").join(".claude").join("settings.local.json")
        );
    }

    #[test]
    fn the_adapter_fills_the_deny_and_ask_lists() {
        let rendered = (ADAPTER.render)(&PolicyRules {
            schema_version: SCHEMA_VERSION,
            paths: PathRules {
                deny: vec!["C:/x/**".into()],
            },
            commands: CommandRules {
                ask: vec!["git push*".into()],
                deny: Vec::new(),
            },
            ssh: Default::default(),
        })
        .expect("render");
        let Output::JsonLists(lists) = rendered.output else {
            panic!("Claude Code merges JSON lists");
        };
        assert_eq!(lists[0].path, vec!["permissions", "deny"]);
        assert_eq!(lists[0].entries.len(), 2);
        assert_eq!(lists[1].path, vec!["permissions", "ask"]);
        assert_eq!(lists[1].entries, vec![Value::from("Bash(git push*)")]);
    }
}

#[cfg(test)]
mod setup_tests {
    use super::*;

    #[test]
    fn hooks_go_to_user_settings_in_exec_form() {
        let setup = setup("C:/Program Files/igris.exe", Path::new("C:/home/.claude"));
        let file = &setup.files[0];
        assert_eq!(file.path, Path::new("C:/home/.claude/settings.json"));
        let pre = &file
            .lists
            .iter()
            .find(|list| list.path == ["hooks", "PreToolUse"])
            .expect("pre-tool")
            .entries[0];
        assert_eq!(pre["matcher"], "*", "a stop must hold at any tool call");
        assert_eq!(pre["hooks"][0]["command"], "C:/Program Files/igris.exe");
        assert_eq!(
            pre["hooks"][0]["args"],
            serde_json::json!(["hook", "pre-tool-use", "--harness", "claude-code"])
        );
        let start = &file
            .lists
            .iter()
            .find(|list| list.path == ["hooks", "SessionStart"])
            .expect("session start")
            .entries[0];
        assert_eq!(start["hooks"][0]["args"][1], "session-start");
        for event in ["SubagentStart", "SubagentStop", "SessionEnd"] {
            let entry = &file
                .lists
                .iter()
                .find(|list| list.path == ["hooks", event])
                .unwrap_or_else(|| panic!("{event}"))
                .entries[0];
            assert_eq!(
                entry["hooks"][0]["args"],
                serde_json::json!(["hook", "observe", "--harness", "claude-code"])
            );
        }
    }

    #[test]
    fn granting_from_the_chat_asks_the_person_first() {
        let setup = setup("C:/bin/igris.exe", Path::new("C:/home/.claude"));
        let ask = setup.files[0]
            .lists
            .iter()
            .find(|list| list.path == ["permissions", "ask"])
            .expect("ask rule");
        assert_eq!(
            ask.entries,
            [
                serde_json::json!("mcp__igris__igris_node_grant"),
                serde_json::json!("mcp__igris__igris_trust_session"),
                serde_json::json!("mcp__igris__igris_evolve_activate")
            ]
        );
        assert!(
            setup.files[0]
                .lists
                .iter()
                .all(|list| list.path != ["permissions", "allow"]),
            "Igris never adds an allow"
        );
    }

    #[test]
    fn the_mcp_server_is_registered_with_the_claude_cli() {
        let setup = setup("C:/bin/igris.exe", Path::new("C:/home/.claude"));
        assert!(setup.manual.is_empty());
        let registration = &setup.registrations[0];
        assert_eq!(registration.program, "claude");
        assert_eq!(registration.check, ["mcp", "get", "igris"]);
        assert_eq!(
            registration.remove,
            ["mcp", "remove", "--scope", "user", "igris"]
        );
        assert_eq!(
            &registration.add[..5],
            ["mcp", "add-json", "--scope", "user", "igris"]
        );
        let added: serde_json::Value = serde_json::from_str(&registration.add[5]).expect("json");
        assert_eq!(added, registration.value);
        assert_eq!(
            added,
            serde_json::json!({"command": "C:/bin/igris.exe", "args": ["mcp", "serve"]})
        );
    }
}
