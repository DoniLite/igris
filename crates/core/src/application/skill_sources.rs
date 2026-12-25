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
        || remote_helper(text)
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

/// Git's `<transport>::<address>` syntax, which runs a remote helper.
fn remote_helper(text: &str) -> bool {
    text.split_once("::").is_some_and(|(transport, _)| {
        !transport.is_empty()
            && transport
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    })
}

/// Refuses transports that are not encrypted or that run commands
/// (`ext::`, `fd::`), addresses Git could read as options, credentials
/// written in the address, and `file://` addresses of another machine.
pub fn check_url(url: &str) -> Result<(), String> {
    if remote_helper(url) {
        return Err(format!(
            "`{url}`: Igris fetches only over https, ssh, or file, never a Git remote helper"
        ));
    }
    let not_an_address = || format!("`{url}` is not a repository address");
    if url.starts_with('-') || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(not_an_address());
    }
    let (authority, https) = if let Some(rest) = url.strip_prefix("https://") {
        (rest.split('/').next().unwrap_or_default(), true)
    } else if let Some(rest) = url.strip_prefix("ssh://") {
        (rest.split('/').next().unwrap_or_default(), false)
    } else if let Some(rest) = url.strip_prefix("file://") {
        if !rest.starts_with('/') || rest.starts_with("//") {
            return Err(format!(
                "`{url}`: a file:// address names a folder on this machine (file:///path)"
            ));
        }
        ("", false)
    } else if scp_like(url) {
        (
            url.split_once(':')
                .map(|(head, _)| head)
                .unwrap_or_default(),
            false,
        )
    } else {
        return Err(format!(
            "`{url}`: use https, ssh, or file; plain http and git:// are not encrypted"
        ));
    };
    if authority
        .split(['@', ':'])
        .any(|part| part.starts_with('-'))
    {
        return Err(not_an_address());
    }
    if let Some((user, _)) = authority.rsplit_once('@')
        && (https || user.contains(':'))
    {
        let shown = url.replacen(user, "…", 1);
        return Err(format!(
            "`{shown}`: the address holds credentials; Igris never stores them in the workspace. Use an address your Git credential helper or SSH key reaches"
        ));
    }
    Ok(())
}

/// A shallow clone in a scratch folder this run created, removed when
/// dropped.
struct Clone {
    scratch: PathBuf,
    dir: PathBuf,
    commit: String,
}

impl Drop for Clone {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.scratch);
    }
}

/// A new folder next to `near` (or in the temporary folder), named from
/// `stem`; it did not exist before.
fn fresh_folder(parent: &Path, stem: &str) -> Result<PathBuf, String> {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.subsec_nanos())
        .unwrap_or_default();
    for _ in 0..16 {
        let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = parent.join(format!("{stem}-{}-{nanos:x}-{count}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("cannot create {}: {error}", path.display())),
        }
    }
    Err(format!(
        "cannot find a free folder name in {}",
        parent.display()
    ))
}

/// Clones `url` at `git_ref` (the default branch when none): no hooks,
/// submodules, filters, fsmonitor, prompts, or redirects to other
/// transports, and the repository's bytes on every machine.
fn fetch(url: &str, git_ref: Option<&str>) -> Result<Clone, String> {
    check_url(url)?;
    if let Some(name) = git_ref
        && (name.is_empty()
            || name.starts_with('-')
            || name.contains("..")
            || name.chars().any(|c| c.is_whitespace() || c.is_control()))
    {
        return Err(format!("`{name}` is not a branch or tag name"));
    }
    let scratch = fresh_folder(&std::env::temp_dir(), "igris-skill-fetch")?;
    let mut clone = Clone {
        dir: scratch.join("repo"),
        scratch,
        commit: String::new(),
    };
    let hooks = clone.scratch.join("no-hooks");
    fs::create_dir(&hooks).map_err(|error| format!("cannot prepare the fetch: {error}"))?;
    let hooks_setting = format!("core.hooksPath={}", hooks.display());
    let mut command = git_command();
    command.args(["-c", &hooks_setting]).args([
        "clone",
        "--quiet",
        "--depth",
        "1",
        "--no-tags",
        "--no-recurse-submodules",
        "--template=",
    ]);
    if let Some(name) = git_ref {
        command.args(["--branch", name]);
    }
    command.arg("--").arg(url).arg(&clone.dir);
    let out = command
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if !out.status.success() {
        return Err(format!(
            "cannot fetch {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let head = git_command()
        .arg("-C")
        .arg(&clone.dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    let commit = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    if !head.status.success()
        || !matches!(commit.len(), 40 | 64)
        || !commit.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(format!(
            "cannot read the fetched commit of {url}: {}",
            String::from_utf8_lossy(&head.stderr).trim()
        ));
    }
    clone.commit = commit;
    Ok(clone)
}

/// Git with the settings every fetch of an untrusted repository needs.
fn git_command() -> Command {
    let mut command = Command::new("git");
    command
        .args([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "protocol.ssh.allow=always",
            "-c",
            "protocol.file.allow=user",
            "-c",
            "submodule.recurse=false",
            "-c",
            "core.symlinks=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.required=false",
            // The skill keeps the repository's bytes on every machine.
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.eol=lf",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_LFS_SKIP_SMUDGE", "1");
    command
}

/// The skill folder at `path` in `clone`, and the path to record; without
/// a path, the repository itself when it is one skill, the only skill it
/// holds, or else the list of skills to choose from.
fn skill_in(clone: &Clone, path: Option<&str>) -> Result<(PathBuf, Option<String>), String> {
    if let Some(path) = path {
        let relative = Path::new(path);
        let outside = relative.is_absolute()
            || path.contains(':')
            || relative.components().any(|part| match part {
                std::path::Component::Normal(name) => name.eq_ignore_ascii_case(".git"),
                std::path::Component::CurDir => false,
                _ => true,
            });
        if outside {
            return Err(format!("--folder `{path}` must stay inside the repository"));
        }
        return Ok((clone.dir.join(relative), Some(path.to_owned())));
    }
    if clone.dir.join(SKILL_FILE).is_file() {
        return Ok((clone.dir.clone(), None));
    }
    let (files, _) = contents(&clone.dir)?;
    let mut found: Vec<String> = files
        .iter()
        .filter(|file| file.file_name().is_some_and(|name| name == SKILL_FILE))
        .filter_map(|file| file.parent())
        .map(|folder| folder.to_string_lossy().replace('\\', "/"))
        .collect();
    found.sort();
    match found.as_slice() {
        [] => Err("the repository holds no SKILL.md".to_owned()),
        [only] => Ok((clone.dir.join(only), Some(only.clone()))),
        _ => Err(format!(
            "the repository holds several skills; name one with --folder:\n{}",
            found.join("\n")
        )),
    }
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
    let (folder, recorded) = skill_in(&clone, path)?;
    let mut source = toml::Table::new();
    let text = |value: &str| toml::Value::String(value.to_owned());
    source.insert("url".to_owned(), text(url));
    if let Some(path) = &recorded {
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
    let (fresh, _) = skill_in(&clone, field("path"))?;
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
    // Without its digest, a copy cannot be shown unedited: it counts as edited.
    if !force && field("digest").is_none_or(|digest| digest != skill_digest(&folder)) {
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
    let parent = folder.parent().unwrap_or(root);
    let staging = fresh_folder(parent, &format!(".{name}.igris-update"))?;
    let staged = staging.join("skill");
    let settings_text = match toml::to_string(&settings) {
        Ok(text) => text,
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!("cannot write {SKILL_SETTINGS}: {error}"));
        }
    };
    let copied = copy_folder_except(&fresh, &staged, &[SKILL_SETTINGS]).and_then(|()| {
        fs::write(staged.join(SKILL_SETTINGS), &settings_text)
            .map_err(|error| format!("cannot write {SKILL_SETTINGS}: {error}"))
    });
    if let Err(error) = copied {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    // The previous copy waits in the staging folder until the new one is in.
    let old = staging.join("previous");
    if let Err(error) = fs::rename(&folder, &old) {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("cannot replace {relative}: {error}"));
    }
    let restore = |why: String| -> String {
        let aside = staging.join("rejected");
        let moved = !folder.exists() || fs::rename(&folder, &aside).is_ok();
        if moved && fs::rename(&old, &folder).is_ok() {
            let _ = fs::remove_dir_all(&staging);
            let _ = space::check(root);
            why
        } else {
            format!(
                "{why}\nthe previous copy of skill `{name}` is kept in {}",
                old.display()
            )
        }
    };
    if let Err(error) = fs::rename(&staged, &folder) {
        return Err(restore(format!("cannot replace {relative}: {error}")));
    }
    let prefix = format!("{relative}/");
    let problems: Vec<String> = match space::check(root) {
        Ok(scan) => scan
            .problems
            .into_iter()
            .filter(|problem| problem.path.starts_with(&prefix))
            .map(|problem| format!("{}: {}", problem.path, problem.message))
            .collect(),
        Err(error) => vec![error],
    };
    if !problems.is_empty() {
        return Err(restore(problems.join("\n")));
    }
    let _ = fs::remove_dir_all(&staging);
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
