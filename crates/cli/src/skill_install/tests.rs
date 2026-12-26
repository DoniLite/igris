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

#[test]
fn opencode_gets_a_command_per_skill_named_by_its_settings() {
    let dir = std::env::temp_dir().join(format!("igris-cli-skill-commands-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("space");
    space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
    skill(&root, "pdf", "all");
    skill(&root, "quiet", "all");
    skill(&root, "notes", "all");
    skill(&root, "init", "all");
    skill(&root, "narrow", "context:personal");
    let settings = |name: &str, extra: &str| {
        fs::write(
            root.join("skills").join(name).join("skill.toml"),
            format!("type = \"skill\"\nschema = 1\n{extra}\n"),
        )
        .expect("settings");
    };
    settings("quiet", "command = false");
    settings("notes", "command = \"jot\"");
    space::check(&root).expect("check");
    space_sync::init_repo(&root).expect("repo");
    let home = dir.join("home");
    fs::create_dir_all(home.join(".config/opencode")).expect("opencode");
    fs::create_dir_all(home.join(".claude")).expect("claude");
    let registry = dir.join("registry.toml");
    fs::write(
        &registry,
        format!(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
            root.display()
        ),
    )
    .expect("registry");
    let (registry_arg, state, home_arg) = (
        registry.display().to_string(),
        dir.join("state").display().to_string(),
        home.display().to_string(),
    );
    let base = strings(&[
        "--path",
        &registry_arg,
        "--state",
        &state,
        "--home",
        &home_arg,
    ]);
    let mut apply = base.clone();
    apply.push("--apply".to_owned());
    sync(&apply).expect("sync");
    let commands = home.join(".config/opencode/commands");
    let pdf = fs::read_to_string(commands.join("pdf.md")).expect("pdf command");
    assert!(pdf.contains("description: \"Does pdf\""), "{pdf}");
    assert!(
        pdf.contains("Load the `pdf` skill and follow it for this request: $ARGUMENTS"),
        "{pdf}"
    );
    assert!(commands.join("jot.md").is_file(), "renamed");
    assert!(!commands.join("notes.md").exists());
    assert!(!commands.join("quiet.md").exists(), "command = false");
    assert!(
        !commands.join("narrow.md").exists(),
        "user-level commands carry only skills scoped all"
    );
    assert!(
        !commands.join("init.md").exists(),
        "never over a built-in command"
    );
    assert!(
        !home.join(".claude/commands").exists(),
        "Claude Code offers skills itself"
    );
    // The person's own command of the same name is never touched.
    fs::remove_file(commands.join("jot.md")).expect("remove");
    fs::write(commands.join("jot.md"), "mine").expect("mine");
    sync(&apply).expect("again");
    assert_eq!(
        fs::read_to_string(commands.join("jot.md")).expect("jot"),
        "mine"
    );
    // `setup --remove` takes out Igris's files only.
    super::report(&apply, true, true).expect("remove");
    assert!(!commands.join("pdf.md").exists());
    assert_eq!(
        fs::read_to_string(commands.join("jot.md")).expect("jot"),
        "mine"
    );
    // No command files for an OpenCode that is not here.
    let bare = dir.join("bare");
    fs::create_dir_all(bare.join(".claude")).expect("claude");
    let (bare_arg, bare_state) = (
        bare.display().to_string(),
        dir.join("bare-state").display().to_string(),
    );
    sync(&strings(&[
        "--path",
        &registry_arg,
        "--state",
        &bare_state,
        "--home",
        &bare_arg,
        "--apply",
    ]))
    .expect("bare sync");
    assert!(!bare.join(".config/opencode").exists());
    let _ = fs::remove_dir_all(&dir);
}
