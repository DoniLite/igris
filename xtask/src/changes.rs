//! Changelog fragments (`changes/<name>.md`, spec 0016 §6): their format,
//! the pull request check, the next version they call for, and the
//! changelog section they become.

/// Fragment types, in the order their changelog headings appear.
pub const KINDS: &[(&str, &str)] = &[
    ("breaking", "Breaking"),
    ("removed", "Removed"),
    ("deprecated", "Deprecated"),
    ("added", "Added"),
    ("changed", "Changed"),
    ("fixed", "Fixed"),
    ("security", "Security"),
];

/// The line a pull request description carries when it changes nothing a
/// person using Igris sees.
pub const NO_CHANGE: &str = "No user-visible change.";

/// One fragment: its type and the sentences for humans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    pub name: String,
    pub kind: String,
    pub body: String,
}

/// Reads one fragment file's text.
pub fn parse_fragment(name: &str, text: &str) -> Result<Fragment, String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(format!(
            "changes/{name}.md: name it with lowercase letters, digits, and dashes"
        ));
    }
    let text = text.replace("\r\n", "\n");
    let rest = text
        .strip_prefix("---\n")
        .ok_or_else(|| format!("changes/{name}.md: start with a `---` front matter block"))?;
    let (header, body) = rest
        .split_once("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(|header| (header, "")))
        .ok_or_else(|| format!("changes/{name}.md: close the front matter with `---`"))?;
    let mut kind = None;
    for line in header.lines().filter(|line| !line.trim().is_empty()) {
        match line.split_once(':') {
            Some(("type", _)) if kind.is_some() => {
                return Err(format!("changes/{name}.md: give `type` once"));
            }
            Some(("type", value)) => kind = Some(value.trim().to_owned()),
            _ => {
                return Err(format!(
                    "changes/{name}.md: unknown front matter line `{line}`"
                ));
            }
        }
    }
    let kind = kind.ok_or_else(|| format!("changes/{name}.md: give a `type`"))?;
    if !KINDS.iter().any(|(known, _)| *known == kind) {
        let known: Vec<&str> = KINDS.iter().map(|(known, _)| *known).collect();
        return Err(format!(
            "changes/{name}.md: type `{kind}` is not one of {}",
            known.join(", ")
        ));
    }
    let body = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if body.is_empty() {
        return Err(format!("changes/{name}.md: say in a sentence what changes"));
    }
    if sentences(&body) == 0 {
        return Err(format!(
            "changes/{name}.md: write whole sentences, ending with `.`, `!`, or `?`"
        ));
    }
    if sentences(&body) > 3 {
        return Err(format!(
            "changes/{name}.md: keep it to three sentences at most"
        ));
    }
    Ok(Fragment {
        name: name.to_owned(),
        kind,
        body,
    })
}

/// Sentence ends: `.`, `!`, or `?` followed by a space or the end.
fn sentences(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    chars
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|next| next.is_whitespace())
        })
        .count()
}

/// Whether a changed path needs a fragment: everything outside `docs/`,
/// `changes/`, test folders, Markdown files, and the generated `llms` files.
pub fn needs_fragment(path: &str) -> bool {
    let path = path.replace('\\', "/");
    let exempt = path.starts_with("docs/")
        || path.starts_with("changes/")
        || path.split('/').any(|segment| segment == "tests")
        || path.ends_with(".md")
        || path == "llms.txt"
        || path == "llms-full.txt";
    !exempt
}

/// One path a pull request changes; `removed` when it deletes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub removed: bool,
}

/// The pull request check: `changed` are the paths the pull request
/// changes (added, modified, or removed), `body` its description, and
/// `head_ref` its branch.
pub fn check_pull_request(changed: &[Change], body: &str, head_ref: &str) -> Result<(), String> {
    if is_release(changed, head_ref)
        || !changed.iter().any(|change| needs_fragment(&change.path))
        || changed.iter().any(|change| {
            !change.removed
                && change.path.starts_with("changes/")
                && change.path.ends_with(".md")
                && change.path != "changes/README.md"
                && change.path != "changes/release.md"
        })
        || body.lines().any(|line| line.trim() == NO_CHANGE)
    {
        return Ok(());
    }
    Err(format!(
        "this pull request changes code or configuration without a changelog fragment: add changes/<short-name>.md (see changes/README.md), or put the line `{NO_CHANGE}` in its description"
    ))
}

/// A release pull request, as the release kit makes it: branch
/// `release/vX.Y.Z`, touching only the changelog, the version, and the
/// fragments it removes.
fn is_release(changed: &[Change], head_ref: &str) -> bool {
    let versioned = head_ref.strip_prefix("release/v").is_some_and(|version| {
        let parts: Vec<&str> = version.split('.').collect();
        parts.len() == 3
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
    });
    versioned
        && changed.iter().all(|change| {
            if change.removed {
                change.path.starts_with("changes/")
            } else {
                matches!(
                    change.path.as_str(),
                    "CHANGELOG.md" | "Cargo.toml" | "Cargo.lock"
                )
            }
        })
}

/// The release note, `changes/release.md`: an optional `bump: minor` in
/// front matter, then the summary and highlights that open the version's
/// changelog section and its release page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub minor: bool,
    pub intro: String,
}

/// Reads the release note's text.
pub fn parse_release(text: &str) -> Result<Release, String> {
    let text = text.replace("\r\n", "\n");
    let (header, body) = match text.strip_prefix("---\n") {
        Some(rest) => rest
            .split_once("\n---\n")
            .ok_or("changes/release.md: close the front matter with `---`")?,
        None => ("", text.as_str()),
    };
    let mut minor = false;
    for line in header.lines().filter(|line| !line.trim().is_empty()) {
        match line
            .split_once(':')
            .map(|(key, value)| (key.trim(), value.trim()))
        {
            Some(("bump", "minor")) => minor = true,
            Some(("bump", other)) => {
                return Err(format!(
                    "changes/release.md: `bump` can only be `minor`, not `{other}`"
                ));
            }
            _ => {
                return Err(format!(
                    "changes/release.md: unknown front matter line `{line}`"
                ));
            }
        }
    }
    let intro = body.trim().to_owned();
    if intro.is_empty() {
        return Err("changes/release.md: write the release's summary".to_owned());
    }
    if intro.lines().any(|line| line.starts_with('#')) {
        return Err(
            "changes/release.md: no heading; the changelog types follow the summary".to_owned(),
        );
    }
    Ok(Release { minor, intro })
}

/// The version after `current` for fragments of these types.
#[cfg(test)]
pub fn next_version(current: &str, kinds: &[&str]) -> Result<String, String> {
    next_version_with(current, kinds, false)
}

/// The version after `current` for fragments of these types, a minor one
/// when `force_minor` (the release note asks for it).
pub fn next_version_with(
    current: &str,
    kinds: &[&str],
    force_minor: bool,
) -> Result<String, String> {
    if kinds.is_empty() {
        return Err("no changelog fragment in changes/: nothing to release".to_owned());
    }
    let parts: Vec<u64> = current
        .split('.')
        .map(|part| part.parse::<u64>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("version `{current}` is not MAJOR.MINOR.PATCH"))?;
    let [major, minor, patch] = parts[..] else {
        return Err(format!("version `{current}` is not MAJOR.MINOR.PATCH"));
    };
    if major != 0 {
        return Err(format!(
            "version {current}: the release policy sets bump rules for 0.x only"
        ));
    }
    if force_minor
        || kinds
            .iter()
            .any(|kind| matches!(*kind, "breaking" | "removed"))
    {
        Ok(format!("0.{}.0", minor + 1))
    } else {
        Ok(format!("0.{minor}.{}", patch + 1))
    }
}

/// The changelog section for a version released on `date`.
#[cfg(test)]
pub fn section(version: &str, date: &str, fragments: &[Fragment]) -> String {
    section_with(version, date, None, fragments)
}

/// The changelog section, opened by the release note's `intro`.
pub fn section_with(
    version: &str,
    date: &str,
    intro: Option<&str>,
    fragments: &[Fragment],
) -> String {
    let mut out = format!("## {version} ({date})\n");
    if let Some(intro) = intro {
        out.push_str(&format!("\n{intro}\n"));
    }
    for (kind, heading) in KINDS {
        let items: Vec<&Fragment> = fragments.iter().filter(|f| f.kind == *kind).collect();
        if items.is_empty() {
            continue;
        }
        out.push_str(&format!("\n### {heading}\n\n"));
        for item in items {
            let line: Vec<&str> = item.body.split_whitespace().collect();
            out.push_str(&format!("- {}\n", line.join(" ")));
        }
    }
    out
}

/// `changelog` with `section` placed before its first version heading.
pub fn insert_section(changelog: &str, section: &str) -> Result<String, String> {
    let at = changelog
        .find("\n## ")
        .ok_or("CHANGELOG.md has no version section to put the new one before")?;
    let section = section.trim_end_matches('\n');
    Ok(format!(
        "{}{section}\n\n{}",
        &changelog[..at + 1],
        &changelog[at + 1..]
    ))
}

/// `cargo_toml` with the version of `[workspace.package]` set to `version`.
pub fn bump_workspace_version(cargo_toml: &str, version: &str) -> Result<String, String> {
    let mut out = String::with_capacity(cargo_toml.len());
    let mut table = "";
    let mut done = false;
    for line in cargo_toml.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            table = trimmed;
        }
        if !done && table == "[workspace.package]" && trimmed.starts_with("version") {
            out.push_str(&format!("version = \"{version}\"\n"));
            done = true;
        } else {
            out.push_str(line);
        }
    }
    if done {
        Ok(out)
    } else {
        Err("Cargo.toml has no version in [workspace.package]".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fragment(kind: &str, body: &str) -> Fragment {
        Fragment {
            name: format!("{kind}-one"),
            kind: kind.to_owned(),
            body: body.to_owned(),
        }
    }

    #[test]
    fn a_fragment_has_a_known_type_and_a_body() {
        let parsed = parse_fragment(
            "kit-timeout",
            "---\ntype: fixed\n---\n\nA kit stopped at its time limit leaves no process behind.\n",
        )
        .expect("valid");
        assert_eq!(parsed.kind, "fixed");
        assert_eq!(
            parsed.body,
            "A kit stopped at its time limit leaves no process behind."
        );
        let crlf = parse_fragment("a", "---\r\ntype: added\r\n---\r\nNew.\r\n").expect("crlf");
        assert_eq!(crlf.body, "New.");
    }

    #[test]
    fn a_bad_fragment_says_what_is_wrong() {
        let unknown = parse_fragment("a", "---\ntype: feature\n---\nx\n").unwrap_err();
        assert!(unknown.contains("feature"), "{unknown}");
        assert!(
            parse_fragment("a", "type: fixed\nx\n").is_err(),
            "no front matter"
        );
        assert!(
            parse_fragment("a", "---\ntype: fixed\n---\n\n").is_err(),
            "empty body"
        );
        assert!(
            parse_fragment("a", "---\ntype: fixed\nother: 1\n---\nx\n").is_err(),
            "unknown field"
        );
        assert!(parse_fragment("Bad Name", "---\ntype: fixed\n---\nx\n").is_err());
        let twice = parse_fragment("a", "---\ntype: breaking\ntype: fixed\n---\nX.\n").unwrap_err();
        assert!(twice.contains("type"), "{twice}");
        assert!(
            parse_fragment("a", "---\ntype: fixed\n---\nno sentence end\n").is_err(),
            "at least one sentence"
        );
        let long = "One. Two. Three. Four.";
        assert!(parse_fragment("a", &format!("---\ntype: fixed\n---\n{long}\n")).is_err());
    }

    #[test]
    fn only_code_and_configuration_need_a_fragment() {
        for path in [
            "crates/core/src/lib.rs",
            "Cargo.toml",
            "install/scripts/install.sh",
            ".github/workflows/release.yml",
            ".igris/policies/project.toml",
        ] {
            assert!(needs_fragment(path), "{path}");
        }
        for path in [
            "docs/guide.md",
            "changes/kit-timeout.md",
            "crates/daemon/tests/peer.rs",
            "README.md",
            ".igris/AGENTS.md",
            "llms.txt",
            "llms-full.txt",
        ] {
            assert!(!needs_fragment(path), "{path}");
        }
    }

    fn touched(paths: &[&str]) -> Vec<Change> {
        paths
            .iter()
            .map(|path| match path.strip_prefix('-') {
                Some(path) => Change {
                    path: path.to_owned(),
                    removed: true,
                },
                None => Change {
                    path: (*path).to_owned(),
                    removed: false,
                },
            })
            .collect()
    }

    #[test]
    fn a_pull_request_changing_code_needs_a_fragment_or_the_line() {
        let code = touched(&["crates/core/src/lib.rs"]);
        let missing = check_pull_request(&code, "Refactor.", "fix-x").unwrap_err();
        assert!(missing.contains("changes/"), "{missing}");
        assert!(missing.contains(NO_CHANGE), "{missing}");
        let with = touched(&["crates/core/src/lib.rs", "changes/kit-timeout.md"]);
        check_pull_request(&with, "", "fix-x").expect("fragment");
        check_pull_request(
            &code,
            "Refactor.\r\n\r\nNo user-visible change.\r\n",
            "fix-x",
        )
        .expect("line");
        check_pull_request(&touched(&["docs/guide.md"]), "", "docs-x").expect("docs only");
        assert!(
            check_pull_request(&code, "It has No user-visible change. here", "x").is_err(),
            "the line stands alone"
        );
    }

    #[test]
    fn a_removed_fragment_or_the_readme_is_not_a_fragment() {
        let removed = touched(&["crates/core/src/lib.rs", "-changes/old.md"]);
        assert!(check_pull_request(&removed, "", "fix-x").is_err());
        let readme = touched(&["crates/core/src/lib.rs", "changes/README.md"]);
        assert!(check_pull_request(&readme, "", "fix-x").is_err());
    }

    #[test]
    fn only_a_real_release_pull_request_skips_the_fragment() {
        let release = touched(&["CHANGELOG.md", "Cargo.toml", "Cargo.lock", "-changes/a.md"]);
        check_pull_request(&release, "", "release/v0.1.1").expect("release");
        let sneaked = touched(&["CHANGELOG.md", "Cargo.toml", "crates/core/src/lib.rs"]);
        assert!(
            check_pull_request(&sneaked, "", "release/v0.1.1").is_err(),
            "code in a release branch"
        );
        let release = touched(&["CHANGELOG.md", "Cargo.toml"]);
        assert!(check_pull_request(&release, "", "release/main").is_err());
        assert!(check_pull_request(&release, "", "release/v0.1.1-x").is_err());
    }

    #[test]
    fn the_release_note_gives_an_intro_and_may_ask_for_a_minor() {
        let note =
            parse_release("---\nbump: minor\n---\n\nThe interactive CLI.\n\n- Welcome screen.\n")
                .unwrap();
        assert_eq!(
            note,
            Release {
                minor: true,
                intro: "The interactive CLI.\n\n- Welcome screen.".to_owned()
            }
        );
        let plain = parse_release("A summary.\r\n").unwrap();
        assert_eq!(
            plain,
            Release {
                minor: false,
                intro: "A summary.".to_owned()
            }
        );
        assert!(
            parse_release("---\nbump: major\n---\nX.\n")
                .unwrap_err()
                .contains("minor")
        );
        assert!(parse_release("---\ntype: added\n---\nX.\n").is_err());
        assert!(
            parse_release("---\nbump: minor\n---\n\n")
                .unwrap_err()
                .contains("summary")
        );
        assert!(
            parse_release("### Added\n\n- X.\n")
                .unwrap_err()
                .contains("heading")
        );
    }

    #[test]
    fn a_minor_can_be_asked_for_without_a_breaking_change() {
        assert_eq!(
            next_version_with("0.1.2", &["added"], true).unwrap(),
            "0.2.0"
        );
        assert_eq!(
            next_version_with("0.1.2", &["breaking"], true).unwrap(),
            "0.2.0"
        );
        assert!(
            next_version_with("0.1.2", &[], true).is_err(),
            "still needs fragments"
        );
    }

    #[test]
    fn the_intro_comes_first_in_the_section() {
        let text = section_with(
            "0.2.0",
            "2027-01-05",
            Some("The CLI.\n\n- Welcome."),
            &[fragment("added", "New.")],
        );
        assert_eq!(
            text,
            "## 0.2.0 (2027-01-05)\n\nThe CLI.\n\n- Welcome.\n\n### Added\n\n- New.\n"
        );
    }

    #[test]
    fn the_release_note_is_not_a_fragment() {
        assert!(
            check_pull_request(
                &touched(&["crates/core/src/lib.rs", "changes/release.md"]),
                "",
                "x"
            )
            .is_err()
        );
    }

    #[test]
    fn the_bump_follows_the_fragment_types() {
        assert_eq!(next_version("0.1.0", &["fixed"]).unwrap(), "0.1.1");
        assert_eq!(
            next_version("0.1.3", &["added", "security"]).unwrap(),
            "0.1.4"
        );
        assert_eq!(
            next_version("0.1.3", &["fixed", "breaking"]).unwrap(),
            "0.2.0"
        );
        assert_eq!(next_version("0.4.2", &["removed"]).unwrap(), "0.5.0");
        assert!(next_version("0.1.0", &[]).is_err(), "nothing to release");
        assert!(
            next_version("1.2.0", &["fixed"]).is_err(),
            "1.0 rules not set"
        );
        assert!(next_version("0.x.0", &["fixed"]).is_err());
    }

    #[test]
    fn the_section_groups_fragments_by_type_in_a_fixed_order() {
        let text = section(
            "0.2.0",
            "2027-01-05",
            &[
                fragment("fixed", "Fix one."),
                fragment("breaking", "Break one.\nSecond line."),
                fragment("fixed", "Fix two."),
            ],
        );
        assert_eq!(
            text,
            "## 0.2.0 (2027-01-05)\n\n### Breaking\n\n- Break one. Second line.\n\n### Fixed\n\n- Fix one.\n- Fix two.\n"
        );
    }

    #[test]
    fn the_section_goes_before_the_latest_version() {
        let changelog = "# Changelog\n\n## 0.1.0 (2026-12-24)\n\nFirst.\n";
        let out =
            insert_section(changelog, "## 0.1.1 (2027-01-02)\n\n### Fixed\n\n- X.\n").unwrap();
        assert_eq!(
            out,
            "# Changelog\n\n## 0.1.1 (2027-01-02)\n\n### Fixed\n\n- X.\n\n## 0.1.0 (2026-12-24)\n\nFirst.\n"
        );
        assert!(insert_section("# Changelog\n", "## 0.1.1\n").is_err());
    }

    #[test]
    fn only_the_workspace_version_is_bumped() {
        let cargo = "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace.dependencies]\nfoo = { version = \"0.1.0\" }\n";
        let out = bump_workspace_version(cargo, "0.1.1").unwrap();
        assert!(
            out.contains("[workspace.package]\nversion = \"0.1.1\"\n"),
            "{out}"
        );
        assert!(out.contains("foo = { version = \"0.1.0\" }"), "{out}");
        assert!(bump_workspace_version("[package]\nversion = \"1\"\n", "0.1.1").is_err());
    }
}
