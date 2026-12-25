//! Skills added from a Git repository (spec 0018 S4): pinned to the commit
//! they came from, recorded as the `[source]` table of their `skill.toml`,
//! and updated only when the person asks, after a preview.

use crate::application::skills::{self, Skill, contents, copy_folder_except, skill_digest};
use crate::application::{space, space_sync};
use crate::domain::skill::{self as skill_file, SKILL_FILE, SKILL_SETTINGS};
use crate::domain::space::{CATALOG, FileType, skill_folder};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Whether `text` names a repository rather than a folder.
pub fn is_url(text: &str) -> bool {
    ["https://", "http://", "ssh://", "git://", "file://"]
        .iter()
        .any(|scheme| text.starts_with(scheme))
        || scp_like(text)
        || text.contains("::")
}

/// `user@host:path`, the short SSH form.
fn scp_like(text: &str) -> bool {
    let Some((user_host, path)) = text.split_once(':') else {
        return false;
    };
    user_host.contains('@')
        && !user_host.contains('/')
        && !path.starts_with("//")
        && !user_host.starts_with('-')
}

/// Refuses transports that are not encrypted or that run commands
/// (`ext::`, `fd::`), and anything Git could read as an option.
pub fn check_url(url: &str) -> Result<(), String> {
    if url.contains("::") {
        return Err(format!(
            "`{url}`: Igris fetches only over https, ssh, or file, never a Git remote helper"
        ));
    }
    if url.starts_with('-') || url.contains(" -") || url.contains("--") {
        return Err(format!("`{url}` is not a repository address"));
    }
    let safe = url.starts_with("https://")
        || url.starts_with("ssh://")
        || url.starts_with("file://")
        || scp_like(url);
    if !safe {
        return Err(format!(
            "`{url}`: use https, ssh, or file; plain http and git:// are not encrypted"
        ));
    }
    Ok(())
}

/// A shallow clone in a scratch folder, removed when dropped.
struct Clone {
    dir: PathBuf,
    commit: String,
}

impl Drop for Clone {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Clones `url` at `git_ref` (the default branch when none), without
/// hooks, submodules, or prompts.
fn fetch(url: &str, git_ref: Option<&str>) -> Result<Clone, String> {
    check_url(url)?;
    if let Some(name) = git_ref
        && (name.starts_with('-') || name.contains(".."))
    {
        return Err(format!("`{name}` is not a branch or tag name"));
    }
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "igris-skill-fetch-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    let mut clone = Clone {
        dir: dir.clone(),
        commit: String::new(),
    };
    let mut command = Command::new("git");
    command
        .args([
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "protocol.fd.allow=never",
            "-c",
            "core.symlinks=false",
            // The skill keeps the repository's bytes on every machine.
            "-c",
            "core.autocrlf=false",
            "clone",
            "--quiet",
            "--depth",
            "1",
            "--no-tags",
        ])
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(name) = git_ref {
        command.args(["--branch", name]);
    }
    command.arg("--").arg(url).arg(&dir);
    let out = command
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if !out.status.success() {
        return Err(format!(
            "cannot fetch {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let head = Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    clone.commit = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    Ok(clone)
}

/// The skill folder at `path` in `clone`; without a path, the repository
/// itself when it is one skill, else the list of skills it holds.
fn skill_in(clone: &Clone, path: Option<&str>) -> Result<PathBuf, String> {
    if let Some(path) = path {
        let relative = Path::new(path);
        if relative.is_absolute()
            || path.contains(':')
            || relative
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(format!("--folder `{path}` must stay inside the repository"));
        }
        return Ok(clone.dir.join(relative));
    }
    if clone.dir.join(SKILL_FILE).is_file() {
        return Ok(clone.dir.clone());
    }
    let (files, _) = contents(&clone.dir)?;
    let mut found: Vec<String> = files
        .iter()
        .filter(|file| file.file_name().is_some_and(|name| name == SKILL_FILE))
        .filter_map(|file| file.parent())
        .map(|folder| folder.to_string_lossy().replace('\\', "/"))
        .collect();
    found.sort();
    if found.is_empty() {
        return Err("the repository holds no SKILL.md".to_owned());
    }
    Err(format!(
        "the repository holds several skills; name one with --folder:\n{}",
        found.join("\n")
    ))
}

/// Adds the skill at `path` in the repository `url` (at `git_ref`, else
/// its default branch), pinned to the fetched commit.
pub fn add(
    root: &Path,
    url: &str,
    path: Option<&str>,
    git_ref: Option<&str>,
    scope: Option<&str>,
    machine: &str,
) -> Result<Skill, String> {
    let clone = fetch(url, git_ref)?;
    let folder = skill_in(&clone, path)?;
    let mut source = toml::Table::new();
    let text = |value: &str| toml::Value::String(value.to_owned());
    source.insert("url".to_owned(), text(url));
    if let Some(path) = path {
        source.insert("path".to_owned(), text(path));
    }
    if let Some(name) = git_ref {
        source.insert("ref".to_owned(), text(name));
    }
    source.insert("commit".to_owned(), text(&clone.commit));
    source.insert("digest".to_owned(), text(&skill_digest(&folder)));
    skills::add_with_source(root, &folder, scope, Some(source), machine)
}

/// What `igris skill update` found: the pinned and the fetched commits, and
/// the files that differ (`+`, `-`, `~` then the path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub name: String,
    pub from: String,
    pub to: String,
    pub changed: Vec<String>,
}

/// Fetches skill `name`'s source again and compares; with `apply`,
/// replaces the skill with it (its `skill.toml` kept) and commits. A copy
/// edited in the workspace since it was fetched is replaced only with
/// `force`.
pub fn update(
    root: &Path,
    name: &str,
    apply: bool,
    force: bool,
    machine: &str,
) -> Result<Update, String> {
    let entries = space::scan(root)?.entries;
    let entry = entries
        .iter()
        .find(|entry| entry.file_type == FileType::Skill && entry.id.as_deref() == Some(name))
        .ok_or_else(|| format!("no skill `{name}` in the workspace"))?;
    let relative = skill_folder(entry).to_owned();
    let folder = root.join(&relative);
    let settings_text = fs::read_to_string(folder.join(SKILL_SETTINGS)).unwrap_or_default();
    let mut settings: toml::Table = toml::from_str(&settings_text).unwrap_or_default();
    let source = settings
        .get("source")
        .and_then(toml::Value::as_table)
        .cloned()
        .ok_or_else(|| {
            format!("skill `{name}` has no source: it was added from a folder; add it again from a repository to follow one")
        })?;
    let field = |key: &str| source.get(key).and_then(toml::Value::as_str);
    let url = field("url").ok_or_else(|| format!("skill `{name}`: its source has no url"))?;
    let from = field("commit").unwrap_or_default().to_owned();
    let clone = fetch(url, field("ref"))?;
    let fresh = skill_in(&clone, field("path"))?;
    let (changed, files) = differences(&folder, &fresh)?;
    let update = Update {
        name: name.to_owned(),
        from,
        to: clone.commit.clone(),
        changed,
    };
    if !apply || (update.from == update.to && update.changed.is_empty()) {
        return Ok(update);
    }
    if !force && field("digest").is_some_and(|digest| digest != skill_digest(&folder)) {
        return Err(format!(
            "skill `{name}` was edited in the workspace since it was fetched; move your change upstream, or pass --force to replace it"
        ));
    }
    let header_text = skills::read_skill_file(&fresh.join(SKILL_FILE))?;
    let header = skill_file::header(&header_text)
        .map_err(|(_, message)| format!("{SKILL_FILE}: {message}"))?;
    if header.name != name {
        return Err(format!(
            "the source now names its skill `{}`, not `{name}`: add it as a new skill",
            header.name
        ));
    }
    let mut new_source = source.clone();
    new_source.insert(
        "commit".to_owned(),
        toml::Value::String(clone.commit.clone()),
    );
    new_source.insert(
        "digest".to_owned(),
        toml::Value::String(skill_digest(&fresh)),
    );
    settings.insert("source".to_owned(), toml::Value::Table(new_source));
    let staged = folder.with_file_name(format!("{name}.igris-update"));
    let old = folder.with_file_name(format!("{name}.igris-old"));
    let _ = fs::remove_dir_all(&staged);
    let _ = fs::remove_dir_all(&old);
    copy_folder_except(&fresh, &staged, &[SKILL_SETTINGS])?;
    let written = fs::write(
        staged.join(SKILL_SETTINGS),
        toml::to_string(&settings).unwrap_or_default(),
    );
    if let Err(error) = written {
        let _ = fs::remove_dir_all(&staged);
        return Err(format!("cannot write {SKILL_SETTINGS}: {error}"));
    }
    fs::rename(&folder, &old).map_err(|error| format!("cannot replace {relative}: {error}"))?;
    if let Err(error) = fs::rename(&staged, &folder) {
        let _ = fs::rename(&old, &folder);
        let _ = fs::remove_dir_all(&staged);
        return Err(format!("cannot replace {relative}: {error}"));
    }
    let prefix = format!("{relative}/");
    let problems: Vec<String> = space::check(root)?
        .problems
        .into_iter()
        .filter(|problem| problem.path.starts_with(&prefix))
        .map(|problem| format!("{}: {}", problem.path, problem.message))
        .collect();
    if !problems.is_empty() {
        let _ = fs::remove_dir_all(&folder);
        let _ = fs::rename(&old, &folder);
        space::check(root)?;
        return Err(problems.join("\n"));
    }
    let _ = fs::remove_dir_all(&old);
    // Git is given each file: a folder path does not match its status.
    let mut paths: Vec<String> = files
        .iter()
        .map(|file| format!("{relative}/{file}"))
        .collect();
    paths.push(format!("{relative}/{SKILL_SETTINGS}"));
    paths.push(CATALOG.to_owned());
    space_sync::commit_paths(
        root,
        machine,
        &paths,
        &format!(
            "igris: update skill {name} to {}",
            &update.to[..update.to.len().min(12)]
        ),
    )?;
    Ok(update)
}

/// The files that differ between the skill `current` and `fresh`, then
/// every file of either, without `skill.toml`; refuses `fresh` when one of
/// its files cannot enter a workspace.
fn differences(current: &Path, fresh: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let digests = |folder: &Path| -> Result<BTreeMap<String, Vec<u8>>, String> {
        use sha2::{Digest, Sha256};
        let (files, refused) = contents(folder)?;
        if !refused.is_empty() && folder == fresh {
            return Err(format!(
                "the source holds files that cannot enter a workspace:\n{}",
                refused.join("\n")
            ));
        }
        Ok(files
            .into_iter()
            .map(|file| file.to_string_lossy().replace('\\', "/"))
            .filter(|file| file != SKILL_SETTINGS)
            .map(|file| {
                let bytes = fs::read(folder.join(&file)).unwrap_or_default();
                (file, Sha256::digest(bytes).to_vec())
            })
            .collect())
    };
    let before = digests(current)?;
    let after = digests(fresh)?;
    let mut changed = Vec::new();
    for (file, digest) in &after {
        match before.get(file) {
            None => changed.push(format!("+ {file}")),
            Some(old) if old != digest => changed.push(format!("~ {file}")),
            Some(_) => {}
        }
    }
    for file in before.keys() {
        if !after.contains_key(file) {
            changed.push(format!("- {file}"));
        }
    }
    let mut files: Vec<String> = before.into_keys().chain(after.into_keys()).collect();
    files.sort();
    files.dedup();
    Ok((changed, files))
}

#[cfg(test)]
mod tests;
