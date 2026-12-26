use super::*;
use igris::application::{space, space_sync};
use igris::domain::space::WorkspaceKind;
use std::fs;

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn setup_registers_all_scope_servers_in_the_harness_s_own_file() {
    let dir = std::env::temp_dir().join(format!("igris-cli-mcp-setup-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("space");
    space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
    fs::create_dir_all(root.join("mcp")).expect("mcp");
    fs::write(
        root.join("mcp/gh.toml"),
        "type = \"mcp\"\nschema = 1\nid = \"gh\"\ncommand = [\"npx\", \"server\"]\n",
    )
    .expect("gh");
    fs::write(
        root.join("mcp/personal.toml"),
        "type = \"mcp\"\nschema = 1\nid = \"personal\"\ncommand = [\"x\"]\nscope = \"context:personal\"\n",
    )
    .expect("scoped");
    fs::write(
        root.join("mcp/coolify.toml"),
        "type = \"mcp\"\nschema = 1\nid = \"coolify\"\nurl = \"https://coolify.example.com/mcp\"\n[headers]\nAuthorization = \"Bearer {secret:coolify}\"\n",
    )
    .expect("relayed");
    fs::write(
        root.join("mcp/direct.toml"),
        "type = \"mcp\"\nschema = 1\nid = \"direct\"\nurl = \"https://direct.example.com/mcp\"\n",
    )
    .expect("direct");
    space_sync::init_repo(&root).expect("repo");
    let registry = dir.join("registry.toml");
    fs::write(
        &registry,
        format!(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
            root.display()
        ),
    )
    .expect("registry");
    let home = dir.join("home");
    fs::create_dir_all(home.join(".codex")).expect("codex");
    let (registry_arg, state, home_arg) = (
        registry.display().to_string(),
        dir.join("state").display().to_string(),
        home.display().to_string(),
    );
    let args = strings(&[
        "--path",
        &registry_arg,
        "--state",
        &state,
        "--home",
        &home_arg,
        "--harness",
        "codex",
        "--exe",
        "C:/bin/igris.exe",
        "--apply",
    ]);
    let servers = user_servers(&args).expect("servers");
    assert_eq!(
        servers.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["coolify", "direct", "gh"]
    );
    super::super::setup::run(&args).expect("setup");
    let config = fs::read_to_string(home.join(".codex/config.toml")).expect("config");
    assert!(config.contains("[mcp_servers.gh]"), "{config}");
    assert!(
        config.contains("\"mcp\", \"run\", \"coolify\"") && !config.contains("coolify.example.com"),
        "a server given secrets runs through Igris's relay: {config}"
    );
    assert!(
        config.contains("https://direct.example.com/mcp"),
        "the harness connects to a server without secrets: {config}"
    );
    assert!(config.contains("\"mcp\", \"run\", \"gh\""), "{config}");
    assert!(
        !config.contains("personal"),
        "scoped servers stay out of user files: {config}"
    );
    fs::remove_file(root.join("mcp/gh.toml")).expect("remove");
    super::super::setup::run(&args).expect("setup again");
    let config = fs::read_to_string(home.join(".codex/config.toml")).expect("config");
    assert!(!config.contains("mcp_servers.gh"), "{config}");
    assert!(config.contains("mcp_servers.igris"), "{config}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn setup_writes_scoped_servers_only_into_the_checkouts_they_cover() {
    let dir = std::env::temp_dir().join(format!("igris-cli-mcp-scoped-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("space");
    space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
    fs::create_dir_all(root.join("contexts/work/projects")).expect("work");
    fs::write(
        root.join("contexts/work/context.toml"),
        "type = \"context\"\nschema = 1\nid = \"work\"\nkind = \"employer\"\n",
    )
    .expect("work");
    for (id, context) in [("app", "personal"), ("job", "work")] {
        fs::write(
            root.join(format!("contexts/{context}/projects/{id}.toml")),
            format!("type = \"project\"\nschema = 1\nid = \"{id}\"\nremote = \"r\"\ncontext = \"{context}\"\n"),
        )
        .expect("project");
    }
    fs::create_dir_all(root.join("mcp")).expect("mcp");
    fs::write(
        root.join("mcp/notes.toml"),
        "type = \"mcp\"\nschema = 1\nid = \"notes\"\ncommand = [\"x\"]\nscope = \"context:personal\"\n",
    )
    .expect("scoped");
    space_sync::init_repo(&root).expect("repo");
    space::check(&root).expect("check");
    let mut checkouts = String::new();
    for id in ["app", "job"] {
        let path = dir.join(id);
        fs::create_dir_all(&path).expect("checkout");
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&path)
                .args(["init", "-q"])
                .status()
                .expect("git")
                .success()
        );
        checkouts.push_str(&format!(
            "[[checkouts]]\nproject = \"{id}\"\npath = '{}'\n",
            path.display()
        ));
    }
    let registry = dir.join("registry.toml");
    fs::write(
        &registry,
        format!(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n{checkouts}",
            root.display()
        ),
    )
    .expect("registry");
    let home = dir.join("home");
    fs::create_dir_all(home.join(".claude")).expect("claude");
    let (registry_arg, state, home_arg) = (
        registry.display().to_string(),
        dir.join("state").display().to_string(),
        home.display().to_string(),
    );
    let args = strings(&[
        "--path",
        &registry_arg,
        "--state",
        &state,
        "--home",
        &home_arg,
        "--harness",
        "claude-code",
        "--exe",
        "C:/bin/igris.exe",
        "--apply",
    ]);
    super::super::setup::run(&args).expect("setup");
    let app: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(dir.join("app/.mcp.json")).expect("app's .mcp.json"),
    )
    .expect("json");
    assert_eq!(
        app["mcpServers"]["notes"]["args"],
        serde_json::json!(["mcp", "run", "notes", "--project", "app"])
    );
    assert!(
        !dir.join("job/.mcp.json").exists(),
        "another context gets nothing"
    );
    // The context's own folder of the workspace too, kept out of its Git.
    let place: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.join("contexts/personal/.mcp.json")).expect("context folder"),
    )
    .expect("json");
    assert_eq!(
        place["mcpServers"]["notes"]["args"],
        serde_json::json!(["mcp", "run", "notes", "--context", "personal"])
    );
    assert!(!root.join("contexts/work/.mcp.json").exists());
    let exclude = fs::read_to_string(root.join(".git/info/exclude")).expect("exclude");
    assert!(
        exclude
            .lines()
            .any(|line| line == "/contexts/personal/.mcp.json"),
        "{exclude}"
    );
    let mut remove = args.clone();
    remove.push("--remove".to_owned());
    super::super::setup::run(&remove).expect("remove");
    assert!(
        !dir.join("app/.mcp.json").exists(),
        "a created file goes with its last entry"
    );
    assert!(!root.join("contexts/personal/.mcp.json").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_shared_server_reaches_the_checkout_once_accepted_and_never_over_one_s_own() {
    let server = |id: &str, body: &str| igris::application::org::SharedServer {
        id: id.to_owned(),
        digest: format!("sha256:{id}"),
        text: format!("type = \"mcp\"\nschema = 1\nid = \"{id}\"\n{body}"),
        variables: Default::default(),
    };
    let offers = ::daemon::peer::ServerOffers {
        organization: "acme".to_owned(),
        servers: vec![
            server(
                "penpot",
                "command = [\"npx\", \"penpot-mcp\"]\nsecrets = [\"penpot\"]\n",
            ),
            server("docs", "url = \"https://docs.example/mcp\"\n"),
            server("figma", "command = [\"npx\", \"figma-mcp\"]\n"),
            server("github", "command = [\"npx\", \"gh-mcp\"]\n"),
            server("broken", ""),
            igris::application::org::SharedServer {
                id: "alias".to_owned(),
                digest: "sha256:alias".to_owned(),
                text: "type = \"mcp\"\nschema = 1\nid = \"other\"\ncommand = [\"npx\", \"x\"]\n"
                    .to_owned(),
                variables: Default::default(),
            },
        ],
        live: true,
    };
    let checkout = std::path::Path::new("/work/billing");
    let accepted = |id: &str, digest: &str| {
        ["penpot", "docs", "github", "broken", "alias"].contains(&id)
            && digest == format!("sha256:{id}")
    };
    let (servers, notes) = super::shared_servers(
        &offers,
        "billing",
        checkout,
        &["github".to_owned()],
        &accepted,
    );
    assert_eq!(
        servers,
        [
            harness::mcp::Server {
                id: "penpot".to_owned(),
                url: None
            },
            harness::mcp::Server {
                id: "docs".to_owned(),
                url: Some("https://docs.example/mcp".to_owned())
            },
        ]
    );
    let text = notes.join("\n");
    assert!(
        text.contains("acme shares mcp server `figma` with project billing: accept it with `igris org accept-mcp figma` in /work/billing"),
        "{text}"
    );
    assert!(
        text.contains("`github`") && text.contains("you have a server named `github`"),
        "{text}"
    );
    assert!(
        text.contains("`broken`"),
        "an unreadable declaration is named: {text}"
    );
    assert!(
        text.contains("`alias` with project billing: its declaration cannot be read"),
        "a declaration naming another id is not installed: {text}"
    );
}
