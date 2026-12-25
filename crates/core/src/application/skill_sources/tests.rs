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

#[test]
fn addresses_are_checked_by_their_parts() {
    for good in [
        "https://github.com/acme/my--skills.git",
        "https://[::1]/repo.git",
        "git@github.com:acme/skills.git",
        "file:///home/me/skills",
    ] {
        assert!(check_url(good).is_ok(), "{good}: {:?}", check_url(good));
    }
    for (bad, says) in [
        ("ssh://-oProxyCommand=id/repo", "not a repository address"),
        ("git@-oProxyCommand=id:repo", "not a repository address"),
        (
            "https://deploy:hunter22@git.example/skills.git",
            "credentials",
        ),
        (
            "https://ghp_token@github.com/acme/skills.git",
            "credentials",
        ),
        ("file://attacker.example/share/repo", "this machine"),
        ("file:////attacker.example/share/repo", "this machine"),
        ("https://example.com/a\tb", "not a repository address"),
        ("ext::sh -c id", "remote helper"),
    ] {
        let error = check_url(bad).unwrap_err();
        assert!(error.contains(says), "{bad}: {error}");
        assert!(
            !error.contains("hunter22"),
            "the password is not repeated: {error}"
        );
    }
    assert!(!is_url("my--folder/skill"));
}

#[test]
fn a_repository_of_one_skill_in_a_folder_needs_no_path() {
    let s = setup("one");
    fs::remove_dir_all(s.upstream.join("skills/docx")).expect("one left");
    git(&s.upstream, &["add", "-A"]);
    git(&s.upstream, &["commit", "-q", "-m", "one"]);
    let skill = add(&s.root, &url(&s), None, None, None, "m").expect("add");
    assert_eq!(skill.name, "pdf");
    let settings = fs::read_to_string(s.root.join("skills/pdf/skill.toml")).expect("settings");
    assert!(settings.contains("path = \"skills/pdf\""), "{settings}");
}

#[test]
fn odd_refs_and_folders_are_refused() {
    let s = setup("odd");
    let error = add(&s.root, &url(&s), Some("skills/pdf"), Some(""), None, "m").unwrap_err();
    assert!(error.contains("branch or tag"), "{error}");
    let error = add(&s.root, &url(&s), Some(".git/hooks"), None, None, "m").unwrap_err();
    assert!(error.contains("inside the repository"), "{error}");
}

#[test]
fn line_endings_stay_the_repository_s_with_text_auto() {
    let s = setup("eol");
    fs::write(s.upstream.join(".gitattributes"), "* text=auto\n").expect("attributes");
    git(&s.upstream, &["add", "."]);
    git(&s.upstream, &["commit", "-q", "-m", "attributes"]);
    add(&s.root, &url(&s), Some("skills/pdf"), None, None, "m").expect("add");
    let bytes = fs::read(s.root.join("skills/pdf/SKILL.md")).expect("skill");
    assert!(!bytes.contains(&b'\r'), "LF kept on every machine");
}

#[test]
fn a_source_without_its_digest_counts_as_edited() {
    let s = setup("nodigest");
    add(&s.root, &url(&s), Some("skills/pdf"), None, None, "m").expect("add");
    let settings_path = s.root.join("skills/pdf/skill.toml");
    let settings = fs::read_to_string(&settings_path).expect("settings");
    let without: String = settings
        .lines()
        .filter(|line| !line.starts_with("digest"))
        .map(|line| format!("{line}\n"))
        .collect();
    fs::write(&settings_path, without).expect("no digest");
    fs::write(s.upstream.join("skills/pdf/extra.md"), "more\n").expect("v2");
    git(&s.upstream, &["add", "."]);
    git(&s.upstream, &["commit", "-q", "-m", "v2"]);
    let error = update(&s.root, "pdf", true, false, "m").unwrap_err();
    assert!(error.contains("--force"), "{error}");
}

#[test]
fn an_update_leaves_folders_it_did_not_make() {
    let s = setup("siblings");
    add(&s.root, &url(&s), Some("skills/pdf"), None, None, "m").expect("add");
    for name in ["pdf.igris-old", "pdf.igris-update"] {
        fs::create_dir_all(s.root.join("skills").join(name)).expect("theirs");
        fs::write(s.root.join("skills").join(name).join("notes.txt"), "mine\n").expect("theirs");
    }
    fs::write(s.upstream.join("skills/pdf/extra.md"), "more\n").expect("v2");
    git(&s.upstream, &["add", "."]);
    git(&s.upstream, &["commit", "-q", "-m", "v2"]);
    update(&s.root, "pdf", true, false, "m").expect("update");
    for name in ["pdf.igris-old", "pdf.igris-update"] {
        assert!(
            s.root.join("skills").join(name).join("notes.txt").is_file(),
            "{name} kept"
        );
    }
    assert!(s.root.join("skills/pdf/extra.md").is_file());
}
