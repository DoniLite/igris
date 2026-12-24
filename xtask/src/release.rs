//! `cargo xtask release preview|prepare` and `cargo xtask changes check`:
//! what the repository's `release` kit and the fragment check run.

use crate::changes::{self, Fragment};
use std::path::{Path, PathBuf};
use std::process::Command;

/// What a release changes, computed without touching anything.
#[derive(Debug)]
pub struct Plan {
    pub version: String,
    pub section: String,
    pub changelog: String,
    pub cargo_toml: String,
    pub fragments: Vec<PathBuf>,
}

/// Every fragment of `changes/`, `README.md` aside, by name. Each problem
/// is reported at once.
pub fn read_fragments(dir: &Path) -> Result<Vec<(PathBuf, Fragment)>, String> {
    let mut found = Vec::new();
    let mut problems = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(error) => return Err(format!("cannot read {}: {error}", dir.display())),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read {}: {error}", dir.display()))?;
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        let file = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if file == "README.md" || file == ".gitkeep" {
            continue;
        }
        let Some(name) = file.strip_suffix(".md") else {
            problems.push(format!("changes/{file}: a fragment is a .md file"));
            continue;
        };
        if path.is_symlink() || !path.is_file() {
            problems.push(format!("changes/{file}: not a plain file"));
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read changes/{file}: {error}"))?;
        match changes::parse_fragment(name, &text) {
            Ok(fragment) => found.push((path, fragment)),
            Err(problem) => problems.push(problem),
        }
    }
    if problems.is_empty() {
        Ok(found)
    } else {
        Err(problems.join("\n"))
    }
}

/// The release of the repository at `root` on `date`.
pub fn plan(root: &Path, date: &str) -> Result<Plan, String> {
    let read = |name: &str| {
        std::fs::read_to_string(root.join(name))
            .map_err(|error| format!("cannot read {name}: {error}"))
    };
    let fragments = read_fragments(&root.join("changes"))?;
    let cargo = read("Cargo.toml")?.replace("\r\n", "\n");
    let current = cargo
        .split("[workspace.package]")
        .nth(1)
        .and_then(|table| {
            table
                .lines()
                .find_map(|line| line.trim().strip_prefix("version = \""))
                .and_then(|rest| rest.strip_suffix('"'))
        })
        .ok_or("Cargo.toml has no version in [workspace.package]")?
        .to_owned();
    let kinds: Vec<&str> = fragments.iter().map(|(_, f)| f.kind.as_str()).collect();
    let version = changes::next_version(&current, &kinds)?;
    let list: Vec<Fragment> = fragments.iter().map(|(_, f)| f.clone()).collect();
    let section = changes::section(&version, date, &list);
    let changelog =
        changes::insert_section(&read("CHANGELOG.md")?.replace("\r\n", "\n"), &section)?;
    let cargo_toml = changes::bump_workspace_version(&cargo, &version)?;
    Ok(Plan {
        version,
        section,
        changelog,
        cargo_toml,
        fragments: fragments.into_iter().map(|(path, _)| path).collect(),
    })
}

/// Today's date (UTC) as `YYYY-MM-DD`.
pub fn today() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    civil_date(seconds / 86_400)
}

/// The calendar date `days` after 1970-01-01 (Howard Hinnant's algorithm).
fn civil_date(days: u64) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn run(program: &str, args: &[&str], root: &Path) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| format!("cannot run {program}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "`{program} {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn top_level() -> Result<PathBuf, String> {
    let here = std::env::current_dir().map_err(|error| error.to_string())?;
    Ok(PathBuf::from(run(
        "git",
        &["rev-parse", "--show-toplevel"],
        &here,
    )?))
}

/// `cargo xtask release preview`: the next version and its section.
pub fn preview() -> Result<(), String> {
    let plan = plan(&top_level()?, &today())?;
    println!("next version: {}\n\n{}", plan.version, plan.section);
    Ok(())
}

/// `cargo xtask release prepare [--local]`: from an up-to-date, clean
/// `main`, a `release/vX.Y.Z` branch with the changelog section, the
/// fragments removed, and the version bumped, committed; then, unless
/// `local`, pushed, built without publishing, and proposed as a pull
/// request. It never tags and never merges.
pub fn prepare(local: bool) -> Result<(), String> {
    let root = top_level()?;
    if !run("git", &["status", "--porcelain"], &root)?.is_empty() {
        return Err("the checkout has uncommitted changes: commit or stash them first".to_owned());
    }
    if run("git", &["branch", "--show-current"], &root)? != "main" {
        return Err("prepare a release from main".to_owned());
    }
    if !local {
        run(
            "git",
            &[
                "fetch",
                "--quiet",
                "--tags",
                "origin",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
            &root,
        )?;
        if run("git", &["rev-parse", "HEAD"], &root)?
            != run("git", &["rev-parse", "origin/main"], &root)?
        {
            return Err("main differs from origin/main: pull first".to_owned());
        }
    }
    let plan = plan(&root, &today())?;
    let tag = format!("v{}", plan.version);
    let branch = format!("release/{tag}");
    if !run("git", &["tag", "--list", &tag], &root)?.is_empty() {
        return Err(format!("tag {tag} already exists"));
    }
    run("git", &["switch", "--quiet", "-c", &branch], &root)?;
    if let Err(error) = commit_release(&root, &plan, &tag) {
        // The checkout was clean on main: going back loses nothing.
        let _ = run("git", &["switch", "--quiet", "--force", "main"], &root);
        let _ = run("git", &["branch", "--quiet", "-D", &branch], &root);
        return Err(format!("{error}\nnothing was pushed; main is as it was"));
    }
    println!("committed {tag} on {branch}:\n\n{}", plan.section);
    if local {
        println!("--local: nothing pushed");
        return Ok(());
    }
    publish_branch(&root, &plan, &tag, &branch).map_err(|error| {
        format!(
            "{error}\nthe release commit is on the local branch {branch}; once the cause is fixed, finish by hand: `git push -u origin {branch}`, `gh workflow run release.yml --ref {branch}`, then `gh pr create --base main --head {branch}`, or delete the branch (`git switch main`, `git branch -D {branch}`, and `git push origin --delete {branch}` if it was pushed) and prepare again"
        )
    })
}

/// The release commit on the new branch.
fn commit_release(root: &Path, plan: &Plan, tag: &str) -> Result<(), String> {
    let root = root.to_path_buf();
    std::fs::write(root.join("CHANGELOG.md"), &plan.changelog).map_err(|e| e.to_string())?;
    std::fs::write(root.join("Cargo.toml"), &plan.cargo_toml).map_err(|e| e.to_string())?;
    for path in &plan.fragments {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        run("git", &["rm", "--quiet", &relative], &root)?;
    }
    // Rewrites the workspace members' versions in Cargo.lock, nothing else.
    run(
        "cargo",
        &["update", "--workspace", "--offline", "--quiet"],
        &root,
    )?;
    run(
        "git",
        &["add", "CHANGELOG.md", "Cargo.toml", "Cargo.lock"],
        &root,
    )?;
    run(
        "git",
        &["commit", "--quiet", "-m", &format!("chore(release): {tag}")],
        &root,
    )?;
    Ok(())
}

/// Pushes the release branch, starts the dry-run build, and opens the
/// release pull request.
fn publish_branch(root: &Path, plan: &Plan, tag: &str, branch: &str) -> Result<(), String> {
    let root = root.to_path_buf();
    run("git", &["push", "--quiet", "-u", "origin", branch], &root)?;
    run(
        "gh",
        &["workflow", "run", "release.yml", "--ref", branch],
        &root,
    )?;
    let body = format!(
        "{}\nMerging this pull request tags {tag} and publishes the release. The release build without publishing was started on this branch (`gh run list --workflow release.yml --branch {branch}`).\n",
        plan.section
    );
    let url = run(
        "gh",
        &[
            "pr",
            "create",
            "--base",
            "main",
            "--head",
            branch,
            "--title",
            &format!("chore(release): {tag}"),
            "--body",
            &body,
        ],
        &root,
    )?;
    println!("release pull request: {url}");
    Ok(())
}

/// `cargo xtask changes check [--base REF --head-ref NAME --body-file F]`:
/// every fragment is valid; with `--base`, the pull request from `REF` to
/// `HEAD` has a fragment when it needs one.
pub fn check(base: Option<&str>, head_ref: &str, body: &str) -> Result<(), String> {
    let root = top_level()?;
    read_fragments(&root.join("changes"))?;
    if let Some(base) = base {
        let changed: Vec<changes::Change> = run(
            "git",
            &[
                "diff",
                "--name-status",
                "--no-renames",
                &format!("{base}...HEAD"),
            ],
            &root,
        )?
        .lines()
        .filter_map(|line| {
            let (status, path) = line.split_once('\t')?;
            Some(changes::Change {
                path: path.to_owned(),
                removed: status.starts_with('D'),
            })
        })
        .collect();
        changes::check_pull_request(&changed, body, head_ref)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xtask-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("changes")).unwrap();
        dir
    }

    #[test]
    fn the_plan_bumps_from_the_fragments() {
        let root = scratch("plan");
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace.package]\r\nversion = \"0.1.0\"\r\n",
        )
        .unwrap();
        std::fs::write(
            root.join("CHANGELOG.md"),
            "# Changelog\n\n## 0.1.0 (2026-12-24)\n\nFirst.\n",
        )
        .unwrap();
        std::fs::write(root.join("changes/README.md"), "# How to\n").unwrap();
        std::fs::write(root.join("changes/b.md"), "---\ntype: fixed\n---\nFix.\n").unwrap();
        std::fs::write(root.join("changes/a.md"), "---\ntype: added\n---\nNew.\n").unwrap();
        let plan = plan(&root, "2027-01-02").unwrap();
        assert_eq!(plan.version, "0.1.1");
        assert!(plan.changelog.starts_with("# Changelog\n\n## 0.1.1 (2027-01-02)\n\n### Added\n\n- New.\n\n### Fixed\n\n- Fix.\n\n## 0.1.0"), "{}", plan.changelog);
        assert!(plan.cargo_toml.contains("version = \"0.1.1\""));
        assert_eq!(plan.fragments.len(), 2, "README.md is not a fragment");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn every_bad_fragment_is_reported() {
        let root = scratch("bad");
        std::fs::write(root.join("changes/one.md"), "---\ntype: nope\n---\nX.\n").unwrap();
        std::fs::write(root.join("changes/two.txt"), "x").unwrap();
        let error = read_fragments(&root.join("changes")).unwrap_err();
        assert!(
            error.contains("one.md") && error.contains("two.txt"),
            "{error}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn no_fragment_means_nothing_to_release() {
        let root = scratch("none");
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace.package]\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(root.join("CHANGELOG.md"), "# Changelog\n\n## 0.1.0\n").unwrap();
        assert!(
            plan(&root, "2027-01-02")
                .unwrap_err()
                .contains("nothing to release")
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn dates_are_calendar_dates() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(11_016), "2000-02-29");
        assert_eq!(civil_date(20_811), "2026-12-24");
    }
}
