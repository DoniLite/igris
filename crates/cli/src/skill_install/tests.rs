use super::*;
use igris::application::{space, space_sync};
use igris::domain::space::WorkspaceKind;
use std::fs;
use std::process::Command;

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn skill(root: &Path, name: &str, scope: &str) {
    let dir = root.join("skills").join(name);
    fs::create_dir_all(&dir).expect("dir");
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Does {name}\n---\n"),
    )
    .expect("SKILL.md");
    if scope != "all" {
        fs::write(
            dir.join("skill.toml"),
            format!("type = \"skill\"\nschema = 1\nscope = \"{scope}\"\n"),
        )
        .expect("settings");
    }
}

#[test]
fn skill_sync_installs_per_scope() {
    let dir = std::env::temp_dir().join(format!("igris-cli-skill-sync-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("space");
    space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
    fs::write(
        root.join("contexts/personal/projects/app.toml"),
        "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"https://x/app.git\"\ncontext = \"personal\"\n",
    )
    .expect("project");
    skill(&root, "pdf", "all");
    skill(&root, "release", "context:personal");
    space::check(&root).expect("check");
    space_sync::init_repo(&root).expect("repo");
    let checkout = dir.join("app");
    fs::create_dir_all(&checkout).expect("checkout");
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(&checkout)
            .args(["init", "-q"])
            .status()
            .expect("git")
            .success()
    );
    let home = dir.join("home");
    fs::create_dir_all(home.join(".claude")).expect("claude");
    fs::create_dir_all(home.join(".codex")).expect("codex");
    let registry = dir.join("registry.toml");
    fs::write(
        &registry,
        format!(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n[[checkouts]]\nproject = \"app\"\npath = '{}'\n",
            root.display(),
            checkout.display()
        ),
    )
    .expect("registry");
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
        "--apply",
    ]);
    sync(&args).expect("sync");
    assert!(home.join(".claude/skills/pdf/SKILL.md").is_file());
    assert!(home.join(".codex/skills/pdf/SKILL.md").is_file());
    assert!(
        !home.join(".config/opencode/skills/pdf").exists(),
        "not set up"
    );
    assert!(checkout.join(".claude/skills/release/SKILL.md").is_file());
    assert!(checkout.join(".agents/skills/release/SKILL.md").is_file());
    assert!(!checkout.join(".claude/skills/pdf").exists());
    assert!(!home.join(".claude/skills/release").exists());
    let planned = plan_for(&args).expect("plan");
    assert!(
        planned
            .iter()
            .all(|item| item.step == harness::skills::Step::Keep),
        "{planned:?}"
    );
    let mut one = args.clone();
    one.extend(strings(&["--harness", "claude-code"]));
    let planned = plan_for(&one).expect("plan for one harness");
    assert!(
        planned
            .iter()
            .all(|item| item.step == harness::skills::Step::Keep),
        "naming one harness never removes the others' copies: {planned:?}"
    );
    let found = findings(&args).expect("findings");
    assert!(
        found.iter().any(|item| item
            .message
            .contains("4 skill copies installed and current")),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|item| item.message.contains(".claude/skills/release")),
        "untracked additions are reported: {found:?}"
    );
    fs::write(home.join(".claude/skills/pdf/SKILL.md"), "edited").expect("edit");
    let found = findings(&args).expect("findings");
    assert!(
        found
            .iter()
            .any(|item| item.severity == harness::doctor::Severity::Notice
                && item.message.contains("edited")),
        "{found:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}
