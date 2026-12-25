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
        ["gh"]
    );
    super::super::setup::run(&args).expect("setup");
    let config = fs::read_to_string(home.join(".codex/config.toml")).expect("config");
    assert!(config.contains("[mcp_servers.gh]"), "{config}");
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
