//! Antigravity CLI (`agy`), spec 0013: user setup (the Igris MCP server in
//! `mcp_config.json`, the `igris` named hook in `hooks.json`, both under
//! `~/.gemini/config/`) and its headless task run.
//!
//! `agy` keeps hooks as named entries, so Igris owns exactly the `igris`
//! key. Its user and workspace pre-tool hooks let a call through when the
//! hook fails; Igris answers a block on its own errors, and says what it
//! cannot cover.

mod rules;

use harness::setup::{Format, Setup, SetupFile};
use harness::{Harness, ManagedKey, command_line};
use igris::domain::task::{self, Executor, Input};
use serde_json::json;
use std::path::Path;

/// This harness, for the CLI's table of harnesses.
pub const HARNESS: Harness = Harness {
    name: "antigravity",
    aliases: &["agy"],
    config_var: None,
    config_home: &[".gemini"],
    windows_local_data: None,
    setup,
    executor: Some(executor),
    adapter: None,
    skill_commands: None,
    skills: Some(harness::SkillFolders {
        user: "config/skills",
        legacy_user: Some("antigravity/skills"),
        project: Some(".agents/skills"),
    }),
    mcp: Some(harness::mcp::McpFormat {
        style: harness::mcp::McpStyle::Antigravity,
        user_file: Some("config/mcp_config.json"),
        project_file: Some(".agents/mcp_config.json"),
        key: &["mcpServers"],
    }),
};

/// User-level setup in `~/.gemini/config/`: the `igris` named hook
/// (context at session start, policies and stop signals before every tool,
/// the end of each turn) and the `igris` MCP server.
pub fn setup(exe: &str, home: &Path) -> Setup {
    let config = home.join("config");
    // Commands run through `cmd /c` or `sh -c`: the path is quoted when it
    // holds a space.
    let handler = |args: &[&str]| json!({"type": "command", "command": command_line(exe, args), "timeout": 10});
    Setup {
        harness: "antigravity",
        gaps: vec![
            "Antigravity's user hooks fail open: a missing, slow, or crashing `igris hook` lets the call through with Antigravity's own checks. Igris answers a block on its own errors; policies applied as rules (spec 0013 A3) do not depend on the hook.".to_owned(),
        ],
        files: vec![
            SetupFile {
                path: config.join("hooks.json"),
                format: Format::Json,
                lists: Vec::new(),
                keys: vec![ManagedKey {
                    path: harness::key_path(&["igris"]),
                    value: json!({
                        "SessionStart": [handler(&["hook", "session-start", "--harness", "antigravity"])],
                        // Every tool, so a stop signal holds at the next call
                        // of any kind; policies ignore tools they do not know.
                        "PreToolUse": [{"matcher": "*", "hooks": [handler(&["hook", "pre-tool-use", "--harness", "antigravity"])]}],
                        "Stop": [handler(&["hook", "observe", "--harness", "antigravity"])],
                    }),
                }],
            },
            SetupFile {
                path: config.join("mcp_config.json"),
                format: Format::Json,
                lists: Vec::new(),
                keys: vec![ManagedKey {
                    path: harness::key_path(&["mcpServers", "igris"]),
                    value: json!({"command": exe, "args": ["mcp", "serve"]}),
                }],
            },
        ],
        registrations: Vec::new(),
        manual: Vec::new(),
        notes: vec![
            "`agy mcp add|remove` rewrites mcp_config.json without its comments.".to_owned(),
            "In tasks, Antigravity denies shell commands that no allow rule in its settings.json covers, since nobody can answer a prompt.".to_owned(),
        ],
    }
}

/// A headless `agy` run in the task folder: the instruction on standard
/// input, typed NDJSON out ending with `{"event": "result"}`. `--sandbox`
/// restricts its terminal; no `--mode`, so edits in the worktree go through
/// and shell commands without an allow rule are denied.
pub fn executor() -> Executor {
    Executor {
        harness: "antigravity".to_owned(),
        program: "agy".to_owned(),
        args: ["--sandbox", "--output-format", "stream-json"]
            .map(str::to_owned)
            .to_vec(),
        input: Input::Stdin,
        output: task::Output::ResultEvent,
        aliases: vec!["agy".to_owned()],
        // These would skip the hooks and rules that carry Igris's policies.
        refused: vec![
            "--dangerously-skip-permissions".to_owned(),
            "--mode=auto".to_owned(),
            // Igris passes its own, carrying the person's rules too.
            "--settings".to_owned(),
        ],
        policy_args: Some(policy_args),
        model_flag: Some("--model".to_owned()),
    }
}

/// The project's deny and ask rules for one task, with the person's own
/// permissions from `~/.gemini/antigravity-cli/settings.json`.
fn policy_args(
    rules: &[igris::domain::policy::PolicyRules],
    task_dir: &Path,
) -> Result<task::TaskPolicy, String> {
    let home = std::env::var_os("USERPROFILE")
        .filter(|home| !home.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|home| !home.is_empty()))
        .ok_or("cannot find the home directory for Antigravity's settings.json")?;
    rules::task_policy(
        rules,
        task_dir,
        &Path::new(&home).join(".gemini/antigravity-cli/settings.json"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_profile_reaches_the_harness_with_its_documented_flag() {
        // Source: antigravity.google/docs/cli/reference: --model (agy 1.2 and later; 1.0 builds lack it).
        assert_eq!(executor().model_flag.as_deref(), Some("--model"));
    }
    use harness::setup::Format;
    use serde_json::json;

    #[test]
    fn setup_owns_its_named_hook_and_its_mcp_server_only() {
        let setup = setup(
            "C:/Program Files/igris/igris.exe",
            Path::new("C:/u/.gemini"),
        );
        assert!(setup.registrations.is_empty() && setup.manual.is_empty());
        let hooks = &setup.files[0];
        assert_eq!(hooks.path, Path::new("C:/u/.gemini/config/hooks.json"));
        assert_eq!(hooks.format, Format::Json);
        assert!(hooks.lists.is_empty());
        assert_eq!(hooks.keys.len(), 1);
        assert_eq!(hooks.keys[0].path, ["igris"]);
        let quoted = "\"C:/Program Files/igris/igris.exe\"";
        let handler = |args: &str| json!({"type": "command", "command": format!("{quoted} {args}"), "timeout": 10});
        assert_eq!(
            hooks.keys[0].value,
            json!({
                "SessionStart": [handler("hook session-start --harness antigravity")],
                "PreToolUse": [{"matcher": "*", "hooks": [handler("hook pre-tool-use --harness antigravity")]}],
                "Stop": [handler("hook observe --harness antigravity")],
            })
        );
        let mcp = &setup.files[1];
        assert_eq!(mcp.path, Path::new("C:/u/.gemini/config/mcp_config.json"));
        assert_eq!(mcp.keys[0].path, ["mcpServers", "igris"]);
        assert_eq!(
            mcp.keys[0].value,
            json!({"command": "C:/Program Files/igris/igris.exe", "args": ["mcp", "serve"]})
        );
        assert!(
            setup.gaps.iter().any(|gap| gap.contains("fail open")),
            "{:?}",
            setup.gaps
        );
    }

    #[test]
    fn a_task_run_reads_stdin_prints_stream_json_and_refuses_bypasses() {
        let executor = executor();
        assert_eq!(executor.program, "agy");
        assert_eq!(executor.input, Input::Stdin);
        assert_eq!(executor.output, task::Output::ResultEvent);
        let args = executor.command_line(&[], "r.txt", "C:/w", "do it");
        assert_eq!(args, ["--sandbox", "--output-format", "stream-json"]);
        assert!(!args.iter().any(|arg| arg == "-p" || arg == "--mode"));
        for bypass in [
            vec!["--dangerously-skip-permissions".to_owned()],
            vec!["--mode".to_owned(), "auto".to_owned()],
            vec!["--settings".to_owned(), "{}".to_owned()],
        ] {
            assert!(task::refused_in(&executor.refused, &bypass).is_some());
        }
        assert_eq!(executor.aliases, ["agy"]);
        assert_eq!(HARNESS.aliases, ["agy"]);
        assert!(executor.policy_args.is_some());
    }
}
