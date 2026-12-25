use super::*;
use std::fs;
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("igris-install-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?}");
}

fn repo(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).expect("checkout");
    git(dir, &["init", "-q"]);
    dir.to_path_buf()
}

/// A workspace skill folder `name` with a `skill.toml` beside its files.
fn source(base: &Path, name: &str, body: &str) -> PathBuf {
    let dir = base.join("space/skills").join(name);
    fs::create_dir_all(dir.join("scripts")).expect("dir");
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: d\n---\n{body}\n"),
    )
    .expect("SKILL.md");
    fs::write(dir.join("scripts/run.py"), "print(1)\n").expect("script");
    fs::write(dir.join("skill.toml"), "type = \"skill\"\nschema = 1\n").expect("settings");
    dir
}

fn user(name: &str, source: &Path, folder: &Path) -> Wanted {
    Wanted {
        name: name.to_owned(),
        source: source.to_path_buf(),
        dir: folder.join(name),
        checkout: None,
    }
}

fn in_checkout(name: &str, source: &Path, checkout: &Path) -> Wanted {
    Wanted {
        name: name.to_owned(),
        source: source.to_path_buf(),
        dir: checkout.join(".claude/skills").join(name),
        checkout: Some(checkout.to_path_buf()),
    }
}

fn steps(planned: &[Planned]) -> Vec<Step> {
    planned.iter().map(|item| item.step.clone()).collect()
}

fn run(wanted: &[Wanted], state: &Path, force: bool) -> Vec<Step> {
    let planned = plan(wanted, state, force).expect("plan");
    apply(&planned, state).expect("apply");
    steps(&planned)
}

#[test]
fn installs_updates_and_removes_owned_copies() {
    let dir = TempDir::new("cycle");
    let state = dir.0.join("state");
    let home = dir.0.join("home/skills");
    let pdf = source(&dir.0, "pdf", "v1");
    let wanted = [user("pdf", &pdf, &home)];
    assert_eq!(run(&wanted, &state, false), vec![Step::Install]);
    assert!(home.join("pdf/scripts/run.py").is_file());
    assert_eq!(run(&wanted, &state, false), vec![Step::Keep]);
    fs::write(
        pdf.join("SKILL.md"),
        "---\nname: pdf\ndescription: d\n---\nv2\n",
    )
    .expect("v2");
    assert_eq!(run(&wanted, &state, false), vec![Step::Update]);
    assert!(
        fs::read_to_string(home.join("pdf/SKILL.md"))
            .expect("copy")
            .contains("v2")
    );
    assert_eq!(run(&[], &state, false), vec![Step::Remove]);
    assert!(!home.join("pdf").exists());
    assert_eq!(run(&[], &state, false), Vec::<Step>::new());
}

#[test]
fn skill_toml_is_never_copied() {
    let dir = TempDir::new("settings");
    let home = dir.0.join("home/skills");
    let pdf = source(&dir.0, "pdf", "v1");
    run(&[user("pdf", &pdf, &home)], &dir.0.join("state"), false);
    assert!(home.join("pdf/SKILL.md").is_file());
    assert!(!home.join("pdf/skill.toml").exists());
}

#[test]
fn a_foreign_folder_is_left_alone() {
    let dir = TempDir::new("foreign");
    let state = dir.0.join("state");
    let home = dir.0.join("home/skills");
    fs::create_dir_all(home.join("pdf")).expect("theirs");
    fs::write(home.join("pdf/SKILL.md"), "mine").expect("theirs");
    let pdf = source(&dir.0, "pdf", "v1");
    assert_eq!(
        run(&[user("pdf", &pdf, &home)], &state, true),
        vec![Step::Foreign]
    );
    assert_eq!(
        fs::read_to_string(home.join("pdf/SKILL.md")).expect("kept"),
        "mine"
    );
    assert_eq!(run(&[], &state, true), Vec::<Step>::new());
    assert!(home.join("pdf/SKILL.md").is_file());
}

#[test]
fn an_edited_copy_is_kept_until_forced() {
    let dir = TempDir::new("edited");
    let state = dir.0.join("state");
    let home = dir.0.join("home/skills");
    let pdf = source(&dir.0, "pdf", "v1");
    let wanted = [user("pdf", &pdf, &home)];
    run(&wanted, &state, false);
    fs::write(home.join("pdf/SKILL.md"), "edited here").expect("edit");
    fs::write(
        pdf.join("SKILL.md"),
        "---\nname: pdf\ndescription: d\n---\nv2\n",
    )
    .expect("v2");
    assert_eq!(run(&wanted, &state, false), vec![Step::Edited]);
    assert_eq!(run(&[], &state, false), vec![Step::Edited]);
    assert_eq!(
        fs::read_to_string(home.join("pdf/SKILL.md")).expect("kept"),
        "edited here"
    );
    assert_eq!(run(&wanted, &state, true), vec![Step::Update]);
    assert!(
        fs::read_to_string(home.join("pdf/SKILL.md"))
            .expect("replaced")
            .contains("v2")
    );
}

#[test]
fn a_tracked_target_is_skipped() {
    let dir = TempDir::new("tracked");
    let checkout = repo(&dir.0.join("app"));
    fs::create_dir_all(checkout.join(".claude/skills/pdf")).expect("theirs");
    fs::write(checkout.join(".claude/skills/pdf/SKILL.md"), "project's").expect("theirs");
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "-q", "-m", "skills"]);
    let pdf = source(&dir.0, "pdf", "v1");
    assert_eq!(
        run(
            &[in_checkout("pdf", &pdf, &checkout)],
            &dir.0.join("state"),
            true
        ),
        vec![Step::Tracked]
    );
    assert_eq!(
        fs::read_to_string(checkout.join(".claude/skills/pdf/SKILL.md")).expect("kept"),
        "project's"
    );
}

#[test]
fn a_committed_copy_becomes_the_persons() {
    let dir = TempDir::new("released");
    let state = dir.0.join("state");
    let checkout = repo(&dir.0.join("app"));
    let pdf = source(&dir.0, "pdf", "v1");
    let wanted = [in_checkout("pdf", &pdf, &checkout)];
    assert_eq!(run(&wanted, &state, false), vec![Step::Install]);
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "-q", "-m", "keep the skill"]);
    assert_eq!(run(&wanted, &state, false), vec![Step::Released]);
    fs::write(
        pdf.join("SKILL.md"),
        "---\nname: pdf\ndescription: d\n---\nv2\n",
    )
    .expect("v2");
    assert_eq!(run(&wanted, &state, true), vec![Step::Tracked]);
    assert_eq!(run(&[], &state, true), Vec::<Step>::new());
    assert!(checkout.join(".claude/skills/pdf/SKILL.md").is_file());
}

#[test]
fn a_checkout_that_is_not_a_repository_is_skipped() {
    let dir = TempDir::new("plain");
    let checkout = dir.0.join("app");
    fs::create_dir_all(&checkout).expect("plain");
    let pdf = source(&dir.0, "pdf", "v1");
    let steps = run(
        &[in_checkout("pdf", &pdf, &checkout)],
        &dir.0.join("state"),
        false,
    );
    assert!(matches!(steps.as_slice(), [Step::Skipped(_)]), "{steps:?}");
    assert!(!checkout.join(".claude").exists());
}

#[test]
fn hide_and_unhide_touch_only_igris_lines() {
    let dir = TempDir::new("hide");
    let state = dir.0.join("state");
    let checkout = repo(&dir.0.join("app"));
    let exclude = checkout.join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().expect("info")).expect("info");
    fs::write(&exclude, "# mine\n/notes/\n").expect("exclude");
    let pdf = source(&dir.0, "pdf", "v1");
    let wanted = [in_checkout("pdf", &pdf, &checkout)];
    run(&wanted, &state, false);
    assert_eq!(
        untracked(&checkout, &state),
        vec![".claude/skills/pdf".to_owned()]
    );
    assert_eq!(
        hide(&checkout, &state, true).expect("hide"),
        vec!["/.claude/skills/pdf/".to_owned()]
    );
    assert!(untracked(&checkout, &state).is_empty());
    // A skill installed later in a hidden checkout is hidden too.
    let post = source(&dir.0, "post", "v1");
    run(
        &[wanted[0].clone(), in_checkout("post", &post, &checkout)],
        &state,
        false,
    );
    let text = fs::read_to_string(&exclude).expect("exclude");
    assert!(text.contains("/.claude/skills/post/"), "{text}");
    // Removing a skill drops its line.
    run(&wanted, &state, false);
    let text = fs::read_to_string(&exclude).expect("exclude");
    assert!(!text.contains("/.claude/skills/post/"), "{text}");
    hide(&checkout, &state, false).expect("unhide");
    assert_eq!(
        fs::read_to_string(&exclude).expect("exclude"),
        "# mine\n/notes/\n"
    );
}

#[test]
fn untracked_lists_only_unignored_owned_paths() {
    let dir = TempDir::new("untracked");
    let state = dir.0.join("state");
    let checkout = repo(&dir.0.join("app"));
    fs::create_dir_all(checkout.join("other")).expect("other");
    fs::write(checkout.join("other/file"), "x").expect("other");
    let pdf = source(&dir.0, "pdf", "v1");
    run(&[in_checkout("pdf", &pdf, &checkout)], &state, false);
    assert_eq!(
        untracked(&checkout, &state),
        vec![".claude/skills/pdf".to_owned()]
    );
    fs::write(checkout.join(".gitignore"), ".claude/\n").expect("ignore");
    assert!(untracked(&checkout, &state).is_empty());
}
