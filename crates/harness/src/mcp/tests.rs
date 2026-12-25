use super::*;
use crate::setup::{Format, Setup, SetupFile};
use serde_json::json;
use std::fs;

fn stdio(id: &str) -> Server {
    Server {
        id: id.to_owned(),
        url: None,
    }
}

fn remote(id: &str) -> Server {
    Server {
        id: id.to_owned(),
        url: Some("https://mcp.example.com/mcp".to_owned()),
    }
}

fn empty(harness: &'static str, files: Vec<SetupFile>) -> Setup {
    Setup {
        harness,
        files,
        registrations: Vec::new(),
        manual: Vec::new(),
        gaps: Vec::new(),
        notes: Vec::new(),
    }
}

#[test]
fn each_style_writes_its_harness_s_entry() {
    let exe = "C:/bin/igris.exe";
    assert_eq!(
        entry(McpStyle::Claude, exe, &stdio("gh"), None),
        json!({"command": exe, "args": ["mcp", "run", "gh"]})
    );
    assert_eq!(
        entry(McpStyle::Claude, exe, &remote("docs"), None),
        json!({"type": "http", "url": "https://mcp.example.com/mcp"})
    );
    assert_eq!(
        entry(McpStyle::Codex, exe, &stdio("gh"), Some("app")),
        json!({"command": exe, "args": ["mcp", "run", "gh", "--project", "app"]})
    );
    assert_eq!(
        entry(McpStyle::Codex, exe, &remote("docs"), None),
        json!({"url": "https://mcp.example.com/mcp"})
    );
    assert_eq!(
        entry(McpStyle::OpenCode, exe, &stdio("gh"), None),
        json!({"type": "local", "command": [exe, "mcp", "run", "gh"]})
    );
    assert_eq!(
        entry(McpStyle::OpenCode, exe, &remote("docs"), None),
        json!({"type": "remote", "url": "https://mcp.example.com/mcp"})
    );
    assert_eq!(
        entry(McpStyle::Antigravity, exe, &remote("docs"), None),
        json!({"serverUrl": "https://mcp.example.com/mcp"})
    );
}

#[test]
fn all_scope_servers_join_the_harness_s_own_file() {
    let config = Path::new("C:/u/.codex");
    let mut setup = empty(
        "codex",
        vec![SetupFile {
            path: config.join("config.toml"),
            format: Format::Toml,
            lists: Vec::new(),
            keys: vec![crate::ManagedKey {
                path: crate::key_path(&["mcp_servers", "igris"]),
                value: json!({"command": "igris"}),
            }],
        }],
    );
    let format = McpFormat {
        style: McpStyle::Codex,
        user_file: Some("config.toml"),
        project_file: Some(".codex/config.toml"),
        key: &["mcp_servers"],
    };
    extend_setup(
        &mut setup,
        &format,
        config,
        "igris",
        &[stdio("gh")],
        Path::new("C:/state"),
    );
    let keys = &setup.files[0].keys;
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[1].path, ["mcp_servers", "gh"]);
}

#[test]
fn claude_servers_are_registered_and_removed_ones_retired() {
    let dir = std::env::temp_dir().join(format!("igris-mcp-claude-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let recorded = dir.join("setup/claude-code");
    fs::create_dir_all(&recorded).expect("state");
    fs::write(recorded.join("mcp-server-old.registration.json"), "{}").expect("old");
    fs::write(recorded.join("mcp-server.registration.json"), "{}").expect("igris's own");
    let mut setup = empty("claude-code", Vec::new());
    let format = McpFormat {
        style: McpStyle::Claude,
        user_file: None,
        project_file: Some(".mcp.json"),
        key: &["mcpServers"],
    };
    extend_setup(&mut setup, &format, &dir, "igris", &[stdio("gh")], &dir);
    let names: Vec<(&str, bool)> = setup
        .registrations
        .iter()
        .map(|registration| (registration.name.as_str(), registration.retired))
        .collect();
    assert_eq!(names, [("mcp-server-gh", false), ("mcp-server-old", true)]);
    let gh = &setup.registrations[0];
    assert_eq!(gh.check, ["mcp", "get", "gh"]);
    assert_eq!(gh.remove, ["mcp", "remove", "--scope", "user", "gh"]);
    assert_eq!(&gh.add[..5], ["mcp", "add-json", "--scope", "user", "gh"]);
    assert_eq!(
        setup.registrations[1].remove,
        ["mcp", "remove", "--scope", "user", "old"]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn hermes_gets_a_snippet_to_add_by_hand() {
    let mut setup = empty("hermes", Vec::new());
    let format = McpFormat {
        style: McpStyle::Hermes,
        user_file: None,
        project_file: None,
        key: &["mcp_servers"],
    };
    extend_setup(
        &mut setup,
        &format,
        Path::new("C:/u/hermes"),
        "igris",
        &[stdio("gh"), remote("docs")],
        Path::new("C:/state"),
    );
    let snippet = setup.manual.join("\n");
    assert!(
        snippet.contains("gh:") && snippet.contains("args: [\"mcp\", \"run\", \"gh\"]"),
        "{snippet}"
    );
    assert!(
        snippet.contains("url: \"https://mcp.example.com/mcp\""),
        "{snippet}"
    );
}
