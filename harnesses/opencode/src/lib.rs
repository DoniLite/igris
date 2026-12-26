//! OpenCode adapter: translates Igris policies into OpenCode V2 `policies`
//! statements in a project's `.opencode/opencode.json`.
//!
//! OpenCode policies only tighten what permissions allow, never prompt, and
//! outrank permissions, so denials are written as `tool.use` deny
//! statements. Confirmation rules can only be expressed as `permissions`
//! entries, where a later matching rule can lift them; that gap is reported.

use harness::Harness;
use harness::ManagedKey;
use harness::setup::{Format, Setup, SetupFile};
use harness::{Adapter, ManagedList, Output, Rendered};
use igris::domain::policy::PolicyRules;
use igris::domain::task::{self, Executor, Input};
use serde_json::{Value, json};
use std::path::Path;

/// This harness, for the CLI's table of harnesses.
pub const HARNESS: Harness = Harness {
    name: "opencode",
    aliases: &[],
    config_var: None,
    config_home: &[".config", "opencode"],
    windows_local_data: None,
    setup,
    executor: Some(executor),
    adapter: Some(ADAPTER),
    skill_commands: Some(harness::SkillCommands {
        // OpenCode reads skills but offers commands from this folder
        // (opencode.ai/docs/commands); MCP prompts reach it as `igris:...`.
        folder: "commands",
        builtin: &[
            "compact", "connect", "details", "editor", "exit", "export", "help", "init", "models",
            "new", "redo", "sessions", "share", "themes", "undo", "unshare",
        ],
    }),
    skills: Some(harness::SkillFolders {
        user: "skills",
        legacy_user: None,
        project: Some(".agents/skills"),
    }),
    mcp: Some(harness::mcp::McpFormat {
        style: harness::mcp::McpStyle::OpenCode,
        user_file: Some("opencode.json"),
        project_file: Some("opencode.json"),
        key: &["mcp", "servers"],
    }),
};

pub const ADAPTER: Adapter = Adapter {
    name: "opencode",
    config_file: |root| root.join(".opencode").join("opencode.json"),
    render,
};

fn render(policy: &PolicyRules) -> Result<Rendered, String> {
    let mut statements = Vec::new();
    let mut permissions = Vec::new();
    let mut gaps = Vec::new();

    let mut paths = Vec::new();
    for pattern in &policy.paths.deny {
        paths.extend(path_patterns(pattern)?);
    }
    for action in ["read", "edit"] {
        for path in &paths {
            statements.push(deny(&format!("{action}:{path}")));
        }
    }
    if !paths.is_empty() {
        gaps.push(
            "OpenCode `grep` and `glob` match their pattern, not the searched path, and shell \
             commands such as `cat` are not path-checked: denied paths are not covered there"
                .to_owned(),
        );
    }
    for pattern in &policy.commands.deny {
        statements.push(deny(&format!("shell:{}", command_pattern(pattern)?)));
    }
    for pattern in &policy.commands.ask {
        let pattern = command_pattern(pattern)?;
        gaps.push(format!(
            "confirmation for `{pattern}` is an OpenCode permission, which a later matching \
             permission rule can lift"
        ));
        permissions.push(json!({"action": "shell", "resource": pattern, "effect": "ask"}));
    }

    let mut lists = Vec::new();
    if !statements.is_empty() {
        lists.push(ManagedList {
            path: vec!["policies"],
            entries: statements,
        });
    }
    if !permissions.is_empty() {
        lists.push(ManagedList {
            path: vec!["permissions"],
            entries: permissions,
        });
    }
    Ok(Rendered {
        output: Output::JsonLists(lists),
        gaps,
    })
}

fn deny(resource: &str) -> Value {
    json!({"action": "tool.use", "resource": resource, "effect": "deny"})
}

/// OpenCode patterns have `*` (crossing `/`) and `?` only. `**` becomes `*`,
/// which can only match more paths: over-denying is safe. A leading `**/`
/// also yields the bare pattern so files at the project root are covered.
fn path_patterns(pattern: &str) -> Result<Vec<String>, String> {
    reject_unsupported(pattern)?;
    let path = pattern.replace('\\', "/");
    let collapse = |text: &str| {
        text.replace("/**/", "/*")
            .replace("/**", "/*")
            .replace("**", "*")
    };
    Ok(match path.strip_prefix("**/") {
        Some(rest) => vec![collapse(rest), format!("*/{}", collapse(rest))],
        None => vec![collapse(&path)],
    })
}

fn command_pattern(pattern: &str) -> Result<String, String> {
    reject_unsupported(pattern)?;
    Ok(pattern.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn reject_unsupported(pattern: &str) -> Result<(), String> {
    if pattern.contains(['[', ']', '{', '}']) {
        return Err(format!(
            "pattern `{pattern}` uses wildcards OpenCode cannot express; use only `*` and `?`"
        ));
    }
    Ok(())
}

/// User-level setup: the Igris MCP server in the global `opencode.json`.
pub fn setup(exe: &str, home: &Path) -> Setup {
    Setup {
        harness: "opencode",
        gaps: Vec::new(),
        files: vec![SetupFile {
            format: Format::Json,
            path: home.join("opencode.json"),
            // A grant or an activation asked from the chat waits for the person.
            lists: vec![ManagedList {
                path: vec!["permissions"],
                entries: vec![
                    json!({"action": "igris_igris_node_grant", "resource": "*", "effect": "ask"}),
                    json!({"action": "igris_igris_trust_session", "resource": "*", "effect": "ask"}),
                    json!({"action": "igris_igris_evolve_activate", "resource": "*", "effect": "ask"}),
                ],
            }],
            keys: vec![ManagedKey {
                path: harness::key_path(&["mcp", "servers", "igris"]),
                value: json!({"type": "local", "command": [exe, "mcp", "serve"], "codemode": false}),
            }],
        }],
        registrations: Vec::new(),
        manual: Vec::new(),
        notes: vec!["OpenCode has no hooks: run `igris policy apply --harness opencode` per project to apply context policies.".to_owned()],
    }
}

/// `opencode run` with the instruction as its argument; its documented
/// output is plain text.
pub fn executor() -> Executor {
    Executor {
        harness: "opencode".to_owned(),
        program: "opencode".to_owned(),
        args: vec!["run".to_owned()],
        input: Input::LastArgument,
        output: task::Output::Text,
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
        // Source: `opencode run --help` (2026-12-25): --model, -m provider/model.
        assert_eq!(executor().model_flag.as_deref(), Some("--model"));
    }
    use igris::domain::policy::{CommandRules, PathRules, SCHEMA_VERSION};

    use std::path::Path;

    fn rules(paths_deny: &[&str], ask: &[&str], deny: &[&str]) -> PolicyRules {
        let to_vec = |items: &[&str]| items.iter().map(|item| item.to_string()).collect();
        PolicyRules {
            schema_version: SCHEMA_VERSION,
            paths: PathRules {
                deny: to_vec(paths_deny),
            },
            commands: CommandRules {
                ask: to_vec(ask),
                deny: to_vec(deny),
            },
            ssh: Default::default(),
        }
    }

    fn lists(rendered: &Rendered) -> &[ManagedList] {
        match &rendered.output {
            Output::JsonLists(lists) => lists,
            Output::OwnedFile(_) => panic!("OpenCode merges JSON lists"),
        }
    }

    fn policies(rendered: &Rendered) -> Vec<Value> {
        lists(rendered)
            .iter()
            .find(|list| list.path == vec!["policies"])
            .map(|list| list.entries.clone())
            .unwrap_or_default()
    }

    fn permissions(rendered: &Rendered) -> Vec<Value> {
        lists(rendered)
            .iter()
            .find(|list| list.path == vec!["permissions"])
            .map(|list| list.entries.clone())
            .unwrap_or_default()
    }

    fn deny(resource: &str) -> Value {
        json!({"action": "tool.use", "resource": resource, "effect": "deny"})
    }

    #[test]
    fn the_adapter_writes_the_project_opencode_directory() {
        assert_eq!(
            (ADAPTER.config_file)(Path::new("/p")),
            Path::new("/p").join(".opencode").join("opencode.json")
        );
    }

    #[test]
    fn a_denied_path_becomes_read_and_edit_policies() {
        let rendered = render(&rules(&["C:/Projects/OBAAS/**"], &[], &[])).expect("render");
        assert_eq!(
            policies(&rendered),
            vec![
                deny("read:C:/Projects/OBAAS/*"),
                deny("edit:C:/Projects/OBAAS/*")
            ]
        );
    }

    #[test]
    fn backslashes_are_converted() {
        let rendered = render(&rules(&[r"D:\Work\**"], &[], &[])).expect("render");
        assert_eq!(policies(&rendered)[0], deny("read:D:/Work/*"));
    }

    #[test]
    fn a_leading_any_depth_prefix_also_covers_the_root() {
        let rendered = render(&rules(&["**/.env*"], &[], &[])).expect("render");
        assert_eq!(
            policies(&rendered),
            vec![
                deny("read:.env*"),
                deny("read:*/.env*"),
                deny("edit:.env*"),
                deny("edit:*/.env*")
            ]
        );
    }

    #[test]
    fn a_denied_command_becomes_a_shell_policy() {
        let rendered = render(&rules(&[], &[], &["rm -rf*"])).expect("render");
        assert_eq!(policies(&rendered), vec![deny("shell:rm -rf*")]);
    }

    #[test]
    fn a_confirmation_rule_becomes_an_ask_permission_and_a_reported_gap() {
        let rendered = render(&rules(&[], &["git push*"], &[])).expect("render");
        assert_eq!(
            permissions(&rendered),
            vec![json!({"action": "shell", "resource": "git push*", "effect": "ask"})]
        );
        assert!(
            rendered.gaps.iter().any(|gap| gap.contains("git push*")),
            "{:?}",
            rendered.gaps
        );
    }

    #[test]
    fn path_denials_report_that_search_tools_are_not_covered() {
        let rendered = render(&rules(&["C:/x/**"], &[], &[])).expect("render");
        assert!(
            rendered.gaps.iter().any(|gap| gap.contains("grep")),
            "{:?}",
            rendered.gaps
        );
    }

    #[test]
    fn a_pattern_opencode_cannot_express_is_rejected() {
        assert!(render(&rules(&["C:/[ab]/**"], &[], &[])).is_err());
        assert!(render(&rules(&[], &["git {push,pull}"], &[])).is_err());
    }

    #[test]
    fn an_empty_policy_renders_nothing() {
        let rendered = render(&rules(&[], &[], &[])).expect("render");
        assert!(policies(&rendered).is_empty());
        assert!(permissions(&rendered).is_empty());
        assert!(rendered.gaps.is_empty());
    }
}

#[cfg(test)]
mod setup_tests {
    use super::*;

    #[test]
    fn the_mcp_server_goes_to_the_global_config() {
        let setup = setup("C:/bin/igris.exe", Path::new("C:/home/.config/opencode"));
        let file = &setup.files[0];
        assert_eq!(
            file.path,
            Path::new("C:/home/.config/opencode/opencode.json")
        );
        assert_eq!(file.keys[0].path, ["mcp", "servers", "igris"]);
        assert_eq!(
            file.keys[0].value,
            // Igris's tools are called directly, not through Code Mode.
            serde_json::json!({"type": "local", "command": ["C:/bin/igris.exe", "mcp", "serve"], "codemode": false})
        );
        // Granting from the chat waits for the person (OpenCode's last
        // matching rule wins, so Igris's rule goes after the user's).
        assert_eq!(file.lists[0].path, ["permissions"]);
        assert_eq!(
            file.lists[0].entries,
            [
                serde_json::json!({"action": "igris_igris_node_grant", "resource": "*", "effect": "ask"}),
                serde_json::json!({"action": "igris_igris_trust_session", "resource": "*", "effect": "ask"}),
                serde_json::json!({"action": "igris_igris_evolve_activate", "resource": "*", "effect": "ask"})
            ]
        );
    }
}
