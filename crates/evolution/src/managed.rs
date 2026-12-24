//! Paths Igris manages for evolutions (spec 0015 E3): a clone of Igris's
//! source in the machine's cache, the source worktree a harness edits,
//! candidates to build, and the patch set kept in the owner's workspace
//! under `igris/evolution/`. Nothing here prints: callers report.

use super::{
    export, git_output, git_text, load_series, plan_candidate, plan_export, prepare_candidate,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// The machine's evolution folders, under `cache/evolution`.
pub struct Managed {
    root: PathBuf,
}

impl Managed {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// The clone of Igris's source.
    pub fn clone_dir(&self) -> PathBuf {
        self.root.join("igris")
    }

    /// The worktree a harness edits.
    pub fn source(&self) -> PathBuf {
        self.root.join("source")
    }

    pub fn candidates(&self) -> PathBuf {
        self.root.join("candidates")
    }

    fn state_file(&self) -> PathBuf {
        self.root.join("state.toml")
    }
}

/// The patch set the workspace holds now: `igris/evolution/current.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Current {
    /// The set's folder under `igris/evolution/sets/`: its last commit.
    pub set: String,
    /// The upstream commit the set applies to.
    pub base: String,
    /// Where Igris's source comes from.
    pub upstream: String,
    /// The machine that saved it.
    pub machine: String,
}

/// What `start` set up, kept for `save`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct State {
    base: String,
    upstream: String,
    branch: String,
    /// The workspace's set the source holds, if any.
    set: Option<String>,
    /// The source's last commit when it matched `set`: a later one is not
    /// saved yet.
    head: String,
}

#[derive(Debug)]
pub struct Started {
    pub source: PathBuf,
    pub branch: String,
    pub base: String,
    /// Patches of the workspace's set replayed into a new source.
    pub applied: usize,
    /// The source was there already and was kept as it is.
    pub kept: bool,
}

#[derive(Debug)]
pub struct Saved {
    pub set: String,
    pub patches: usize,
}

fn current_file(workspace: &Path) -> PathBuf {
    workspace
        .join("igris")
        .join("evolution")
        .join("current.toml")
}

/// The set folder of `current` in `workspace`.
pub fn set_dir(workspace: &Path, set: &str) -> Result<PathBuf, String> {
    let mut path = workspace.to_path_buf();
    // Read without following links: a link here would point outside the
    // workspace.
    for part in ["igris", "evolution", "sets", set] {
        path.push(part);
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(format!(
                "{} is a link; evolutions are read from plain folders",
                path.display()
            ));
        }
    }
    Ok(path)
}

/// The workspace's current patch set, if it has one.
pub fn read_current(workspace: &Path) -> Result<Option<Current>, String> {
    let file = current_file(workspace);
    match fs::read_to_string(&file) {
        Ok(text) => {
            let current: Current = toml::from_str(&text)
                .map_err(|error| format!("{} is invalid: {error}", file.display()))?;
            // The set names a folder and the base a Git revision: only a
            // full commit id, never a path or an option.
            for (field, value) in [("set", &current.set), ("base", &current.base)] {
                if !is_commit(value) {
                    return Err(format!("{}: `{field}` is not a commit id", file.display()));
                }
            }
            if current.upstream.starts_with('-') {
                return Err(format!("{}: `upstream` is not a URL", file.display()));
            }
            Ok(Some(current))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {}: {error}", file.display())),
    }
}

/// A full Git commit id, SHA-1 or SHA-256, in lowercase.
fn is_commit(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Clones Igris's source into the cache, or fetches what is new.
fn ensure_clone(managed: &Managed, upstream: &str) -> Result<PathBuf, String> {
    let clone = managed.clone_dir();
    if clone.join(".git").exists() {
        git_text(&clone, ["remote", "set-url", "origin", upstream])?;
        git_text(&clone, ["fetch", "-q", "--tags", "origin"])?;
        return Ok(clone);
    }
    fs::create_dir_all(&managed.root)
        .map_err(|error| format!("cannot create {}: {error}", managed.root.display()))?;
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "protocol.ext.allow=never",
            "clone",
            "-q",
            "--",
            upstream,
        ])
        .arg(&clone)
        .output()
        .map_err(|error| format!("cannot start Git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot clone Igris's source from {upstream}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(clone)
}

fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !name.starts_with('.')
}

/// Sets up the source worktree on branch `igris/evolve/<name>`: from the
/// workspace's patch set when there is one (its base, its patches
/// replayed), else from `base` (the running version's tag). An existing
/// source is kept as it is.
pub fn start(
    managed: &Managed,
    upstream: &str,
    workspace: Option<&Path>,
    base: &str,
    name: &str,
) -> Result<Started, String> {
    if !plain_name(name) {
        return Err(format!("`{name}` is not a plain evolution name"));
    }
    let branch = format!("igris/evolve/{name}");
    let source = managed.source();
    let current = match workspace {
        Some(workspace) => read_current(workspace)?,
        None => None,
    };
    let clone = ensure_clone(managed, upstream)?;
    if source.exists() {
        let state = load_state(managed)?;
        let wanted = current.as_ref().map(|current| current.set.clone());
        if wanted.is_none() || state.set == wanted {
            return Ok(Started {
                branch: git_text(&source, ["branch", "--show-current"])?,
                source,
                base: state.base,
                applied: 0,
                kept: true,
            });
        }
        let head = git_text(&source, ["rev-parse", "HEAD"])?;
        let clean = git_text(&source, ["status", "--porcelain"])?.is_empty();
        if head != state.head || !clean {
            let machine = current.map(|current| current.machine).unwrap_or_default();
            return Err(format!(
                "the workspace holds a newer evolution, saved on {machine}, and the source at {} has unsaved commits or changes: keep them (`git format-patch`), remove that folder, and run `igris evolve start` again",
                source.display()
            ));
        }
        git_output(
            &clone,
            [
                OsStr::new("worktree"),
                OsStr::new("remove"),
                OsStr::new("--force"),
                source.as_os_str(),
            ],
        )?;
    }
    git_text(&clone, ["worktree", "prune"])?;
    let base_commit = match &current {
        Some(current) => current.base.clone(),
        None => git_text(
            &clone,
            ["rev-parse", "--verify", &format!("{base}^{{commit}}")],
        )
        .map_err(|_| format!("Igris's source has no `{base}`: pass the revision to start from"))?,
    };
    git_output(
        &clone,
        [
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("-q"),
            OsStr::new("-B"),
            OsStr::new(&branch),
            source.as_os_str(),
            OsStr::new(&base_commit),
        ],
    )?;
    let mut state = State {
        base: base_commit.clone(),
        upstream: upstream.to_owned(),
        branch: branch.clone(),
        set: None,
        head: git_text(&source, ["rev-parse", "HEAD"])?,
    };
    save_state(managed, &state)?;
    let mut applied = 0;
    if let (Some(current), Some(workspace)) = (&current, workspace) {
        let set = set_dir(workspace, &current.set)?;
        let series = load_series(&set)?;
        let patches: Vec<PathBuf> = series.patches.iter().map(|name| set.join(name)).collect();
        if let Err(error) = git_output(&source, super::replay_args(&source, &patches)) {
            return Err(format!(
                "replaying the workspace's evolutions stopped in {}: {error}; resolve it there and run `git am --continue`",
                source.display()
            ));
        }
        applied = patches.len();
        state.set = Some(current.set.clone());
        state.head = git_text(&source, ["rev-parse", "HEAD"])?;
        save_state(managed, &state)?;
    }
    Ok(Started {
        source,
        branch,
        base: base_commit,
        applied,
        kept: false,
    })
}

/// Saves the source's commits since its base as the workspace's patch
/// set, refusing a change that adds secret-like text or touches a
/// secret-like file. The caller commits and syncs the workspace.
pub fn save(managed: &Managed, workspace: &Path, machine: &str) -> Result<Saved, String> {
    let source = managed.source();
    if !source.exists() {
        return Err(
            "no evolution started on this machine: run `igris evolve start` first".to_owned(),
        );
    }
    let mut state = load_state(managed)?;
    if let Some(current) = read_current(workspace)?
        && state.set.as_ref() != Some(&current.set)
    {
        return Err(format!(
            "the workspace holds a newer evolution, saved on {}: run `igris evolve start` to take it, then save",
            current.machine
        ));
    }
    let saved = publish(&source, workspace, &state.base, &state.upstream, machine)?;
    state.set = Some(saved.set.clone());
    state.head = saved.set.clone();
    save_state(managed, &state)?;
    Ok(saved)
}

/// Exports `source`'s commits since `base` as the workspace's evolution,
/// screened for secrets, and names it in `current.toml`.
fn publish(
    source: &Path,
    workspace: &Path,
    base: &str,
    upstream: &str,
    machine: &str,
) -> Result<Saved, String> {
    let plan = plan_export(source, workspace, base).map_err(|error| {
        if error.contains("already exists") {
            "these commits are already saved in the workspace".to_owned()
        } else {
            error
        }
    })?;
    let series = export(&plan)?;
    if let Err(problem) = screen(&plan.destination, &series.patches) {
        let _ = fs::remove_dir_all(&plan.destination);
        return Err(problem);
    }
    let current = Current {
        set: plan.head_commit.clone(),
        base: base.to_owned(),
        upstream: upstream.to_owned(),
        machine: machine.to_owned(),
    };
    let file = current_file(workspace);
    let text = toml::to_string(&current).map_err(|error| error.to_string())?;
    fs::write(&file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    Ok(Saved {
        set: plan.head_commit,
        patches: series.patches.len(),
    })
}

/// What rebuilding the workspace's evolution on a release gave.
#[derive(Debug)]
pub enum Rebuilt {
    /// The evolution applied: the candidate is ready to check.
    Ready(PathBuf),
    /// Replaying stopped; the candidate is kept, with the patch replay in
    /// progress, for a harness or person to resolve.
    Stopped { candidate: PathBuf, problem: String },
}

/// The release `version`'s source with the workspace's evolution
/// replayed, in a candidate of its own. `commit` is the source commit the
/// verified release records; its tag must name the same commit.
pub fn rebuild(
    managed: &Managed,
    workspace: &Path,
    version: &str,
    commit: &str,
) -> Result<Rebuilt, String> {
    if !is_commit(commit) {
        return Err(format!("the release records `{commit}`, not a commit id"));
    }
    if !version
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
    {
        return Err(format!("`{version}` is not a release version"));
    }
    let current = read_current(workspace)?
        .ok_or("the workspace holds no evolution: there is nothing to rebuild")?;
    let clone = ensure_clone(managed, &current.upstream)?;
    let tagged = git_text(
        &clone,
        [
            "rev-parse",
            "--verify",
            &format!("refs/tags/v{version}^{{commit}}"),
        ],
    )
    .map_err(|_| format!("Igris's source has no tag v{version}"))?;
    if tagged != commit {
        return Err(format!(
            "tag v{version} names {tagged}, but the verified release was built from {commit}: not rebuilt"
        ));
    }
    let candidates = managed.candidates();
    fs::create_dir_all(&candidates)
        .map_err(|error| format!("cannot create {}: {error}", candidates.display()))?;
    let candidate = candidates.join(format!(
        "{}-v{version}",
        &current.set[..current.set.len().min(12)]
    ));
    let set = set_dir(workspace, &current.set)?;
    if candidate.exists() {
        if replay_unfinished(&candidate) {
            return Ok(Rebuilt::Stopped {
                problem: "patch replay stopped earlier and is not finished".to_owned(),
                candidate,
            });
        }
        // Reused only when it is the replay of this very series on this
        // commit, with every patch there; anything else is made again.
        let patches = load_series(&set)?.patches.len();
        let held = git_text(
            &candidate,
            ["rev-list", "--count", &format!("{commit}..HEAD")],
        )
        .ok()
        .and_then(|count| count.parse::<usize>().ok());
        let same = fs::read_to_string(replay_marker(&candidate)).ok()
            == Some(replay_identity(&set, commit)?);
        if same && held == Some(patches) {
            return Ok(Rebuilt::Ready(candidate));
        }
        git_output(
            &clone,
            [
                OsStr::new("worktree"),
                OsStr::new("remove"),
                OsStr::new("--force"),
                candidate.as_os_str(),
            ],
        )?;
    }
    let plan = plan_candidate(&clone, workspace, &set, commit, &candidate)?;
    let identity = replay_identity(&set, commit)?;
    let prepared = prepare_candidate(&plan, false);
    if candidate.exists() {
        fs::write(replay_marker(&candidate), identity).map_err(|error| {
            format!(
                "cannot record the replay of {}: {error}",
                candidate.display()
            )
        })?;
    }
    match prepared {
        Ok(_) => Ok(Rebuilt::Ready(candidate)),
        Err(problem) if candidate.exists() => Ok(Rebuilt::Stopped { candidate, problem }),
        Err(problem) => Err(problem),
    }
}

/// Beside the candidate: which series on which commit it replays.
fn replay_marker(candidate: &Path) -> PathBuf {
    let mut name = candidate.file_name().unwrap_or_default().to_os_string();
    name.push(".replay");
    candidate.with_file_name(name)
}

/// The series' files and the release commit, as one digest.
fn replay_identity(set: &Path, commit: &str) -> Result<String, String> {
    let series = load_series(set)?;
    let mut bytes = commit.as_bytes().to_vec();
    for name in std::iter::once("series.toml").chain(series.patches.iter().map(String::as_str)) {
        let file = set.join(name);
        bytes.extend(name.as_bytes());
        bytes.extend(
            fs::read(&file).map_err(|error| format!("cannot read {}: {error}", file.display()))?,
        );
    }
    Ok(super::bytes_digest(&bytes))
}

/// Whether Git's patch replay is still in progress in `candidate`.
fn replay_unfinished(candidate: &Path) -> bool {
    git_text(candidate, ["rev-parse", "--git-path", "rebase-apply"])
        .map(|path| {
            let path = PathBuf::from(path);
            let path = if path.is_absolute() {
                path
            } else {
                candidate.join(path)
            };
            path.exists()
        })
        .unwrap_or(false)
}

/// Saves a rebuilt candidate's commits since the release `commit` as the
/// workspace's evolution, when the workspace still holds `from`, the set
/// it was rebuilt from.
pub fn save_rebuilt(
    workspace: &Path,
    machine: &str,
    candidate: &Path,
    commit: &str,
    from: &str,
) -> Result<Saved, String> {
    if replay_unfinished(candidate) {
        return Err(format!(
            "the patch replay in {} is unfinished: resolve it, then `igris evolve continue --candidate {}`",
            candidate.display(),
            candidate.display()
        ));
    }
    let current = read_current(workspace)?.ok_or("the workspace holds no evolution")?;
    if current.set != from {
        return Err(format!(
            "the workspace holds a newer evolution, saved on {}, than the one rebuilt: run `igris update` again",
            current.machine
        ));
    }
    publish(candidate, workspace, commit, &current.upstream, machine)
}

/// Refuses patches that add secret-like text or touch secret-like files.
pub(crate) fn screen(set: &Path, patches: &[String]) -> Result<(), String> {
    for name in patches {
        let text = fs::read_to_string(set.join(name))
            .map_err(|error| format!("cannot read {name}: {error}"))?;
        for line in text.lines() {
            // Every added line is read as text, even one shaped like a
            // header; paths come from new-file headers, renames and copies.
            if let Some(added) = line.strip_prefix('+')
                && igris::domain::session::looks_like_secret(added)
            {
                return Err(format!(
                    "{name} adds text that looks like a secret; it is not saved"
                ));
            }
            let path = ["+++ b/", "rename to ", "copy to "]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix));
            if let Some(path) = path {
                let file = path.rsplit('/').next().unwrap_or(path);
                if igris::application::workspace::is_secret_like(file) {
                    return Err(format!(
                        "{name} changes {path}, a secret-like file; it is not saved"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Where the candidate of `current` is prepared.
pub fn candidate_path(managed: &Managed, current: &Current) -> PathBuf {
    managed
        .candidates()
        .join(&current.set[..current.set.len().min(12)])
}

/// A candidate of the workspace's current set, prepared once in the cache
/// for checking and activation.
pub fn prepare_current(managed: &Managed, workspace: &Path) -> Result<PathBuf, String> {
    let current = read_current(workspace)?
        .ok_or("the workspace holds no evolution: save one with `igris evolve save`")?;
    let candidates = managed.candidates();
    let candidate = candidate_path(managed, &current);
    if candidate.exists() {
        return Ok(candidate);
    }
    let clone = ensure_clone(managed, &current.upstream)?;
    fs::create_dir_all(&candidates)
        .map_err(|error| format!("cannot create {}: {error}", candidates.display()))?;
    let plan = plan_candidate(
        &clone,
        workspace,
        &set_dir(workspace, &current.set)?,
        &current.base,
        &candidate,
    )?;
    prepare_candidate(&plan, false)?;
    Ok(candidate)
}

fn load_state(managed: &Managed) -> Result<State, String> {
    let file = managed.state_file();
    let text = fs::read_to_string(&file)
        .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
    toml::from_str(&text).map_err(|error| format!("{} is invalid: {error}", file.display()))
}

fn save_state(managed: &Managed, state: &State) -> Result<(), String> {
    let file = managed.state_file();
    let text = toml::to_string(state).map_err(|error| error.to_string())?;
    fs::write(&file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))
}
