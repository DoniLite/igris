//! Antigravity CLI (`agy`), spec 0013. A1: the harness descriptor and its
//! headless task run. Setup (MCP registration, the `igris` named hook in
//! `hooks.json`, the rules file) and policies come in A2 and A3.

use harness::Harness;
use harness::setup::Setup;
use igris::domain::task::{self, Executor, Input};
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
};

/// User-level setup: not written yet (spec 0013 A2).
pub fn setup(exe: &str, _home: &Path) -> Setup {
    Setup {
        harness: "antigravity",
        files: Vec::new(),
        registrations: Vec::new(),
        manual: vec![format!(
            "Register the Igris MCP server with Antigravity: agy mcp add igris \"{exe}\" mcp serve"
        )],
        notes: vec![
            "Igris's hooks and policies for Antigravity come with its next release (spec 0013 A2, A3).".to_owned(),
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
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        ] {
            assert!(task::refused_in(&executor.refused, &bypass).is_some());
        }
        assert_eq!(executor.aliases, ["agy"]);
        assert_eq!(HARNESS.aliases, ["agy"]);
    }
}
