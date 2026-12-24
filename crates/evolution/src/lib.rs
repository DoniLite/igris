pub mod managed;

pub use managed::{
    Current, Managed, Rebuilt, Saved, Started, candidate_path, prepare_current, read_current,
    rebuild, save, save_rebuilt, start,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SERIES_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PatchSeries {
    pub format_version: u32,
    pub upstream_base: String,
    pub source_head: String,
    pub patches: Vec<String>,
}

pub struct ExportPlan {
    pub source_root: PathBuf,
    pub sync_root: PathBuf,
    pub base_commit: String,
    pub head_commit: String,
    pub patch_count: usize,
    pub destination: PathBuf,
}

pub struct CandidatePlan {
    pub repository_root: PathBuf,
    pub patch_set: PathBuf,
    pub candidate: PathBuf,
    pub upstream_commit: String,
    pub series: PatchSeries,
}

pub fn plan_export(source: &Path, sync: &Path, base_revision: &str) -> Result<ExportPlan, String> {
    require_text("base revision", base_revision)?;
    let source_root = repository_root(source)?;
    let sync_root = repository_root(sync)?;
    if source_root == sync_root {
        return Err(
            "source checkout and private sync repository must be different Git repositories".into(),
        );
    }
    require_clean(&source_root, "source checkout")?;

    let base_commit = git_text(
        &source_root,
        [
            "rev-parse",
            "--verify",
            &format!("{base_revision}^{{commit}}"),
        ],
    )?;
    let head_commit = git_text(&source_root, ["rev-parse", "--verify", "HEAD^{commit}"])?;
    let merges = git_text(
        &source_root,
        [
            "rev-list",
            "--merges",
            &format!("{base_commit}..{head_commit}"),
        ],
    )?;
    if !merges.is_empty() {
        return Err(
            "source evolution contains merge commits; export a linear committed change series"
                .into(),
        );
    }
    let ancestor = git_status(
        &source_root,
        ["merge-base", "--is-ancestor", &base_commit, &head_commit],
    )?;
    if !ancestor.success() {
        return Err(format!(
            "base revision {base_revision} is not an ancestor of the source HEAD"
        ));
    }
    let count = git_text(
        &source_root,
        [
            "rev-list",
            "--no-merges",
            "--count",
            &format!("{base_commit}..{head_commit}"),
        ],
    )?;
    let patch_count = count
        .parse::<usize>()
        .map_err(|_| format!("Git returned an invalid commit count: {count}"))?;
    if patch_count == 0 {
        return Err("there are no committed Igris changes to export from this base".into());
    }

    let destination = sync_root
        .join("igris")
        .join("evolution")
        .join("sets")
        .join(&head_commit);
    if destination.exists() {
        return Err(format!(
            "change set already exists: {}",
            destination.display()
        ));
    }

    Ok(ExportPlan {
        source_root,
        sync_root,
        base_commit,
        head_commit,
        patch_count,
        destination,
    })
}

pub fn export(plan: &ExportPlan) -> Result<PatchSeries, String> {
    if plan.destination.exists() {
        return Err(format!(
            "refusing to replace existing change set {}",
            plan.destination.display()
        ));
    }
    let parent = plan
        .destination
        .parent()
        .ok_or_else(|| "change set destination has no parent".to_owned())?;
    let mut existing_ancestor = parent;
    while !existing_ancestor.exists() {
        existing_ancestor = existing_ancestor
            .parent()
            .ok_or_else(|| "cannot find an existing sync repository ancestor".to_owned())?;
    }
    let existing_ancestor = existing_ancestor
        .canonicalize()
        .map(|path| for_git(&path))
        .map_err(|error| format!("cannot resolve sync repository ancestor: {error}"))?;
    if !existing_ancestor.starts_with(&plan.sync_root) {
        return Err("patch set destination would escape the private sync repository".into());
    }
    fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    let canonical_parent = parent
        .canonicalize()
        .map(|path| for_git(&path))
        .map_err(|error| format!("cannot resolve {}: {error}", parent.display()))?;
    if !canonical_parent.starts_with(&plan.sync_root) {
        return Err("patch set destination escapes the private sync repository".into());
    }

    let staging = parent.join(format!(".staging-{}", std::process::id()));
    fs::create_dir(&staging).map_err(|error| {
        format!(
            "cannot create staging directory {}: {error}",
            staging.display()
        )
    })?;

    let result = export_into_staging(plan, &staging);
    match result {
        Ok(series) => {
            fs::rename(&staging, &plan.destination).map_err(|error| {
                format!(
                    "cannot publish change set {}: {error}",
                    plan.destination.display()
                )
            })?;
            Ok(series)
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

pub fn load_series(path: &Path) -> Result<PatchSeries, String> {
    let manifest = path.join("series.toml");
    let contents = fs::read_to_string(&manifest)
        .map_err(|error| format!("cannot read {}: {error}", manifest.display()))?;
    let series: PatchSeries = toml::from_str(&contents)
        .map_err(|error| format!("invalid patch series {}: {error}", manifest.display()))?;
    validate_series(&series, path)?;
    Ok(series)
}

pub fn plan_candidate(
    source: &Path,
    sync: &Path,
    patch_set: &Path,
    upstream_revision: &str,
    candidate: &Path,
) -> Result<CandidatePlan, String> {
    require_text("upstream revision", upstream_revision)?;
    let source_root = repository_root(source)?;
    let sync_root = repository_root(sync)?;
    if source_root == sync_root {
        return Err(
            "source checkout and private sync repository must be different Git repositories".into(),
        );
    }
    let patch_set = patch_set
        .canonicalize()
        .map(|path| for_git(&path))
        .map_err(|error| format!("cannot resolve patch set {}: {error}", patch_set.display()))?;
    if !patch_set.starts_with(&sync_root) {
        return Err("patch set must be inside the private sync repository".into());
    }
    let series = load_series(&patch_set)?;
    let upstream_commit = git_text(
        &source_root,
        [
            "rev-parse",
            "--verify",
            &format!("{upstream_revision}^{{commit}}"),
        ],
    )?;
    let upstream_descends_from_base = git_status(
        &source_root,
        [
            "merge-base",
            "--is-ancestor",
            &series.upstream_base,
            &upstream_commit,
        ],
    )?;
    if !upstream_descends_from_base.success() {
        return Err(
            "selected upstream revision does not descend from the patch series base".into(),
        );
    }

    let candidate = candidate_absolute(candidate)?;
    if candidate.exists() {
        return Err(format!(
            "candidate path already exists: {}",
            candidate.display()
        ));
    }
    if candidate.starts_with(&source_root) || candidate.starts_with(&sync_root) {
        return Err(
            "candidate worktree must be outside the source and private sync repositories".into(),
        );
    }

    Ok(CandidatePlan {
        repository_root: source_root,
        patch_set,
        candidate,
        upstream_commit,
        series,
    })
}

pub fn prepare_candidate(plan: &CandidatePlan, build: bool) -> Result<PathBuf, String> {
    git_output(
        &plan.repository_root,
        [
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("--detach"),
            plan.candidate.as_os_str(),
            OsStr::new(&plan.upstream_commit),
        ],
    )?;

    // One `git am` for the whole series: after a conflict, Git's own
    // `--continue` and `--skip` go on with the patches that follow.
    let patches: Vec<PathBuf> = plan
        .series
        .patches
        .iter()
        .map(|name| plan.patch_set.join(name))
        .collect();
    if let Err(error) = git_output(&plan.candidate, replay_args(&plan.candidate, &patches)) {
        return Err(format!(
            "patch application stopped in candidate {}: {error}; resolve it there and run `igris evolve continue --candidate {}`",
            plan.candidate.display(),
            plan.candidate.display()
        ));
    }

    if build {
        build_candidate(&plan.candidate)?;
    }
    Ok(binary_path(&plan.candidate))
}

pub fn continue_candidate(candidate: &Path, build: bool) -> Result<PathBuf, String> {
    let candidate = candidate_absolute(candidate)?;
    let root = repository_root(&candidate)?;
    let output = Command::new("git")
        .arg("-C")
        .arg(for_git(&root))
        .arg("-c")
        .arg("core.editor=true")
        .args(identity(&root))
        .args(["am", "--continue"])
        .output()
        .map_err(|error| format!("cannot start Git: {error}"))?;
    if !output.status.success() {
        let detail = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stderr).trim(),
            String::from_utf8_lossy(&output.stdout).trim()
        );
        return Err(format!("cannot continue patch application: {detail}"));
    }
    if build {
        build_candidate(&root)?;
    }
    Ok(binary_path(&root))
}

pub fn skip_candidate_patch(candidate: &Path) -> Result<(), String> {
    run_am_control(candidate, "--skip")
}

pub fn abort_candidate_patch(candidate: &Path) -> Result<(), String> {
    run_am_control(candidate, "--abort")
}

fn run_am_control(candidate: &Path, action: &str) -> Result<(), String> {
    let candidate = candidate_absolute(candidate)?;
    let root = repository_root(&candidate)?;
    let output = Command::new("git")
        .arg("-C")
        .arg(for_git(&root))
        .args(identity(&root))
        .args(["am", action])
        .output()
        .map_err(|error| format!("cannot start Git: {error}"))?;
    if !output.status.success() {
        let detail = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stderr).trim(),
            String::from_utf8_lossy(&output.stdout).trim()
        );
        return Err(format!("git am {action} failed: {detail}"));
    }
    Ok(())
}

pub fn build_candidate(candidate: &Path) -> Result<PathBuf, String> {
    let root = repository_root(candidate)?;
    let manifest = root.join("Cargo.toml");
    let check = Command::new("cargo")
        .arg("check")
        .args(["--locked", "--workspace", "--manifest-path"])
        .arg(&manifest)
        .output()
        .map_err(|error| format!("cannot start Cargo check: {error}"))?;
    if !check.status.success() {
        let detail = String::from_utf8_lossy(&check.stderr).trim().to_owned();
        return Err(format!("candidate cargo check failed: {detail}"));
    }
    let build = Command::new("cargo")
        .arg("build")
        .args(["--locked", "--workspace", "--release", "--manifest-path"])
        .arg(&manifest)
        .output()
        .map_err(|error| format!("cannot start Cargo release build: {error}"))?;
    if !build.status.success() {
        let detail = String::from_utf8_lossy(&build.stderr).trim().to_owned();
        return Err(format!("candidate release build failed: {detail}"));
    }
    Ok(binary_path(&root))
}

/// A candidate binary that passed the checks activation needs (spec 0015
/// E2): a locked release build, the whole workspace test suite, and its
/// `--version` naming the candidate's version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    pub binary: PathBuf,
    pub version: String,
    /// SHA-256 of the binary when it passed: what is activated is what
    /// was checked.
    pub digest: String,
    /// The candidate's commit: Igris's source plus the evolutions in it.
    pub patch_set: String,
}

/// Builds and checks the candidate, then records the result in its
/// `target/` folder (ignored by Git, so the worktree stays clean).
pub fn check_candidate(candidate: &Path) -> Result<Checked, String> {
    let binary = build_candidate(candidate)?;
    let root = repository_root(candidate)?;
    let manifest = root.join("Cargo.toml");
    let tests = Command::new("cargo")
        .arg("test")
        .args(["--locked", "--workspace", "--manifest-path"])
        .arg(&manifest)
        .output()
        .map_err(|error| format!("cannot start Cargo tests: {error}"))?;
    if !tests.status.success() {
        let detail = String::from_utf8_lossy(&tests.stdout);
        let failed: Vec<&str> = detail
            .lines()
            .filter(|line| line.contains("FAILED") || line.contains("panicked"))
            .take(20)
            .collect();
        return Err(format!(
            "candidate tests failed:\n{}",
            if failed.is_empty() {
                String::from_utf8_lossy(&tests.stderr).trim().to_owned()
            } else {
                failed.join("\n")
            }
        ));
    }
    let text = fs::read_to_string(&manifest)
        .map_err(|error| format!("cannot read {}: {error}", manifest.display()))?;
    let version = workspace_version(&text)
        .ok_or_else(|| format!("{} names no workspace version", manifest.display()))?;
    let output = Command::new(&binary)
        .arg("--version")
        .output()
        .map_err(|error| format!("cannot run {}: {error}", binary.display()))?;
    let reported = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || reported != format!("igris {version}") {
        return Err(format!(
            "the candidate binary reports `{reported}`, not `igris {version}`"
        ));
    }
    let checked = Checked {
        digest: file_digest(&binary)?,
        patch_set: git_text(&root, ["rev-parse", "--short=12", "HEAD"])?,
        binary,
        version,
    };
    record_checked(&root, &checked)?;
    Ok(checked)
}

/// The workspace version of a root `Cargo.toml`.
pub fn workspace_version(text: &str) -> Option<String> {
    let value: toml::Value = toml::from_str(text).ok()?;
    value
        .get("workspace")?
        .get("package")?
        .get("version")?
        .as_str()
        .map(str::to_owned)
}

/// SHA-256 of a file, read in pieces.
pub fn file_digest(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file =
        fs::File::open(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(format!("sha256:{hex}"))
}

/// SHA-256 of bytes already read, in the form `file_digest` gives.
pub fn bytes_digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("sha256:{hex}")
}

fn checked_file(root: &Path) -> PathBuf {
    root.join("target").join("igris-checked.json")
}

fn record_checked(root: &Path, checked: &Checked) -> Result<(), String> {
    let file = checked_file(root);
    let text = serde_json::to_string_pretty(checked).map_err(|error| error.to_string())?;
    fs::write(&file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))
}

fn read_checked(root: &Path) -> Result<Option<Checked>, String> {
    let file = checked_file(root);
    let Ok(text) = fs::read_to_string(&file) else {
        return Ok(None);
    };
    let checked: Checked = serde_json::from_str(&text)
        .map_err(|error| format!("{} is invalid: {error}", file.display()))?;
    if checked.binary != binary_path(root) {
        return Ok(None);
    }
    match file_digest(&checked.binary) {
        Ok(digest) if digest == checked.digest => Ok(Some(checked)),
        _ => Ok(None),
    }
}

/// The candidate's checked binary, when it passed its checks and has not
/// changed since.
pub fn checked_candidate(candidate: &Path) -> Result<Option<Checked>, String> {
    read_checked(&repository_root(candidate)?)
}

fn binary_path(root: &Path) -> PathBuf {
    let name = if cfg!(windows) { "igris.exe" } else { "igris" };
    root.join("target").join("release").join(name)
}

fn candidate_absolute(path: &Path) -> Result<PathBuf, String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("candidate path has no parent: {}", path.display()))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("candidate path has no name: {}", path.display()))?;
    let parent = parent
        .canonicalize()
        .map(|path| for_git(&path))
        .map_err(|error| {
            format!(
                "cannot resolve candidate parent {}: {error}",
                parent.display()
            )
        })?;
    Ok(parent.join(file_name))
}

/// A path without the `\\?\` prefix `canonicalize` adds to plain drive
/// paths on Windows: Git refuses it, and so does the MSVC linker under
/// a build folder.
pub(crate) fn for_git(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// `-c` settings naming Igris as committer, when Git has no identity.
fn identity(root: &Path) -> Vec<std::ffi::OsString> {
    if git_text(root, ["var", "GIT_COMMITTER_IDENT"]).is_ok() {
        return Vec::new();
    }
    ["-c", "user.name=Igris", "-c", "user.email=igris@localhost"]
        .map(Into::into)
        .to_vec()
}

/// `git am --3way PATCHES...`, with a committer identity when Git has
/// none: a replay commits, and a machine that never committed has no
/// identity.
pub(crate) fn replay_args(root: &Path, patches: &[PathBuf]) -> Vec<std::ffi::OsString> {
    let mut args = identity(root);
    args.extend(["am".into(), "--3way".into()]);
    args.extend(patches.iter().map(|patch| patch.as_os_str().to_os_string()));
    args
}

fn export_into_staging(plan: &ExportPlan, staging: &Path) -> Result<PatchSeries, String> {
    let range = format!("{}..{}", plan.base_commit, plan.head_commit);
    git_output(
        &plan.source_root,
        [
            OsStr::new("format-patch"),
            OsStr::new("--no-signature"),
            OsStr::new("--output-directory"),
            staging.as_os_str(),
            OsStr::new(&range),
        ],
    )?;

    let mut patch_names = fs::read_dir(staging)
        .map_err(|error| format!("cannot list {}: {error}", staging.display()))?
        .map(|entry| {
            let entry = entry.map_err(|error| format!("cannot read staging entry: {error}"))?;
            let file_type = entry
                .file_type()
                .map_err(|error| format!("cannot inspect {}: {error}", entry.path().display()))?;
            if !file_type.is_file() {
                return Err(format!(
                    "unexpected non-file in patch staging: {}",
                    entry.path().display()
                ));
            }
            let name = entry.file_name().into_string().map_err(|_| {
                format!(
                    "patch filename is not valid UTF-8: {}",
                    entry.path().display()
                )
            })?;
            Ok(name)
        })
        .collect::<Result<Vec<_>, String>>()?;
    patch_names.sort();
    if patch_names.len() != plan.patch_count {
        return Err(format!(
            "Git exported {} patches for {} commits; refusing incomplete change set",
            patch_names.len(),
            plan.patch_count
        ));
    }

    let series = PatchSeries {
        format_version: SERIES_FORMAT_VERSION,
        upstream_base: plan.base_commit.clone(),
        source_head: plan.head_commit.clone(),
        patches: patch_names,
    };
    validate_series(&series, staging)?;
    let manifest = toml::to_string_pretty(&series)
        .map_err(|error| format!("cannot serialize patch series: {error}"))?;
    fs::write(staging.join("series.toml"), manifest)
        .map_err(|error| format!("cannot write patch series manifest: {error}"))?;
    Ok(series)
}

fn validate_series(series: &PatchSeries, directory: &Path) -> Result<(), String> {
    if series.format_version != SERIES_FORMAT_VERSION {
        return Err(format!(
            "unsupported patch series format {}",
            series.format_version
        ));
    }
    require_text("upstream base", &series.upstream_base)?;
    require_text("source head", &series.source_head)?;
    if series.patches.is_empty() {
        return Err("patch series must contain at least one patch".into());
    }
    for name in &series.patches {
        let path = Path::new(name);
        if path.components().count() != 1
            || path.file_name() != Some(OsStr::new(name))
            || !name.ends_with(".patch")
        {
            return Err(format!("invalid patch filename in series: {name}"));
        }
        let patch = directory.join(path);
        let metadata = fs::symlink_metadata(&patch)
            .map_err(|_| format!("patch file is missing: {}", patch.display()))?;
        if !metadata.file_type().is_file() {
            return Err(format!("patch file is missing: {}", patch.display()));
        }
    }
    Ok(())
}

fn repository_root(path: &Path) -> Result<PathBuf, String> {
    let supplied = path
        .canonicalize()
        .map(|path| for_git(&path))
        .map_err(|error| format!("cannot resolve repository path {}: {error}", path.display()))?;
    let output = git_text(&supplied, ["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(output)
        .canonicalize()
        .map(|path| for_git(&path))
        .map_err(|error| {
            format!(
                "cannot resolve Git root for {}: {error}",
                supplied.display()
            )
        })?;
    if root != supplied {
        return Err(format!(
            "expected a Git repository root, got {}",
            supplied.display()
        ));
    }
    Ok(root)
}

fn require_clean(root: &Path, label: &str) -> Result<(), String> {
    let status = git_text(root, ["status", "--porcelain", "--untracked-files=all"])?;
    if !status.is_empty() {
        return Err(format!(
            "{label} has uncommitted or untracked files; commit the Igris evolution before exporting"
        ));
    }
    Ok(())
}

fn require_text(name: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{name} must not be empty"));
    }
    Ok(())
}

fn git_text<const N: usize>(root: &Path, args: [&str; N]) -> Result<String, String> {
    let args = args.map(OsStr::new);
    let output = git_output(root, args)?;
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_owned())
        .map_err(|error| format!("Git returned invalid UTF-8: {error}"))
}

fn git_status<const N: usize>(
    root: &Path,
    args: [&str; N],
) -> Result<std::process::ExitStatus, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(for_git(root))
        .args(args)
        .status()
        .map_err(|error| format!("cannot start Git: {error}"))?;
    Ok(output)
}

fn git_output<I, S>(root: &Path, args: I) -> Result<Output, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = Command::new("git")
        .arg("-C")
        .arg(for_git(root))
        .args(
            args.into_iter()
                .map(|arg| for_git(Path::new(arg.as_ref())).into_os_string()),
        )
        .output()
        .map_err(|error| format!("cannot start Git: {error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if detail.is_empty() {
            format!("Git exited with {}", output.status)
        } else {
            format!("Git failed: {detail}")
        });
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.email=t@e", "-c", "user.name=T"])
            .args(args)
            .output()
            .expect("git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// An upstream repository with one tagged release, and a workspace
    /// repository for the patch sets.
    fn upstream_and_workspace(root: &Path) -> (String, PathBuf) {
        let upstream = root.join("upstream");
        fs::create_dir_all(upstream.join("src")).expect("dir");
        git(&upstream, &["init", "-q", "-b", "main"]);
        fs::write(
            upstream.join("src/lib.rs"),
            "pub fn answer() -> u32 {\n    41\n}\n",
        )
        .expect("src");
        git(&upstream, &["add", "."]);
        git(&upstream, &["commit", "-qm", "release"]);
        git(&upstream, &["tag", "v0.1.0"]);
        let workspace = root.join("workspace");
        fs::create_dir_all(&workspace).expect("dir");
        git(&workspace, &["init", "-q", "-b", "main"]);
        fs::write(workspace.join("igris.toml"), "type = \"workspace\"\n").expect("marker");
        git(&workspace, &["add", "."]);
        git(&workspace, &["commit", "-qm", "workspace"]);
        (upstream.display().to_string().replace('\\', "/"), workspace)
    }

    #[test]
    fn an_evolution_made_on_one_machine_is_saved_and_started_again_on_another() {
        let root =
            std::env::temp_dir().join(format!("igris-evolution-managed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let (upstream, workspace) = upstream_and_workspace(&root);

        // Machine A starts, edits, commits, saves.
        let a = Managed::new(root.join("a-cache"));
        let started = start(&a, &upstream, Some(&workspace), "v0.1.0", "main").expect("start");
        assert_eq!(started.applied, 0);
        assert_eq!(
            git(&started.source, &["branch", "--show-current"]),
            "igris/evolve/main"
        );
        fs::write(
            started.source.join("src/lib.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )
        .expect("edit");
        git(&started.source, &["commit", "-qam", "answer 42"]);
        let saved = save(&a, &workspace, "a").expect("save");
        assert_eq!(saved.patches, 1);
        let current = read_current(&workspace).expect("read").expect("current");
        assert_eq!(current.set, saved.set);
        assert_eq!(current.upstream, upstream);
        assert!(
            workspace
                .join("igris/evolution/sets")
                .join(&saved.set)
                .join("series.toml")
                .is_file()
        );
        // Saving again with nothing new says so.
        let again = save(&a, &workspace, "a").expect_err("nothing new");
        assert!(again.contains("already saved"), "{again}");

        // Machine B starts from the saved set and gets the change.
        let b = Managed::new(root.join("b-cache"));
        let started = start(&b, &upstream, Some(&workspace), "v0.1.0", "main").expect("start b");
        assert_eq!(started.applied, 1);
        assert!(
            fs::read_to_string(started.source.join("src/lib.rs"))
                .expect("src")
                .contains("42")
        );
        // And B can prepare a candidate of it to build and activate.
        let candidate = prepare_current(&b, &workspace).expect("candidate");
        assert!(
            fs::read_to_string(candidate.join("src/lib.rs"))
                .expect("src")
                .contains("42")
        );
        assert_eq!(
            prepare_current(&b, &workspace).expect("again"),
            candidate,
            "reused"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_source_behind_the_workspace_takes_the_newer_evolution_before_saving() {
        let root =
            std::env::temp_dir().join(format!("igris-evolution-behind-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let (upstream, workspace) = upstream_and_workspace(&root);
        let edit = |source: &Path, file: &str, text: &str, message: &str| {
            fs::write(source.join(file), text).expect("edit");
            git(source, &["add", "-A"]);
            git(source, &["commit", "-qm", message]);
        };

        let a = Managed::new(root.join("a-cache"));
        let source_a = start(&a, &upstream, Some(&workspace), "v0.1.0", "main")
            .expect("start a")
            .source;
        edit(&source_a, "a.txt", "a\n", "from a");
        save(&a, &workspace, "a").expect("save a");

        // B takes A's evolution, adds its own, saves.
        let b = Managed::new(root.join("b-cache"));
        let source_b = start(&b, &upstream, Some(&workspace), "v0.1.0", "main")
            .expect("start b")
            .source;
        edit(&source_b, "b.txt", "b\n", "from b");
        let from_b = save(&b, &workspace, "b").expect("save b");

        // A's untouched source is behind: starting again takes B's work.
        let again = start(&a, &upstream, Some(&workspace), "v0.1.0", "main").expect("again");
        assert!(!again.kept, "a source behind the workspace is refreshed");
        assert_eq!(again.applied, 2);
        assert!(again.source.join("b.txt").is_file());

        // A change made on a source that is behind is not saved over B's.
        edit(&source_b, "b2.txt", "b2\n", "more from b");
        save(&b, &workspace, "b").expect("save b again");
        edit(&again.source, "a2.txt", "a2\n", "more from a");
        let refused = save(&a, &workspace, "a").expect_err("behind");
        assert!(refused.contains("newer"), "{refused}");
        assert_ne!(
            read_current(&workspace)
                .expect("read")
                .expect("current")
                .set,
            from_b.set,
            "B's second save stays current"
        );
        // Nor is the source thrown away while it holds unsaved commits.
        let kept =
            start(&a, &upstream, Some(&workspace), "v0.1.0", "main").expect_err("unsaved commits");
        assert!(kept.contains("unsaved"), "{kept}");
        assert!(again.source.join("a2.txt").is_file());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn paths_given_to_git_and_cargo_lose_only_the_verbatim_drive_prefix() {
        assert_eq!(for_git(Path::new(r"\\?\C:\a\b")), Path::new(r"C:\a\b"));
        for kept in [r"\\?\UNC\host\share", r"C:\a", "/tmp/a"] {
            assert_eq!(for_git(Path::new(kept)), Path::new(kept));
        }
    }

    #[test]
    fn a_new_release_is_rebuilt_with_the_evolution_or_stops_on_a_conflict() {
        let root =
            std::env::temp_dir().join(format!("igris-evolution-rebuild-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let (upstream_url, workspace) = upstream_and_workspace(&root);
        let upstream = PathBuf::from(&upstream_url);
        let a = Managed::new(root.join("cache"));
        let source = start(&a, &upstream_url, Some(&workspace), "v0.1.0", "main")
            .expect("start")
            .source;
        fs::write(
            source.join("src/lib.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )
        .expect("edit");
        git(&source, &["commit", "-qam", "answer 42"]);
        fs::write(source.join("notes.txt"), "notes\n").expect("notes");
        git(&source, &["add", "."]);
        git(&source, &["commit", "-qm", "notes"]);
        let from = save(&a, &workspace, "a").expect("save").set;

        // A release that leaves the evolution's lines alone.
        fs::write(upstream.join("README.md"), "release 0.2.0\n").expect("readme");
        git(&upstream, &["add", "."]);
        git(&upstream, &["commit", "-qm", "0.2.0"]);
        git(&upstream, &["tag", "v0.2.0"]);
        let commit = git(&upstream, &["rev-parse", "HEAD"]);
        let wrong = git(&upstream, &["rev-parse", "v0.1.0"]);
        let refused = rebuild(&a, &workspace, "0.2.0", &wrong).expect_err("tag mismatch");
        assert!(refused.contains("tag"), "{refused}");
        let Rebuilt::Ready(candidate) = rebuild(&a, &workspace, "0.2.0", &commit).expect("rebuild")
        else {
            panic!("a release that leaves the evolution alone rebuilds");
        };
        assert!(
            fs::read_to_string(candidate.join("src/lib.rs"))
                .expect("src")
                .contains("42")
        );
        assert!(candidate.join("README.md").is_file());
        // A candidate is reused only for the same series: patch files
        // changed since are replayed afresh.
        let set_dir = workspace.join("igris/evolution/sets").join(&from);
        let notes = fs::read_dir(&set_dir)
            .expect("set")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| path.to_string_lossy().contains("notes"))
            .expect("notes patch");
        let original = fs::read_to_string(&notes).expect("patch");
        fs::write(&notes, original.replace("+notes", "+changed notes")).expect("change");
        let Rebuilt::Ready(again) = rebuild(&a, &workspace, "0.2.0", &commit).expect("again")
        else {
            panic!("rebuilt again");
        };
        // Compared without line endings: Git may check files out with CRLF.
        assert_eq!(
            fs::read_to_string(again.join("notes.txt"))
                .expect("notes")
                .trim_end(),
            "changed notes"
        );
        fs::write(&notes, original).expect("restore");
        let Rebuilt::Ready(candidate) = rebuild(&a, &workspace, "0.2.0", &commit).expect("back")
        else {
            panic!("rebuilt back");
        };

        // Not over an evolution saved since the rebuild started.
        let newer =
            save_rebuilt(&workspace, "a", &candidate, &commit, &"c".repeat(40)).expect_err("newer");
        assert!(newer.contains("newer"), "{newer}");
        // The rebuilt evolution is saved on the release.
        let saved = save_rebuilt(&workspace, "a", &candidate, &commit, &from).expect("save");
        let current = read_current(&workspace).expect("read").expect("current");
        assert_eq!(current.base, commit);
        assert_eq!(current.set, saved.set);
        assert_eq!(saved.patches, 2);

        // A release changing the same lines stops on the conflict and
        // keeps the candidate for a harness or person to resolve.
        git(&upstream, &["checkout", "-q", "-b", "conflict", "v0.2.0"]);
        fs::write(
            upstream.join("src/lib.rs"),
            "pub fn answer() -> u32 {\n    43\n}\n",
        )
        .expect("conflict");
        git(&upstream, &["commit", "-qam", "0.3.0"]);
        git(&upstream, &["tag", "v0.3.0"]);
        let commit = git(&upstream, &["rev-parse", "HEAD"]);
        match rebuild(&a, &workspace, "0.3.0", &commit).expect("rebuild") {
            Rebuilt::Stopped { candidate, problem } => {
                assert!(candidate.is_dir());
                assert!(problem.contains("stopped"), "{problem}");
                let unfinished = save_rebuilt(&workspace, "a", &candidate, &commit, &saved.set)
                    .expect_err("unfinished replay");
                assert!(unfinished.contains("unfinished"), "{unfinished}");
                // Given up, then tried again: replayed afresh, never taken
                // as ready with patches missing.
                abort_candidate_patch(&candidate).expect("abort");
                assert!(matches!(
                    rebuild(&a, &workspace, "0.3.0", &commit).expect("again"),
                    Rebuilt::Stopped { .. }
                ));
                // Resolved and continued: the patches after the conflict
                // are replayed too.
                fs::write(
                    candidate.join("src/lib.rs"),
                    "pub fn answer() -> u32 {\n    42\n}\n",
                )
                .expect("resolve");
                git(&candidate, &["add", "src/lib.rs"]);
                continue_candidate(&candidate, false).expect("continue");
                assert!(
                    candidate.join("notes.txt").is_file(),
                    "later patches replayed"
                );
                let resolved = save_rebuilt(&workspace, "a", &candidate, &commit, &saved.set)
                    .expect("save resolved");
                assert_eq!(resolved.patches, 2);
            }
            Rebuilt::Ready(_) => panic!("a conflicting release must stop"),
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_change_holding_a_secret_is_not_saved() {
        let root =
            std::env::temp_dir().join(format!("igris-evolution-secret-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let (upstream, workspace) = upstream_and_workspace(&root);
        let a = Managed::new(root.join("cache"));
        let started = start(&a, &upstream, Some(&workspace), "v0.1.0", "main").expect("start");
        let token = format!("ghp_{}", "a".repeat(36));
        fs::write(
            started.source.join("src/key.rs"),
            format!("const KEY: &str = \"{token}\";\n"),
        )
        .expect("edit");
        git(&started.source, &["add", "."]);
        git(&started.source, &["commit", "-qm", "key"]);
        let refused = save(&a, &workspace, "a").expect_err("secret");
        assert!(refused.contains("secret"), "{refused}");
        assert!(!refused.contains(&token), "{refused}");
        assert!(
            !workspace.join("igris/evolution/sets").exists()
                || fs::read_dir(workspace.join("igris/evolution/sets"))
                    .expect("dir")
                    .next()
                    .is_none()
        );
        assert!(read_current(&workspace).expect("read").is_none());

        // Nor is a change to a secret-like file, whatever it holds.
        git(&started.source, &["reset", "-q", "--hard", "HEAD~1"]);
        fs::write(started.source.join(".env"), "MODE=dev\n").expect("env");
        git(&started.source, &["add", "."]);
        git(&started.source, &["commit", "-qm", "env"]);
        let refused = save(&a, &workspace, "a").expect_err("secret-like file");
        assert!(refused.contains("secret-like file"), "{refused}");
        assert!(read_current(&workspace).expect("read").is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_workspace_naming_a_set_outside_its_sets_folder_is_refused() {
        let root =
            std::env::temp_dir().join(format!("igris-evolution-hostile-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let file = root.join("igris/evolution/current.toml");
        fs::create_dir_all(file.parent().expect("dir")).expect("dir");
        for set in [
            "../../../outside",
            "abc",
            "ABCDEF0123456789ABCDEF0123456789ABCDEF01",
        ] {
            fs::write(
                &file,
                format!("set = \"{set}\"\nbase = \"0000000\"\nupstream = \"u\"\nmachine = \"m\"\n"),
            )
            .expect("current");
            let refused = read_current(&root).expect_err(set);
            assert!(refused.contains("not a commit"), "{refused}");
        }
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_set_folder_that_is_a_link_is_not_read() {
        let root =
            std::env::temp_dir().join(format!("igris-evolution-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let sets = root.join("igris/evolution/sets");
        fs::create_dir_all(&sets).expect("sets");
        fs::create_dir_all(root.join("outside")).expect("outside");
        let set = "a".repeat(40);
        std::os::unix::fs::symlink(root.join("outside"), sets.join(&set)).expect("link");
        assert!(
            managed::set_dir(&root, &set)
                .expect_err("link")
                .contains("link")
        );
        assert!(managed::set_dir(&root, &"b".repeat(40)).is_ok());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn the_patch_screen_reads_added_lines_and_renames_whatever_they_look_like() {
        let dir =
            std::env::temp_dir().join(format!("igris-evolution-screen-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let token = format!("ghp_{}", "a".repeat(36));
        let cases = [
            format!("diff --git a/doc.md b/doc.md\n--- a/doc.md\n+++ b/doc.md\n@@ -1 +1,2 @@\n x\n+++ b/{token}\n"),
            "diff --git a/config b/.env\nsimilarity index 100%\nrename from config\nrename to .env\n".to_owned(),
        ];
        for (index, patch) in cases.iter().enumerate() {
            let name = format!("000{index}.patch");
            fs::write(dir.join(&name), patch).expect("patch");
            assert!(managed::screen(&dir, &[name]).is_err(), "{patch}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_version_a_candidate_must_report_comes_from_its_workspace() {
        let text = "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"0.2.1\"\nedition = \"2024\"\n";
        assert_eq!(workspace_version(text).as_deref(), Some("0.2.1"));
        assert_eq!(workspace_version("[package]\nversion = \"9\"\n"), None);
    }

    #[test]
    fn a_checked_binary_is_recognized_until_it_changes() {
        let root =
            std::env::temp_dir().join(format!("igris-evolution-checked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let binary = binary_path(&root);
        fs::create_dir_all(binary.parent().expect("dir")).expect("dir");
        fs::write(&binary, b"igris build").expect("binary");
        assert_eq!(
            bytes_digest(b"igris build"),
            file_digest(&binary).expect("digest")
        );
        let checked = Checked {
            binary: binary.clone(),
            version: "0.2.1".to_owned(),
            digest: file_digest(&binary).expect("digest"),
            patch_set: "abc1234".to_owned(),
        };
        record_checked(&root, &checked).expect("record");
        assert_eq!(read_checked(&root).expect("read"), Some(checked));
        fs::write(&binary, b"igris build, changed after its checks").expect("change");
        assert_eq!(
            read_checked(&root).expect("read"),
            None,
            "a changed binary is not the checked one"
        );
        // A marker naming a binary other than the candidate's own build is
        // not trusted, even when its digest matches.
        let elsewhere = root.join("elsewhere");
        fs::write(&elsewhere, b"another build").expect("elsewhere");
        let forged = Checked {
            binary: elsewhere.clone(),
            version: "0.2.1".to_owned(),
            digest: file_digest(&elsewhere).expect("digest"),
            patch_set: "abc1234".to_owned(),
        };
        record_checked(&root, &forged).expect("record");
        assert_eq!(read_checked(&root).expect("read"), None);
        let _ = fs::remove_dir_all(root);
    }
}
