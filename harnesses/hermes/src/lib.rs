//! Hermes Agent setup. Hermes keeps its MCP servers and hooks in
//! `config.yaml`, which Igris does not rewrite (a YAML rewrite would drop
//! comments), and asks for consent the first time it sees a hook command.
//! Setup therefore prints the entries to add.

use harness::Harness;
use harness::command_line;
use harness::setup::Setup;
use igris::domain::task::{self, Executor, Input};
use std::path::Path;

/// This harness, for the CLI's table of harnesses.
pub const HARNESS: Harness = Harness {
    name: "hermes",
    aliases: &[],
    config_var: Some("HERMES_HOME"),
    config_home: &[".hermes"],
    windows_local_data: Some("hermes"),
    setup,
    executor: Some(executor),
    adapter: None,
    skill_commands: None,
    skills: Some(harness::SkillFolders {
        user: "skills/igris",
        legacy_user: None,
        project: None,
    }),
    mcp: Some(harness::mcp::McpFormat {
        style: harness::mcp::McpStyle::Hermes,
        user_file: None,
        project_file: None,
        key: &["mcp_servers"],
    }),
};

/// User-level setup: the snippet to add to `config.yaml`.
pub fn setup(exe: &str, home: &Path) -> Setup {
    let hook = command_line(exe, &["hook", "pre-tool-use", "--harness", "hermes"]);
    let observe = command_line(exe, &["hook", "observe", "--harness", "hermes"]);
    Setup {
        harness: "hermes",
        gaps: Vec::new(),
        files: Vec::new(),
        registrations: Vec::new(),
        manual: vec![format!(
            "Add to {}:\nmcp_servers:\n  igris:\n    command: \"{exe}\"\n    args: [\"mcp\", \"serve\"]\nhooks:\n  pre_tool_call:\n    - matcher: \"terminal|write_file|patch|read_file|search_files\"\n      command: '{hook}'\n      timeout: 10\n      fail_closed: true\n  on_session_start:\n    - command: '{observe}'\n  on_session_end:\n    - command: '{observe}'\napprovals:\n  tools:\n    \"mcp*igris_node_grant\": ask",
            home.join("config.yaml").display()
        )],
        notes: vec![
            "Hermes asks for consent the first time it runs each hook command: start one interactive `hermes` session to approve them, or a task run without a terminal skips them.".to_owned(),
            "Hermes's execute_code tool runs Python that Igris cannot judge; Igris gives it no objection.".to_owned(),
            "Hermes cannot add context at session start; keep the igris_context instruction line in its instructions.".to_owned(),
        ],
    }
}

/// A one-shot Hermes chat: the instruction from standard input
/// (`--query-file -`), run in the task folder (`--in`), JSONL out ending
/// with a `result` event.
pub fn executor() -> Executor {
    Executor {
        harness: "hermes".to_owned(),
        program: "hermes".to_owned(),
        args: [
            "chat",
            "--query-file",
            "-",
            "--format",
            "stream-json",
            "--in",
            "{workdir}",
        ]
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
        // Source: hermes-agent.nousresearch.com/docs/reference/cli-commands: hermes chat --model, -m.
        assert_eq!(executor().model_flag.as_deref(), Some("--model"));
    }

    #[test]
    fn hermes_setup_is_a_snippet_for_config_yaml() {
        let setup = setup("C:/bin/igris.exe", Path::new("C:/home/.hermes"));
        assert!(setup.files.is_empty());
        let snippet = &setup.manual[0];
        assert!(
            snippet.contains("config.yaml")
                && snippet.contains("mcp_servers:")
                && snippet.contains("pre_tool_call:"),
            "{snippet}"
        );
        assert!(
            snippet.contains("C:/bin/igris.exe hook pre-tool-use --harness hermes"),
            "{snippet}"
        );
        // Granting from the chat asks first, whichever name Hermes gives the tool.
        assert!(
            snippet.contains("approvals:\n  tools:\n    \"mcp*igris_node_grant\": ask"),
            "{snippet}"
        );
        // An Igris failure blocks the call, as the docs promise.
        assert!(
            snippet.contains("fail_closed: true") && snippet.contains("timeout: 10"),
            "{snippet}"
        );
        assert!(
            snippet.contains("on_session_start:")
                && snippet.contains("on_session_end:")
                && snippet.contains("C:/bin/igris.exe hook observe --harness hermes"),
            "{snippet}"
        );
    }
}
