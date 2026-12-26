//! Translates harness hook payloads: pre-tool payloads into Igris actions
//! and decisions back into each harness's response, and session-start
//! payloads into the context package the harness adds for the model.
//!
//! Unknown tools produce no action: Igris has no opinion on them. A harness
//! whose hooks cannot ask for confirmation receives a block for `Ask`, which
//! only ever tightens what the harness would do.

use igris::domain::policy::{Action, Decision};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness {
    ClaudeCode,
    Codex,
    Hermes,
    Antigravity,
}

impl Harness {
    pub const ALL: [Harness; 4] = [
        Harness::ClaudeCode,
        Harness::Codex,
        Harness::Hermes,
        Harness::Antigravity,
    ];

    /// The environment variable through which the harness gives its
    /// session id, the one its hooks report, to the processes it starts,
    /// MCP servers included, where it does.
    pub fn session_variable(self) -> Option<&'static str> {
        match self {
            Harness::ClaudeCode => Some("CLAUDE_CODE_SESSION_ID"),
            Harness::Codex => Some("CODEX_THREAD_ID"),
            Harness::Hermes | Harness::Antigravity => None,
        }
    }

    /// The bytes of context its session-start hook may add: Claude Code
    /// caps `additionalContext` at 10,000 characters, Codex at 2,500
    /// tokens by default. Hermes adds none; its size is only a bound.
    pub fn session_context_limit(self) -> usize {
        match self {
            Harness::ClaudeCode => 9_500,
            Harness::Codex | Harness::Hermes | Harness::Antigravity => 8 * 1024,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "claude-code",
            Harness::Codex => "codex",
            Harness::Hermes => "hermes",
            Harness::Antigravity => "antigravity",
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "claude-code" => Ok(Harness::ClaudeCode),
            "codex" => Ok(Harness::Codex),
            "hermes" => Ok(Harness::Hermes),
            "antigravity" | "agy" => Ok(Harness::Antigravity),
            _ => Err(format!(
                "unsupported harness `{name}`; supported: claude-code, codex, hermes, antigravity"
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolAction {
    Read(String),
    Write(String),
    Command(String),
}

impl ToolAction {
    pub fn as_action(&self) -> Action<'_> {
        match self {
            ToolAction::Read(path) => Action::Read(path),
            ToolAction::Write(path) => Action::Write(path),
            ToolAction::Command(command) => Action::Command(command),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub cwd: String,
    pub actions: Vec<ToolAction>,
}

/// Parses a pre-tool hook payload: `cwd`, `tool_name` and `tool_input`,
/// common to the three supported harnesses.
pub fn parse(harness: Harness, input: &str) -> Result<Request, String> {
    let payload: Value =
        serde_json::from_str(input).map_err(|error| format!("invalid hook payload: {error}"))?;
    let cwd = payload
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .ok_or("hook payload has no `cwd`")?
        .to_owned();
    // Antigravity nests the call: `toolCall: {name, args}`.
    let (tool, input) = match harness {
        Harness::Antigravity => (
            payload
                .pointer("/toolCall/name")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            payload
                .pointer("/toolCall/args")
                .cloned()
                .unwrap_or(Value::Null),
        ),
        _ => (
            payload
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            payload.get("tool_input").cloned().unwrap_or(Value::Null),
        ),
    };
    let actions = match kind(harness, tool) {
        Kind::Read => path(&input).map(ToolAction::Read).into_iter().collect(),
        Kind::Write => path(&input).map(ToolAction::Write).into_iter().collect(),
        Kind::Command => command(&input)
            .map(ToolAction::Command)
            .into_iter()
            .collect(),
        Kind::Patch => patch_paths(&input)
            .into_iter()
            .map(ToolAction::Write)
            .collect(),
        Kind::Unknown => Vec::new(),
    };
    Ok(Request { cwd, actions })
}

/// Renders a decision as the harness's hook stdout. `NoObjection` leaves
/// the harness to its own permission flow.
pub fn render(harness: Harness, decision: &Decision) -> String {
    let blocked = |reason: &str| match harness {
        Harness::Hermes => serde_json::json!({"decision": "block", "reason": reason}),
        Harness::Antigravity => serde_json::json!({"decision": "deny", "reason": reason}),
        Harness::ClaudeCode | Harness::Codex => pre_tool_use("deny", reason),
    };
    match (harness, decision) {
        // Antigravity parses answers strictly: only `decision` and
        // `reason`, and `{}` for its own permission checks.
        (Harness::Hermes | Harness::Antigravity, Decision::NoObjection) => "{}".to_owned(),
        (Harness::Antigravity, Decision::Ask(reason)) => {
            serde_json::json!({"decision": "ask", "reason": reason}).to_string()
        }
        (_, Decision::NoObjection) => String::new(),
        (_, Decision::Deny(reason)) => blocked(reason).to_string(),
        (Harness::ClaudeCode, Decision::Ask(reason)) => pre_tool_use("ask", reason).to_string(),
        (_, Decision::Ask(reason)) => blocked(&format!(
            "{reason}; this harness's hooks cannot ask for confirmation, so Igris blocks the call: \
             run it yourself or change the policy"
        ))
        .to_string(),
    }
}

fn pre_tool_use(decision: &str, reason: &str) -> Value {
    serde_json::json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": decision,
        "permissionDecisionReason": reason,
    }})
}

enum Kind {
    Read,
    Write,
    Command,
    Patch,
    Unknown,
}

fn kind(harness: Harness, tool: &str) -> Kind {
    match (harness, tool) {
        (Harness::ClaudeCode, "Read" | "Grep" | "Glob") => Kind::Read,
        (Harness::ClaudeCode, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") => Kind::Write,
        (Harness::ClaudeCode, "Bash") => Kind::Command,
        (Harness::Codex, "Bash" | "exec_command" | "shell") => Kind::Command,
        (Harness::Codex, "apply_patch" | "Edit" | "Write") => Kind::Patch,
        (Harness::Hermes, "read_file" | "search_files") => Kind::Read,
        (Harness::Hermes, "write_file" | "patch") => Kind::Write,
        (Harness::Hermes, "terminal") => Kind::Command,
        (Harness::Antigravity, "read_file" | "view_file") => Kind::Read,
        (
            Harness::Antigravity,
            "write_file"
            | "edit_file"
            | "write_to_file"
            | "replace_file_content"
            | "multi_replace_file_content",
        ) => Kind::Write,
        (Harness::Antigravity, "run_command") => Kind::Command,
        _ => Kind::Unknown,
    }
}

fn path(input: &Value) -> Option<String> {
    [
        "file_path",
        "notebook_path",
        "path",
        "Path",
        "TargetFile",
        "AbsolutePath",
    ]
    .iter()
    .find_map(|key| input.get(key).and_then(Value::as_str))
    .filter(|path| !path.is_empty())
    .map(str::to_owned)
}

fn command(input: &Value) -> Option<String> {
    match input.get("command").or_else(|| input.get("CommandLine"))? {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => {
            let words: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
            // `bash -lc "<script>"` and similar wrappers: check the script.
            match words.as_slice() {
                [shell, flag, script]
                    if matches!(*shell, "bash" | "sh" | "zsh") && matches!(*flag, "-c" | "-lc") =>
                {
                    Some((*script).to_owned())
                }
                _ => Some(words.join(" ")),
            }
        }
        _ => None,
    }
}

/// Collects the files an `apply_patch` call touches from any string field.
fn patch_paths(input: &Value) -> Vec<String> {
    const MARKERS: [&str; 4] = [
        "*** Add File: ",
        "*** Update File: ",
        "*** Delete File: ",
        "*** Move to: ",
    ];
    let mut texts = Vec::new();
    collect_strings(input, &mut texts);
    let mut paths: Vec<String> = Vec::new();
    for text in texts {
        for line in text.lines() {
            if let Some(path) = MARKERS.iter().find_map(|marker| line.strip_prefix(marker)) {
                let path = path.trim().to_owned();
                if !path.is_empty() && !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    if let Some(path) = path(input)
        && !paths.contains(&path)
    {
        paths.push(path);
    }
    paths
}

fn collect_strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        Value::Object(map) => map.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}

/// Who a hook payload comes from: the harness session and, inside a
/// subagent, the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub session: String,
    pub agent: Option<String>,
    pub agent_type: Option<String>,
    pub event: String,
    pub cwd: Option<String>,
}

/// Reads the session identity common to Claude Code, Codex, and Hermes
/// payloads. Nothing when the payload names no session.
pub fn identity(input: &str) -> Option<Identity> {
    let payload: Value = serde_json::from_str(input).ok()?;
    let text = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    if let Some(conversation) = text("conversationId") {
        // Antigravity: a subagent runs its own conversation under the root.
        let root = text("rootConversationId").unwrap_or_else(|| conversation.clone());
        return Some(Identity {
            agent: (conversation != root).then_some(conversation),
            session: root,
            agent_type: None,
            event: text("hookEventName").unwrap_or_default(),
            cwd: text("cwd"),
        });
    }
    Some(Identity {
        session: text("session_id")?,
        agent: text("agent_id"),
        agent_type: text("agent_type"),
        event: common_event(&text("hook_event_name").unwrap_or_default()).to_owned(),
        cwd: text("cwd"),
    })
}

/// Hermes names its hook events after its plugin hooks; Igris uses the
/// names Claude Code and Codex share.
fn common_event(event: &str) -> &str {
    match event {
        "on_session_start" => "SessionStart",
        "on_session_end" => "SessionEnd",
        "pre_tool_call" => "PreToolUse",
        other => other,
    }
}

/// The pre-tool answer that stops a session or subagent. Claude Code also
/// ends the turn (`continue: false`), which inside a subagent ends only
/// that subagent; Codex does not support it on pre-tool hooks.
pub fn render_stop(harness: Harness, message: &str) -> String {
    match harness {
        Harness::ClaudeCode => {
            let mut answer = pre_tool_use("deny", message);
            answer["continue"] = Value::Bool(false);
            answer["stopReason"] = Value::String(message.to_owned());
            answer.to_string()
        }
        Harness::Codex => pre_tool_use("deny", message).to_string(),
        Harness::Hermes => serde_json::json!({"decision": "block", "reason": message}).to_string(),
        Harness::Antigravity => {
            serde_json::json!({"decision": "deny", "reason": message}).to_string()
        }
    }
}

/// The pre-tool answer when Igris itself fails, for a harness whose hooks
/// let a call through on a failing hook (Antigravity): a block, rather
/// than a check silently skipped. Other harnesses keep their own failure
/// setting.
pub fn render_failure(harness: Harness, error: &str) -> Option<String> {
    (harness == Harness::Antigravity).then(|| {
        serde_json::json!({
            "decision": "deny",
            "reason": format!(
                "Igris could not decide ({error}); it blocks the call rather than let it through unchecked"
            ),
        })
        .to_string()
    })
}

/// The working directory of a session-start hook payload.
pub fn session_start_cwd(harness: Harness, input: &str) -> Result<String, String> {
    if harness == Harness::Hermes {
        return Err("Hermes session-start hooks cannot add context; instruct the agent to call `igris_context` instead".into());
    }
    let payload: Value =
        serde_json::from_str(input).map_err(|error| format!("invalid hook payload: {error}"))?;
    payload
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "hook payload has no `cwd`".to_owned())
}

/// The session-start hook response that adds `context` for the model and
/// shows `message` to the person where the harness documents a field for
/// it (`systemMessage` in Claude Code and Codex; spec 0025 R4).
pub fn render_session_start_with(harness: Harness, context: &str, message: Option<&str>) -> String {
    let message = message.filter(|text| !text.is_empty());
    let shows_message = matches!(harness, Harness::ClaudeCode | Harness::Codex);
    let Some(message) = message.filter(|_| shows_message) else {
        return render_session_start(harness, context);
    };
    let mut output = serde_json::json!({"systemMessage": message});
    if !context.is_empty() {
        output["hookSpecificOutput"] =
            serde_json::json!({"hookEventName": "SessionStart", "additionalContext": context});
    }
    output.to_string()
}

/// The session-start hook response that adds `context` for the model.
/// Empty context produces no output.
pub fn render_session_start(harness: Harness, context: &str) -> String {
    if harness == Harness::Antigravity {
        // Antigravity wants valid JSON every time, and adds context as an
        // injected system message.
        if context.is_empty() {
            return "{}".to_owned();
        }
        return serde_json::json!({"injectSteps": [{"systemMessage": {"systemMessage": context}}]})
            .to_string();
    }
    if context.is_empty() {
        return String::new();
    }
    serde_json::json!({"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":context}}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_message_for_the_person_rides_along_where_the_harness_shows_it() {
        for harness in [Harness::ClaudeCode, Harness::Codex] {
            let output: Value =
                serde_json::from_str(&render_session_start_with(harness, "ctx", Some("Igris: x")))
                    .expect("json");
            assert_eq!(output["systemMessage"], "Igris: x");
            assert_eq!(output["hookSpecificOutput"]["additionalContext"], "ctx");
            let alone: Value =
                serde_json::from_str(&render_session_start_with(harness, "", Some("Igris: x")))
                    .expect("json");
            assert_eq!(alone, json!({"systemMessage": "Igris: x"}));
        }
        assert_eq!(
            render_session_start_with(Harness::Antigravity, "ctx", Some("Igris: x")),
            render_session_start(Harness::Antigravity, "ctx"),
            "no documented field: the package carries the notices"
        );
        assert_eq!(render_session_start_with(Harness::ClaudeCode, "", None), "");
    }

    #[test]
    fn session_context_stays_under_each_harness_cap() {
        assert!(Harness::ClaudeCode.session_context_limit() < 10_000);
        assert!(Harness::Codex.session_context_limit() <= 2_500 * 4);
    }

    #[test]
    fn identities_name_the_session_and_the_subagent() {
        let main =
            json!({"session_id":"s1","hook_event_name":"PreToolUse","cwd":"C:/w"}).to_string();
        let inside = json!({"session_id":"s1","agent_id":"a7","agent_type":"Explore","hook_event_name":"SubagentStart"}).to_string();
        assert_eq!(
            identity(&main),
            Some(Identity {
                session: "s1".into(),
                agent: None,
                agent_type: None,
                event: "PreToolUse".into(),
                cwd: Some("C:/w".into()),
            })
        );
        let inside = identity(&inside).expect("identity");
        assert_eq!(inside.agent.as_deref(), Some("a7"));
        assert_eq!(inside.agent_type.as_deref(), Some("Explore"));
        assert_eq!(identity(r#"{"cwd":"C:/w"}"#), None);
        assert_eq!(identity("not json"), None);
    }

    #[test]
    fn stops_use_each_harness_deny() {
        let claude: Value =
            serde_json::from_str(&render_stop(Harness::ClaudeCode, "stopped by cli: x")).unwrap();
        assert_eq!(claude["hookSpecificOutput"]["permissionDecision"], "deny");
        assert_eq!(
            claude["hookSpecificOutput"]["permissionDecisionReason"],
            "stopped by cli: x"
        );
        assert_eq!(claude["continue"], false);
        let codex: Value = serde_json::from_str(&render_stop(Harness::Codex, "m")).unwrap();
        assert_eq!(codex["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(
            codex.get("continue").is_none(),
            "Codex pre-tool hooks do not support continue"
        );
        let hermes: Value = serde_json::from_str(&render_stop(Harness::Hermes, "m")).unwrap();
        assert_eq!(hermes["decision"], "block");
    }

    #[test]
    fn session_start_reads_the_cwd_of_claude_code_and_codex() {
        let payload = json!({"session_id":"s","cwd":"C:/w/app","hook_event_name":"SessionStart","source":"startup"}).to_string();
        for harness in [Harness::ClaudeCode, Harness::Codex] {
            assert_eq!(
                session_start_cwd(harness, &payload).expect("cwd"),
                "C:/w/app"
            );
        }
        assert!(session_start_cwd(Harness::Codex, "{}").is_err());
    }

    #[test]
    fn hermes_session_start_hooks_cannot_add_context() {
        let payload = json!({"cwd":"C:/w"}).to_string();
        let error = session_start_cwd(Harness::Hermes, &payload).expect_err("refused");
        assert!(error.contains("igris_context"), "{error}");
    }

    #[test]
    fn session_start_context_is_additional_context() {
        for harness in [Harness::ClaudeCode, Harness::Codex] {
            let output: Value =
                serde_json::from_str(&render_session_start(harness, "# Igris context\nline"))
                    .expect("json");
            assert_eq!(
                output["hookSpecificOutput"]["hookEventName"],
                "SessionStart"
            );
            assert_eq!(
                output["hookSpecificOutput"]["additionalContext"],
                "# Igris context\nline"
            );
        }
        assert_eq!(render_session_start(Harness::ClaudeCode, ""), "");
    }

    fn actions(harness: Harness, tool: &str, input: Value) -> Vec<ToolAction> {
        let payload =
            json!({"cwd": "C:/Projects/Gurren/app", "tool_name": tool, "tool_input": input});
        parse(harness, &payload.to_string())
            .expect("payload parses")
            .actions
    }

    fn read(path: &str) -> ToolAction {
        ToolAction::Read(path.to_owned())
    }

    fn write(path: &str) -> ToolAction {
        ToolAction::Write(path.to_owned())
    }

    fn command(text: &str) -> ToolAction {
        ToolAction::Command(text.to_owned())
    }

    #[test]
    fn the_working_directory_is_taken_from_the_payload() {
        let payload = json!({"cwd": "C:/w", "tool_name": "Bash", "tool_input": {"command": "ls"}});
        let request = parse(Harness::ClaudeCode, &payload.to_string()).expect("parses");
        assert_eq!(request.cwd, "C:/w");
    }

    #[test]
    fn a_payload_without_a_working_directory_is_an_error() {
        let payload = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
        assert!(parse(Harness::ClaudeCode, &payload.to_string()).is_err());
        assert!(parse(Harness::ClaudeCode, "not json").is_err());
    }

    #[test]
    fn claude_code_file_tools_map_to_reads_and_writes() {
        let h = Harness::ClaudeCode;
        assert_eq!(
            actions(h, "Read", json!({"file_path": "a.rs"})),
            vec![read("a.rs")]
        );
        assert_eq!(
            actions(h, "Edit", json!({"file_path": "a.rs"})),
            vec![write("a.rs")]
        );
        assert_eq!(
            actions(h, "Write", json!({"file_path": "b.rs"})),
            vec![write("b.rs")]
        );
        assert_eq!(
            actions(h, "NotebookEdit", json!({"notebook_path": "n.ipynb"})),
            vec![write("n.ipynb")]
        );
        assert_eq!(
            actions(h, "Grep", json!({"pattern": "x", "path": "src"})),
            vec![read("src")]
        );
        assert!(actions(h, "Grep", json!({"pattern": "x"})).is_empty());
    }

    #[test]
    fn claude_code_bash_maps_to_a_command() {
        assert_eq!(
            actions(Harness::ClaudeCode, "Bash", json!({"command": "git push"})),
            vec![command("git push")]
        );
    }

    #[test]
    fn an_unknown_tool_produces_no_action() {
        assert!(actions(Harness::ClaudeCode, "WebFetch", json!({"url": "https://x"})).is_empty());
    }

    #[test]
    fn codex_shell_commands_are_read_from_a_string_or_an_argument_list() {
        assert_eq!(
            actions(Harness::Codex, "Bash", json!({"command": "git push"})),
            vec![command("git push")]
        );
        assert_eq!(
            actions(
                Harness::Codex,
                "exec_command",
                json!({"command": ["bash", "-lc", "git push origin"]})
            ),
            vec![command("git push origin")]
        );
        assert_eq!(
            actions(
                Harness::Codex,
                "Bash",
                json!({"command": ["git", "status"]})
            ),
            vec![command("git status")]
        );
    }

    #[test]
    fn codex_patches_name_every_file_they_touch() {
        let patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-x\n+y\n*** Add File: src/b.rs\n+z\n*** Delete File: old.rs\n*** Update File: c.rs\n*** Move to: d.rs\n*** End Patch\n";
        assert_eq!(
            actions(Harness::Codex, "apply_patch", json!({"input": patch})),
            vec![
                write("src/a.rs"),
                write("src/b.rs"),
                write("old.rs"),
                write("c.rs"),
                write("d.rs")
            ]
        );
    }

    #[test]
    fn hermes_tools_map_to_actions() {
        let h = Harness::Hermes;
        assert_eq!(
            actions(h, "terminal", json!({"command": "git push"})),
            vec![command("git push")]
        );
        assert_eq!(
            actions(h, "write_file", json!({"path": "a.rs"})),
            vec![write("a.rs")]
        );
        assert_eq!(
            actions(h, "patch", json!({"path": "a.rs"})),
            vec![write("a.rs")]
        );
        assert_eq!(
            actions(h, "read_file", json!({"path": "a.rs"})),
            vec![read("a.rs")]
        );
    }

    fn json_of(stdout: &str) -> Value {
        serde_json::from_str(stdout).expect("stdout is JSON")
    }

    #[test]
    fn claude_code_receives_deny_and_ask_decisions() {
        let denied = render(Harness::ClaudeCode, &Decision::Deny("no".into()));
        let value = json_of(&denied);
        assert_eq!(value["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        assert_eq!(value["hookSpecificOutput"]["permissionDecision"], "deny");
        assert_eq!(
            value["hookSpecificOutput"]["permissionDecisionReason"],
            "no"
        );
        let asked = render(Harness::ClaudeCode, &Decision::Ask("confirm".into()));
        assert_eq!(
            json_of(&asked)["hookSpecificOutput"]["permissionDecision"],
            "ask"
        );
    }

    #[test]
    fn no_objection_lets_claude_code_follow_its_own_permissions() {
        assert_eq!(render(Harness::ClaudeCode, &Decision::NoObjection), "");
    }

    #[test]
    fn codex_cannot_ask_so_a_confirmation_becomes_a_denial() {
        let asked = render(Harness::Codex, &Decision::Ask("confirm".into()));
        let value = json_of(&asked);
        assert_eq!(value["hookSpecificOutput"]["permissionDecision"], "deny");
        let reason = value["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap();
        assert!(reason.contains("confirm"), "{reason}");
    }

    #[test]
    fn hermes_receives_a_block_or_an_empty_object() {
        let denied = render(Harness::Hermes, &Decision::Deny("no".into()));
        assert_eq!(json_of(&denied)["decision"], "block");
        assert_eq!(json_of(&denied)["reason"], "no");
        let asked = render(Harness::Hermes, &Decision::Ask("confirm".into()));
        assert_eq!(json_of(&asked)["decision"], "block");
        let allowed = render(Harness::Hermes, &Decision::NoObjection);
        assert_eq!(allowed, "{}");
    }

    #[test]
    fn hermes_events_take_the_common_names() {
        let end =
            json!({"session_id":"h1","hook_event_name":"on_session_end","cwd":"C:/w"}).to_string();
        assert_eq!(identity(&end).expect("identity").event, "SessionEnd");
        let start = json!({"session_id":"h1","hook_event_name":"on_session_start"}).to_string();
        assert_eq!(identity(&start).expect("identity").event, "SessionStart");
        let tool = json!({"session_id":"h1","hook_event_name":"pre_tool_call"}).to_string();
        assert_eq!(identity(&tool).expect("identity").event, "PreToolUse");
    }

    /// An Antigravity payload as `agy` 1.6.3 sends it (camelCase, the tool
    /// under `toolCall`).
    fn agy(tool: &str, args: Value) -> String {
        json!({
            "conversationId": "c2", "rootConversationId": "c1",
            "hookEventName": "PreToolUse", "cwd": "C:/w", "stepIdx": 3,
            "workspacePaths": ["C:/w"], "modelName": "m",
            "toolCall": {"id": "call_1", "name": tool, "args": args},
        })
        .to_string()
    }

    #[test]
    fn antigravity_tools_map_to_actions() {
        let read = parse(
            Harness::Antigravity,
            &agy("read_file", json!({"Path": "C:/w/.env"})),
        );
        assert_eq!(
            read.expect("read"),
            Request {
                cwd: "C:/w".into(),
                actions: vec![ToolAction::Read("C:/w/.env".into())]
            }
        );
        for (tool, args) in [
            ("write_file", json!({"Path": "C:/w/a.txt", "Content": "x"})),
            (
                "edit_file",
                json!({"Path": "C:/w/a.txt", "Target": "a", "Replacement": "b"}),
            ),
            ("write_to_file", json!({"TargetFile": "C:/w/a.txt"})),
        ] {
            let request = parse(Harness::Antigravity, &agy(tool, args)).expect("write");
            assert_eq!(
                request.actions,
                vec![ToolAction::Write("C:/w/a.txt".into())],
                "{tool}"
            );
        }
        let command = parse(
            Harness::Antigravity,
            &agy(
                "run_command",
                json!({"CommandLine": "git push", "WaitMsBeforeAsync": 5000}),
            ),
        );
        assert_eq!(
            command.expect("command").actions,
            vec![ToolAction::Command("git push".into())]
        );
        let unknown = parse(
            Harness::Antigravity,
            &agy("search_web", json!({"Query": "x"})),
        );
        assert!(unknown.expect("unknown").actions.is_empty());
    }

    #[test]
    fn antigravity_receives_only_a_decision_and_a_reason() {
        assert_eq!(render(Harness::Antigravity, &Decision::NoObjection), "{}");
        let denied = json_of(&render(
            Harness::Antigravity,
            &Decision::Deny("no .env".into()),
        ));
        assert_eq!(denied, json!({"decision": "deny", "reason": "no .env"}));
        let asked = json_of(&render(
            Harness::Antigravity,
            &Decision::Ask("push?".into()),
        ));
        assert_eq!(asked, json!({"decision": "ask", "reason": "push?"}));
        let stop = json_of(&render_stop(Harness::Antigravity, "stopped"));
        assert_eq!(stop, json!({"decision": "deny", "reason": "stopped"}));
        assert_eq!(
            render_failure(Harness::Antigravity, "boom")
                .as_deref()
                .map(json_of),
            Some(
                json!({"decision": "deny", "reason": "Igris could not decide (boom); it blocks the call rather than let it through unchecked"})
            )
        );
        assert_eq!(render_failure(Harness::ClaudeCode, "boom"), None);
    }

    #[test]
    fn antigravity_sessions_and_subagents_come_from_conversation_ids() {
        let who = identity(&agy("read_file", json!({}))).expect("identity");
        assert_eq!(who.session, "c1");
        assert_eq!(who.agent.as_deref(), Some("c2"));
        assert_eq!(who.event, "PreToolUse");
        assert_eq!(who.cwd.as_deref(), Some("C:/w"));
        let main = json!({"conversationId": "c1", "rootConversationId": "c1", "hookEventName": "SessionStart", "cwd": "C:/w"}).to_string();
        assert_eq!(identity(&main).expect("main").agent, None);
        assert_eq!(
            session_start_cwd(Harness::Antigravity, &main).as_deref(),
            Ok("C:/w")
        );
    }

    #[test]
    fn antigravity_context_arrives_as_an_injected_system_message() {
        let answer = json_of(&render_session_start(Harness::Antigravity, "the package"));
        assert_eq!(
            answer,
            json!({"injectSteps": [{"systemMessage": {"systemMessage": "the package"}}]})
        );
        assert_eq!(render_session_start(Harness::Antigravity, ""), "{}");
        assert_eq!(Harness::parse("agy"), Ok(Harness::Antigravity));
        assert_eq!(Harness::parse("antigravity"), Ok(Harness::Antigravity));
    }
}
