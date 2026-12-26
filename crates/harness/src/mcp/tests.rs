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
        entry(
            McpStyle::Codex,
            exe,
            &stdio("gh"),
            Some(Place::Project("app"))
        ),
        json!({"command": exe, "args": ["mcp", "run", "gh", "--project", "app"]})
    );
    let folder = Path::new("C:/space/contexts/acme");
    assert_eq!(
        entry(
            McpStyle::Claude,
            exe,
            &stdio("gh"),
            Some(Place::Context { id: "acme", folder })
        ),
        json!({"command": exe, "args": ["mcp", "run", "gh", "--context", "acme"]})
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
        r"C:\Users\it's me\igris.exe",
        &[stdio("gh"), remote("docs")],
        Path::new("C:/state"),
    );
    let snippet = setup.manual.join("\n");
    // Single-quoted YAML: backslashes stay literal, a quote is doubled.
    assert!(
        snippet.contains(r"command: 'C:\Users\it''s me\igris.exe'"),
        "{snippet}"
    );
    assert!(
        snippet.contains("gh:") && snippet.contains("args: [\"mcp\", \"run\", \"gh\"]"),
        "{snippet}"
    );
    assert!(
        snippet.contains("url: 'https://mcp.example.com/mcp'"),
        "{snippet}"
    );
}

struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("igris-mcp-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("dir");
    TempDir(dir)
}

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?}");
}

fn checkout(dir: &Path) -> std::path::PathBuf {
    let checkout = dir.join("app");
    fs::create_dir_all(&checkout).expect("checkout");
    git(&checkout, &["init", "-q"]);
    checkout
}

const CLAUDE: McpFormat = McpFormat {
    style: McpStyle::Claude,
    user_file: None,
    project_file: Some(".mcp.json"),
    key: &["mcpServers"],
};

fn wanted(checkout: &Path, servers: &[Server]) -> ProjectEntries {
    project_entries(
        &CLAUDE,
        "claude-code",
        "igris",
        checkout,
        Place::Project("app"),
        servers,
    )
    .expect("project file")
}

fn run(entries: &[ProjectEntries], state: &Path, remove: bool) -> Vec<PlannedFile> {
    let planned = plan_projects(entries, state, remove).expect("plan");
    apply_projects(&planned, state).expect("apply");
    planned
}

fn read(path: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(path).expect("file")).expect("json")
}

#[test]
fn scoped_entries_join_a_project_file_and_keep_the_person_s() {
    let dir = temp("project");
    let app = checkout(&dir.0);
    let file = app.join(".mcp.json");
    fs::write(
        &file,
        r#"{"mcpServers":{"gh":{"command":"mine"}},"other":1}"#,
    )
    .expect("theirs");
    let planned = run(
        &[wanted(&app, &[stdio("gh"), stdio("tools")])],
        &dir.0.join("state"),
        false,
    );
    assert_eq!(planned[0].step, FileStep::Write);
    let value = read(&file);
    assert_eq!(value["mcpServers"]["gh"]["command"], "mine");
    assert_eq!(
        value["mcpServers"]["tools"]["args"],
        json!(["mcp", "run", "tools", "--project", "app"])
    );
    assert_eq!(value["other"], 1);
    let kept = &planned[0].prepared.as_ref().expect("prepared").plan.kept;
    assert_eq!(kept.len(), 1, "{kept:?}");
}

#[test]
fn a_tracked_project_file_is_never_written() {
    let dir = temp("tracked");
    let app = checkout(&dir.0);
    fs::write(app.join(".mcp.json"), "{}\n").expect("committed");
    git(&app, &["add", "."]);
    git(&app, &["commit", "-q", "-m", "mcp"]);
    let planned = run(&[wanted(&app, &[stdio("gh")])], &dir.0.join("state"), false);
    assert_eq!(planned[0].step, FileStep::Tracked);
    assert_eq!(
        fs::read_to_string(app.join(".mcp.json")).expect("kept"),
        "{}\n"
    );
}

#[test]
fn the_last_entry_takes_a_created_file_and_its_exclude_line_with_it() {
    let dir = temp("created");
    let state = dir.0.join("state");
    let app = checkout(&dir.0);
    let file = app.join(".mcp.json");
    let planned = run(&[wanted(&app, &[stdio("gh")])], &state, false);
    assert!(planned[0].created);
    assert!(file.is_file());
    assert_eq!(
        crate::skills::untracked(&app, &state),
        vec![".mcp.json".to_owned()]
    );
    crate::skills::hide(&app, &state, true).expect("hide");
    let exclude = app.join(".git/info/exclude");
    assert!(
        fs::read_to_string(&exclude)
            .expect("exclude")
            .contains("/.mcp.json\n")
    );
    run(&[], &state, false);
    assert!(
        !file.exists(),
        "a created file goes with Igris's last entry"
    );
    assert!(
        !fs::read_to_string(&exclude)
            .expect("exclude")
            .contains("/.mcp.json")
    );
    assert!(
        crate::skills::load(&state)
            .expect("state")
            .project_files
            .is_empty()
    );
}

#[test]
fn a_file_the_person_made_in_place_of_igris_s_is_kept() {
    let dir = temp("replaced");
    let state = dir.0.join("state");
    let app = checkout(&dir.0);
    let file = app.join(".mcp.json");
    run(&[wanted(&app, &[stdio("gh")])], &state, false);
    assert!(file.is_file());
    // The person deletes Igris's file and makes their own, empty for now.
    fs::remove_file(&file).expect("deleted");
    fs::write(&file, "{ }\n").expect("theirs");
    run(&[], &state, false);
    assert!(file.is_file(), "a file Igris did not write stays");
    assert_eq!(fs::read_to_string(&file).expect("kept"), "{ }\n");
}

#[test]
fn remove_takes_out_only_igris_s_entries() {
    let dir = temp("remove");
    let state = dir.0.join("state");
    let app = checkout(&dir.0);
    let file = app.join(".mcp.json");
    fs::write(&file, r#"{"mcpServers":{"mine":{"command":"x"}}}"#).expect("theirs");
    let entries = [wanted(&app, &[stdio("gh")])];
    run(&entries, &state, false);
    assert!(read(&file)["mcpServers"].get("gh").is_some());
    run(&entries, &state, true);
    let value = read(&file);
    assert!(value["mcpServers"].get("gh").is_none(), "{value}");
    assert_eq!(value["mcpServers"]["mine"]["command"], "x");
}

#[test]
fn a_created_file_takes_the_empty_folders_it_needed_with_it() {
    let dir = temp("folders");
    let state = dir.0.join("state");
    let app = checkout(&dir.0);
    fs::create_dir_all(app.join(".agents/skills")).expect("other content");
    let codex = McpFormat {
        style: McpStyle::Codex,
        user_file: Some("config.toml"),
        project_file: Some(".codex/config.toml"),
        key: &["mcp_servers"],
    };
    let entries = project_entries(
        &codex,
        "codex",
        "igris",
        &app,
        Place::Project("app"),
        &[stdio("gh")],
    )
    .expect("entries");
    run(&[entries], &state, false);
    assert!(app.join(".codex/config.toml").is_file());
    run(&[], &state, false);
    assert!(
        !app.join(".codex").exists(),
        "the folder Igris needed goes too"
    );
    assert!(app.join(".agents/skills").is_dir(), "other folders stay");
}

#[test]
fn a_context_folder_s_file_lies_in_it_and_stays_out_of_the_workspace_s_git() {
    let dir = temp("context-folder");
    let state = dir.0.join("state");
    let space = checkout(&dir.0);
    let folder = space.join("contexts/acme");
    fs::create_dir_all(&folder).expect("folder");
    let entries = project_entries(
        &CLAUDE,
        "claude-code",
        "igris",
        &space,
        Place::Context {
            id: "acme",
            folder: &folder,
        },
        &[stdio("gh")],
    )
    .expect("entries");
    assert_eq!(entries.file, folder.join(".mcp.json"));
    run(&[entries], &state, false);
    let written = read(&folder.join(".mcp.json"));
    assert_eq!(
        written["mcpServers"]["gh"]["args"],
        json!(["mcp", "run", "gh", "--context", "acme"])
    );
    let exclude = fs::read_to_string(space.join(".git/info/exclude")).expect("exclude");
    assert!(
        exclude
            .lines()
            .any(|line| line == "/contexts/acme/.mcp.json"),
        "{exclude}"
    );
    run(&[], &state, false);
    assert!(
        !folder.join(".mcp.json").exists(),
        "taken out when no longer wanted"
    );
    let exclude = fs::read_to_string(space.join(".git/info/exclude")).expect("exclude");
    assert!(!exclude.contains("/contexts/acme/.mcp.json"), "{exclude}");
}
