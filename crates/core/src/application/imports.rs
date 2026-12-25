//! Bringing what a person already has into the workspace (spec 0008 §4.1,
//! W4b): a plan first, written to machine state and never applied by
//! itself; then one workspace commit that records where each file came
//! from, and that `undo` reverts. The source folder is never changed.

use crate::application::workspace::is_secret_like;
use crate::application::{registry, skills, space, space_sync, start};
use crate::domain::peer::is_plain_name;
use crate::domain::session::looks_like_secret;
use crate::domain::skill::{self, SKILL_FILE};
use crate::domain::space::{self as types, CATALOG, FileType, MARKER, Read};
use serde::{Deserialize, Serialize};

use std::fs;
use std::path::{Component, Path, PathBuf};

/// Files above this size are never copied: they become references.
const AS_IS_LIMIT: u64 = 1024 * 1024;

/// Instruction files that become `rules`.
const INSTRUCTIONS: &[&str] = &["AGENTS.md", "CLAUDE.md", "GEMINI.md"];

/// Folders of dependencies, builds, and caches: never imported.
const GENERATED: &[&str] = &[
    "node_modules",
    "target",
    "vendor",
    "dist",
    "build",
    "cache",
    "tmp",
    "__pycache__",
];

/// Where imported files go, below the workspace root.
const IMPORTED: &str = "imported";

/// One thing found in the source, and what to do with it. The person may
/// change `action`, `scope`, and `destination` before applying.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Relative to the source folder, with `/`; a folder ends with `/`.
    pub source: String,
    /// The type it becomes: a workspace type, `project`, or `-`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Relative to the workspace root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    /// as-is, checkout, or never (§6), or skip.
    pub class: String,
    /// add, update, keep, take, both, merge, checkout, or skip.
    pub action: String,
    pub reason: String,
    /// The workspace has its own version of this file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conflict: bool,
}

/// An import plan: written first, applied only when the person says so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// The source label recorded in each file's `imported_from`.
    pub label: String,
    /// The source folder on this machine; stays in machine state.
    pub source: String,
    #[serde(default)]
    pub items: Vec<Item>,
}

/// What the last import of a source wrote, to show only changes next time.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    seen: Vec<String>,
    #[serde(default)]
    files: Vec<Record>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    source: String,
    destination: String,
    source_hash: String,
    written_hash: String,
}

/// What [`apply`] did.
#[derive(Debug, Default)]
pub struct Applied {
    pub written: Vec<String>,
    pub checkouts: Vec<String>,
    pub commit: Option<String>,
}

/// Classifies everything under `source` and compares it with the workspace
/// and with the last import of `label`. Writes nothing.
pub fn plan(root: &Path, source: &Path, label: &str, state_dir: &Path) -> Result<Plan, String> {
    check_label(label)?;
    let source = std::path::absolute(source)
        .map_err(|error| format!("cannot resolve {}: {error}", source.display()))?;
    if !source.is_dir() {
        return Err(format!("{} is not a folder", source.display()));
    }
    let root_abs = std::path::absolute(root).map_err(|error| error.to_string())?;
    if root_abs.starts_with(&source) || source.starts_with(&root_abs) {
        return Err("the source and the workspace must not contain each other".to_owned());
    }
    let state = read_state(state_dir, label)?;
    let first = state.is_none();
    let state = state.unwrap_or_default();
    let scan = space::scan(root)?;
    let owners = Owners::of(&scan.entries);
    let mut found = Vec::new();
    walk(&source, "", &mut found);
    let mut items = Vec::new();
    for mut item in found {
        if item.class != "as-is" {
            if first || !state.seen.contains(&item.source) {
                items.push(item);
            }
            continue;
        }
        if item.kind != "-" && types_scoped(&item.kind) && item.scope.is_none() {
            item.scope = Some(owners.guess(&item.source));
        }
        let destination = destination(label, &item, &scan.entries);
        let source_hash = content_hash(&source.join(&item.source));
        let current = root
            .join(&destination)
            .exists()
            .then(|| content_hash(&root.join(&destination)));
        let settings = destination.ends_with(".toml");
        // A skill is replaced whole, never kept beside or merged.
        let on_conflict = if settings || item.kind == "skill" {
            "keep"
        } else {
            "both"
        };
        let record = state
            .files
            .iter()
            .find(|record| record.source == item.source);
        match (record, current) {
            (Some(record), _) if record.source_hash == source_hash => continue,
            (Some(_), None) => {
                item.action = "skip".to_owned();
                item.reason = "removed from the workspace since the last import; set action = \"add\" to bring it back".to_owned();
            }
            (Some(record), Some(current)) if current == record.written_hash => {
                item.action = "update".to_owned();
                item.reason = "changed in the source since the last import".to_owned();
            }
            (Some(_), Some(_)) => {
                item.action = on_conflict.to_owned();
                item.conflict = true;
                item.reason =
                    "changed in the source and in the workspace since the last import".to_owned();
            }
            (None, Some(_)) => {
                item.action = on_conflict.to_owned();
                item.conflict = true;
                item.reason = "the workspace already has this file".to_owned();
            }
            (None, None) => {}
        }
        item.destination = Some(destination);
        items.push(item);
    }
    Ok(Plan {
        label: label.to_owned(),
        source: source.display().to_string().replace('\\', "/"),
        items,
    })
}

fn types_scoped(kind: &str) -> bool {
    matches!(kind, "rules" | "document" | "idea" | "policy" | "skill")
}

/// A hash of a file's bytes, or of a folder's files.
fn content_hash(path: &Path) -> String {
    if path.is_dir() {
        skills::folder_digest(path)
    } else {
        hash(&fs::read(path).unwrap_or_default())
    }
}

/// The item for a folder holding a valid skill named like it, if it is one.
fn skill_item(dir: &Path, name: &str, folder: &str) -> Option<Item> {
    let file = dir.join(SKILL_FILE);
    if !fs::symlink_metadata(&file).is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    let header = skill::header(&skills::read_skill_file(&file).ok()?).ok()?;
    if !skill::valid_name(&header.name) || header.name != name {
        return None;
    }
    let (_, refused) = skills::contents(dir).ok()?;
    if !refused.is_empty() {
        return Some(skip(
            folder,
            "never",
            &format!(
                "a skill with files that cannot enter a workspace: {}",
                refused.join("; ")
            ),
        ));
    }
    Some(Item {
        source: folder.to_owned(),
        kind: "skill".to_owned(),
        scope: None,
        destination: None,
        class: "as-is".to_owned(),
        action: "add".to_owned(),
        reason: "a skill: copied whole, SKILL.md unchanged, scope guessed from the folder"
            .to_owned(),
        conflict: false,
    })
}

/// Context, organization, and project ids, to guess a scope from folders.
struct Owners(Vec<(String, String)>);

impl Owners {
    fn of(entries: &[types::Entry]) -> Owners {
        Owners(
            entries
                .iter()
                .filter_map(|entry| {
                    let kind = match entry.file_type {
                        FileType::Context => "context",
                        FileType::Organization => "organization",
                        FileType::Project => "project",
                        _ => return None,
                    };
                    Some((entry.id.clone()?, kind.to_owned()))
                })
                .collect(),
        )
    }

    /// The innermost folder named like a context, organization, or project.
    fn guess(&self, source: &str) -> String {
        let folders: Vec<&str> = source.split('/').collect();
        for folder in folders[..folders.len().saturating_sub(1)].iter().rev() {
            let slug = space::slug(folder);
            if let Some((id, kind)) = self.0.iter().find(|(id, _)| *id == slug) {
                return format!("{kind}:{id}");
            }
        }
        "all".to_owned()
    }
}

/// Where an item goes: the file with the same id when the workspace has
/// one, else below `imported/<label>/`.
fn destination(label: &str, item: &Item, entries: &[types::Entry]) -> String {
    if let Some(id) = item_id(item)
        && let Some(existing) = entries.iter().find(|entry| {
            entry.file_type.name() == item.kind && entry.id.as_deref() == Some(id.as_str())
        })
    {
        if existing.file_type == FileType::Skill {
            return types::skill_folder(existing).to_owned();
        }
        return existing.path.clone();
    }
    format!("{IMPORTED}/{label}/{}", item.source.trim_end_matches('/'))
}

fn item_id(item: &Item) -> Option<String> {
    if item.kind == "skill" {
        return item
            .source
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .map(str::to_owned);
    }
    if item.kind == "idea" {
        let name = item.source.rsplit('/').next()?;
        return Some(space::slug(name.trim_end_matches(".md")));
    }
    None
}

fn walk(dir: &Path, relative: &str, found: &mut Vec<Item>) {
    let Ok(children) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<_> = children.flatten().collect();
    children.sort_by_key(|child| child.file_name());
    for child in children {
        let Ok(kind) = child.file_type() else {
            continue;
        };
        let name = child.file_name().to_string_lossy().into_owned();
        let path = format!("{relative}{name}");
        if kind.is_symlink() {
            found.push(skip(
                &format!("{path}{}", if child.path().is_dir() { "/" } else { "" }),
                "never",
                "a link: Igris never follows links",
            ));
        } else if kind.is_dir() {
            if relative.is_empty() && name == ".git" {
                continue;
            }
            let folder = format!("{path}/");
            if name.starts_with('.') {
                found.push(skip(
                    &folder,
                    "never",
                    "a hidden folder: tool or harness state",
                ));
            } else if GENERATED.contains(&name.as_str()) {
                found.push(skip(&folder, "never", "dependencies, builds, or caches"));
            } else if child.path().join(".git").exists() {
                found.push(Item {
                    source: folder,
                    kind: "project".to_owned(),
                    scope: None,
                    destination: None,
                    class: "checkout".to_owned(),
                    action: "checkout".to_owned(),
                    reason: "a Git repository: it becomes a project and this machine's checkout, never copied".to_owned(),
                    conflict: false,
                });
            } else if let Some(item) = skill_item(&child.path(), &name, &folder) {
                found.push(item);
            } else {
                walk(&child.path(), &folder, found);
            }
        } else if kind.is_file() {
            found.push(classify(&child.path(), &path));
        }
    }
}

fn skip(source: &str, class: &str, reason: &str) -> Item {
    Item {
        source: source.to_owned(),
        kind: "-".to_owned(),
        scope: None,
        destination: None,
        class: class.to_owned(),
        action: "skip".to_owned(),
        reason: reason.to_owned(),
        conflict: false,
    }
}

fn classify(path: &Path, source: &str) -> Item {
    let name = source.rsplit('/').next().unwrap_or(source);
    if let Some(reason) = refusal(path, name) {
        return skip(source, "never", &reason);
    }
    let markdown = name.ends_with(".md");
    if !markdown && !name.ends_with(".toml") {
        return skip(source, "skip", "not a Markdown or typed file");
    }
    let Ok(text) = fs::read_to_string(path) else {
        return skip(source, "skip", "not UTF-8 text");
    };
    if !markdown && text.contains("schema_version") && text.contains("[machine]") {
        return skip(
            source,
            "skip",
            "an Igris registry: `igris space migrate` brings its projects",
        );
    }
    let as_is = |kind: &str, scope: Option<String>, reason: &str| Item {
        source: source.to_owned(),
        kind: kind.to_owned(),
        scope,
        destination: None,
        class: "as-is".to_owned(),
        action: "add".to_owned(),
        reason: reason.to_owned(),
        conflict: false,
    };
    match types::read(source, &text) {
        Read::Typed(entry) => {
            if matches!(entry.file_type, FileType::Workspace | FileType::Profile) {
                return skip(source, "skip", "another workspace's own settings");
            }
            return as_is(
                entry.file_type.name(),
                entry.scope.map(String::from),
                "a typed file: keeps its type",
            );
        }
        Read::Invalid(problem) => {
            return skip(
                source,
                "skip",
                &format!("an invalid typed file: {}", problem.message),
            );
        }
        Read::Untyped => {}
    }
    if !markdown {
        return skip(source, "skip", "not a typed file");
    }
    let in_ideas = source
        .split('/')
        .rev()
        .skip(1)
        .any(|folder| folder.eq_ignore_ascii_case("ideas"));
    if in_ideas {
        if matches!(name.to_ascii_uppercase().as_str(), "INDEX.MD" | "README.MD") {
            return skip(source, "skip", "an ideas index: the catalog lists ideas");
        }
        return as_is("idea", None, "an idea from an ideas list: waits for review");
    }
    if INSTRUCTIONS.contains(&name) {
        return as_is(
            "rules",
            None,
            "instructions for agents: rules, scope guessed from the folder",
        );
    }
    as_is(
        "document",
        None,
        "Markdown: a document, scope guessed from the folder",
    )
}

/// Why a file never enters a workspace, if it does not.
pub(crate) fn refusal(path: &Path, name: &str) -> Option<String> {
    if is_secret_like(name) {
        return Some("a secret-like file: never stored; keep a reference to it".to_owned());
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".jsonl") || lower.ends_with(".log") {
        return Some("transcripts and logs never enter a workspace".to_owned());
    }
    let size = fs::symlink_metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if size > AS_IS_LIMIT {
        return Some("larger than 1 MB: store it as a reference or a recipe".to_owned());
    }
    // Bytes, not UTF-8 text: one invalid byte must not hide a key after it.
    if let Ok(bytes) = fs::read(path)
        && looks_like_secret(&String::from_utf8_lossy(&bytes))
    {
        return Some("it looks like it holds a secret: never stored".to_owned());
    }
    None
}

/// Writes the plan to machine state, with a summary; returns its path.
pub fn write_plan(state_dir: &Path, plan: &Plan) -> Result<PathBuf, String> {
    check_label(&plan.label)?;
    let body = toml::to_string(plan).map_err(|error| format!("cannot write the plan: {error}"))?;
    let count = |test: &dyn Fn(&Item) -> bool| plan.items.iter().filter(|item| test(item)).count();
    let text = format!(
        "# Igris import plan. Nothing is written until you run\n#   igris space import --apply <this file>\n# Change `action` (add, update, keep, take, both, merge, checkout, skip),\n# `scope`, or `destination` as you like. keep = the workspace's version,\n# take = the imported one, both = the imported copy beside it,\n# merge = both versions in one file with conflict markers to resolve.\n\n{body}\n# Summary\n# added or updated: {}\n# conflicts: {}\n# checkouts: {}\n# skipped: {}\n# never stored: {}\n",
        count(&|item| matches!(item.action.as_str(), "add" | "update" | "take") && !item.conflict),
        count(&|item| item.conflict),
        count(&|item| item.action == "checkout"),
        count(&|item| item.action == "skip" && item.class != "never"),
        count(&|item| item.class == "never"),
    );
    fs::create_dir_all(state_dir)
        .map_err(|error| format!("cannot create {}: {error}", state_dir.display()))?;
    let path = state_dir.join(format!("{}.plan.toml", plan.label));
    fs::write(&path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(path)
}

pub fn read_plan(path: &Path) -> Result<Plan, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    toml::from_str(&text)
        .map_err(|error| format!("invalid plan {}: {}", path.display(), error.message()))
}

struct Write {
    item: usize,
    destination: String,
    content: String,
    source_hash: String,
}

/// Applies a plan as one workspace commit. Refuses the whole plan, writing
/// nothing, when an item would leave the workspace or copy a secret.
pub fn apply(
    root: &Path,
    registry_path: &Path,
    state_dir: &Path,
    plan: &Plan,
    machine: &str,
) -> Result<Applied, String> {
    check_label(&plan.label)?;
    let source = PathBuf::from(&plan.source);
    let entries = space::scan(root)?.entries;
    let mut writes = Vec::new();
    let mut skill_writes = Vec::new();
    let mut checkouts = Vec::new();
    for (index, item) in plan.items.iter().enumerate() {
        let source_path = inside(&source, item.source.trim_end_matches('/'))
            .ok_or_else(|| format!("`{}` is not inside the source", item.source))?;
        match item.action.as_str() {
            "skip" | "keep" => {}
            "checkout" => checkouts.push(source_path),
            "add" | "update" | "take" | "both" | "merge" if item.kind == "skill" => {
                if matches!(item.action.as_str(), "both" | "merge") {
                    return Err(format!(
                        "`{}`: a skill is replaced whole: use take or keep",
                        item.source
                    ));
                }
                let destination = item
                    .destination
                    .as_deref()
                    .ok_or_else(|| format!("`{}` needs a destination", item.source))?;
                let destination = safe_folder(destination)?;
                if !fs::symlink_metadata(&source_path).is_ok_and(|metadata| metadata.is_dir()) {
                    return Err(format!("`{}` is not a folder", item.source));
                }
                let scope = types::Scope::parse(item.scope.as_deref().unwrap_or("all"))
                    .map_err(|error| format!("`{}`: {error}", item.source))?;
                if let Some((file_type, id)) = scope.target()
                    && !entries.iter().any(|entry| {
                        entry.file_type == file_type && entry.id.as_deref() == Some(id)
                    })
                {
                    return Err(format!(
                        "`{}`: scope names {} `{id}`, which no file defines",
                        item.source,
                        file_type.name()
                    ));
                }
                // The source may have changed since the plan was written.
                let header = skills::read_skill_file(&source_path.join(SKILL_FILE))
                    .and_then(|text| skill::header(&text).map_err(|(_, message)| message))
                    .map_err(|message| format!("`{}`: {message}", item.source))?;
                let folder_name = destination.rsplit('/').next().unwrap_or_default();
                if !skill::valid_name(&header.name) || header.name != folder_name {
                    return Err(format!(
                        "`{}`: skill `{}` must go in a folder of the same name, not {destination}",
                        item.source, header.name
                    ));
                }
                let (_, refused) = skills::contents(&source_path)?;
                if !refused.is_empty() {
                    return Err(format!(
                        "`{}`: nothing imported; these files cannot enter a workspace:\n{}",
                        item.source,
                        refused.join("\n")
                    ));
                }
                if let Some(other) = entries.iter().find(|entry| {
                    entry.file_type == FileType::Skill
                        && entry.id.as_deref() == Some(header.name.as_str())
                        && types::skill_folder(entry) != destination
                }) {
                    return Err(format!(
                        "`{}`: the workspace already has skill `{}` in {}; import it there or rename it",
                        item.source,
                        header.name,
                        types::skill_folder(other)
                    ));
                }
                let existing = root.join(&destination);
                if fs::symlink_metadata(&existing).is_ok() {
                    if item.action == "add" {
                        return Err(format!(
                            "`{}`: {destination} already exists; set action = \"take\" to replace it, or choose another destination",
                            item.source
                        ));
                    }
                    let same = fs::symlink_metadata(&existing)
                        .is_ok_and(|metadata| metadata.is_dir())
                        && skills::read_skill_file(&existing.join(SKILL_FILE))
                            .ok()
                            .and_then(|text| skill::header(&text).ok())
                            .is_some_and(|found| found.name == header.name);
                    if !same {
                        return Err(format!(
                            "`{}`: {destination} is not the skill `{}`: Igris replaces only that skill's folder",
                            item.source, header.name
                        ));
                    }
                    let prefix = format!("{destination}/");
                    let skill_file = format!("{destination}/{SKILL_FILE}");
                    let others: Vec<&str> = entries
                        .iter()
                        .filter(|entry| entry.path.starts_with(&prefix) && entry.path != skill_file)
                        .map(|entry| entry.path.as_str())
                        .collect();
                    if !others.is_empty() {
                        return Err(format!(
                            "`{}`: {destination} also holds other workspace files ({}); move the skill to a folder of its own first",
                            item.source,
                            others.join(", ")
                        ));
                    }
                }
                if let Some(link) = linked_ancestor(root, &destination) {
                    return Err(format!(
                        "`{}`: {link} is a link: Igris never writes through links",
                        item.source
                    ));
                }
                skill_writes.push((index, destination, source_path, scope));
            }
            "add" | "update" | "take" | "both" | "merge" => {
                let destination = item
                    .destination
                    .as_deref()
                    .ok_or_else(|| format!("`{}` needs a destination", item.source))?;
                let mut destination = safe_destination(destination)?;
                let metadata = fs::symlink_metadata(&source_path)
                    .map_err(|error| format!("cannot read {}: {error}", item.source))?;
                if !metadata.is_file() {
                    return Err(format!("`{}` is not a file", item.source));
                }
                let name = item.source.rsplit('/').next().unwrap_or_default();
                if let Some(reason) = refusal(&source_path, name) {
                    return Err(format!("`{}` cannot be imported: {reason}", item.source));
                }
                let text = fs::read_to_string(&source_path)
                    .map_err(|error| format!("cannot read {}: {error}", item.source))?;
                if item.action == "both" && root.join(&destination).exists() {
                    destination = beside(&destination);
                }
                let mut content = render(plan, item, &destination, &text)?;
                if item.action == "merge"
                    && let Ok(current) = fs::read_to_string(root.join(&destination))
                {
                    content = format!(
                        "<<<<<<< workspace\n{}=======\n{}>>>>>>> imported {}:{}\n",
                        with_newline(&current),
                        with_newline(&content),
                        plan.label,
                        item.source
                    );
                }
                writes.push(Write {
                    item: index,
                    destination,
                    content,
                    source_hash: hash(text.as_bytes()),
                });
            }
            other => return Err(format!("unknown action `{other}` for `{}`", item.source)),
        }
    }
    space_sync::init_repo(root)?;
    // The person's own edits to these files are committed first, so undo
    // takes back the import only.
    let targets: Vec<String> = writes
        .iter()
        .map(|write| write.destination.clone())
        .chain(
            skill_writes
                .iter()
                .map(|(_, destination, _, _)| destination.clone()),
        )
        .collect();
    let pending = space_sync::uncommitted(root, &targets)?;
    space_sync::commit_paths(
        root,
        machine,
        &pending,
        &format!(
            "igris: keep workspace changes before importing {}",
            plan.label
        ),
    )?;

    let mut applied = Applied::default();
    for write in &writes {
        let path = root.join(&write.destination);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        fs::write(&path, &write.content)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        applied.written.push(write.destination.clone());
    }
    let mut skill_records = Vec::new();
    for (index, destination, source_path, scope) in &skill_writes {
        let item = &plan.items[*index];
        let path = root.join(destination);
        // Built beside the destination, then swapped in: a failure leaves
        // the skill that was there.
        let fresh = root.join(format!("{destination}.igris-import"));
        let _ = fs::remove_dir_all(&fresh);
        let built = skills::copy_folder(source_path, &fresh).and_then(|()| {
            skills::write_imported_settings(
                &fresh,
                scope,
                &format!("{}:{}", plan.label, item.source),
            )
        });
        if let Err(error) = built {
            let _ = fs::remove_dir_all(&fresh);
            return Err(error);
        }
        if fs::symlink_metadata(&path).is_ok() {
            if !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir()) {
                let _ = fs::remove_dir_all(&fresh);
                return Err(format!(
                    "{destination} is a link or a file: Igris does not replace it"
                ));
            }
            fs::remove_dir_all(&path)
                .map_err(|error| format!("cannot replace {destination}: {error}"))?;
        }
        fs::rename(&fresh, &path).map_err(|error| {
            format!("cannot move the imported skill into {destination}: {error}")
        })?;
        applied.written.push(destination.clone());
        skill_records.push((
            item.source.clone(),
            destination.clone(),
            skills::folder_digest(source_path),
            skills::folder_digest(&path),
        ));
    }
    space::check(root)?;
    let mut files = applied.written.clone();
    if !checkouts.is_empty() {
        let found = start::find_repos(&checkouts, 0);
        let recorded = registry::load(registry_path)?.checkouts;
        let proposals = start::propose(root, &found, &recorded)?;
        let done = start::apply(root, registry_path, &proposals)?;
        files.extend(done.files);
        applied.checkouts = done.steps;
    }
    files.push(CATALOG.to_owned());
    applied.commit = space_sync::commit_paths(
        root,
        machine,
        &files,
        &format!("igris: import {}", plan.label),
    )?;

    let previous = read_state(state_dir, &plan.label)?;
    let mut state = previous.clone().unwrap_or_default();
    for item in &plan.items {
        if item.class != "as-is" && !state.seen.contains(&item.source) {
            state.seen.push(item.source.clone());
        }
        if item.action == "keep"
            && let Some(destination) = &item.destination
        {
            let source_hash = content_hash(&source.join(&item.source));
            let written_hash = content_hash(&root.join(destination));
            remember(
                &mut state,
                &item.source,
                destination,
                source_hash,
                written_hash,
            );
        }
    }
    for write in &writes {
        let source = &plan.items[write.item].source;
        remember(
            &mut state,
            source,
            &write.destination,
            write.source_hash.clone(),
            hash(write.content.as_bytes()),
        );
    }
    for (source, destination, source_hash, written_hash) in skill_records {
        remember(&mut state, &source, &destination, source_hash, written_hash);
    }
    if applied.commit.is_some() {
        state.commit = applied.commit.clone();
    }
    if let Some(previous) = previous {
        save(
            &state_dir.join(format!("{}.prev.toml", plan.label)),
            &previous,
        )?;
    }
    save(&state_path(state_dir, &plan.label), &state)?;
    Ok(applied)
}

fn remember(
    state: &mut State,
    source: &str,
    destination: &str,
    source_hash: String,
    written_hash: String,
) {
    state.files.retain(|record| record.source != source);
    state.files.push(Record {
        source: source.to_owned(),
        destination: destination.to_owned(),
        source_hash,
        written_hash,
    });
}

/// Reverts the last import of `label`.
pub fn undo(root: &Path, state_dir: &Path, label: &str, machine: &str) -> Result<String, String> {
    check_label(label)?;
    let state = read_state(state_dir, label)?
        .ok_or_else(|| format!("no import `{label}` on this machine"))?;
    let commit = state
        .commit
        .ok_or_else(|| format!("the import `{label}` changed nothing to undo"))?;
    space_sync::revert(root, machine, &commit)?;
    let previous = state_dir.join(format!("{label}.prev.toml"));
    let current = state_path(state_dir, label);
    if previous.is_file() {
        fs::rename(&previous, &current).map_err(|error| error.to_string())?;
    } else {
        fs::remove_file(&current).map_err(|error| error.to_string())?;
    }
    space::check(root)?;
    Ok(commit)
}

/// The file as it enters the workspace: typed, with its provenance.
fn render(plan: &Plan, item: &Item, destination: &str, text: &str) -> Result<String, String> {
    let from = format!("{}:{}", plan.label, item.source);
    let scope = item.scope.clone().unwrap_or_else(|| "all".to_owned());
    if types_scoped(&item.kind) {
        types::Scope::parse(&scope).map_err(|error| format!("`{}`: {error}", item.source))?;
    }
    if !item.source.ends_with(".md") {
        return Ok(format!(
            "imported_from = \"{}\"\n{text}",
            from.replace(['"', '\\'], "")
        ));
    }
    if let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
        && matches!(types::read(&item.source, text), Read::Typed(_))
    {
        return Ok(format!("---\nimported_from: {from}\n{rest}"));
    }
    let header = match item.kind.as_str() {
        "rules" => format!("type: rules\nschema: 1\nscope: {scope}"),
        "document" => format!("type: document\nschema: 1\nscope: {scope}"),
        "idea" => {
            let name = destination.rsplit('/').next().unwrap_or(destination);
            let id = space::slug(name.trim_end_matches(".md"));
            format!("type: idea\nschema: 1\nid: {id}\nstatus: review\nscope: {scope}\nfrom: import")
        }
        other => {
            return Err(format!(
                "`{}`: Igris does not import Markdown as `{other}`",
                item.source
            ));
        }
    };
    Ok(format!("---\n{header}\nimported_from: {from}\n---\n{text}"))
}

fn with_newline(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    }
}

/// `notes.md` becomes `notes.imported.md`.
fn beside(destination: &str) -> String {
    match destination.rsplit_once('.') {
        Some((stem, extension)) if !stem.ends_with('/') => format!("{stem}.imported.{extension}"),
        _ => format!("{destination}.imported"),
    }
}

/// A destination inside the workspace, for a typed file Igris may write.
fn safe_destination(destination: &str) -> Result<String, String> {
    let clean = destination.replace('\\', "/");
    let path = Path::new(&clean);
    let plain = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let first = clean.split('/').next().unwrap_or_default();
    if !plain || clean.is_empty() || first == ".git" || clean == MARKER || clean == CATALOG {
        return Err(format!(
            "destination `{destination}` must stay inside the workspace"
        ));
    }
    if !clean.ends_with(".md") && !clean.ends_with(".toml") {
        return Err(format!(
            "destination `{destination}` must be a .md or .toml file"
        ));
    }
    if is_secret_like(clean.rsplit('/').next().unwrap_or_default()) {
        return Err(format!(
            "destination `{destination}` has a secret-like name"
        ));
    }
    Ok(clean)
}

/// A folder destination inside the workspace, for a skill.
fn safe_folder(destination: &str) -> Result<String, String> {
    let clean = destination
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned();
    let plain = Path::new(&clean)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let first = clean.split('/').next().unwrap_or_default();
    // A leading `:` is Git pathspec magic; the path reaches `git add`.
    let magic = clean.split('/').any(|part| part.starts_with(':'));
    if !plain || magic || clean.is_empty() || first == ".git" || clean == MARKER || clean == CATALOG
    {
        return Err(format!(
            "destination `{destination}` must stay inside the workspace"
        ));
    }
    Ok(clean)
}

/// The first folder on the way from `root` to `relative`, `relative`
/// included, that is a symbolic link.
fn linked_ancestor(root: &Path, relative: &str) -> Option<String> {
    let mut path = root.to_path_buf();
    let mut shown = String::new();
    for part in relative.split('/') {
        path.push(part);
        if !shown.is_empty() {
            shown.push('/');
        }
        shown.push_str(part);
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Some(shown);
        }
    }
    None
}

/// `relative` under `base`, when it stays inside it.
fn inside(base: &Path, relative: &str) -> Option<PathBuf> {
    let path = Path::new(relative);
    path.components()
        .all(|part| matches!(part, Component::Normal(_)))
        .then(|| base.join(path))
}

fn check_label(label: &str) -> Result<(), String> {
    if is_plain_name(label) {
        Ok(())
    } else {
        Err(format!(
            "label `{label}`: use letters, digits, `-`, `_`, or `.`"
        ))
    }
}

fn state_path(state_dir: &Path, label: &str) -> PathBuf {
    state_dir.join(format!("{label}.state.toml"))
}

fn read_state(state_dir: &Path, label: &str) -> Result<Option<State>, String> {
    let path = state_path(state_dir, label);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).map_err(|error| error.to_string())?;
    toml::from_str(&text).map(Some).map_err(|error| {
        format!(
            "invalid import state {}: {}",
            path.display(),
            error.message()
        )
    })
}

fn save(path: &Path, state: &State) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = toml::to_string(state).map_err(|error| error.to_string())?;
    fs::write(path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// FNV-1a: notices changes between imports; not a security check.
fn hash(bytes: &[u8]) -> String {
    let mut value: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        value ^= u64::from(*byte);
        value = value.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{value:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{ideas, space};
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

    struct Setup {
        _dir: TempDir,
        source: PathBuf,
        root: PathBuf,
        registry: PathBuf,
        state: PathBuf,
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(path, text).expect("write");
    }

    /// A folder shaped like a workbench, and an empty workspace.
    fn setup(name: &str) -> Setup {
        let dir = std::env::temp_dir().join(format!("igris-import-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let source = dir.join("bench");
        put(
            &source.join("AGENTS.md"),
            "# Bench rules\n\nAnswer in French.\n",
        );
        put(
            &source.join("docs/decisions/0001/DECISION.md"),
            "# Principles\n\nObserve first.\n",
        );
        put(
            &source.join("docs/specs/0008/README.md"),
            "# Workspace spec\n",
        );
        put(&source.join("ideas/INDEX.md"), "| id | title |\n");
        put(
            &source.join("ideas/calendary.md"),
            "# I001 — Calendary as a kit\n\nTimelines in one place.\n",
        );
        put(&source.join(".env"), "TOKEN=abc\n");
        put(
            &source.join("daemon/target/debug/out.md"),
            "# build output\n",
        );
        put(&source.join("scripts/run.ps1"), "Write-Host hi\n");
        let app = source.join("code/app");
        fs::create_dir_all(&app).expect("app");
        Command::new("git")
            .arg("-C")
            .arg(&app)
            .args(["init", "-q"])
            .status()
            .expect("git");
        Command::new("git")
            .arg("-C")
            .arg(&app)
            .args(["remote", "add", "origin", "https://github.com/doni/app.git"])
            .status()
            .expect("git");
        let root = dir.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        crate::application::space_sync::init_repo(&root).expect("repo");
        let registry = dir.join("registry.toml");
        fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"a\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
                root.display()
            ),
        )
        .expect("registry");
        let state = dir.join("imports");
        Setup {
            _dir: TempDir(dir),
            source,
            root,
            registry,
            state,
        }
    }

    fn item<'a>(plan: &'a Plan, source: &str) -> &'a Item {
        plan.items
            .iter()
            .find(|item| item.source == source)
            .unwrap_or_else(|| panic!("no item {source}: {:#?}", plan.items))
    }

    fn skill_source(s: &Setup) {
        put(
            &s.source.join("personal/pdf/SKILL.md"),
            "---\nname: pdf\ndescription: >-\n  Fills PDF\n  forms.\n---\n# PDF\n",
        );
        put(
            &s.source.join("personal/pdf/scripts/fill.py"),
            "print('fill')\n",
        );
    }

    #[test]
    fn a_skill_folder_is_one_item_and_is_copied_whole() {
        let s = setup("skill");
        skill_source(&s);
        let plan = plan(&s.root, &s.source, "claude", &s.state).expect("plan");
        let skill = item(&plan, "personal/pdf/");
        assert_eq!(
            (
                skill.kind.as_str(),
                skill.action.as_str(),
                skill.scope.as_deref()
            ),
            ("skill", "add", Some("context:personal"))
        );
        assert_eq!(
            skill.destination.as_deref(),
            Some("imported/claude/personal/pdf")
        );
        assert!(
            !plan
                .items
                .iter()
                .any(|item| item.source.starts_with("personal/pdf/") && item.kind != "skill"),
            "the skill's files are not separate items: {:#?}",
            plan.items
        );
        apply(&s.root, &s.registry, &s.state, &plan, "m").expect("apply");
        let dir = s.root.join("imported/claude/personal/pdf");
        assert!(dir.join("scripts/fill.py").is_file());
        assert_eq!(
            fs::read(dir.join("SKILL.md")).expect("copied"),
            fs::read(s.source.join("personal/pdf/SKILL.md")).expect("source")
        );
        let settings = fs::read_to_string(dir.join("skill.toml")).expect("settings");
        assert!(
            settings.contains("scope = \"context:personal\""),
            "{settings}"
        );
        assert!(
            settings.contains("imported_from = \"claude:personal/pdf/\""),
            "{settings}"
        );
        let scan = space::check(&s.root).expect("check");
        assert!(
            !scan
                .problems
                .iter()
                .any(|problem| problem.path.contains("pdf")),
            "{:?}",
            scan.problems
        );
        assert!(
            scan.entries
                .iter()
                .any(|entry| entry.id.as_deref() == Some("pdf"))
        );
    }

    #[test]
    fn a_skill_never_replaces_a_folder_that_is_not_that_skill() {
        let s = setup("skill-overwrite");
        skill_source(&s);
        let mut plan = plan(&s.root, &s.source, "claude", &s.state).expect("plan");
        let index = plan
            .items
            .iter()
            .position(|item| item.kind == "skill")
            .expect("skill item");
        plan.items[index].destination = Some("contexts/personal".to_owned());
        let error = apply(&s.root, &s.registry, &s.state, &plan, "m").expect_err("refused");
        assert!(error.contains("contexts/personal"), "{error}");
        assert!(
            s.root.join("contexts/personal/context.toml").is_file(),
            "nothing removed"
        );
        plan.items[index].action = "take".to_owned();
        let error = apply(&s.root, &s.registry, &s.state, &plan, "m").expect_err("refused");
        assert!(error.contains("contexts/personal"), "{error}");
        assert!(
            s.root.join("contexts/personal/context.toml").is_file(),
            "nothing removed"
        );
        put(&s.root.join("notes/pdf/todo.txt"), "keep me\n");
        plan.items[index].destination = Some("notes/pdf".to_owned());
        let error = apply(&s.root, &s.registry, &s.state, &plan, "m").expect_err("refused");
        assert!(error.contains("not the skill"), "{error}");
        assert!(
            s.root.join("notes/pdf/todo.txt").is_file(),
            "nothing removed"
        );
    }

    #[test]
    fn a_skill_already_in_the_workspace_is_a_conflict_on_its_folder() {
        let s = setup("skill-known");
        skill_source(&s);
        put(
            &s.root.join("tools/pdf/SKILL.md"),
            "---\nname: pdf\ndescription: Mine\n---\n",
        );
        let plan = plan(&s.root, &s.source, "claude", &s.state).expect("plan");
        let skill = item(&plan, "personal/pdf/");
        assert_eq!(skill.destination.as_deref(), Some("tools/pdf"));
        assert!(skill.conflict && skill.action == "keep", "{skill:?}");
        let mut take = plan.clone();
        let index = take
            .items
            .iter()
            .position(|item| item.kind == "skill")
            .expect("skill");
        take.items[index].action = "take".to_owned();
        apply(&s.root, &s.registry, &s.state, &take, "m").expect("take");
        assert!(s.root.join("tools/pdf/scripts/fill.py").is_file());
        assert_eq!(
            space::check(&s.root)
                .expect("check")
                .entries
                .iter()
                .filter(|entry| entry.id.as_deref() == Some("pdf"))
                .count(),
            1
        );
    }

    #[test]
    fn replacing_a_skill_keeps_other_files_and_the_old_skill_on_failure() {
        let s = setup("skill-replace");
        skill_source(&s);
        // A skill folder that also holds a rules file.
        put(
            &s.root.join("tools/pdf/SKILL.md"),
            "---\nname: pdf\ndescription: Mine\n---\n",
        );
        put(
            &s.root.join("tools/pdf/AGENTS.md"),
            "---\ntype: rules\nschema: 1\n---\n# Rules\n",
        );
        let mut plan = plan(&s.root, &s.source, "claude", &s.state).expect("plan");
        let index = plan
            .items
            .iter()
            .position(|item| item.kind == "skill")
            .expect("skill");
        plan.items[index].action = "take".to_owned();
        let error = apply(&s.root, &s.registry, &s.state, &plan, "m").expect_err("refused");
        assert!(error.contains("other workspace files"), "{error}");
        assert!(s.root.join("tools/pdf/AGENTS.md").is_file());
        // A source that became unsafe after planning leaves the old skill in place.
        fs::remove_file(s.root.join("tools/pdf/AGENTS.md")).expect("remove rules");
        put(&s.source.join("personal/pdf/.env"), "TOKEN=x\n");
        let error = apply(&s.root, &s.registry, &s.state, &plan, "m").expect_err("refused");
        assert!(error.contains(".env"), "{error}");
        let kept = fs::read_to_string(s.root.join("tools/pdf/SKILL.md")).expect("old skill kept");
        assert!(kept.contains("Mine"));
    }

    #[test]
    fn a_skill_plan_with_a_bad_scope_or_destination_is_refused() {
        let s = setup("skill-bad-plan");
        skill_source(&s);
        let base = plan(&s.root, &s.source, "claude", &s.state).expect("plan");
        let index = base
            .items
            .iter()
            .position(|item| item.kind == "skill")
            .expect("skill");
        let mut scoped = base.clone();
        scoped.items[index].scope = Some("context:nope".to_owned());
        let error = apply(&s.root, &s.registry, &s.state, &scoped, "m").expect_err("scope");
        assert!(error.contains("nope"), "{error}");
        let mut magic = base.clone();
        magic.items[index].destination = Some(":(glob)x/pdf".to_owned());
        assert!(apply(&s.root, &s.registry, &s.state, &magic, "m").is_err());
        let mut renamed = base.clone();
        renamed.items[index].destination = Some("imported/claude/other".to_owned());
        let error = apply(&s.root, &s.registry, &s.state, &renamed, "m").expect_err("name");
        assert!(error.contains("folder"), "{error}");
        assert!(!s.root.join("imported").exists(), "nothing written");
    }

    #[test]
    fn reimporting_an_unchanged_skill_shows_nothing_and_a_changed_one_updates() {
        let s = setup("skill-again");
        skill_source(&s);
        let first = plan(&s.root, &s.source, "claude", &s.state).expect("plan");
        apply(&s.root, &s.registry, &s.state, &first, "m").expect("apply");
        let again = plan(&s.root, &s.source, "claude", &s.state).expect("plan again");
        assert!(
            !again.items.iter().any(|item| item.kind == "skill"),
            "{:#?}",
            again.items
        );
        put(
            &s.source.join("personal/pdf/scripts/fill.py"),
            "print('fill v2')\n",
        );
        let changed = plan(&s.root, &s.source, "claude", &s.state).expect("plan changed");
        assert_eq!(item(&changed, "personal/pdf/").action, "update");
        apply(&s.root, &s.registry, &s.state, &changed, "m").expect("apply update");
        let script =
            fs::read_to_string(s.root.join("imported/claude/personal/pdf/scripts/fill.py"))
                .expect("script");
        assert!(script.contains("v2"));
    }

    #[test]
    fn a_plan_classifies_everything_and_writes_nothing() {
        let s = setup("plan");
        let before = space::entries(&s.root).expect("entries").len();
        let plan = plan(&s.root, &s.source, "workbench", &s.state).expect("plan");
        let decision = item(&plan, "docs/decisions/0001/DECISION.md");
        assert_eq!(
            (decision.kind.as_str(), decision.action.as_str()),
            ("document", "add")
        );
        assert_eq!(
            decision.destination.as_deref(),
            Some("imported/workbench/docs/decisions/0001/DECISION.md")
        );
        assert_eq!(item(&plan, "AGENTS.md").kind, "rules");
        assert_eq!(item(&plan, "ideas/calendary.md").kind, "idea");
        assert_eq!(item(&plan, "ideas/INDEX.md").action, "skip");
        let secret = item(&plan, ".env");
        assert_eq!(
            (secret.class.as_str(), secret.action.as_str()),
            ("never", "skip")
        );
        assert_eq!(item(&plan, "daemon/target/").class, "never");
        assert_eq!(item(&plan, "scripts/run.ps1").action, "skip");
        let app = item(&plan, "code/app/");
        assert_eq!(
            (app.kind.as_str(), app.action.as_str()),
            ("project", "checkout")
        );
        assert_eq!(space::entries(&s.root).expect("entries").len(), before);
        assert!(!s.root.join("imported").exists());

        let written = write_plan(&s.state, &plan).expect("write");
        let text = fs::read_to_string(&written).expect("plan file");
        assert!(
            text.contains("# Summary") && text.contains("never stored: 2"),
            "{text}"
        );
        assert_eq!(read_plan(&written).expect("read").items, plan.items);
    }

    #[test]
    fn apply_records_provenance_keeps_secrets_out_and_undo_reverts_it() {
        let s = setup("apply");
        let plan = plan(&s.root, &s.source, "workbench", &s.state).expect("plan");
        apply(&s.root, &s.registry, &s.state, &plan, "a").expect("apply");
        let decision = fs::read_to_string(
            s.root
                .join("imported/workbench/docs/decisions/0001/DECISION.md"),
        )
        .expect("imported");
        assert!(
            decision.contains("imported_from: workbench:docs/decisions/0001/DECISION.md")
                && decision.contains("Observe first."),
            "{decision}"
        );
        assert!(!s.root.join("imported/workbench/.env").exists());
        let listed = space::entries(&s.root).expect("entries");
        assert!(
            listed
                .iter()
                .any(|entry| entry.path.ends_with("AGENTS.md")
                    && entry.path.starts_with("imported/"))
        );
        let titles: Vec<String> = ideas::list(&s.root)
            .expect("ideas")
            .into_iter()
            .map(|idea| idea.title)
            .collect();
        assert!(
            titles.iter().any(|title| title.contains("Calendary")),
            "{titles:?}"
        );
        let registry = crate::application::registry::load(&s.registry).expect("registry");
        assert!(
            registry
                .checkouts
                .iter()
                .any(|checkout| checkout.project == "app")
        );
        assert!(
            fs::read_to_string(s.source.join(".env")).is_ok(),
            "the source is untouched"
        );

        undo(&s.root, &s.state, "workbench", "a").expect("undo");
        assert!(!s.root.join("imported").exists());
        assert!(ideas::list(&s.root).expect("ideas").is_empty());
    }

    #[test]
    fn importing_again_shows_only_what_changed_and_a_change_on_both_sides_is_a_conflict() {
        let s = setup("again");
        let first = plan(&s.root, &s.source, "workbench", &s.state).expect("plan");
        apply(&s.root, &s.registry, &s.state, &first, "a").expect("apply");
        let copy = s
            .root
            .join("imported/workbench/docs/decisions/0001/DECISION.md");
        let edited = fs::read_to_string(&copy).expect("copy") + "Workspace note.\n";
        fs::write(&copy, edited).expect("edit copy");
        put(
            &s.source.join("docs/decisions/0001/DECISION.md"),
            "# Principles\n\nObserve first, then act.\n",
        );

        let again = plan(&s.root, &s.source, "workbench", &s.state).expect("plan again");
        let files: Vec<&Item> = again
            .items
            .iter()
            .filter(|item| item.class == "as-is")
            .collect();
        assert_eq!(files.len(), 1, "{:#?}", again.items);
        assert!(
            files[0].conflict && files[0].action == "both",
            "{:#?}",
            files[0]
        );

        let mut merge = again.clone();
        for item in &mut merge.items {
            if item.conflict {
                item.action = "merge".to_owned();
            }
        }
        apply(&s.root, &s.registry, &s.state, &merge, "a").expect("merge");
        let merged = fs::read_to_string(&copy).expect("merged");
        assert!(
            merged.contains("<<<<<<< workspace") && merged.contains(">>>>>>> imported"),
            "{merged}"
        );
        let scan = space::check(&s.root).expect("check");
        assert!(
            scan.problems
                .iter()
                .any(|problem| problem.path.ends_with("DECISION.md")),
            "an unresolved merge is reported: {:?}",
            scan.problems
        );
    }

    #[test]
    fn an_edited_plan_cannot_escape_the_workspace_or_copy_a_secret() {
        let s = setup("edited");
        let mut escape = plan(&s.root, &s.source, "workbench", &s.state).expect("plan");
        for item in &mut escape.items {
            if item.source == "AGENTS.md" {
                item.destination = Some("../outside.md".to_owned());
            }
        }
        assert!(apply(&s.root, &s.registry, &s.state, &escape, "a").is_err());
        let mut secret = plan(&s.root, &s.source, "workbench", &s.state).expect("plan");
        for item in &mut secret.items {
            if item.source == ".env" {
                item.action = "add".to_owned();
                item.destination = Some("imported/workbench/env.md".to_owned());
            }
        }
        assert!(apply(&s.root, &s.registry, &s.state, &secret, "a").is_err());
        assert!(!s.root.join("imported").exists(), "nothing written");
    }
}
