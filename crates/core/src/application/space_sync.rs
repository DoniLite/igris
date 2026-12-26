//! Workspace synchronization (spec 0008 W3): the workspace is a Git
//! repository on any remote. A machine joins with a partial, sparse clone:
//! it holds the typed settings and rules, lists every document through the
//! catalog, and fetches a document's content only when asked. Igris never
//! stores a credential: Git's own authentication applies.

use crate::application::space;
use crate::application::workspace::is_secret_like;
use crate::domain::session::looks_like_secret;
use crate::domain::space::{CATALOG, FileType, MARKER};
use std::collections::{BTreeMap, BTreeSet};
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
    report.committed = commit_changes(root, machine, &|_| message.clone(), &mut report)?;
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
    git(root, &["log", "-1", "--format=%s", "--", path]).is_ok_and(|subject| {
        let subject = subject.trim();
        subject == format!("igris: sync from {}", plain(machine))
            || subject.starts_with(&format!("igris: {} — ", plain(machine)))
    })
}

/// The workspace's Git status, as the daemon's watcher compares it
/// between looks; empty outside a Git repository.
pub fn status(root: &Path) -> String {
    if !root.join(".git").exists() {
        return String::new();
    }
    let porcelain =
        git(root, &["status", "--porcelain=v1", "--untracked-files=all"]).unwrap_or_default();
    // Git shows a file edited again the same way: its size and time tell
    // the watcher it changed (a fixed invalid file starts a round).
    porcelain
        .lines()
        .map(|line| {
            let stamp = line
                .get(3..)
                .and_then(|path| fs::symlink_metadata(root.join(path.trim_matches('"'))).ok())
                .map(|metadata| {
                    let modified = metadata
                        .modified()
                        .ok()
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|elapsed| elapsed.as_nanos())
                        .unwrap_or(0);
                    format!(" {} {modified}", metadata.len())
                })
                .unwrap_or_default();
            format!("{line}{stamp}\n")
        })
        .collect()
}

/// What one automatic round did (spec 0025 R1).
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Round {
    /// The commit made from this machine's changes, if any.
    pub committed: Option<String>,
    /// Files left out of the commit, and why.
    pub skipped: Vec<(String, String)>,
    pub pushed: bool,
    /// The workspace commit changed: this machine's or the remote's.
    pub moved: bool,
    /// Why the round stopped short, with what to do.
    pub problem: Option<String>,
}

/// One automatic round (spec 0025 R1): commits this machine's valid
/// changes as `igris: <machine> — <files>`, takes the remote's commits
/// (fast-forward, or this machine's commits replayed on them), and
/// pushes. On a conflict it stops and leaves the tree as it was; a
/// person resolves it with `igris space sync`.
pub fn auto_round(root: &Path, machine: &str) -> Result<Round, String> {
    let mut round = Round::default();
    if !root.join(".git").exists() {
        return Ok(round);
    }
    let before = git(root, &["rev-parse", "-q", "--verify", "HEAD"]).ok();
    let mut report = SyncReport::default();
    let name = plain(machine);
    round.committed = commit_changes(
        root,
        machine,
        &|paths| format!("igris: {name} — {}", short_list(paths)),
        &mut report,
    )?;
    round.skipped = report.skipped;
    if has_remote(root) {
        round.problem = take_remote(root, machine, &mut round);
    }
    refresh_sparse(root)?;
    round.moved = git(root, &["rev-parse", "-q", "--verify", "HEAD"]).ok() != before;
    Ok(round)
}

/// The fetch, integration and push of a round; the problem that stopped
/// it, if any.
fn take_remote(root: &Path, machine: &str, round: &mut Round) -> Option<String> {
    if let Err(error) = git(root, &["fetch", "-q", "origin"]) {
        return Some(format!(
            "the workspace remote did not answer ({}); changes stay committed here and go out at the next round",
            first_line(&error)
        ));
    }
    let branch = git(root, &["symbolic-ref", "--short", "HEAD"])
        .ok()?
        .trim()
        .to_owned();
    let upstream = format!("origin/{branch}");
    let count = |range: String| {
        git(root, &["rev-list", "--count", &range])
            .ok()
            .and_then(|count| count.trim().parse::<u32>().ok())
            .unwrap_or(0)
    };
    let known = git(root, &["rev-parse", "--verify", "-q", &upstream]).is_ok();
    let (ahead, behind) = if known {
        (
            count(format!("{upstream}..HEAD")),
            count(format!("HEAD..{upstream}")),
        )
    } else {
        (1, 0)
    };
    if behind > 0 {
        let integrated = if ahead == 0 {
            git_as(
                root,
                machine,
                &["merge", "-q", "--ff-only", "--autostash", &upstream],
            )
        } else {
            replay(root, machine, &upstream)
        };
        if integrated.is_err() {
            return Some(
                "the workspace changed here and on another machine in the same files: run `igris space sync` to keep both versions".to_owned(),
            );
        }
    }
    if ahead > 0 {
        match git(
            root,
            &["push", "-q", "-u", "origin", &format!("HEAD:{branch}")],
        ) {
            Ok(_) => round.pushed = true,
            Err(error) => {
                return Some(format!(
                    "the push to the workspace remote failed ({}); changes stay committed here",
                    first_line(&error)
                ));
            }
        }
    }
    None
}

/// Replays this machine's commits on `upstream`. The catalog, which both
/// sides rewrite, takes the entries of both (a machine holding part of the
/// workspace cannot rebuild it from its files); any other conflict aborts.
/// Replayed commits need a committer: Igris on this machine when Git does
/// not know the person.
fn replay(root: &Path, machine: &str, upstream: &str) -> Result<String, String> {
    if git_as(root, machine, &["rebase", "-q", "--autostash", upstream]).is_ok() {
        return Ok(String::new());
    }
    for _ in 0..100 {
        let conflicted = git(root, &["diff", "--name-only", "--diff-filter=U"])?;
        let conflicted: Vec<&str> = conflicted.lines().filter(|line| !line.is_empty()).collect();
        if conflicted != [CATALOG] {
            break;
        }
        merge_catalogs(root)?;
        git(root, &["add", "--", CATALOG])?;
        if git_as(
            root,
            machine,
            &["-c", "core.editor=true", "rebase", "--continue"],
        )
        .is_ok()
        {
            return Ok(String::new());
        }
    }
    let _ = git(root, &["rebase", "--abort"]);
    Err("conflict".to_owned())
}

/// Writes the catalog in conflict as the union of both sides' entries, the
/// replayed commit's winning for the same path.
fn merge_catalogs(root: &Path) -> Result<(), String> {
    let side = |stage: &str| -> Result<space::Catalog, String> {
        let text = git(root, &["show", &format!(":{stage}:{CATALOG}")])?;
        serde_json::from_str(&text).map_err(|error| format!("{CATALOG}: {error}"))
    };
    let (mut base, replayed) = (side("2")?, side("3")?);
    for entry in replayed.entries {
        base.entries.retain(|known| known.path != entry.path);
        base.entries.push(entry);
    }
    base.entries.sort_by(|a, b| a.path.cmp(&b.path));
    let text = serde_json::to_string_pretty(&base).map_err(|error| error.to_string())?;
    fs::write(root.join(CATALOG), text).map_err(|error| format!("cannot write {CATALOG}: {error}"))
}

/// At most three of `paths`, the catalog left out, then how many more.
fn short_list(paths: &[String]) -> String {
    let named: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| *path != CATALOG)
        .collect();
    let mut list = named.iter().take(3).copied().collect::<Vec<_>>().join(", ");
    if named.len() > 3 {
        list.push_str(&format!(" and {} more", named.len() - 3));
    }
    if list.is_empty() {
        list = "catalog".to_owned();
    }
    list
}

/// Why a file must not leave this machine, if it must not: secret-like by
/// name or content, or larger than 1 MB.
pub fn refusal_reason(root: &Path, path: &str) -> Option<String> {
    refusal(root, path, &BTreeMap::new())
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
        note_reads(root, paths, crate::adapters::clock::unix_now())?;
    }
    Ok(paths.to_vec())
}

/// Where this machine notes when it last read each fetched file: inside
/// `.git`, so it is never committed or shared.
fn reads_path(root: &Path) -> std::path::PathBuf {
    root.join(".git").join("igris-reads.json")
}

fn load_reads(root: &Path) -> std::collections::BTreeMap<String, u64> {
    fs::read_to_string(reads_path(root))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Notes that `paths` were read at `now` (seconds since the epoch), for
/// [`forget_unread`].
pub fn note_reads(root: &Path, paths: &[String], now: u64) -> Result<(), String> {
    if !root.join(".git").is_dir() || paths.is_empty() {
        return Ok(());
    }
    let mut reads = load_reads(root);
    for path in paths {
        let at = reads.entry(path.clone()).or_default();
        *at = (*at).max(now);
    }
    let text = serde_json::to_string_pretty(&reads).map_err(|error| error.to_string())?;
    let file = reads_path(root);
    fs::write(&file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))
}

/// Sends back to the remote the fetched files not read for `keep_days`
/// days (spec 0025 R0): never an essential file, never one changed here
/// and not synced yet. Returns the files taken out.
pub fn forget_unread(root: &Path, keep_days: u32, now: u64) -> Result<Vec<String>, String> {
    if !root.join(".git").exists() || !is_sparse(root) {
        return Ok(Vec::new());
    }
    let mut reads = load_reads(root);
    let limit = u64::from(keep_days) * 86_400;
    let essential = essential_patterns(root)?;
    let changed: BTreeSet<String> = git(root, &["status", "--porcelain"])?
        .lines()
        .filter_map(|line| line.get(3..))
        .map(|path| {
            path.rsplit(" -> ")
                .next()
                .unwrap_or(path)
                .trim_matches('"')
                .to_owned()
        })
        .collect();
    let mut patterns: BTreeSet<String> = git(root, &["sparse-checkout", "list"])?
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    let forgotten: Vec<String> = reads
        .iter()
        .filter(|(path, at)| {
            let pattern = format!("/{path}");
            now.saturating_sub(**at) > limit
                && !essential.contains(&pattern)
                && !changed.contains(path.as_str())
                && patterns.contains(&pattern)
        })
        .map(|(path, _)| path.clone())
        .collect();
    if forgotten.is_empty() {
        return Ok(forgotten);
    }
    for path in &forgotten {
        patterns.remove(&format!("/{path}"));
        reads.remove(path);
    }
    let list: Vec<String> = patterns.into_iter().collect();
    git_input(
        root,
        &["sparse-checkout", "set", "--no-cone", "--stdin"],
        &list.join("\n"),
    )?;
    let text = serde_json::to_string_pretty(&reads).map_err(|error| error.to_string())?;
    fs::write(reads_path(root), text).map_err(|error| error.to_string())?;
    Ok(forgotten)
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
    message: &dyn Fn(&[String]) -> String,
    report: &mut SyncReport,
) -> Result<Option<String>, String> {
    let scan = space::check(root)?;
    // Each invalid file with the check's first message about it.
    let mut invalid: BTreeMap<&str, &str> = BTreeMap::new();
    for problem in &scan.problems {
        invalid
            .entry(problem.path.as_str())
            .or_insert(problem.message.as_str());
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
    git_as(root, machine, &["commit", "-q", "-m", &message(&paths)])?;
    Ok(Some(
        git(root, &["rev-parse", "--short", "HEAD"])?
            .trim()
            .to_owned(),
    ))
}

/// Why `path` must not be committed, if it must not.
fn refusal(root: &Path, path: &str, invalid: &BTreeMap<&str, &str>) -> Option<String> {
    if let Some(message) = invalid.get(path) {
        return Some(format!("invalid: {message}"));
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

/// The sparse patterns of the essential files (spec 0025 R0): the ones
/// every machine holds, whatever else it fetched.
fn essential_patterns(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut patterns: BTreeSet<String> = ALWAYS.iter().map(|name| format!("/{name}")).collect();
    // Every machine knows each kit's published versions and revocations.
    patterns.insert("/kits/*.versions.json".to_owned());
    // The READMEs that say what each folder is for, at any depth.
    patterns.insert("README.md".to_owned());
    for entry in space::entries(root)? {
        if !entry.file_type.essential() {
            continue;
        }
        if entry.file_type == FileType::Skill {
            // A skill is its whole folder: scripts and references come with it.
            patterns.insert(format!("/{}/", crate::domain::space::skill_folder(&entry)));
        } else {
            // A kit's entry is its manifest: its code comes at its first call.
            patterns.insert(format!("/{}", entry.path));
        }
    }
    Ok(patterns)
}

/// The sparse patterns: what is fetched already, plus the essential files.
fn refresh_sparse(root: &Path) -> Result<(), String> {
    if !is_sparse(root) {
        return Ok(());
    }
    let mut patterns: BTreeSet<String> = git(root, &["sparse-checkout", "list"])?
        .lines()
        .map(str::to_owned)
        .filter(|line| !line.is_empty())
        .collect();
    patterns.extend(essential_patterns(root)?);
    let list: Vec<String> = patterns.into_iter().collect();
    git_input(
        root,
        &["sparse-checkout", "set", "--no-cone", "--stdin"],
        &list.join("\n"),
    )?;
    Ok(())
}

/// Whether this machine holds only part of the workspace.
pub fn is_partial(root: &Path) -> bool {
    root.join(".git").exists() && is_sparse(root)
}

/// The files held here that `slim` would send back to the remote: the
/// documents, ideas, references and recipes the catalog lists.
pub fn slimmable(root: &Path) -> Result<usize, String> {
    Ok(space::entries(root)?
        .iter()
        .filter(|entry| !entry.file_type.essential() && root.join(&entry.path).is_file())
        .count())
}

/// Keeps only the essential files on this machine (spec 0025 R0), and
/// what changed here and is not synced yet; the rest stays listed and
/// comes back on demand. A full workspace becomes a partial one: with a
/// remote, later fetches leave file contents there. Returns the files
/// taken out, sorted.
pub fn slim(root: &Path) -> Result<Vec<String>, String> {
    if !root.join(".git").exists() {
        return Err(format!(
            "{} is not a Git repository: nothing to slim",
            root.display()
        ));
    }
    let held = |root: &Path| -> Result<BTreeSet<String>, String> {
        Ok(git(root, &["ls-files"])?
            .lines()
            .filter(|path| !path.is_empty() && root.join(path).is_file())
            .map(str::to_owned)
            .collect())
    };
    let before = held(root)?;
    let mut patterns = essential_patterns(root)?;
    for line in git(root, &["status", "--porcelain", "--untracked-files=no"])?.lines() {
        let Some(path) = line.get(3..) else { continue };
        let path = path.rsplit(" -> ").next().unwrap_or(path).trim_matches('"');
        patterns.insert(format!("/{path}"));
    }
    if has_remote(root) {
        git(root, &["config", "remote.origin.promisor", "true"])?;
        git(
            root,
            &["config", "remote.origin.partialclonefilter", "blob:none"],
        )?;
    }
    let list: Vec<String> = patterns.into_iter().collect();
    git_input(
        root,
        &["sparse-checkout", "set", "--no-cone", "--stdin"],
        &list.join("\n"),
    )?;
    let after = held(root)?;
    Ok(before.difference(&after).cloned().collect())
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

    /// Writes `text` at `path` under `root`, folders included.
    fn put(root: &Path, path: &str, text: &str) {
        let file = root.join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, text).expect("write");
    }

    /// An idea, an MCP server and a model profile, beside the documents.
    fn typed_files(root: &Path) -> (String, String, String) {
        let idea = "ideas/calendary.md".to_owned();
        put(
            root,
            &idea,
            "---\ntype: idea\nschema: 1\nid: calendary\nstatus: review\n---\n# Calendary as a kit\n",
        );
        let mcp = "mcp/context7.toml".to_owned();
        put(
            root,
            &mcp,
            "type = \"mcp\"\nschema = 1\nid = \"context7\"\ncommand = [\"npx\", \"context7\"]\n",
        );
        let model = "models/sonnet.toml".to_owned();
        put(
            root,
            &model,
            "type = \"model\"\nschema = 1\nid = \"sonnet\"\n[harnesses]\nclaude-code = \"sonnet\"\n",
        );
        (idea, mcp, model)
    }

    #[test]
    fn a_joining_machine_holds_the_essentials_and_leaves_ideas_on_the_remote() {
        let dir = scratch("essentials");
        let (a, b) = two_machines(&dir.0);
        let (idea, mcp, model) = typed_files(&a);
        let note = document(&a, "notes", "Meeting notes");
        assert!(sync(&a, "laptop").expect("sync a").pushed);
        sync(&b, "desktop").expect("sync b");
        assert!(b.join(&mcp).is_file() && b.join(&model).is_file());
        assert!(b.join("me/AGENTS.md").is_file());
        assert!(!b.join(&idea).exists(), "ideas stay on the remote");
        assert!(!b.join(&note).exists(), "documents stay on the remote");
        let lazy = lazy_paths(&b);
        assert!(lazy.contains(&idea) && lazy.contains(&note), "{lazy:?}");
        let listed = space::entries(&b).expect("entries");
        let entry = listed
            .iter()
            .find(|entry| entry.path == idea)
            .expect("listed");
        assert_eq!(entry.status.as_deref(), Some("review"));
        assert_eq!(entry.title.as_deref(), Some("Calendary as a kit"));
    }

    #[test]
    fn slimming_a_full_workspace_keeps_the_essentials_and_local_changes() {
        let dir = scratch("slim");
        let (a, _b) = two_machines(&dir.0);
        let (idea, mcp, model) = typed_files(&a);
        let note = document(&a, "notes", "Meeting notes");
        let draft = document(&a, "draft", "Draft");
        assert!(sync(&a, "laptop").expect("sync a").pushed);
        // An edit not synced yet stays where it is.
        fs::write(
            a.join(&draft),
            "---\ntype: document\nschema: 1\nscope: context:personal\n---\n# Draft, edited\n",
        )
        .expect("edit");
        let removed = slim(&a).expect("slim");
        assert_eq!(
            removed,
            vec![note.clone(), idea.clone()],
            "sorted, edits kept"
        );
        assert!(a.join(&mcp).is_file() && a.join(&model).is_file());
        assert!(a.join("me/AGENTS.md").is_file() && a.join("igris.toml").is_file());
        assert!(!a.join(&note).exists() && !a.join(&idea).exists());
        assert!(
            fs::read_to_string(a.join(&draft))
                .expect("kept")
                .contains("edited")
        );
        // Still listed, and fetched back on demand.
        assert!(lazy_paths(&a).contains(&note));
        fetch(&a, std::slice::from_ref(&note)).expect("fetch");
        assert!(a.join(&note).is_file());
        // Slimming again takes out what was fetched, and nothing else.
        assert_eq!(slim(&a).expect("again"), vec![note.clone()]);
        // A sync after slimming commits the edit and holds on to it.
        sync(&a, "laptop").expect("sync after slim");
        assert!(a.join(&draft).is_file());
    }

    #[test]
    fn a_fetched_file_unread_for_its_keep_days_goes_back_to_the_remote() {
        let dir = scratch("keep-days");
        let (a, _b) = two_machines(&dir.0);
        let old = document(&a, "old", "Old");
        let recent = document(&a, "recent", "Recent");
        let (_, mcp, _) = typed_files(&a);
        assert!(sync(&a, "laptop").expect("sync").pushed);
        slim(&a).expect("slim");
        let day = 86_400;
        let start = crate::adapters::clock::unix_now();
        note_reads(&a, &[old.clone(), recent.clone(), mcp.clone()], start).expect("note");
        fetch(&a, &[old.clone(), recent.clone()]).expect("fetch");
        note_reads(&a, &[old.clone(), recent.clone()], start).expect("note");
        note_reads(&a, std::slice::from_ref(&recent), start + 20 * day).expect("read again");
        assert!(
            forget_unread(&a, 30, start + 29 * day)
                .expect("too soon")
                .is_empty()
        );
        assert_eq!(
            forget_unread(&a, 30, start + 31 * day).expect("forget"),
            vec![old.clone()]
        );
        assert!(!a.join(&old).exists() && a.join(&recent).is_file());
        assert!(a.join(&mcp).is_file(), "an essential file always stays");
        // An edit not synced yet is never taken out.
        fs::write(
            a.join(&recent),
            "---\ntype: document\nschema: 1\nscope: context:personal\n---\n# Edited\n",
        )
        .expect("edit");
        assert!(
            forget_unread(&a, 30, start + 90 * day)
                .expect("kept")
                .is_empty()
        );
        assert!(a.join(&recent).is_file());
    }

    fn subject(root: &Path) -> String {
        git(root, &["log", "-1", "--format=%s"])
            .expect("log")
            .trim()
            .to_owned()
    }

    #[test]
    fn the_status_changes_when_a_changed_file_is_edited_again() {
        let dir = scratch("status");
        let (a, _) = two_machines(&dir.0);
        put(&a, "mcp/broken.toml", "type = \"mcp\"\nschema = 1\n");
        let first = status(&a);
        assert_eq!(status(&a), first, "nothing moved");
        put(
            &a,
            "mcp/broken.toml",
            "type = \"mcp\"\nschema = 1\nid = \"broken\"\ncommand = [\"x\"]\n",
        );
        assert_ne!(status(&a), first, "a fixed file starts a round");
    }

    #[test]
    fn a_round_commits_and_pushes_valid_changes_and_leaves_invalid_ones() {
        let dir = scratch("round");
        let (a, b) = two_machines(&dir.0);
        let (_, mcp, _) = typed_files(&a);
        put(&a, "mcp/broken.toml", "type = \"mcp\"\nschema = 1\n");
        let round = auto_round(&a, "laptop").expect("round");
        assert!(round.committed.is_some() && round.pushed, "{round:?}");
        assert_eq!(round.skipped.len(), 1, "{round:?}");
        let (path, reason) = &round.skipped[0];
        assert_eq!(path, "mcp/broken.toml");
        // The check's own message, so the person knows what to fix.
        assert!(
            reason.starts_with("invalid: ") && reason.contains("`id`"),
            "{reason}"
        );
        assert!(
            subject(&a).starts_with("igris: laptop — "),
            "{}",
            subject(&a)
        );
        assert!(subject(&a).contains("mcp/context7.toml"), "{}", subject(&a));
        assert!(
            written_here(&a, "mcp/context7.toml", "laptop"),
            "a round's commit is this machine's"
        );
        assert!(!written_here(&a, "mcp/context7.toml", "desktop"));
        // Nothing changed since: a round does nothing.
        let idle = auto_round(&a, "laptop").expect("idle");
        assert_eq!(idle.committed, None);
        assert!(!idle.moved);
        // The other machine takes it: fast-forward, nothing of its own.
        let taken = auto_round(&b, "desktop").expect("b");
        assert!(taken.moved && taken.committed.is_none(), "{taken:?}");
        let head = |root: &Path| git(root, &["rev-parse", "HEAD"]).expect("head");
        assert_eq!(head(&b), head(&a), "a fast-forward, no merge commit");
        assert!(
            b.join(&mcp).is_file(),
            "an essential file arrives with the commit"
        );
        assert!(!b.join("mcp/broken.toml").exists());
    }

    #[test]
    fn a_round_replays_this_machine_s_commit_on_the_remote_s() {
        let dir = scratch("round-both");
        let (a, b) = two_machines(&dir.0);
        put(
            &a,
            "models/a.toml",
            "type = \"model\"\nschema = 1\nid = \"a\"\n[harnesses]\ncodex = \"x\"\n",
        );
        assert!(auto_round(&a, "laptop").expect("a").pushed);
        put(
            &b,
            "models/b.toml",
            "type = \"model\"\nschema = 1\nid = \"b\"\n[harnesses]\ncodex = \"y\"\n",
        );
        let round = auto_round(&b, "desktop").expect("b");
        assert!(
            round.pushed && round.moved && round.problem.is_none(),
            "{round:?}"
        );
        assert!(b.join("models/a.toml").is_file() && b.join("models/b.toml").is_file());
        let catalog = space::entries(&b).expect("catalog");
        let paths: BTreeSet<&str> = catalog.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(paths.len(), catalog.len(), "each file once in the catalog");
        assert!(paths.contains("models/a.toml") && paths.contains("models/b.toml"));
        assert!(auto_round(&a, "laptop").expect("a again").moved);
        assert!(a.join("models/b.toml").is_file());
    }

    #[test]
    fn a_conflict_stops_the_round_and_leaves_the_tree_as_it_was() {
        let dir = scratch("round-conflict");
        let (a, b) = two_machines(&dir.0);
        let rules = "me/AGENTS.md";
        let text = |line: &str| format!("---\ntype: rules\nschema: 1\n---\n{line}\n");
        put(&a, rules, &text("From the laptop."));
        assert!(auto_round(&a, "laptop").expect("a").pushed);
        put(&b, rules, &text("From the desktop."));
        let round = auto_round(&b, "desktop").expect("b");
        assert!(!round.pushed, "{round:?}");
        let problem = round.problem.expect("a problem");
        assert!(problem.contains("igris space sync"), "{problem}");
        assert_eq!(
            fs::read_to_string(b.join(rules)).expect("rules"),
            text("From the desktop."),
            "this machine's version stays"
        );
        assert!(!b.join(".git/rebase-merge").exists() && !b.join(".git/rebase-apply").exists());
        assert!(
            subject(&b).starts_with("igris: desktop — "),
            "its commit stays here"
        );
    }

    #[test]
    fn a_round_without_a_remote_commits_here() {
        let dir = scratch("round-local");
        let a = dir.0.join("a");
        space::init(&a, WorkspaceKind::Personal, "Doni").expect("init");
        init_repo(&a).expect("repo");
        let round = auto_round(&a, "laptop").expect("round");
        assert!(
            round.committed.is_some() && !round.pushed && round.problem.is_none(),
            "{round:?}"
        );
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
