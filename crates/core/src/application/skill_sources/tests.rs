use super::*;
use crate::application::{space, space_sync};
use crate::domain::space::WorkspaceKind;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Setup {
    dir: PathBuf,
    root: PathBuf,
    upstream: PathBuf,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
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

/// A workspace and an upstream repository holding two skills under `skills/`.
fn setup(name: &str) -> Setup {
    let dir = std::env::temp_dir().join(format!("igris-skill-src-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("space");
    space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
    space_sync::init_repo(&root).expect("repo");
    let upstream = dir.join("upstream");
    for skill in ["pdf", "docx"] {
        let folder = upstream.join("skills").join(skill);
        fs::create_dir_all(folder.join("scripts")).expect("skill");
        fs::write(
            folder.join("SKILL.md"),
            format!("---\nname: {skill}\ndescription: Works with {skill}\n---\nv1\n"),
        )
        .expect("SKILL.md");
        fs::write(folder.join("scripts/run.py"), "print(1)\n").expect("script");
    }
    git(&upstream, &["init", "-q", "-b", "main"]);
    git(&upstream, &["add", "."]);
    git(&upstream, &["commit", "-q", "-m", "v1"]);
    Setup {
        dir,
        root,
        upstream,
    }
}

fn url(s: &Setup) -> String {
    format!(
        "file:///{}",
        s.upstream
            .display()
            .to_string()
            .replace('\\', "/")
            .trim_start_matches('/')
    )
}

fn head(dir: &Path) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .expect("git");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[test]
fn only_safe_transports_are_fetched() {
    for good in [
        "https://github.com/acme/skills.git",
        "ssh://git@github.com/acme/skills.git",
        "git@github.com:acme/skills.git",
        "file:///C:/repos/skills",
    ] {
        assert!(is_url(good), "{good}");
        assert!(check_url(good).is_ok(), "{good}");
    }
    for bad in [
        "http://example.com/skills.git",
        "git://example.com/skills.git",
        "ext::sh -c touch% /tmp/pwned",
        "fd::17",
        "https://example.com/--upload-pack=x",
        "-oProxyCommand=x",
    ] {
        assert!(check_url(bad).is_err(), "{bad}");
    }
    let helper = check_url("ext::sh -c id").unwrap_err();
    assert!(helper.contains("remote helper"), "{helper}");
    assert!(!is_url("C:/skills/pdf"));
    assert!(!is_url("skills/pdf"));
}

#[test]
fn a_skill_is_added_from_a_repository_pinned_to_its_commit() {
    let s = setup("add");
    let skill = add(&s.root, &url(&s), Some("skills/pdf"), None, None, "m").expect("add");
    assert_eq!(skill.name, "pdf");
    assert!(s.root.join("skills/pdf/scripts/run.py").is_file());
    let settings = fs::read_to_string(s.root.join("skills/pdf/skill.toml")).expect("settings");
    let table: toml::Table = toml::from_str(&settings).expect("toml");
    let source = table["source"].as_table().expect("source");
    assert_eq!(source["url"].as_str(), Some(url(&s).as_str()));
    assert_eq!(source["path"].as_str(), Some("skills/pdf"));
    assert_eq!(source["commit"].as_str(), Some(head(&s.upstream).as_str()));
    assert!(space::check(&s.root).expect("check").problems.is_empty());
}

#[test]
fn a_repository_of_several_skills_needs_a_path() {
    let s = setup("several");
    let error = add(&s.root, &url(&s), None, None, None, "m").unwrap_err();
    assert!(
        error.contains("--folder") && error.contains("skills/pdf") && error.contains("skills/docx"),
        "{error}"
    );
    for outside in ["../space", "C:/Windows"] {
        let error = add(&s.root, &url(&s), Some(outside), None, None, "m").unwrap_err();
        assert!(
            error.contains("inside the repository"),
            "{outside}: {error}"
        );
    }
}

#[test]
fn update_follows_the_ref_and_keeps_an_edited_copy_until_forced() {
    let s = setup("update");
    add(
        &s.root,
        &url(&s),
        Some("skills/pdf"),
        None,
        Some("context:personal"),
        "m",
    )
    .expect("add");
    let same = update(&s.root, "pdf", false, false, "m").expect("check");
    assert_eq!(same.from, same.to, "up to date");
    fs::write(
        s.upstream.join("skills/pdf/SKILL.md"),
        "---\nname: pdf\ndescription: Works with pdf\n---\nv2\n",
    )
    .expect("v2");
    fs::write(s.upstream.join("skills/pdf/scripts/new.py"), "print(2)\n").expect("new");
    git(&s.upstream, &["add", "."]);
    git(&s.upstream, &["commit", "-q", "-m", "v2"]);
    let preview = update(&s.root, "pdf", false, false, "m").expect("preview");
    assert_ne!(preview.from, preview.to);
    assert!(
        preview.changed.contains(&"~ SKILL.md".to_owned()),
        "{:?}",
        preview.changed
    );
    assert!(
        preview.changed.contains(&"+ scripts/new.py".to_owned()),
        "{:?}",
        preview.changed
    );
    assert!(
        fs::read_to_string(s.root.join("skills/pdf/SKILL.md"))
            .expect("kept")
            .contains("v1"),
        "a preview writes nothing"
    );
    fs::write(
        s.root.join("skills/pdf/SKILL.md"),
        "---\nname: pdf\ndescription: mine\n---\n",
    )
    .expect("edit");
    let error = update(&s.root, "pdf", true, false, "m").unwrap_err();
    assert!(error.contains("--force"), "{error}");
    let done = update(&s.root, "pdf", true, true, "m").expect("forced");
    assert_eq!(done.to, head(&s.upstream));
    assert!(
        fs::read_to_string(s.root.join("skills/pdf/SKILL.md"))
            .expect("new")
            .contains("v2")
    );
    assert!(s.root.join("skills/pdf/scripts/new.py").is_file());
    let settings = fs::read_to_string(s.root.join("skills/pdf/skill.toml")).expect("settings");
    assert!(
        settings.contains("context:personal"),
        "scope kept: {settings}"
    );
    assert!(settings.contains(&head(&s.upstream)), "{settings}");
    let status = Command::new("git")
        .arg("-C")
        .arg(&s.root)
        .args(["status", "--porcelain", "--", "skills"])
        .output()
        .expect("status");
    assert!(
        status.stdout.is_empty(),
        "the update is committed: {}",
        String::from_utf8_lossy(&status.stdout)
    );
    assert!(space::check(&s.root).expect("check").problems.is_empty());
    let error = update(&s.root, "nope", false, false, "m").unwrap_err();
    assert!(error.contains("nope"), "{error}");
}

#[test]
fn a_skill_added_from_a_folder_has_no_source_to_update() {
    let s = setup("folder");
    crate::application::skills::add(&s.root, &s.upstream.join("skills/docx"), None, "m")
        .expect("add");
    let error = update(&s.root, "docx", false, false, "m").unwrap_err();
    assert!(error.contains("source"), "{error}");
}

#[test]
fn a_source_that_renames_its_skill_is_not_applied() {
    let s = setup("rename");
    add(&s.root, &url(&s), Some("skills/pdf"), None, None, "m").expect("add");
    fs::write(
        s.upstream.join("skills/pdf/SKILL.md"),
        "---\nname: pdf-tools\ndescription: Works with pdf\n---\n",
    )
    .expect("renamed");
    git(&s.upstream, &["commit", "-q", "-am", "rename"]);
    let error = update(&s.root, "pdf", true, false, "m").unwrap_err();
    assert!(error.contains("pdf-tools"), "{error}");
    assert!(
        fs::read_to_string(s.root.join("skills/pdf/SKILL.md"))
            .expect("kept")
            .contains("name: pdf\n"),
        "the workspace copy is untouched"
    );
}
