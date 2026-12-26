//! The Igris workspace: creating it from a starting layout, scanning its
//! typed files wherever they are, checking them, and writing the catalog
//! that lets a machine know what exists without reading everything.

use crate::domain::registry::Project;
use crate::domain::skill;
use crate::domain::space::{
    self, CATALOG, Entry, FileType, MARKER, Problem, ProjectFile, Read, SCHEMA, WorkspaceKind,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Largest typed TOML file read; Markdown files are read up to this size
/// for their front matter only.
const FILE_LIMIT: u64 = 256 * 1024;

/// What a scan found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Scan {
    pub kind: Option<WorkspaceKind>,
    pub owner: Option<String>,
    pub entries: Vec<Entry>,
    pub problems: Vec<Problem>,
}

/// The catalog file: the valid typed files, sorted, without timestamps so
/// it changes only when the workspace does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    pub kind: WorkspaceKind,
    pub owner: String,
    pub entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Marker {
    kind: WorkspaceKind,
    owner: String,
}

/// Reads every typed file under `root`, wherever it is. Folders named
/// `.git`, and symbolic links, are skipped.
pub fn scan(root: &Path) -> Result<Scan, String> {
    let marker_path = root.join(MARKER);
    if !marker_path.is_file() {
        return Err(format!(
            "{} is not an Igris workspace: no {MARKER}; create one with `igris space init`",
            root.display()
        ));
    }
    let mut scan = Scan::default();
    let walker = ignore::WalkBuilder::new(root)
        .follow_links(false)
        .hidden(false)
        .git_ignore(true)
        .git_exclude(false)
        .git_global(false)
        .require_git(false)
        .sort_by_file_path(|a, b| a.cmp(b))
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    for item in walker {
        let Ok(item) = item else { continue };
        if item.path_is_symlink() && item.file_name() == skill::SKILL_FILE {
            if let Ok(relative) = item.path().strip_prefix(root) {
                scan.problems.push(Problem {
                    path: relative.to_string_lossy().replace('\\', "/"),
                    line: None,
                    message: format!(
                        "{} is a link: Igris never follows links; put the file itself here",
                        skill::SKILL_FILE
                    ),
                });
            }
            continue;
        }
        if !item.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let path = item.path();
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        if relative == CATALOG {
            continue;
        }
        let markdown = relative.ends_with(".md");
        if !markdown && !relative.ends_with(".toml") {
            continue;
        }
        let size = item.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        if !markdown && size > FILE_LIMIT {
            scan.problems.push(Problem {
                path: relative,
                line: None,
                message: format!("larger than {} KB", FILE_LIMIT / 1024),
            });
            continue;
        }
        let name = relative.rsplit('/').next().unwrap_or_default();
        if name == skill::SKILL_SETTINGS {
            let beside = path.with_file_name(skill::SKILL_FILE);
            if !fs::symlink_metadata(&beside).is_ok_and(|metadata| metadata.is_file()) {
                scan.problems.push(Problem {
                    path: relative,
                    line: None,
                    message: format!(
                        "{} without a {} beside it",
                        skill::SKILL_SETTINGS,
                        skill::SKILL_FILE
                    ),
                });
            }
            continue;
        }
        let Some(text) = read_prefix(path) else {
            continue;
        };
        if name == skill::SKILL_FILE {
            let folder = path.parent().unwrap_or(root);
            if let Some(link) = link_inside(folder) {
                scan.problems.push(Problem {
                    path: relative,
                    line: None,
                    message: format!(
                        "a link inside the skill ({link}): Igris never follows or copies links"
                    ),
                });
                continue;
            }
            let settings_path = folder.join(skill::SKILL_SETTINGS);
            let settings = match fs::symlink_metadata(&settings_path) {
                Err(_) => None,
                Ok(metadata) => match metadata
                    .is_file()
                    .then(|| read_prefix(&settings_path))
                    .flatten()
                {
                    Some(text) => Some(text),
                    None => {
                        scan.problems.push(Problem {
                            path: relative,
                            line: None,
                            message: format!(
                                "{} beside it cannot be read (a folder, a link, or unreadable)",
                                skill::SKILL_SETTINGS
                            ),
                        });
                        continue;
                    }
                },
            };
            match space::read_skill(&relative, &text, settings.as_deref()) {
                Read::Untyped => {}
                Read::Typed(entry) => scan.entries.push(entry),
                Read::Invalid(problem) => scan.problems.push(problem),
            }
            continue;
        }
        match space::read(&relative, &text) {
            Read::Untyped => {}
            Read::Typed(entry) => scan.entries.push(entry),
            Read::Invalid(problem) => scan.problems.push(problem),
        }
    }
    let marker: Option<Marker> = fs::read_to_string(&marker_path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok());
    match marker {
        Some(marker)
            if scan
                .entries
                .iter()
                .any(|entry| entry.file_type == FileType::Workspace && entry.path == MARKER) =>
        {
            scan.kind = Some(marker.kind);
            scan.owner = Some(marker.owner);
        }
        _ if !scan.problems.iter().any(|problem| problem.path == MARKER) => {
            scan.problems.push(Problem {
                path: MARKER.to_owned(),
                line: None,
                message: "the workspace marker must be a `workspace` file".to_owned(),
            });
        }
        _ => {}
    }
    cross_check(&mut scan);
    Ok(scan)
}

/// The first symbolic link under `folder`, relative to it, with `/`;
/// `.git` folders are skipped.
pub fn link_inside(folder: &Path) -> Option<String> {
    let walker = ignore::WalkBuilder::new(folder)
        .follow_links(false)
        .standard_filters(false)
        .sort_by_file_path(|a, b| a.cmp(b))
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    for item in walker.flatten() {
        if item.path_is_symlink() {
            let relative = item.path().strip_prefix(folder).ok()?;
            return Some(relative.to_string_lossy().replace('\\', "/"));
        }
    }
    None
}

fn read_prefix(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(FILE_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Problems that need more than one file: a repeated id, a scope or a
/// project naming something that does not exist, a second marker.
fn cross_check(scan: &mut Scan) {
    let mut seen: BTreeMap<(FileType, String), String> = BTreeMap::new();
    let mut keep = Vec::new();
    for entry in std::mem::take(&mut scan.entries) {
        if entry.file_type == FileType::Workspace && entry.path != MARKER {
            scan.problems.push(Problem {
                path: entry.path,
                line: None,
                message: format!("only the root {MARKER} may be a workspace file"),
            });
            continue;
        }
        if let Some(id) = &entry.id {
            if let Some(first) = seen.get(&(entry.file_type, id.clone())) {
                scan.problems.push(Problem {
                    path: entry.path.clone(),
                    line: None,
                    message: format!(
                        "{} `{id}` is already defined in {first}",
                        entry.file_type.name()
                    ),
                });
                continue;
            }
            seen.insert((entry.file_type, id.clone()), entry.path.clone());
        }
        keep.push(entry);
    }
    let known: HashSet<(FileType, &str)> = keep
        .iter()
        .filter_map(|entry| Some((entry.file_type, entry.id.as_deref()?)))
        .collect();
    let mut problems = Vec::new();
    for entry in &keep {
        if let Some((file_type, id)) = entry.scope.as_ref().and_then(|scope| scope.target())
            && !known.contains(&(file_type, id))
        {
            problems.push(Problem {
                path: entry.path.clone(),
                line: None,
                message: format!(
                    "scope names {} `{id}`, which no file defines",
                    file_type.name()
                ),
            });
        }
    }
    scan.problems.extend(problems);
    scan.entries = keep;
}

/// Scans `root` and writes its catalog; the scan, problems included.
pub fn check(root: &Path) -> Result<Scan, String> {
    let scan = scan(root)?;
    if let (Some(kind), Some(owner)) = (scan.kind, &scan.owner) {
        let mut entries = scan.entries.clone();
        // On a machine that holds only part of the workspace, files left on
        // the remote keep the entries the catalog already had.
        let lazy = crate::application::space_sync::lazy_paths(root);
        if !lazy.is_empty() {
            let known: Vec<Entry> = self::entries(root).unwrap_or_default();
            for entry in known {
                if lazy.contains(&entry.path) && !entries.iter().any(|kept| kept.path == entry.path)
                {
                    entries.push(entry);
                }
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let catalog = Catalog {
            schema: SCHEMA,
            kind,
            owner: owner.clone(),
            entries,
        };
        let text = serde_json::to_string_pretty(&catalog).map_err(|error| error.to_string())?;
        let path = root.join(CATALOG);
        if fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            fs::write(&path, text)
                .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        }
    }
    Ok(scan)
}

/// The catalog of `root`, or a fresh scan's entries when it is missing or
/// unreadable.
pub fn entries(root: &Path) -> Result<Vec<Entry>, String> {
    if let Ok(text) = fs::read_to_string(root.join(CATALOG))
        && let Ok(catalog) = serde_json::from_str::<Catalog>(&text)
    {
        return Ok(catalog.entries);
    }
    Ok(scan(root)?.entries)
}

/// The workspace's projects that have a checkout on this machine, as the
/// registry describes projects. `checkouts` maps project ids to paths.
pub fn projects(root: &Path, checkouts: &BTreeMap<String, String>) -> Result<Vec<Project>, String> {
    let mut projects = Vec::new();
    for entry in entries(root)? {
        if entry.file_type != FileType::Project {
            continue;
        }
        let Some(path) = entry.id.as_ref().and_then(|id| checkouts.get(id)) else {
            continue;
        };
        let file = root.join(&entry.path);
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let Ok(project) = toml::from_str::<ProjectFile>(&text) else {
            continue;
        };
        projects.push(Project {
            id: project.id.clone(),
            organization: project.owner().to_owned(),
            remote: project.remote.clone(),
            revision: project.branch.clone(),
            path: path.clone(),
            active: true,
        });
    }
    Ok(projects)
}

/// The starting text of rules files: a file whose body holds nothing else
/// is still to be filled.
const PERSONAL_HINT: &str = "Write here how you want agents to work with you, in every context: language, tone, how much to ask before acting, what never to do.";
const CONTEXT_HINT: &str = "Rules that apply only to your personal projects.";
const ORGANIZATION_HINT: &str = "Write here how agents must work on this organization's projects.";
const RULES_FOOTER: &str = "A project's own rules (its AGENTS.md, CLAUDE.md, .igris/) always come first: these add to them, they never replace them.";
const STARTING_TEXT: &[&str] = &[PERSONAL_HINT, CONTEXT_HINT, ORGANIZATION_HINT, RULES_FOOTER];

/// What a harness needs to help the user shape the workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Overview {
    pub kind: Option<WorkspaceKind>,
    pub owner: Option<String>,
    /// Typed files by type, those left on the remote included.
    pub counts: BTreeMap<FileType, usize>,
    /// Rules and documents that still hold only their starting text.
    pub unfilled: Vec<String>,
    /// What is missing, one sentence each.
    pub gaps: Vec<String>,
    pub problems: usize,
    /// Files that stay on the remote.
    pub lazy: usize,
}

/// Says what `root` holds, what is still empty, and what is missing.
pub fn overview(root: &Path) -> Result<Overview, String> {
    let scan = scan(root)?;
    // What is here, then what the catalog knows that stays on the remote.
    let mut listed = scan.entries.clone();
    for entry in entries(root).unwrap_or_default() {
        if !listed.iter().any(|known| known.path == entry.path) {
            listed.push(entry);
        }
    }
    let mut overview = Overview {
        kind: scan.kind,
        owner: scan.owner.clone(),
        problems: scan.problems.len(),
        lazy: crate::application::space_sync::lazy_paths(root).len(),
        ..Overview::default()
    };
    for entry in &listed {
        *overview.counts.entry(entry.file_type).or_default() += 1;
    }
    let mut owners_with_projects = HashSet::new();
    for entry in &scan.entries {
        match entry.file_type {
            FileType::Rules | FileType::Document => {
                let text = read_limited(&root.join(&entry.path)).unwrap_or_default();
                if starting_only(space::body(&text)) {
                    overview.unfilled.push(entry.path.clone());
                }
            }
            FileType::Project => {
                if let Ok(text) = fs::read_to_string(root.join(&entry.path))
                    && let Ok(project) = toml::from_str::<ProjectFile>(&text)
                {
                    owners_with_projects.insert(project.owner().to_owned());
                }
            }
            _ => {}
        }
    }
    for entry in &listed {
        let (noun, scope) = match entry.file_type {
            FileType::Context => ("context", "context"),
            FileType::Organization => ("organization", "organization"),
            _ => continue,
        };
        let Some(id) = &entry.id else { continue };
        let scoped = format!("{scope}:{id}");
        let has_rules = listed.iter().any(|other| {
            other.file_type == FileType::Rules
                && other
                    .scope
                    .as_ref()
                    .map(|scope| String::from(scope.clone()))
                    .as_deref()
                    == Some(scoped.as_str())
        });
        let mut missing = Vec::new();
        if !has_rules {
            missing.push("no rules");
        }
        if !owners_with_projects.contains(id) {
            missing.push("no project");
        }
        if !missing.is_empty() {
            overview.gaps.push(format!(
                "{noun} `{id}` ({}): {}",
                entry.path,
                missing.join(", ")
            ));
        }
    }
    overview.unfilled.sort();
    Ok(overview)
}

/// Whether a body holds only headings and starting text.
fn starting_only(body: &str) -> bool {
    body.lines()
        .map(str::trim)
        .all(|line| line.is_empty() || line.starts_with('#') || STARTING_TEXT.contains(&line))
}

/// Reads at most `FILE_LIMIT` bytes of a file.
fn read_limited(path: &Path) -> Option<String> {
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(FILE_LIMIT)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// Creates a workspace at `root` from the starting layout of `kind`;
/// returns the files written. `root` must be missing or empty.
pub fn init(root: &Path, kind: WorkspaceKind, owner: &str) -> Result<Vec<PathBuf>, String> {
    let owner = owner.trim();
    if owner.is_empty() || owner.contains(['"', '\n', '\\']) {
        return Err("give the owner's name, without quotes or line breaks".to_owned());
    }
    if root.exists()
        && fs::read_dir(root)
            .map_err(|error| format!("cannot read {}: {error}", root.display()))?
            .next()
            .is_some()
    {
        return Err(format!(
            "{} is not empty: a workspace starts in a new or empty folder",
            root.display()
        ));
    }
    let files = match kind {
        WorkspaceKind::Personal => personal_layout(owner),
        WorkspaceKind::Organization => organization_layout(owner),
    };
    let mut written = Vec::new();
    for (path, text) in files {
        let path = root.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        fs::write(&path, text)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        written.push(path);
    }
    check(root)?;
    Ok(written)
}

/// A plain id from a display name: lowercase letters, digits, `-`.
pub fn slug(name: &str) -> String {
    let mut slug = String::new();
    for character in name.trim().chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-').to_owned();
    if slug.is_empty() {
        "owner".to_owned()
    } else {
        slug
    }
}

fn marker(kind: &str, owner: &str) -> String {
    format!(
        "# The root of an Igris workspace. Igris finds every typed file below it,\n# wherever you put it: move folders as you like.\ntype = \"workspace\"\nschema = {SCHEMA}\nkind = \"{kind}\"\nowner = \"{owner}\"\n"
    )
}

pub(crate) fn rules(scope: &str, title: &str, hint: &str) -> String {
    format!(
        "---\ntype: rules\nschema: {SCHEMA}\nscope: {scope}\n---\n\n# {title}\n\n{hint}\n\n{RULES_FOOTER}\n"
    )
}

fn personal_layout(owner: &str) -> Vec<(&'static str, String)> {
    vec![
        (MARKER, marker("personal", owner)),
        (
            "README.md",
            format!(
                "# {owner}'s Igris workspace\n\nEverything you shape with Igris lives here and follows you to every machine that points to this workspace.\n\n- `me/`: who you are (profile.toml), your rules for every agent (AGENTS.md), your references and notes.\n- `contexts/<context>/`: the ways you group your work (a company you work for, a client, a side project), each with its rules, documents, and projects.\n- `organizations/`: organizations you work with, and where their Igris node is.\n- `kits/`, `assets/`: scripts and files you share with your machines.\n\nEvery file Igris reads says what it is in its first lines (`type = ...`), so you can move folders freely. Check your changes with `igris space check`, or ask any harness: \"help me fill my Igris workspace\".\n"
            ),
        ),
        (
            "me/profile.toml",
            format!(
                "type = \"profile\"\nschema = {SCHEMA}\nname = \"{owner}\"\n# languages = [\"fr\", \"en\"]   # languages you work in\n"
            ),
        ),
        (
            "me/AGENTS.md",
            rules(
                "all",
                "My rules for every agent",
                PERSONAL_HINT,
            ),
        ),
        (
            "contexts/personal/context.toml",
            format!(
                "type = \"context\"\nschema = {SCHEMA}\nid = \"personal\"\nkind = \"personal\"\nname = \"Personal\"\n# Add a folder per context: contexts/<id>/context.toml with kind = employer, client, community, or other.\n"
            ),
        ),
        (
            "contexts/personal/AGENTS.md",
            rules(
                "context:personal",
                "Rules for personal work",
                CONTEXT_HINT,
            ),
        ),
        (
            "contexts/personal/projects/README.md",
            "# Projects\n\nOne file per project: `<id>.toml` with `type = \"project\"`, `schema = 1`, `id`, `remote`, `context = \"personal\"`, and optionally `branch` and `assets`.\n".to_owned(),
        ),
        (
            "organizations/README.md",
            "# Organizations\n\nOne file per organization you work with: `<id>.toml` with `type = \"organization\"`, `schema = 1`, `id`, `name`, and its node when it runs one.\n".to_owned(),
        ),
        (
            "kits/README.md",
            "# Kits\n\nScripts with everything they need, callable by any harness (coming with spec 0009).\n".to_owned(),
        ),
        (
            "assets/README.md",
            "# Assets\n\nSmall files shared as they are. Larger files and secrets go in as references: never put a secret value here.\n".to_owned(),
        ),
    ]
}

fn organization_layout(owner: &str) -> Vec<(&'static str, String)> {
    let id = slug(owner);
    vec![
        (MARKER, marker("organization", owner)),
        (
            "README.md",
            format!(
                "# {owner} Igris workspace\n\nThe rules, policies, context documents, projects, and shares of {owner}.\n\n- `organization.toml`: identity and node.\n- `AGENTS.md`, `policies/`: rules for everyone working on the organization's projects.\n- `documents/`: context material, each with an audience.\n- `projects/`: one file per project.\n- `shares/`: what the organization's node serves, and to whom.\n\nCheck changes with `igris space check`.\n"
            ),
        ),
        (
            "organization.toml",
            format!(
                "type = \"organization\"\nschema = {SCHEMA}\nid = \"{id}\"\nname = \"{owner}\"\n# [node]   # where the organization's Igris node serves its shares\n# id = \"{id}-hq\"\n# address = \"igris.example.com:7443\"\n"
            ),
        ),
        (
            "AGENTS.md",
            rules(
                &format!("organization:{id}"),
                &format!("Rules for {owner}'s projects"),
                ORGANIZATION_HINT,
            ),
        ),
        (
            "documents/README.md",
            "# Documents\n\nContext material: Markdown files starting with front matter (`type: document`, `schema: 1`, `scope`, `audience`).\n".to_owned(),
        ),
        (
            "projects/README.md",
            format!(
                "# Projects\n\nOne file per project: `<id>.toml` with `type = \"project\"`, `schema = 1`, `id`, `remote`, `organization = \"{id}\"`.\n"
            ),
        ),
        (
            "shares/README.md",
            "# Shares\n\nWhat the organization's node serves: `<id>.toml` with `type = \"share\"`, `schema = 1`, `id`, `audience`, and its content.\n".to_owned(),
        ),
        (
            "policies/README.md",
            "# Policies\n\nIgris deny and ask policies for the organization's projects.\n".to_owned(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::space::Scope;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("igris-space-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Scratch(dir)
    }

    fn types(scan: &Scan) -> Vec<(FileType, String)> {
        scan.entries
            .iter()
            .map(|entry| (entry.file_type, entry.path.clone()))
            .collect()
    }

    fn skill(root: &Path, folder: &str, name: &str, settings: Option<&str>) {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).expect("skill folder");
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: >-\n  Fills PDF\n  forms.\n---\n# Body\n"),
        )
        .expect("SKILL.md");
        if let Some(settings) = settings {
            fs::write(dir.join("skill.toml"), settings).expect("skill.toml");
        }
    }

    #[test]
    fn a_skill_folder_is_cataloged_with_its_scope() {
        let scratch = scratch("skill");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        skill(
            &root,
            "skills/pdf",
            "pdf",
            Some("type = \"skill\"\nschema = 1\nscope = \"context:personal\"\n"),
        );
        skill(&root, "tools/notes", "notes", None);
        let scan = check(&root).expect("check");
        assert_eq!(scan.problems, [], "skills are valid");
        let pdf = scan
            .entries
            .iter()
            .find(|entry| entry.id.as_deref() == Some("pdf"))
            .expect("pdf listed");
        assert_eq!(pdf.file_type, FileType::Skill);
        assert_eq!(
            pdf.scope,
            Some(Scope::parse("context:personal").expect("scope"))
        );
        assert_eq!(pdf.path, "skills/pdf/SKILL.md");
        let notes = scan
            .entries
            .iter()
            .find(|entry| entry.id.as_deref() == Some("notes"))
            .expect("notes listed");
        assert_eq!(notes.scope, Some(Scope::All));
        let catalog = fs::read_to_string(root.join(CATALOG)).expect("catalog");
        assert!(catalog.contains("\"skill\"") && catalog.contains("skills/pdf/SKILL.md"));
    }

    #[test]
    fn invalid_skills_are_reported_with_their_path() {
        let scratch = scratch("bad-skills");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        skill(&root, "tools/Pdf", "Pdf", None);
        skill(&root, "a", "b", None);
        skill(&root, "x/one", "one", None);
        skill(&root, "y/one", "one", None);
        fs::create_dir_all(root.join("orphan")).expect("orphan");
        fs::write(
            root.join("orphan/skill.toml"),
            "type = \"skill\"\nschema = 1\n",
        )
        .expect("orphan");
        skill(
            &root,
            "s/scoped",
            "scoped",
            Some("type = \"skill\"\nschema = 1\nscope = \"context:nope\"\n"),
        );
        skill(
            &root,
            "s/named",
            "named",
            Some("type = \"skill\"\nschema = 1\ncommand = \"Not A Name\"\n"),
        );
        let scan = check(&root).expect("check");
        let problem = |path: &str, text: &str| {
            scan.problems
                .iter()
                .any(|problem| problem.path == path && problem.message.contains(text))
        };
        assert!(
            problem("tools/Pdf/SKILL.md", "lowercase"),
            "{:?}",
            scan.problems
        );
        assert!(problem("a/SKILL.md", "folder"), "{:?}", scan.problems);
        assert!(
            problem("y/one/SKILL.md", "skill `one` is already defined"),
            "{:?}",
            scan.problems
        );
        assert!(
            problem("orphan/skill.toml", "skill.toml without a SKILL.md"),
            "{:?}",
            scan.problems
        );
        assert!(
            problem("s/scoped/SKILL.md", "scope names context `nope`"),
            "{:?}",
            scan.problems
        );
        assert!(
            problem("s/named/SKILL.md", "`command` must be"),
            "{:?}",
            scan.problems
        );
    }

    #[test]
    fn a_linked_skill_file_or_unreadable_settings_are_reported() {
        let scratch = scratch("skill-file-link");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        skill(&root, "skills/pdf", "pdf", None);
        fs::create_dir_all(root.join("skills/pdf/skill.toml")).expect("a folder named skill.toml");
        let outside = scratch.0.join("SKILL.md");
        fs::write(&outside, "---\nname: other\ndescription: d\n---\n").expect("outside");
        fs::create_dir_all(root.join("skills/other")).expect("other");
        #[cfg(unix)]
        let linked =
            std::os::unix::fs::symlink(&outside, root.join("skills/other/SKILL.md")).is_ok();
        #[cfg(windows)]
        let linked =
            std::os::windows::fs::symlink_file(&outside, root.join("skills/other/SKILL.md"))
                .is_ok();
        let scan = check(&root).expect("check");
        assert!(
            scan.problems
                .iter()
                .any(|problem| problem.path == "skills/pdf/SKILL.md"
                    && problem.message.contains("skill.toml")),
            "{:?}",
            scan.problems
        );
        if linked {
            assert!(
                scan.problems
                    .iter()
                    .any(|problem| problem.path == "skills/other/SKILL.md"
                        && problem.message.contains("link")),
                "{:?}",
                scan.problems
            );
        }
    }

    #[test]
    fn a_link_inside_a_skill_makes_it_invalid() {
        let scratch = scratch("skill-link");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        skill(&root, "skills/pdf", "pdf", None);
        fs::create_dir_all(root.join("skills/pdf/scripts")).expect("scripts");
        let target = scratch.0.join("outside.sh");
        fs::write(&target, "echo hi").expect("target");
        #[cfg(unix)]
        let linked =
            std::os::unix::fs::symlink(&target, root.join("skills/pdf/scripts/run.sh")).is_ok();
        #[cfg(windows)]
        let linked =
            std::os::windows::fs::symlink_file(&target, root.join("skills/pdf/scripts/run.sh"))
                .is_ok();
        if !linked {
            return; // this machine cannot create links
        }
        let scan = check(&root).expect("check");
        assert!(
            scan.problems
                .iter()
                .any(|problem| problem.path == "skills/pdf/SKILL.md"
                    && problem.message.contains("link")),
            "{:?}",
            scan.problems
        );
        assert!(
            !scan
                .entries
                .iter()
                .any(|entry| entry.file_type == FileType::Skill)
        );
    }

    #[test]
    fn a_new_personal_workspace_is_valid_and_catalogued() {
        let scratch = scratch("personal");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni Lite").expect("init");
        let scan = check(&root).expect("check");
        assert_eq!(scan.problems, [], "the starting layout has problems");
        assert_eq!(scan.kind, Some(WorkspaceKind::Personal));
        assert_eq!(scan.owner.as_deref(), Some("Doni Lite"));
        let found = types(&scan);
        for expected in [
            (FileType::Workspace, "igris.toml"),
            (FileType::Profile, "me/profile.toml"),
            (FileType::Rules, "me/AGENTS.md"),
            (FileType::Context, "contexts/personal/context.toml"),
            (FileType::Rules, "contexts/personal/AGENTS.md"),
        ] {
            assert!(
                found.contains(&(expected.0, expected.1.to_owned())),
                "missing {expected:?} in {found:?}"
            );
        }
        let catalog: Catalog =
            serde_json::from_str(&fs::read_to_string(root.join(CATALOG)).expect("catalog"))
                .expect("json");
        assert_eq!(catalog.entries, scan.entries);
        assert!(
            init(&root, WorkspaceKind::Personal, "Again").is_err(),
            "init over a workspace"
        );
    }

    #[test]
    fn a_new_organization_workspace_is_valid() {
        let scratch = scratch("organization");
        let root = scratch.0.join("acme");
        init(&root, WorkspaceKind::Organization, "Acme Corp").expect("init");
        let scan = check(&root).expect("check");
        assert_eq!(scan.problems, []);
        assert!(
            scan.entries
                .iter()
                .any(|entry| entry.file_type == FileType::Organization
                    && entry.id.as_deref() == Some("acme-corp"))
        );
        assert!(
            !root.join("me").exists(),
            "an organization has no personal corner"
        );
    }

    #[test]
    fn folders_move_freely_and_an_invalid_file_is_reported_alone() {
        let scratch = scratch("move");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        fs::create_dir_all(root.join("work")).expect("dir");
        fs::rename(root.join("contexts/personal"), root.join("work/personal")).expect("move");
        fs::write(
            root.join("work/personal/projects/app.toml"),
            "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"https://x/app.git\"\ncontext = \"personal\"\n",
        )
        .expect("project");
        fs::write(
            root.join("me/broken.toml"),
            "type = \"profile\"\nschema = 1\nname = \n",
        )
        .expect("broken");
        let scan = check(&root).expect("check");
        let found = types(&scan);
        assert!(found.contains(&(FileType::Context, "work/personal/context.toml".to_owned())));
        assert!(found.contains(&(
            FileType::Project,
            "work/personal/projects/app.toml".to_owned()
        )));
        assert_eq!(scan.problems.len(), 1, "{:?}", scan.problems);
        assert_eq!(scan.problems[0].path, "me/broken.toml");
        assert_eq!(scan.problems[0].line, Some(3));
    }

    #[test]
    fn repeated_ids_and_unknown_scopes_are_problems() {
        let scratch = scratch("cross");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        fs::write(
            root.join("me/again.toml"),
            "type = \"context\"\nschema = 1\nid = \"personal\"\n",
        )
        .expect("again");
        fs::write(
            root.join("me/gurren.md"),
            "---\ntype: rules\nschema: 1\nscope: context:gurren\n---\n",
        )
        .expect("rules");
        let scan = check(&root).expect("check");
        let messages: Vec<&str> = scan.problems.iter().map(|p| p.message.as_str()).collect();
        assert!(
            messages.iter().any(|m| m.contains("already defined")),
            "{messages:?}"
        );
        assert!(
            messages.iter().any(|m| m.contains("context `gurren`")),
            "{messages:?}"
        );
        assert!(
            !scan
                .entries
                .iter()
                .any(|entry| entry.path == "me/again.toml")
        );
    }

    #[test]
    fn projects_with_a_checkout_here_become_registry_projects() {
        let scratch = scratch("projects");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        for id in ["app", "elsewhere"] {
            fs::write(
                root.join(format!("contexts/personal/projects/{id}.toml")),
                format!("type = \"project\"\nschema = 1\nid = \"{id}\"\nremote = \"https://x/{id}.git\"\ncontext = \"personal\"\nbranch = \"dev\"\n"),
            )
            .expect("project");
        }
        check(&root).expect("check");
        let checkouts = BTreeMap::from([("app".to_owned(), "C:/Projects/app".to_owned())]);
        let projects = projects(&root, &checkouts).expect("projects");
        assert_eq!(
            projects.len(),
            1,
            "a project without a checkout here was listed"
        );
        assert_eq!(projects[0].id, "app");
        assert_eq!(projects[0].organization, "personal");
        assert_eq!(projects[0].revision, "dev");
        assert_eq!(projects[0].path, "C:/Projects/app");
    }

    #[test]
    fn the_overview_says_what_is_filled_and_what_is_still_empty() {
        let scratch = scratch("overview");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        let fresh = overview(&root).expect("overview");
        assert_eq!(fresh.kind, Some(WorkspaceKind::Personal));
        assert_eq!(
            fresh.unfilled,
            ["contexts/personal/AGENTS.md", "me/AGENTS.md"],
            "starting rules count as empty"
        );
        assert!(
            fresh
                .gaps
                .iter()
                .any(|gap| gap.contains("context `personal`") && gap.contains("no project")),
            "{:?}",
            fresh.gaps
        );
        assert_eq!(fresh.counts[&FileType::Rules], 2);

        fs::write(
            root.join("me/AGENTS.md"),
            "---\ntype: rules\nschema: 1\nscope: all\n---\n\n# My rules for every agent\n\nAnswer in French.\n",
        )
        .expect("fill");
        fs::create_dir_all(root.join("contexts/gurren")).expect("context");
        fs::write(
            root.join("contexts/gurren/context.toml"),
            "type = \"context\"\nschema = 1\nid = \"gurren\"\n",
        )
        .expect("context");
        let filled = overview(&root).expect("overview");
        assert_eq!(filled.unfilled, ["contexts/personal/AGENTS.md"]);
        assert!(
            filled
                .gaps
                .iter()
                .any(|gap| gap.contains("context `gurren`") && gap.contains("no rules")),
            "{:?}",
            filled.gaps
        );
    }

    #[test]
    fn every_type_has_one_schema_line() {
        for name in [
            "workspace",
            "profile",
            "context",
            "organization",
            "project",
            "rules",
            "policy",
            "document",
            "reference",
            "recipe",
            "share",
            "kit",
            "idea",
            "secret",
        ] {
            let file_type = FileType::parse(name).expect("type");
            assert_eq!(
                crate::domain::space::SCHEMAS
                    .iter()
                    .filter(|schema| schema.file_type == file_type)
                    .count(),
                1,
                "{name}"
            );
        }
    }

    #[test]
    fn names_become_plain_ids() {
        assert_eq!(slug("Acme Corp."), "acme-corp");
        assert_eq!(slug("  Ünï  "), "n");
        assert_eq!(slug("!!!"), "owner");
    }

    #[test]
    fn a_secret_scoped_to_an_unknown_context_is_a_problem() {
        let scratch = scratch("secret-scope");
        let root = scratch.0.join("space");
        init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        fs::create_dir_all(root.join("contexts/gurren/secrets")).expect("dir");
        fs::write(
            root.join("contexts/gurren/secrets/coolify.toml"),
            "type = \"secret\"\nschema = 1\nid = \"acme.coolify\"\nscope = \"context:gurren\"\nenv = \"COOLIFY_TOKEN\"\ndescription = \"Coolify API token\"\n",
        )
        .expect("secret");
        let scan = check(&root).expect("check");
        let messages: Vec<&str> = scan.problems.iter().map(|p| p.message.as_str()).collect();
        assert!(
            messages
                .iter()
                .any(|m| m.contains("context `gurren`") && m.contains("no file defines")),
            "{messages:?}"
        );
        // The entry is reported as a problem like any other scoped type.
        assert!(
            scan.entries
                .iter()
                .any(|entry| entry.path.ends_with("coolify.toml")),
            "the file is still typed; only its scope is reported: {:?}",
            scan.entries
        );
    }
}
