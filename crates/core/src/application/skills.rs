//! Skills kept in the workspace (spec 0018 S1): adding a skill folder,
//! scoping it, listing, and removing. A skill's `SKILL.md` is never
//! changed; its scope lives in a `skill.toml` beside it.

use crate::application::{imports, space, space_sync};
use crate::domain::skill::{self, SKILL_FILE, SKILL_SETTINGS};
use crate::domain::space::{CATALOG, Entry, FileType, Scope, skill_folder};
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Where `igris skill add` puts skills; the person may move them anywhere.
const FOLDER: &str = "skills";

/// The largest `SKILL.md` read, as for any file entering a workspace.
const SKILL_FILE_LIMIT: u64 = 1024 * 1024;

/// A skill of the workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub scope: Scope,
    /// The skill's folder, relative to the workspace root, with `/`.
    pub path: String,
    /// The `/` command it is offered as, if any (spec 0025 R5).
    pub command: Option<String>,
}

/// Copies the skill in `folder` to `skills/<name>/` in the workspace, with
/// `scope` in a `skill.toml` when given, and commits it. Nothing is copied
/// when a file cannot enter a workspace.
pub fn add(
    root: &Path,
    folder: &Path,
    scope: Option<&str>,
    machine: &str,
) -> Result<Skill, String> {
    add_with_source(root, folder, scope, None, machine)
}

/// [`add`], recording where the skill came from as the `[source]` table of
/// its `skill.toml`; the folder's own `skill.toml`, if any, is left out.
pub(crate) fn add_with_source(
    root: &Path,
    folder: &Path,
    scope: Option<&str>,
    source: Option<toml::Table>,
    machine: &str,
) -> Result<Skill, String> {
    if !fs::symlink_metadata(folder).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(format!("{} is not a folder", folder.display()));
    }
    let file = folder.join(SKILL_FILE);
    if !fs::symlink_metadata(&file).is_ok_and(|metadata| metadata.is_file()) {
        return Err(format!(
            "{} holds no {SKILL_FILE}: a skill is a folder with a {SKILL_FILE}",
            folder.display()
        ));
    }
    let text = read_skill_file(&file)?;
    let header = skill::header(&text).map_err(|(_, message)| format!("{SKILL_FILE}: {message}"))?;
    if !skill::valid_name(&header.name) {
        return Err(format!(
            "skill name `{}` must be lowercase letters, digits, and -, at most {} characters",
            header.name,
            skill::MAX_NAME
        ));
    }
    let entries = space::scan(root)?.entries;
    if let Some(existing) = find(&entries, &header.name) {
        return Err(format!(
            "a skill named `{}` is already in the workspace: {}",
            header.name,
            skill_folder(existing)
        ));
    }
    let scope = scope
        .map(|text| checked_scope(&entries, text))
        .transpose()?;
    let skills = root.join(FOLDER);
    if fs::symlink_metadata(&skills).is_ok_and(|metadata| !metadata.is_dir()) {
        return Err(format!(
            "{FOLDER} is a link or a file: Igris writes only in a real folder"
        ));
    }
    let relative = format!("{FOLDER}/{}", header.name);
    let destination = root.join(&relative);
    if source.is_some() {
        copy_folder_except(folder, &destination, &[SKILL_SETTINGS])?;
    } else {
        copy_folder(folder, &destination)?;
    }
    if scope.is_some() || source.is_some() {
        let mut table = toml::Table::new();
        if let Some(source) = source {
            table.insert("source".to_owned(), toml::Value::Table(source));
        }
        let current = toml::to_string(&table)
            .map_err(|error| format!("cannot write {SKILL_SETTINGS}: {error}"))?;
        let text = settings(scope.as_ref().unwrap_or(&Scope::All), Some(&current));
        let written = fs::write(destination.join(SKILL_SETTINGS), text);
        if let Err(error) = written {
            let _ = fs::remove_dir_all(&destination);
            return Err(format!("cannot write {SKILL_SETTINGS}: {error}"));
        }
    }
    let scan = space::check(root)?;
    let prefix = format!("{relative}/");
    let problems: Vec<String> = scan
        .problems
        .iter()
        .filter(|problem| problem.path.starts_with(&prefix))
        .map(|problem| format!("{}: {}", problem.path, problem.message))
        .collect();
    if !problems.is_empty() {
        let _ = fs::remove_dir_all(&destination);
        space::check(root)?;
        return Err(problems.join("\n"));
    }
    space_sync::commit_paths(
        root,
        machine,
        &[relative.clone(), CATALOG.to_owned()],
        &format!("igris: add skill {}", header.name),
    )?;
    let stored = scan
        .entries
        .iter()
        .find(|entry| {
            entry.file_type == FileType::Skill && entry.id.as_deref() == Some(header.name.as_str())
        })
        .and_then(|entry| entry.scope.clone());
    Ok(Skill {
        command: Some(header.name.clone()),
        name: header.name,
        description: header.description,
        scope: stored.or(scope).unwrap_or(Scope::All),
        path: relative,
    })
}

/// A `SKILL.md`'s text, refused above 1 MB before anything is read.
pub fn read_skill_file(file: &Path) -> Result<String, String> {
    let size = fs::symlink_metadata(file)
        .map(|metadata| metadata.len())
        .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
    if size > SKILL_FILE_LIMIT {
        return Err(format!("{SKILL_FILE} is larger than 1 MB"));
    }
    fs::read_to_string(file).map_err(|error| format!("cannot read {}: {error}", file.display()))
}

/// Copies the folder `source` to `destination`, which must not exist,
/// without following links. When a file cannot enter a workspace (a link,
/// a secret-like name or content, over 1 MB, a transcript or log), nothing
/// is copied and every such file is named with its reason.
pub fn copy_folder(source: &Path, destination: &Path) -> Result<(), String> {
    copy_folder_except(source, destination, &[])
}

/// [`copy_folder`], leaving out the files at the top of `source` named in
/// `skip`.
pub fn copy_folder_except(source: &Path, destination: &Path, skip: &[&str]) -> Result<(), String> {
    if fs::symlink_metadata(destination).is_ok() {
        return Err(format!("{} already exists", destination.display()));
    }
    let (files, refused) = contents(source)?;
    if !refused.is_empty() {
        return Err(format!(
            "nothing copied; these files cannot enter a workspace:\n{}",
            refused.join("\n")
        ));
    }
    for relative in files {
        if skip.iter().any(|name| relative.as_os_str() == *name) {
            continue;
        }
        let target = destination.join(&relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        if let Err(error) = fs::copy(source.join(&relative), &target) {
            let _ = fs::remove_dir_all(destination);
            return Err(format!("cannot copy {}: {error}", relative.display()));
        }
    }
    Ok(())
}

/// The files of the folder `source` that may enter a workspace, relative
/// and sorted, and the refused ones as `<path>: <reason>`. Links are never
/// followed; `.git` is skipped.
pub fn contents(source: &Path) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let mut files = Vec::new();
    let mut refused = Vec::new();
    let walker = ignore::WalkBuilder::new(source)
        .follow_links(false)
        .standard_filters(false)
        .sort_by_file_path(|a, b| a.cmp(b))
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    for item in walker {
        let item = item.map_err(|error| format!("cannot read {}: {error}", source.display()))?;
        let Ok(relative) = item.path().strip_prefix(source) else {
            continue;
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        let shown = relative.to_string_lossy().replace('\\', "/");
        if item.path_is_symlink() {
            refused.push(format!("{shown}: a link: Igris never follows links"));
        } else if item.file_type().is_some_and(|kind| kind.is_file()) {
            let name = item.file_name().to_string_lossy();
            match imports::refusal(item.path(), &name) {
                Some(reason) => refused.push(format!("{shown}: {reason}")),
                None => files.push(relative.to_path_buf()),
            }
        }
    }
    Ok((files, refused))
}

/// A digest of a folder's files: their relative paths and bytes, sorted;
/// links are not followed. Empty for a missing folder.
pub fn folder_digest(folder: &Path) -> String {
    folder_digest_except(folder, &[])
}

/// [`folder_digest`] of what an installed copy holds: without the skill's
/// `skill.toml`.
pub fn skill_digest(folder: &Path) -> String {
    folder_digest_except(folder, &[SKILL_SETTINGS])
}

fn folder_digest_except(folder: &Path, skip: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let walker = ignore::WalkBuilder::new(folder)
        .follow_links(false)
        .standard_filters(false)
        .sort_by_file_path(|a, b| a.cmp(b))
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    for item in walker.flatten() {
        if !item.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(relative) = item.path().strip_prefix(folder) else {
            continue;
        };
        if skip.iter().any(|name| relative.as_os_str() == *name) {
            continue;
        }
        hasher.update(relative.to_string_lossy().replace('\\', "/").as_bytes());
        hasher.update([0]);
        hasher.update(Sha256::digest(fs::read(item.path()).unwrap_or_default()));
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Writes the `skill.toml` of an imported skill.
pub fn write_imported_settings(
    folder: &Path,
    scope: &Scope,
    imported_from: &str,
) -> Result<(), String> {
    let mut table = toml::Table::new();
    table.insert(
        "imported_from".to_owned(),
        toml::Value::String(imported_from.to_owned()),
    );
    let text = settings(scope, Some(&toml::to_string(&table).unwrap_or_default()));
    fs::write(folder.join(SKILL_SETTINGS), text)
        .map_err(|error| format!("cannot write {SKILL_SETTINGS}: {error}"))
}

/// Sets the scope of skill `name` in its `skill.toml`, and commits it.
pub fn set_scope(root: &Path, name: &str, scope: &str, machine: &str) -> Result<Skill, String> {
    let entries = space::scan(root)?.entries;
    let entry = find(&entries, name).ok_or_else(|| missing(name))?;
    let scope = checked_scope(&entries, scope)?;
    let folder = skill_folder(entry).to_owned();
    let path = root.join(&folder).join(SKILL_SETTINGS);
    let current = match fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(format!(
                "{folder}/{SKILL_SETTINGS} is a link or a folder: Igris does not write through it"
            ));
        }
        Ok(_) => Some(
            fs::read_to_string(&path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?,
        ),
        Err(_) => None,
    };
    fs::write(&path, settings(&scope, current.as_deref()))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    space::check(root)?;
    space_sync::commit_paths(
        root,
        machine,
        &[format!("{folder}/{SKILL_SETTINGS}"), CATALOG.to_owned()],
        &format!(
            "igris: scope skill {name} to {}",
            String::from(scope.clone())
        ),
    )?;
    skill_of(root, entry, scope)
}

/// The workspace's valid skills, sorted by name.
pub fn list(root: &Path) -> Result<Vec<Skill>, String> {
    let mut skills = Vec::new();
    for entry in space::scan(root)?.entries {
        if entry.file_type != FileType::Skill {
            continue;
        }
        let scope = entry.scope.clone().unwrap_or(Scope::All);
        if let Ok(skill) = skill_of(root, &entry, scope) {
            skills.push(skill);
        }
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(skills)
}

/// Where a skill is installed: the harnesses' user folders, or one
/// checkout's project folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    User,
    Checkout { project: String, path: PathBuf },
}

/// One skill and one place it belongs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub name: String,
    /// The skill's folder in the workspace.
    pub source: PathBuf,
    pub target: Target,
}

/// Where each workspace skill belongs, scoped exactly like rules: `all`
/// goes to the user folders only, a narrower scope to the checkouts of the
/// `projects` it covers. A project without a checkout here gets nothing.
pub fn placements(
    root: &Path,
    projects: &[crate::domain::registry::Project],
) -> Result<Vec<Placement>, String> {
    let mut found = Vec::new();
    for skill in list(root)? {
        let source = root.join(&skill.path);
        if skill.scope == Scope::All {
            found.push(Placement {
                name: skill.name,
                source,
                target: Target::User,
            });
            continue;
        }
        for project in projects {
            if crate::application::context::rank(&skill.scope, project).is_some() {
                found.push(Placement {
                    name: skill.name.clone(),
                    source: source.clone(),
                    target: Target::Checkout {
                        project: project.id.clone(),
                        path: PathBuf::from(&project.path),
                    },
                });
            }
        }
    }
    Ok(found)
}

/// The copies of this project's scoped workspace skills in its checkout
/// that Git shows as new (neither tracked nor ignored) and that still hold
/// exactly the workspace's skill: folders Igris added that the person has
/// not decided about yet. Relative to the checkout, with `/`.
pub fn untracked_copies(root: &Path, project: &crate::domain::registry::Project) -> Vec<String> {
    let checkout = Path::new(&project.path);
    let mut found = Vec::new();
    for placement in placements(root, std::slice::from_ref(project)).unwrap_or_default() {
        let suffix = format!("skills/{}", placement.name);
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(checkout)
            .args(["ls-files", "--others", "--exclude-standard", "--"])
            .arg(format!("*{suffix}/*"))
            .output();
        let Ok(out) = out else { continue };
        if !out.status.success() {
            continue;
        }
        let digest = skill_digest(&placement.source);
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let Some(end) = line.find(&format!("{suffix}/")) else {
                continue;
            };
            let dir = &line[..end + suffix.len()];
            if found.iter().any(|known: &String| known == dir) {
                continue;
            }
            if folder_digest(&checkout.join(dir)) == digest {
                found.push(dir.to_owned());
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Removes skill `name`'s folder from the workspace and commits it;
/// returns the folder.
pub fn remove(root: &Path, name: &str, machine: &str) -> Result<String, String> {
    let entries = space::scan(root)?.entries;
    let entry = find(&entries, name).ok_or_else(|| missing(name))?;
    let folder = skill_folder(entry).to_owned();
    let plain = !folder.is_empty()
        && Path::new(&folder)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    let full = root.join(&folder);
    if !plain || !fs::symlink_metadata(&full).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(format!(
            "skill `{name}`: {folder} is not a folder Igris removes"
        ));
    }
    let prefix = format!("{folder}/");
    let others: Vec<&str> = entries
        .iter()
        .filter(|other| other.path.starts_with(&prefix) && other.path != entry.path)
        .map(|other| other.path.as_str())
        .collect();
    if !others.is_empty() {
        return Err(format!(
            "skill `{name}`: {folder} also holds other workspace files ({}); move the skill to a folder of its own first",
            others.join(", ")
        ));
    }
    fs::remove_dir_all(&full).map_err(|error| format!("cannot remove {folder}: {error}"))?;
    space::check(root)?;
    space_sync::commit_paths(
        root,
        machine,
        &[folder.clone(), CATALOG.to_owned()],
        &format!("igris: remove skill {name}"),
    )?;
    Ok(folder)
}

fn find<'a>(entries: &'a [Entry], name: &str) -> Option<&'a Entry> {
    entries
        .iter()
        .find(|entry| entry.file_type == FileType::Skill && entry.id.as_deref() == Some(name))
}

fn missing(name: &str) -> String {
    format!("no skill `{name}` in the workspace; `igris skill list` lists them")
}

/// `text` as a scope whose target exists in the workspace.
pub(crate) fn checked_scope(entries: &[Entry], text: &str) -> Result<Scope, String> {
    let scope = Scope::parse(text)?;
    if let Some((file_type, id)) = scope.target()
        && !entries
            .iter()
            .any(|entry| entry.file_type == file_type && entry.id.as_deref() == Some(id))
    {
        return Err(format!(
            "scope names {} `{id}`, which no file defines",
            file_type.name()
        ));
    }
    Ok(scope)
}

/// The text of a `skill.toml` with `scope`, keeping the other fields of
/// `current`.
fn settings(scope: &Scope, current: Option<&str>) -> String {
    let mut table = current
        .and_then(|text| toml::from_str::<toml::Table>(text).ok())
        .unwrap_or_default();
    table.insert("type".to_owned(), toml::Value::String("skill".to_owned()));
    table.insert(
        "schema".to_owned(),
        toml::Value::Integer(i64::from(crate::domain::space::SCHEMA)),
    );
    table.insert(
        "scope".to_owned(),
        toml::Value::String(String::from(scope.clone())),
    );
    toml::to_string(&table).unwrap_or_default()
}

fn skill_of(root: &Path, entry: &Entry, scope: Scope) -> Result<Skill, String> {
    let folder = skill_folder(entry).to_owned();
    let text = fs::read_to_string(root.join(&entry.path))
        .map_err(|error| format!("cannot read {}: {error}", entry.path))?;
    let header = skill::header(&text).map_err(|(_, message)| message)?;
    let settings = fs::read_to_string(root.join(&folder).join(SKILL_SETTINGS))
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .unwrap_or_default();
    let command = skill::command(&settings, &header.name)?;
    Ok(Skill {
        name: header.name,
        description: header.description,
        scope,
        path: folder,
        command,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{space, space_sync};
    use crate::domain::space::{CATALOG, WorkspaceKind};
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Setup {
        _dir: TempDir,
        dir: PathBuf,
        root: PathBuf,
    }

    fn setup(name: &str) -> Setup {
        let dir = std::env::temp_dir().join(format!("igris-skills-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let root = dir.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        space_sync::init_repo(&root).expect("repo");
        Setup {
            _dir: TempDir(dir.clone()),
            dir,
            root,
        }
    }

    /// A skill folder outside the workspace, named `folder`.
    fn source(s: &Setup, folder: &str, header: &str) -> PathBuf {
        let dir = s.dir.join("outside").join(folder);
        fs::create_dir_all(dir.join("scripts")).expect("dir");
        fs::write(
            dir.join("SKILL.md"),
            format!("---\n{header}\n---\n# Skill\n"),
        )
        .expect("SKILL.md");
        fs::write(dir.join("scripts/fill.py"), "print('fill')\n").expect("script");
        dir
    }

    fn log(root: &Path) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["log", "--format=%s"])
            .output()
            .expect("git log");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    const PDF: &str = "name: pdf\ndescription: Fills PDF forms";

    fn project(id: &str, context: &str, path: &Path) -> crate::domain::registry::Project {
        crate::domain::registry::Project {
            id: id.to_owned(),
            organization: context.to_owned(),
            remote: String::new(),
            revision: String::new(),
            path: path.display().to_string(),
            active: false,
        }
    }

    /// Writes skill `name` in the workspace, scoped by its `skill.toml`.
    fn stored(root: &Path, name: &str, scope: &str) {
        let dir = root.join("skills").join(name);
        fs::create_dir_all(&dir).expect("dir");
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Does {name}\n---\n"),
        )
        .expect("SKILL.md");
        if scope != "all" {
            fs::write(
                dir.join("skill.toml"),
                format!("type = \"skill\"\nschema = 1\nscope = \"{scope}\"\n"),
            )
            .expect("settings");
        }
    }

    #[test]
    fn untracked_copies_lists_only_unchanged_uncommitted_workspace_skills() {
        let s = setup("untracked");
        stored(&s.root, "release", "context:acme");
        let checkout = s.dir.join("app");
        fs::create_dir_all(&checkout).expect("checkout");
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&checkout)
                    .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                    .args(args)
                    .status()
                    .expect("git")
                    .success()
            )
        };
        git(&["init", "-q"]);
        let app = project("app", "acme", &checkout);
        assert!(untracked_copies(&s.root, &app).is_empty());
        copy_folder_except(
            &s.root.join("skills/release"),
            &checkout.join(".claude/skills/release"),
            &[SKILL_SETTINGS],
        )
        .expect("copy");
        fs::create_dir_all(checkout.join(".agents/skills/release")).expect("other");
        fs::write(checkout.join(".agents/skills/release/SKILL.md"), "theirs").expect("other");
        assert_eq!(
            untracked_copies(&s.root, &app),
            vec![".claude/skills/release".to_owned()]
        );
        let other = project("blog", "personal", &checkout);
        assert!(untracked_copies(&s.root, &other).is_empty());
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "keep"]);
        assert!(untracked_copies(&s.root, &app).is_empty());
    }

    #[test]
    fn placements_follow_scopes_like_rules() {
        let s = setup("placements");
        stored(&s.root, "pdf", "all");
        stored(&s.root, "release", "context:acme");
        stored(&s.root, "post", "project:blog");
        stored(&s.root, "orphan", "project:gone");
        let app = s.dir.join("app");
        let blog = s.dir.join("blog");
        let projects = [
            project("app", "acme", &app),
            project("blog", "personal", &blog),
        ];
        let mut found: Vec<(String, Target)> = placements(&s.root, &projects)
            .expect("placements")
            .into_iter()
            .map(|placement| {
                assert!(placement.source.is_absolute());
                assert!(placement.source.join("SKILL.md").is_file());
                (placement.name, placement.target)
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            found,
            vec![
                ("pdf".to_owned(), Target::User),
                (
                    "post".to_owned(),
                    Target::Checkout {
                        project: "blog".to_owned(),
                        path: blog.clone()
                    }
                ),
                (
                    "release".to_owned(),
                    Target::Checkout {
                        project: "app".to_owned(),
                        path: app.clone()
                    }
                ),
            ]
        );
    }

    #[test]
    fn add_copies_the_folder_under_skills_and_commits_it() {
        let s = setup("add");
        let from = source(&s, "pdf-v2", PDF);
        let skill = add(&s.root, &from, Some("context:personal"), "m").expect("add");
        assert_eq!(skill.path, "skills/pdf");
        assert_eq!(skill.name, "pdf");
        assert_eq!(
            skill.scope,
            Scope::parse("context:personal").expect("scope")
        );
        assert!(s.root.join("skills/pdf/scripts/fill.py").is_file());
        assert_eq!(
            fs::read(s.root.join("skills/pdf/SKILL.md")).expect("copied"),
            fs::read(from.join("SKILL.md")).expect("source")
        );
        let settings = fs::read_to_string(s.root.join("skills/pdf/skill.toml")).expect("settings");
        assert!(
            settings.contains("scope = \"context:personal\""),
            "{settings}"
        );
        assert!(log(&s.root).contains("igris: add skill pdf"));
        let catalog = fs::read_to_string(s.root.join(CATALOG)).expect("catalog");
        assert!(catalog.contains("skills/pdf/SKILL.md"));
    }

    #[test]
    fn add_without_scope_writes_no_skill_toml() {
        let s = setup("no-scope");
        let from = source(&s, "pdf", PDF);
        let skill = add(&s.root, &from, None, "m").expect("add");
        assert_eq!(skill.scope, Scope::All);
        assert!(!s.root.join("skills/pdf/skill.toml").exists());
    }

    #[test]
    fn add_refuses_and_names_every_refused_file() {
        let s = setup("refuse");
        let from = source(&s, "pdf", PDF);
        fs::write(from.join(".env"), "TOKEN=abc\n").expect("env");
        fs::write(from.join("big.bin"), vec![0u8; 1024 * 1024 + 1]).expect("big");
        let error = add(&s.root, &from, None, "m").expect_err("refused");
        assert!(
            error.contains(".env") && error.contains("big.bin"),
            "{error}"
        );
        assert!(!s.root.join("skills/pdf").exists());
    }

    #[test]
    fn a_secret_behind_a_non_utf8_byte_is_still_refused() {
        let s = setup("binary-secret");
        let from = source(&s, "pdf", PDF);
        let mut bytes = vec![0xffu8];
        bytes.extend_from_slice(b"-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n");
        fs::write(from.join("data.bin"), bytes).expect("binary");
        let error = add(&s.root, &from, None, "m").expect_err("refused");
        assert!(error.contains("data.bin"), "{error}");
    }

    #[test]
    fn add_refuses_a_skill_file_over_one_megabyte() {
        let s = setup("big-skill");
        let from = source(&s, "pdf", PDF);
        let mut text = format!("---\n{PDF}\n---\n");
        text.push_str(&"a".repeat(1024 * 1024));
        fs::write(from.join("SKILL.md"), text).expect("big");
        let error = add(&s.root, &from, None, "m").expect_err("refused");
        assert!(error.contains("1 MB"), "{error}");
    }

    #[test]
    fn add_reports_the_scope_the_copied_settings_hold() {
        let s = setup("source-settings");
        let from = source(&s, "pdf", PDF);
        fs::write(
            from.join("skill.toml"),
            "type = \"skill\"\nschema = 1\nscope = \"context:personal\"\n",
        )
        .expect("settings");
        let skill = add(&s.root, &from, None, "m").expect("add");
        assert_eq!(
            skill.scope,
            Scope::parse("context:personal").expect("scope")
        );
    }

    #[test]
    fn add_refuses_a_folder_with_a_link() {
        let s = setup("link");
        let from = source(&s, "pdf", PDF);
        let target = s.dir.join("target.sh");
        fs::write(&target, "echo hi").expect("target");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&target, from.join("scripts/run.sh")).is_ok();
        #[cfg(windows)]
        let linked =
            std::os::windows::fs::symlink_file(&target, from.join("scripts/run.sh")).is_ok();
        if !linked {
            return;
        }
        let error = add(&s.root, &from, None, "m").expect_err("refused");
        assert!(
            error.contains("scripts/run.sh") && error.contains("link"),
            "{error}"
        );
        assert!(!s.root.join("skills/pdf").exists());
    }

    #[test]
    fn add_refuses_a_name_already_defined_and_an_invalid_skill() {
        let s = setup("twice");
        add(&s.root, &source(&s, "pdf", PDF), None, "m").expect("first");
        let error = add(&s.root, &source(&s, "pdf-again", PDF), None, "m").expect_err("twice");
        assert!(error.contains("already"), "{error}");
        let error = add(&s.root, &source(&s, "bad", "name: bad"), None, "m").expect_err("invalid");
        assert!(error.contains("description"), "{error}");
        let error = add(
            &s.root,
            &source(&s, "scoped", "name: scoped\ndescription: d"),
            Some("context:nope"),
            "m",
        )
        .expect_err("unknown scope");
        assert!(error.contains("nope"), "{error}");
        assert!(!s.root.join("skills/scoped").exists());
    }

    #[test]
    fn remove_refuses_a_folder_holding_other_workspace_files() {
        let s = setup("remove-shared");
        let dir = s.root.join("contexts/personal");
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: personal\ndescription: d\n---\n",
        )
        .expect("skill in a context folder");
        let error = remove(&s.root, "personal", "m").expect_err("refused");
        assert!(error.contains("other workspace files"), "{error}");
        assert!(dir.join("context.toml").is_file(), "nothing removed");
    }

    #[test]
    fn set_scope_list_and_remove() {
        let s = setup("manage");
        add(&s.root, &source(&s, "pdf", PDF), None, "m").expect("add");
        let skill = set_scope(&s.root, "pdf", "context:personal", "m").expect("scope");
        assert_eq!(
            skill.scope,
            Scope::parse("context:personal").expect("scope")
        );
        assert!(
            fs::read_to_string(s.root.join("skills/pdf/skill.toml"))
                .expect("settings")
                .contains("context:personal")
        );
        let listed = list(&s.root).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].description, "Fills PDF forms");
        assert_eq!(
            listed[0].scope,
            Scope::parse("context:personal").expect("scope")
        );
        let error = set_scope(&s.root, "pdf", "context:nope", "m").expect_err("unknown");
        assert!(error.contains("nope"), "{error}");
        assert_eq!(remove(&s.root, "pdf", "m").expect("remove"), "skills/pdf");
        assert!(!s.root.join("skills/pdf").exists());
        assert!(log(&s.root).contains("igris: remove skill pdf"));
        assert!(list(&s.root).expect("list").is_empty());
        let error = remove(&s.root, "pdf", "m").expect_err("gone");
        assert!(error.contains("no skill `pdf`"), "{error}");
    }
}
