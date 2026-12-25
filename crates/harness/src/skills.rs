//! Installs workspace skills into harness skill folders (spec 0018 S2).
//! Igris owns a copy it wrote while the copy still holds what it wrote: an
//! edited copy, a folder someone else made, and anything a repository
//! tracks are left alone. In a checkout, every addition stays visible to
//! Git unless the person hides it through `.git/info/exclude`.

use crate::apply::{read_if_exists, write_atomically};
use igris::application::skills::{copy_folder_except, folder_digest, skill_digest};
use igris::domain::skill::SKILL_SETTINGS;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// One skill copy Igris should hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub name: String,
    /// The skill's folder in the workspace.
    pub source: PathBuf,
    /// The copy's folder: `<skills folder>/<name>`.
    pub dir: PathBuf,
    /// The checkout holding `dir`, when it is a project folder.
    pub checkout: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Install,
    Update,
    Remove,
    /// Igris's copy is current.
    Keep,
    /// Igris's copy was changed in place; kept until forced.
    Edited,
    /// A folder Igris did not write.
    Foreign,
    /// The repository tracks the folder.
    Tracked,
    /// The person committed Igris's copy: it is theirs now.
    Released,
    /// Why nothing can be written there.
    Skipped(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub name: String,
    pub dir: PathBuf,
    pub checkout: Option<PathBuf>,
    /// Where an install or update copies from.
    pub source: Option<PathBuf>,
    pub step: Step,
}

/// What Igris installed, in `<state>/setup/skills.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub installed: Vec<Installed>,
    /// Checkouts whose Igris folders are hidden from Git.
    #[serde(default)]
    pub hidden: Vec<PathBuf>,
    /// Lines Igris wrote in a checkout's `.git/info/exclude`.
    #[serde(default)]
    pub excluded: Vec<Excluded>,
    /// Checkout files holding MCP server entries Igris owns (spec 0018 S3).
    #[serde(default)]
    pub project_files: Vec<ProjectFile>,
    /// The workspace commit the last install followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub name: String,
    pub dir: PathBuf,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub checkout: PathBuf,
    pub path: PathBuf,
    pub harness: String,
    /// Igris created the file: it goes when Igris's last entry goes.
    pub created: bool,
    /// The FNV-1a digest of what Igris last wrote: a file holding anything
    /// else was rewritten by the person, and is theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excluded {
    pub checkout: PathBuf,
    pub line: String,
}

pub fn state_path(state_dir: &Path) -> PathBuf {
    state_dir.join("setup").join("skills.json")
}

pub fn load(state_dir: &Path) -> Result<State, String> {
    let path = state_path(state_dir);
    match read_if_exists(&path)? {
        Some(text) => serde_json::from_str(&text)
            .map_err(|error| format!("invalid Igris state {}: {error}", path.display())),
        None => Ok(State::default()),
    }
}

pub fn save(state_dir: &Path, state: &State) -> Result<(), String> {
    let text = serde_json::to_string_pretty(state).map_err(|error| error.to_string())?;
    write_atomically(&state_path(state_dir), &format!("{text}\n"))
}

/// What installing `wanted` changes, against what Igris installed before.
/// With `force`, edited copies are replaced or removed too.
pub fn plan(wanted: &[Wanted], state_dir: &Path, force: bool) -> Result<Vec<Planned>, String> {
    let state = load(state_dir)?;
    let mut planned: Vec<Planned> = Vec::new();
    for item in wanted {
        if planned.iter().any(|known| known.dir == item.dir) {
            continue;
        }
        let owned = state.installed.iter().find(|known| known.dir == item.dir);
        let step = step_for_wanted(item, owned, force);
        planned.push(Planned {
            name: item.name.clone(),
            dir: item.dir.clone(),
            checkout: item.checkout.clone(),
            source: Some(item.source.clone()),
            step,
        });
    }
    for known in &state.installed {
        if planned.iter().any(|item| item.dir == known.dir) {
            continue;
        }
        if fs::symlink_metadata(&known.dir).is_err() {
            // Already gone: forgotten when the state is written.
            continue;
        }
        let step = match blocked(known.checkout.as_deref(), &known.dir) {
            Some(reason) => Step::Skipped(reason),
            None if tracked(known.checkout.as_deref(), &known.dir) => Step::Released,
            None if folder_digest(&known.dir) != known.digest && !force => Step::Edited,
            None => Step::Remove,
        };
        planned.push(Planned {
            name: known.name.clone(),
            dir: known.dir.clone(),
            checkout: known.checkout.clone(),
            source: None,
            step,
        });
    }
    Ok(planned)
}

fn step_for_wanted(item: &Wanted, owned: Option<&Installed>, force: bool) -> Step {
    if let Some(reason) = blocked(item.checkout.as_deref(), &item.dir) {
        return Step::Skipped(reason);
    }
    if tracked(item.checkout.as_deref(), &item.dir) {
        return if owned.is_some() {
            Step::Released
        } else {
            Step::Tracked
        };
    }
    if fs::symlink_metadata(&item.dir).is_err() {
        return Step::Install;
    }
    let Some(owned) = owned else {
        return Step::Foreign;
    };
    if folder_digest(&item.dir) != owned.digest {
        return if force { Step::Update } else { Step::Edited };
    }
    if skill_digest(&item.source) != owned.digest {
        Step::Update
    } else {
        Step::Keep
    }
}

/// Why nothing may be written at `dir`: a checkout that is not a Git
/// repository, or a link on the way. Links are never followed.
pub(crate) fn blocked(checkout: Option<&Path>, dir: &Path) -> Option<String> {
    let checkout = checkout?;
    let is_link =
        |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    if is_link(checkout) {
        return Some(format!("{} is a link", checkout.display()));
    }
    match fs::symlink_metadata(checkout.join(".git")) {
        Ok(meta) if !meta.file_type().is_symlink() => {}
        _ => return Some(format!("{} is not a Git repository", checkout.display())),
    }
    let Ok(relative) = dir.strip_prefix(checkout) else {
        return Some(format!(
            "{} is outside {}",
            dir.display(),
            checkout.display()
        ));
    };
    let mut path = checkout.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Some(format!("{} is not a plain path", dir.display()));
        };
        path.push(part);
        if is_link(&path) {
            return Some(format!("{} is a link", path.display()));
        }
    }
    None
}

/// `dir`, relative to `checkout`, with `/`.
fn relative(checkout: &Path, dir: &Path) -> String {
    dir.strip_prefix(checkout)
        .unwrap_or(dir)
        .to_string_lossy()
        .replace('\\', "/")
}

fn git_lines(checkout: &Path, args: &[&str]) -> Vec<String> {
    Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(args)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The repository at `checkout` tracks a file under `dir`.
pub(crate) fn tracked(checkout: Option<&Path>, dir: &Path) -> bool {
    let Some(checkout) = checkout else {
        return false;
    };
    let path = relative(checkout, dir);
    !git_lines(checkout, &["ls-files", "--", &path]).is_empty()
}

/// Carries out `planned`, recording what Igris then owns.
pub fn apply(planned: &[Planned], state_dir: &Path) -> Result<(), String> {
    let mut state = load(state_dir)?;
    for item in planned {
        match &item.step {
            Step::Install | Step::Update => {
                let source = item
                    .source
                    .as_deref()
                    .ok_or_else(|| format!("no source for {}", item.dir.display()))?;
                replace(source, &item.dir)?;
                state.installed.retain(|known| known.dir != item.dir);
                state.installed.push(Installed {
                    name: item.name.clone(),
                    dir: item.dir.clone(),
                    digest: folder_digest(&item.dir),
                    checkout: item.checkout.clone(),
                });
                if let Some(checkout) = &item.checkout
                    && state.hidden.contains(checkout)
                {
                    exclude(&mut state, checkout, &item.dir)?;
                }
            }
            Step::Remove => {
                fs::remove_dir_all(&item.dir)
                    .map_err(|error| format!("cannot remove {}: {error}", item.dir.display()))?;
                forget(&mut state, item)?;
            }
            Step::Released => forget(&mut state, item)?,
            Step::Keep | Step::Edited | Step::Foreign | Step::Tracked | Step::Skipped(_) => {}
        }
        save(state_dir, &state)?;
    }
    // Copies that disappeared on their own are no longer Igris's.
    let before = state.installed.len();
    state
        .installed
        .retain(|known| fs::symlink_metadata(&known.dir).is_ok());
    if state.installed.len() != before {
        save(state_dir, &state)?;
    }
    Ok(())
}

fn forget(state: &mut State, item: &Planned) -> Result<(), String> {
    state.installed.retain(|known| known.dir != item.dir);
    if let Some(checkout) = &item.checkout {
        unexclude(state, checkout, &item.dir)?;
    }
    Ok(())
}

/// Writes `source`'s copy at `dir`, built beside it and swapped in whole.
fn replace(source: &Path, dir: &Path) -> Result<(), String> {
    let parent = dir
        .parent()
        .ok_or_else(|| format!("{} has no parent", dir.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let fresh = parent.join(format!("{name}.igris-new"));
    let old = parent.join(format!("{name}.igris-old"));
    let _ = fs::remove_dir_all(&fresh);
    let _ = fs::remove_dir_all(&old);
    copy_folder_except(source, &fresh, &[SKILL_SETTINGS])?;
    if fs::symlink_metadata(dir).is_ok() {
        fs::rename(dir, &old)
            .map_err(|error| format!("cannot replace {}: {error}", dir.display()))?;
    }
    if let Err(error) = fs::rename(&fresh, dir) {
        let _ = fs::rename(&old, dir);
        return Err(format!("cannot write {}: {error}", dir.display()));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

fn exclude_file(checkout: &Path) -> PathBuf {
    checkout.join(".git").join("info").join("exclude")
}

fn exclude_line(checkout: &Path, dir: &Path) -> String {
    format!("/{}/", relative(checkout, dir))
}

/// An exclude line for one file Igris created in a checkout.
pub(crate) fn file_exclude_line(checkout: &Path, file: &Path) -> String {
    format!("/{}", relative(checkout, file))
}

/// Adds `dir`'s line to the checkout's exclude file, unless a line there
/// already says it.
fn exclude(state: &mut State, checkout: &Path, dir: &Path) -> Result<Option<String>, String> {
    exclude_entry(state, checkout, exclude_line(checkout, dir))
}

/// Adds `line` to the checkout's exclude file, unless a line there already
/// says it; records it as Igris's.
pub(crate) fn exclude_entry(
    state: &mut State,
    checkout: &Path,
    line: String,
) -> Result<Option<String>, String> {
    let file = exclude_file(checkout);
    let text = read_if_exists(&file)?.unwrap_or_default();
    if text.lines().any(|existing| existing == line) {
        return Ok(None);
    }
    let mut text = text;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&line);
    text.push('\n');
    write_atomically(&file, &text)?;
    state.excluded.push(Excluded {
        checkout: checkout.to_path_buf(),
        line: line.clone(),
    });
    Ok(Some(line))
}

/// Takes out the exclude line Igris wrote for `dir`, if any.
fn unexclude(state: &mut State, checkout: &Path, dir: &Path) -> Result<Option<String>, String> {
    unexclude_entry(state, checkout, exclude_line(checkout, dir))
}

/// Takes out `line` from the checkout's exclude file if Igris wrote it.
pub(crate) fn unexclude_entry(
    state: &mut State,
    checkout: &Path,
    line: String,
) -> Result<Option<String>, String> {
    let ours = Excluded {
        checkout: checkout.to_path_buf(),
        line: line.clone(),
    };
    if !state.excluded.contains(&ours) {
        return Ok(None);
    }
    state.excluded.retain(|known| *known != ours);
    let file = exclude_file(checkout);
    let Some(text) = read_if_exists(&file)? else {
        return Ok(None);
    };
    let kept: String = text
        .split_inclusive('\n')
        .filter(|existing| existing.trim_end_matches(['\r', '\n']) != line)
        .collect();
    write_atomically(&file, &kept)?;
    Ok(Some(line))
}

/// Hides (or shows again) Igris's folders in `checkout` from Git, now and
/// for later installs; returns the exclude lines added or removed.
pub fn hide(checkout: &Path, state_dir: &Path, hidden: bool) -> Result<Vec<String>, String> {
    let mut state = load(state_dir)?;
    if let Some(reason) = blocked(Some(checkout), checkout) {
        return Err(reason);
    }
    state.hidden.retain(|known| known != checkout);
    if hidden {
        state.hidden.push(checkout.to_path_buf());
    }
    let dirs: Vec<PathBuf> = state
        .installed
        .iter()
        .filter(|known| known.checkout.as_deref() == Some(checkout))
        .map(|known| known.dir.clone())
        .collect();
    let mut lines: Vec<String> = dirs.iter().map(|dir| exclude_line(checkout, dir)).collect();
    lines.extend(
        state
            .project_files
            .iter()
            .filter(|known| known.created && known.checkout == checkout)
            .map(|known| file_exclude_line(checkout, &known.path)),
    );
    let mut changed = Vec::new();
    for line in lines {
        let line = if hidden {
            exclude_entry(&mut state, checkout, line)?
        } else {
            unexclude_entry(&mut state, checkout, line)?
        };
        changed.extend(line);
    }
    save(state_dir, &state)?;
    Ok(changed)
}

/// Igris's folders and created files in `checkout` that Git shows as new: neither tracked
/// nor ignored, relative with `/`.
pub fn untracked(checkout: &Path, state_dir: &Path) -> Vec<String> {
    let Ok(state) = load(state_dir) else {
        return Vec::new();
    };
    let created = state
        .project_files
        .iter()
        .filter(|known| known.created && known.checkout == checkout)
        .map(|known| relative(checkout, &known.path));
    state
        .installed
        .iter()
        .filter(|known| known.checkout.as_deref() == Some(checkout))
        .map(|known| relative(checkout, &known.dir))
        .chain(created)
        .filter(|path| {
            !git_lines(
                checkout,
                &["ls-files", "--others", "--exclude-standard", "--", path],
            )
            .is_empty()
        })
        .collect()
}

#[cfg(test)]
mod tests;
