//! Workspace synchronization (spec 0008 W3): the workspace is a Git
//! repository on any remote. A machine joins with a partial, sparse clone:
//! it holds the typed settings and rules, lists every document through the
//! catalog, and fetches a document's content only when asked. Igris never
//! stores a credential: Git's own authentication applies.

use crate::application::space;
use crate::application::workspace::is_secret_like;
use crate::domain::session::looks_like_secret;
use crate::domain::space::{CATALOG, FileType, MARKER};
use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path};
use std::process::{Command, Stdio};

/// Files above this size are not stored as is (spec 0008 §6): a reference
/// or a recipe keeps them out of Git.
pub const AS_IS_LIMIT: u64 = 1024 * 1024;

/// Files every machine holds, whatever the catalog says.
const ALWAYS: &[&str] = &[MARKER, CATALOG, "README.md", ".gitignore"];

/// What one sync did.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SyncReport {
    /// The commit made from this machine's changes, if any.
    pub committed: Option<String>,
    /// Files left out of the commit, and why.
    pub skipped: Vec<(String, String)>,
    /// Files changed here and on the remote: this machine's version stays
    /// in place, the remote's sits beside it as `<name>.from-remote.<ext>`.
    pub conflicts: Vec<String>,
    pub pushed: bool,
    pub notes: Vec<String>,
}

/// Makes `root` a Git repository, once.
pub fn init_repo(root: &Path) -> Result<(), String> {
    if !root.join(".git").exists() {
        git(root, &["init", "-q", "-b", "main"])?;
    }
    keep_line_endings(root)?;
    let ignore = root.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, "*.partial\n")
            .map_err(|error| format!("cannot write {}: {error}", ignore.display()))?;
    }
    Ok(())
}

/// Points the workspace at `url`, its remote.
pub fn set_remote(root: &Path, url: &str) -> Result<(), String> {
    init_repo(root)?;
    if has_remote(root) {
        git(root, &["remote", "set-url", "origin", url])?;
    } else {
        git(root, &["remote", "add", "origin", url])?;
    }
    Ok(())
}

/// Joins a workspace from its remote: a partial clone that holds the
/// typed settings and rules, and lists the rest through the catalog.
pub fn clone(url: &str, dir: &Path) -> Result<(), String> {
    if dir.exists()
        && fs::read_dir(dir)
            .map_err(|error| format!("cannot read {}: {error}", dir.display()))?
            .next()
            .is_some()
    {
        return Err(format!("{} is not empty", dir.display()));
    }
    let parent = dir.parent().ok_or("the folder has no parent")?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    run(
        parent,
        &[
            "clone",
            "-q",
            "--config",
            "core.autocrlf=false",
            "--filter=blob:none",
            "--sparse",
            url,
        ],
        Some(dir),
        None,
        false,
    )?;
    keep_line_endings(dir)?;
    let base: Vec<String> = ALWAYS.iter().map(|name| format!("/{name}")).collect();
    git_input(
        dir,
        &["sparse-checkout", "set", "--no-cone", "--stdin"],
        &base.join("\n"),
    )?;
    // A remote made with `git init --bare` points HEAD at a branch Igris
    // never pushes: take `main`, the branch Igris creates.
    if git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).is_err()
        && git(
            dir,
            &["rev-parse", "--verify", "-q", "refs/remotes/origin/main"],
        )
        .is_ok()
    {
        git(
            dir,
            &["checkout", "-q", "-b", "main", "--track", "origin/main"],
        )?;
    }
    refresh_sparse(dir)
}

/// Commits this machine's valid changes, takes the remote's, and pushes.
/// Files that are invalid, secret-like, or too large stay out, each with
/// its reason; a conflict keeps both versions; without the remote, the
/// work stays committed here until the next sync.
pub fn sync(root: &Path, machine: &str) -> Result<SyncReport, String> {
    init_repo(root)?;
    let mut report = SyncReport::default();
    let message = format!("igris: sync from {}", plain(machine));
    report.committed = commit_changes(root, machine, &message, &mut report)?;
    exchange(root, machine, &mut report)?;
    refresh_sparse(root)?;
    Ok(report)
}

/// Takes the remote's changes and pushes what is committed here, without
/// committing anything else: for a change made as one commit, such as a
/// kit's publication.
pub fn share(root: &Path, machine: &str) -> Result<SyncReport, String> {
    let mut report = SyncReport::default();
    if root.join(".git").exists() {
        exchange(root, machine, &mut report)?;
        refresh_sparse(root)?;
    }
    Ok(report)
}

/// Whether the files under `path` (a folder, relative with `/`) were last
/// changed on this machine: changed and not committed yet, last committed
/// by this machine's sync, or the workspace is not a Git repository.
pub fn written_here(root: &Path, path: &str, machine: &str) -> bool {
    if !root.join(".git").exists() {
        return true;
    }
    let changed = git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--",
            path,
        ],
    )
    .map(|status| !status.trim().is_empty())
    .unwrap_or(false);
    if changed {
        return true;
    }
    git(root, &["log", "-1", "--format=%s", "--", path])
        .is_ok_and(|subject| subject.trim() == format!("igris: sync from {}", plain(machine)))
}

/// Why a file must not leave this machine, if it must not: secret-like by
/// name or content, or larger than 1 MB.
pub fn refusal_reason(root: &Path, path: &str) -> Option<String> {
    refusal(root, path, &BTreeSet::new())
}

/// Takes the remote's changes and pushes; notes say what did not go out.
fn exchange(root: &Path, machine: &str, report: &mut SyncReport) -> Result<(), String> {
    if has_remote(root) {
        let branch = git(root, &["symbolic-ref", "--short", "HEAD"])?
            .trim()
            .to_owned();
        match git(root, &["fetch", "-q", "origin"]) {
            Err(error) => report.notes.push(format!(
                "the remote did not answer ({}); the work is committed here and goes out at the next sync",
                first_line(&error)
            )),
            Ok(_) => {
                let upstream = format!("origin/{branch}");
                if git(root, &["rev-parse", "--verify", "-q", &upstream]).is_ok() {
                    integrate(root, machine, &upstream, report)?;
                }
                match git(root, &["push", "-q", "-u", "origin", &format!("HEAD:{branch}")]) {
                    Ok(_) => report.pushed = true,
                    Err(error) => report.notes.push(format!(
                        "the push failed ({}); the work stays committed here",
                        first_line(&error)
                    )),
                }
            }
        }
    } else {
        report
            .notes
            .push("no remote yet: the work is committed on this machine only".to_owned());
    }
    Ok(())
}

/// Brings the content of `paths` onto this machine, from the remote when
/// it is not here yet.
pub fn fetch(root: &Path, paths: &[String]) -> Result<Vec<String>, String> {
    let mut patterns = Vec::new();
    for path in paths {
        if path.is_empty()
            || !Path::new(path)
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(format!("`{path}` is not a path inside the workspace"));
        }
        if git(root, &["ls-tree", "-r", "--name-only", "HEAD", "--", path])?
            .trim()
            .is_empty()
        {
            return Err(format!("`{path}` is not in the workspace"));
        }
        patterns.push(format!("/{path}"));
    }
    if is_sparse(root) {
        git_input(
            root,
            &["sparse-checkout", "add", "--stdin"],
            &patterns.join("\n"),
        )?;
    }
    Ok(paths.to_vec())
}

/// Takes the remote's new commits when nothing here would be touched:
/// fetch, then fast-forward if the working tree is clean. Never prompts.
/// `true` when the workspace moved.
pub fn background_fetch(root: &Path) -> Result<bool, String> {
    if !root.join(".git").exists() || !has_remote(root) {
        return Ok(false);
    }
    run(root, &["fetch", "-q", "origin"], None, None, true)?;
    let branch = git(root, &["symbolic-ref", "--short", "HEAD"])?
        .trim()
        .to_owned();
    let upstream = format!("origin/{branch}");
    let clean = git(root, &["status", "--porcelain"])?.trim().is_empty();
    let behind = git(root, &["rev-list", "--count", &format!("HEAD..{upstream}")])
        .map(|count| count.trim() != "0")
        .unwrap_or(false);
    if !clean || !behind {
        return Ok(false);
    }
    git(root, &["merge", "-q", "--ff-only", &upstream])?;
    refresh_sparse(root)?;
    Ok(true)
}

/// Tracked files this machine does not hold: left on the remote by the
/// sparse checkout. Empty outside a sparse Git checkout.
pub fn lazy_paths(root: &Path) -> BTreeSet<String> {
    if !root.join(".git").exists() || !is_sparse(root) {
        return BTreeSet::new();
    }
    git(root, &["ls-files", "-t"])
        .map(|listing| {
            listing
                .lines()
                .filter_map(|line| line.strip_prefix("S "))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `relative` is held on this machine, or only listed.
pub fn is_here(root: &Path, relative: &str) -> bool {
    root.join(relative).is_file()
}

fn integrate(
    root: &Path,
    machine: &str,
    upstream: &str,
    report: &mut SyncReport,
) -> Result<(), String> {
    if git(root, &["rebase", "-q", upstream]).is_err() {
        let _ = git(root, &["rebase", "--abort"]);
        if git_as(root, machine, &["merge", "-q", "--no-edit", upstream]).is_err() {
            let conflicted: Vec<String> = git(root, &["diff", "--name-only", "--diff-filter=U"])?
                .lines()
                .map(str::to_owned)
                .filter(|line| !line.is_empty())
                .collect();
            if conflicted.is_empty() {
                let _ = git(root, &["merge", "--abort"]);
                return Err("the remote's changes could not be merged".to_owned());
            }
            // Both versions of a conflict stay on this machine.
            let mut held = Vec::new();
            for path in &conflicted {
                if path == CATALOG {
                    git(root, &["checkout", "--theirs", "--", CATALOG])?;
                    continue;
                }
                let ours = bytes(root, &["show", &format!(":2:{path}")]);
                let theirs = bytes(root, &["show", &format!(":3:{path}")]);
                let file = root.join(path);
                match ours {
                    Some(content) => fs::write(&file, content),
                    None => fs::remove_file(&file).or(Ok(())),
                }
                .map_err(|error| format!("cannot write {path}: {error}"))?;
                if let Some(content) = theirs {
                    let side = beside(path);
                    fs::write(root.join(&side), content)
                        .map_err(|error| format!("cannot write {side}: {error}"))?;
                    git(root, &["add", "--sparse", "--", &side])?;
                    held.push(format!("/{side}"));
                }
                git(root, &["add", "--sparse", "-A", "--", path])?;
                held.push(format!("/{path}"));
                report.conflicts.push(path.clone());
            }
            space::check(root)?;
            git(root, &["add", "--", CATALOG])?;
            git_as(
                root,
                machine,
                &[
                    "commit",
                    "-q",
                    "-m",
                    &format!(
                        "igris: merge from the remote, {} conflict(s) kept side by side",
                        report.conflicts.len()
                    ),
                ],
            )?;
            if is_sparse(root) && !held.is_empty() {
                git_input(
                    root,
                    &["sparse-checkout", "add", "--stdin"],
                    &held.join("\n"),
                )?;
            }
        }
    }
    // The catalog follows the merged files.
    space::check(root)?;
    if !git(root, &["status", "--porcelain", "--", CATALOG])?
        .trim()
        .is_empty()
    {
        git(root, &["add", "--", CATALOG])?;
        // Line-ending normalization can leave nothing to commit.
        if run(root, &["diff", "--cached", "--quiet"], None, None, false).is_err() {
            git_as(
                root,
                machine,
                &["commit", "-q", "-m", "igris: refresh the catalog"],
            )?;
        }
    }
    Ok(())
}

/// Stages this machine's valid changes and commits them; the short hash.
fn commit_changes(
    root: &Path,
    machine: &str,
    message: &str,
    report: &mut SyncReport,
) -> Result<Option<String>, String> {
    let scan = space::check(root)?;
    let invalid: BTreeSet<&str> = scan
        .problems
        .iter()
        .map(|problem| problem.path.as_str())
        .collect();
    let status = git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
    )?;
    let mut paths = Vec::new();
    // A deletion already in the index (`git rm`) matches no file nor index
    // entry, so `git add` would refuse it; the commit takes it as it is.
    let mut staged_deletion = false;
    for item in status.split('\0').filter(|item| item.len() > 3) {
        let (code, path) = item.split_at(3);
        if code.starts_with('D') {
            staged_deletion = true;
            continue;
        }
        if code.contains('D') {
            paths.push(path.to_owned());
            continue;
        }
        match refusal(root, path, &invalid) {
            Some(reason) => report.skipped.push((path.to_owned(), reason)),
            None => paths.push(path.to_owned()),
        }
    }
    if paths.is_empty() && !staged_deletion {
        return Ok(None);
    }
    // Files made here are held here: the sparse checkout keeps them.
    if is_sparse(root) {
        let present: Vec<String> = paths
            .iter()
            .filter_map(|path| {
                let full = root.join(path);
                if full.is_file() {
                    Some(format!("/{path}"))
                } else if full.is_dir() {
                    Some(format!("/{}/", path.trim_end_matches('/')))
                } else {
                    None
                }
            })
            .collect();
        if !present.is_empty() {
            git_input(
                root,
                &["sparse-checkout", "add", "--stdin"],
                &present.join("\n"),
            )?;
        }
    }
    if !paths.is_empty() {
        let mut list = paths.join("\0");
        list.push('\0');
        git_input(
            root,
            &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"],
            &list,
        )?;
    }
    if run(root, &["diff", "--cached", "--quiet"], None, None, false).is_ok() {
        return Ok(None);
    }
    git_as(root, machine, &["commit", "-q", "-m", message])?;
    Ok(Some(
        git(root, &["rev-parse", "--short", "HEAD"])?
            .trim()
            .to_owned(),
    ))
}

/// Why `path` must not be committed, if it must not.
fn refusal(root: &Path, path: &str, invalid: &BTreeSet<&str>) -> Option<String> {
    if invalid.contains(path) {
        return Some("invalid: see `igris space check`".to_owned());
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if is_secret_like(name) {
        return Some("a secret-like file: keep a reference to it instead".to_owned());
    }
    let file = root.join(path);
    let size = fs::symlink_metadata(&file)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if size > AS_IS_LIMIT {
        return Some("larger than 1 MB: store it as a reference or a recipe".to_owned());
    }
    let mut text = String::new();
    if fs::File::open(&file)
        .and_then(|mut handle| handle.read_to_string(&mut text))
        .is_ok()
        && looks_like_secret(&text)
    {
        return Some("it looks like it holds a secret".to_owned());
    }
    None
}

/// The sparse patterns: what is fetched already, plus every typed file but
/// documents, which come on demand.
fn refresh_sparse(root: &Path) -> Result<(), String> {
    if !is_sparse(root) {
        return Ok(());
    }
    let mut patterns: BTreeSet<String> = git(root, &["sparse-checkout", "list"])?
        .lines()
        .map(str::to_owned)
        .filter(|line| !line.is_empty())
        .collect();
    patterns.extend(ALWAYS.iter().map(|name| format!("/{name}")));
    // Every machine knows each kit's published versions and revocations.
    patterns.insert("/kits/*.versions.json".to_owned());
    for entry in space::entries(root)? {
        match entry.file_type {
            FileType::Document => {}
            // A skill is its whole folder: scripts and references come with it.
            FileType::Skill => {
                patterns.insert(format!("/{}/", crate::domain::space::skill_folder(&entry)));
            }
            _ => {
                patterns.insert(format!("/{}", entry.path));
            }
        }
    }
    let list: Vec<String> = patterns.into_iter().collect();
    git_input(
        root,
        &["sparse-checkout", "set", "--no-cone", "--stdin"],
        &list.join("\n"),
    )?;
    Ok(())
}

/// Commits `paths` (relative, with `/`) as one change, and only them;
/// returns the commit, or `None` when nothing changed. New files stay held
/// on a sparse machine.
pub fn commit_paths(
    root: &Path,
    machine: &str,
    paths: &[String],
    message: &str,
) -> Result<Option<String>, String> {
    if paths.is_empty() {
        return Ok(None);
    }
    if is_sparse(root) {
        let present: Vec<String> = paths
            .iter()
            .filter(|path| root.join(path).is_file())
            .map(|path| format!("/{path}"))
            .collect();
        if !present.is_empty() {
            git_input(
                root,
                &["sparse-checkout", "add", "--stdin"],
                &present.join("\n"),
            )?;
        }
    }
    let mut list = paths.join("\0");
    list.push('\0');
    git_input(
        root,
        &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"],
        &list,
    )?;
    if uncommitted(root, paths)?.is_empty() {
        return Ok(None);
    }
    let identity = identity(root, machine);
    let mut args: Vec<&str> = identity.iter().map(String::as_str).collect();
    args.extend([
        "commit",
        "-q",
        "-m",
        message,
        "--pathspec-from-file=-",
        "--pathspec-file-nul",
    ]);
    run(root, &args, None, Some(&list), false)?;
    Ok(Some(git(root, &["rev-parse", "HEAD"])?.trim().to_owned()))
}

/// Of `paths`, those with changes Git has not committed.
pub fn uncommitted(root: &Path, paths: &[String]) -> Result<Vec<String>, String> {
    if !root.join(".git").exists() {
        return Ok(Vec::new());
    }
    let status = git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
    )?;
    let changed: BTreeSet<&str> = status
        .split('\0')
        .filter(|item| item.len() > 3)
        .map(|item| &item[3..])
        .collect();
    Ok(paths
        .iter()
        .filter(|path| changed.contains(path.as_str()))
        .cloned()
        .collect())
}

/// Reverts `commit` with a new commit; leaves the tree as it was when the
/// revert cannot apply cleanly.
pub fn revert(root: &Path, machine: &str, commit: &str) -> Result<(), String> {
    let identity = identity(root, machine);
    let mut args: Vec<&str> = identity.iter().map(String::as_str).collect();
    args.extend(["revert", "--no-edit", commit]);
    if let Err(error) = run(root, &args, None, None, false) {
        let _ = git(root, &["revert", "--abort"]);
        return Err(format!(
            "cannot undo {commit}: later changes touch the same files ({error})"
        ));
    }
    Ok(())
}

/// The `-c` options that make Igris the author when Git does not know the
/// person.
fn identity(root: &Path, machine: &str) -> Vec<String> {
    let known = git(root, &["config", "user.email"]).is_ok_and(|email| !email.trim().is_empty());
    if known {
        return Vec::new();
    }
    vec![
        "-c".to_owned(),
        format!("user.name=Igris on {}", plain(machine)),
        "-c".to_owned(),
        format!("user.email=igris@{}.invalid", plain(machine)),
    ]
}

/// Igris writes `\n` line endings and reads files as written: Git must not
/// convert them in this repository, whatever the machine's `core.autocrlf`.
fn keep_line_endings(root: &Path) -> Result<(), String> {
    git(root, &["config", "core.autocrlf", "false"]).map(|_| ())
}

fn is_sparse(root: &Path) -> bool {
    git(root, &["config", "--bool", "core.sparseCheckout"])
        .is_ok_and(|value| value.trim() == "true")
}

fn has_remote(root: &Path) -> bool {
    git(root, &["remote"])
        .is_ok_and(|remotes| remotes.lines().any(|remote| remote.trim() == "origin"))
}

/// `notes.md` → `notes.from-remote.md`.
fn beside(path: &str) -> String {
    match path.rsplit_once('.') {
        Some((stem, extension)) if !stem.ends_with('/') && !extension.contains('/') => {
            format!("{stem}.from-remote.{extension}")
        }
        _ => format!("{path}.from-remote"),
    }
}

fn plain(machine: &str) -> String {
    let name: String = machine
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
        .take(40)
        .collect();
    if name.is_empty() {
        "machine".to_owned()
    } else {
        name
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// Runs Git as the person when Git knows who they are, else as Igris on
/// this machine.
fn git_as(root: &Path, machine: &str, args: &[&str]) -> Result<String, String> {
    let known = git(root, &["config", "user.email"]).is_ok_and(|email| !email.trim().is_empty());
    if known {
        return git(root, args);
    }
    let name = format!("user.name=Igris on {}", plain(machine));
    let email = format!("user.email=igris@{}.invalid", plain(machine));
    let mut full = vec!["-c", name.as_str(), "-c", email.as_str()];
    full.extend_from_slice(args);
    git(root, &full)
}

pub(crate) fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    run(root, args, None, None, false)
}

fn git_input(root: &Path, args: &[&str], input: &str) -> Result<String, String> {
    run(root, args, None, Some(input), false)
}

fn bytes(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

/// Runs `git -C root args`, with `target` appended (for clone), `input` on
/// standard input, and without prompts in `background`.
fn run(
    root: &Path,
    args: &[&str],
    target: Option<&Path>,
    input: Option<&str>,
    background: bool,
) -> Result<String, String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off"])
        .args(args);
    if let Some(target) = target {
        command.arg(target);
    }
    if background {
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never");
    }
    command.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin
            .write_all(input.as_bytes())
            .map_err(|error| format!("cannot write to git: {error}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("git failed: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        let command = args
            .iter()
            .find(|arg| !arg.starts_with('-') && !arg.contains('='))
            .unwrap_or(&"");
        Err(format!("git {command} failed: {detail}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::space;
    use crate::domain::space::WorkspaceKind;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("igris-sync-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        TempDir(dir)
    }

    fn bare(dir: &Path) -> String {
        let remote = dir.join("remote.git");
        let status = Command::new("git")
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&remote)
            .status()
            .expect("git");
        assert!(status.success());
        Command::new("git")
            .arg("-C")
            .arg(&remote)
            .args(["config", "uploadpack.allowFilter", "true"])
            .status()
            .expect("git");
        format!("file://{}", remote.display().to_string().replace('\\', "/"))
    }

    fn document(root: &Path, name: &str, title: &str) -> String {
        let path = format!("contexts/personal/documents/{name}.md");
        let file = root.join(&path);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(
            &file,
            format!("---\ntype: document\nschema: 1\nscope: context:personal\n---\n# {title}\n"),
        )
        .expect("document");
        path
    }

    /// Machine `a` creates the workspace and pushes it; machine `b` joins.
    fn two_machines(dir: &Path) -> (PathBuf, PathBuf) {
        let url = bare(dir);
        let a = dir.join("a");
        space::init(&a, WorkspaceKind::Personal, "Doni").expect("init");
        set_remote(&a, &url).expect("remote");
        let report = sync(&a, "laptop").expect("first sync");
        assert!(report.pushed, "{report:?}");
        let b = dir.join("b");
        clone(&url, &b).expect("clone");
        (a, b)
    }

    #[test]
    fn a_remote_made_with_git_defaults_still_clones_the_workspace() {
        // `git init --bare` leaves HEAD on a branch Igris never pushes.
        let dir = scratch("default-head");
        let remote = dir.0.join("plain.git");
        let status = Command::new("git")
            .args(["init", "-q", "--bare", "-b", "trunk"])
            .arg(&remote)
            .status()
            .expect("git");
        assert!(status.success());
        let url = remote.display().to_string().replace('\\', "/");
        let a = dir.0.join("a");
        space::init(&a, WorkspaceKind::Personal, "Doni").expect("init");
        set_remote(&a, &url).expect("remote");
        let path = document(&a, "notes", "Meeting notes");
        assert!(sync(&a, "laptop").expect("first sync").pushed);
        let b = dir.0.join("b");
        clone(&url, &b).expect("clone");
        assert!(
            b.join("igris.toml").is_file(),
            "the workspace is checked out"
        );
        assert!(!b.join(&path).exists(), "documents stay lazy");
    }

    #[test]
    fn a_second_machine_lists_a_new_document_without_its_content_then_fetches_it() {
        let dir = scratch("lazy");
        let (a, b) = two_machines(&dir.0);
        assert!(b.join("igris.toml").is_file() && b.join("me/AGENTS.md").is_file());
        let path = document(&a, "notes", "Meeting notes");
        assert!(sync(&a, "laptop").expect("sync a").pushed);

        sync(&b, "desktop").expect("sync b");
        let listed = space::entries(&b).expect("entries");
        assert!(
            listed.iter().any(|entry| entry.path == path),
            "the catalog lists it"
        );
        assert!(!b.join(&path).exists(), "its content stays on the remote");
        assert_eq!(
            fetch(&b, std::slice::from_ref(&path)).expect("fetch"),
            std::slice::from_ref(&path)
        );
        let text = fs::read_to_string(b.join(&path)).expect("fetched");
        assert!(text.contains("Meeting notes"));
        assert!(fetch(&b, &["../outside.md".to_owned()]).is_err());
    }

    #[test]
    fn sparse_patterns_hold_whole_skill_folders() {
        let dir = scratch("skill-folder");
        let (a, b) = two_machines(&dir.0);
        let skill = a.join("skills/pdf");
        fs::create_dir_all(skill.join("scripts")).expect("skill");
        fs::write(
            skill.join("SKILL.md"),
            "---\nname: pdf\ndescription: Fills forms\n---\n",
        )
        .expect("SKILL.md");
        fs::write(skill.join("scripts/fill.py"), "print('fill')\n").expect("script");
        assert!(sync(&a, "laptop").expect("sync a").pushed);
        sync(&b, "desktop").expect("sync b");
        assert!(b.join("skills/pdf/SKILL.md").is_file());
        assert!(
            b.join("skills/pdf/scripts/fill.py").is_file(),
            "a skill's files come with it"
        );
    }

    #[test]
    fn invalid_and_secret_like_files_stay_out_of_the_commit() {
        let dir = scratch("refuse");
        let (a, _) = two_machines(&dir.0);
        fs::write(a.join(".env"), "TOKEN=x\n").expect("env");
        fs::write(
            a.join("token.md"),
            "ghp_0123456789abcdefghijklmnopqrstuvwxyz\n",
        )
        .expect("token");
        fs::write(
            a.join("me/broken.md"),
            "---\ntype: rules\nschema: 1\nscope: nowhere\n---\n",
        )
        .expect("broken");
        let fine = document(&a, "fine", "Fine");
        let report = sync(&a, "laptop").expect("sync");
        let skipped: Vec<&str> = report
            .skipped
            .iter()
            .map(|(path, _)| path.as_str())
            .collect();
        for path in [".env", "token.md", "me/broken.md"] {
            assert!(skipped.contains(&path), "{path} not skipped: {report:?}");
        }
        let tracked = git(&a, &["ls-files"]).expect("ls-files");
        assert!(
            tracked.contains(&fine) && !tracked.contains(".env") && !tracked.contains("token.md")
        );
    }

    #[test]
    fn a_conflict_keeps_both_versions_and_the_rest_syncs() {
        let dir = scratch("conflict");
        let (a, b) = two_machines(&dir.0);
        fs::write(
            a.join("me/AGENTS.md"),
            "---\ntype: rules\nschema: 1\n---\nFrom the laptop.\n",
        )
        .expect("a");
        sync(&a, "laptop").expect("sync a");
        fs::write(
            b.join("me/AGENTS.md"),
            "---\ntype: rules\nschema: 1\n---\nFrom the desktop.\n",
        )
        .expect("b");
        let other = document(&b, "other", "Other");
        let report = sync(&b, "desktop").expect("sync b");
        assert_eq!(report.conflicts, ["me/AGENTS.md"], "{report:?}");
        assert!(report.pushed, "{report:?}");
        let mine = fs::read_to_string(b.join("me/AGENTS.md")).expect("mine");
        let theirs = fs::read_to_string(b.join("me/AGENTS.from-remote.md")).expect("theirs");
        assert!(mine.contains("desktop") && theirs.contains("laptop"));
        sync(&a, "laptop").expect("sync a again");
        assert!(
            space::entries(&a)
                .expect("entries")
                .iter()
                .any(|entry| entry.path == other)
        );
    }

    #[test]
    fn the_background_fetch_follows_the_remote_only_when_nothing_here_moved() {
        let dir = scratch("background");
        let (a, b) = two_machines(&dir.0);
        let first = document(&a, "first", "First");
        sync(&a, "laptop").expect("sync a");
        assert!(background_fetch(&b).expect("fetch"), "b follows the remote");
        assert!(
            space::entries(&b)
                .expect("entries")
                .iter()
                .any(|entry| entry.path == first)
        );
        assert!(!b.join(&first).exists(), "listed, not downloaded");
        fs::write(
            b.join("me/AGENTS.md"),
            "---\ntype: rules\nschema: 1\n---\nLocal edit.\n",
        )
        .expect("edit");
        document(&a, "second", "Second");
        sync(&a, "laptop").expect("sync a");
        assert!(
            !background_fetch(&b).expect("fetch"),
            "a local change waits for a sync"
        );
        assert!(
            fs::read_to_string(b.join("me/AGENTS.md"))
                .expect("rules")
                .contains("Local edit.")
        );
    }

    #[test]
    fn a_deletion_already_staged_is_synced() {
        let dir = scratch("staged-deletion");
        let (a, _) = two_machines(&dir.0);
        let path = document(&a, "gone", "Gone");
        assert!(sync(&a, "laptop").expect("sync").pushed);
        git(&a, &["rm", "-q", &path]).expect("git rm");
        let report = sync(&a, "laptop").expect("sync after git rm");
        assert!(report.committed.is_some() && report.pushed, "{report:?}");
        assert!(
            git(&a, &["status", "--porcelain"])
                .expect("status")
                .trim()
                .is_empty()
        );
    }

    #[test]
    fn without_the_remote_the_work_is_committed_and_pushed_later() {
        let dir = scratch("offline");
        let (a, _) = two_machines(&dir.0);
        fs::rename(dir.0.join("remote.git"), dir.0.join("away.git")).expect("go offline");
        document(&a, "offline", "Offline");
        let report = sync(&a, "laptop").expect("offline sync");
        assert!(report.committed.is_some() && !report.pushed, "{report:?}");
        fs::rename(dir.0.join("away.git"), dir.0.join("remote.git")).expect("back online");
        assert!(sync(&a, "laptop").expect("sync").pushed);
    }
}
