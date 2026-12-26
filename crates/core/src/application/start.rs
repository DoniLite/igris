//! The workspace's first run (spec 0008 W4): contexts and organizations,
//! and project discovery. Igris finds the Git checkouts under the folders
//! the person names, recognizes the workspace's projects by their remote,
//! proposes the others with a guessed context, and records this machine's
//! checkouts. A second machine joins with the remote alone and finds its
//! checkouts the same way.

use crate::adapters::{git, registry_file};
use crate::application::space;
use crate::domain::registry::Checkout;
use crate::domain::space::{FileType, ProjectFile, SCHEMA, WorkspaceKind};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// Folders Igris never searches for checkouts: dependencies and builds.
const SKIPPED: &[&str] = &["node_modules", "target", "vendor", "dist", "build"];

/// The context kinds a context file accepts.
pub const CONTEXT_KINDS: &[&str] = &["employer", "client", "personal", "community", "other"];

/// A Git checkout found on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Absolute, with `/`.
    pub path: String,
    /// Its `origin` remote, when it has one.
    pub remote: Option<String>,
    /// A linked Git worktree (`.git` is a file), not a main checkout.
    pub worktree: bool,
}

/// What the first run proposes for one checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A workspace project with the same remote: record this checkout.
    Join { project: String },
    /// A new workspace project, under `owner` (a context or an
    /// organization); `guessed` when nothing pointed to that owner.
    Create {
        project: String,
        owner: String,
        guessed: bool,
    },
    /// Nothing to do, and why.
    Skip(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub path: String,
    pub remote: Option<String>,
    pub action: Action,
}

/// The Git checkouts under `dirs`, at most `depth` folders down, sorted by
/// path. Never follows links, skips hidden and dependency folders, and
/// does not look inside a checkout.
pub fn find_repos(dirs: &[impl AsRef<Path>], depth: usize) -> Vec<Found> {
    let mut found = Vec::new();
    for dir in dirs {
        let dir = dir.as_ref();
        let Ok(dir) = std::path::absolute(dir) else {
            continue;
        };
        walk(&dir, depth, &mut found);
    }
    found.sort_by(|left, right| left.path.cmp(&right.path));
    found.dedup_by(|left, right| left.path == right.path);
    found
}

fn walk(dir: &Path, depth: usize, found: &mut Vec<Found>) {
    let marker = dir.join(".git");
    if marker.exists() {
        found.push(Found {
            path: slashed(dir),
            remote: git::origin(dir),
            worktree: marker.is_file(),
        });
        return;
    }
    if depth == 0 {
        return;
    }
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
        if !kind.is_dir()
            || kind.is_symlink()
            || name.starts_with('.')
            || SKIPPED.contains(&name.as_str())
        {
            continue;
        }
        walk(&child.path(), depth - 1, found);
    }
}

fn slashed(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// One form for every way of writing a remote: `host/owner/repo`,
/// lowercase, without scheme, user, port, or `.git`. Local paths keep
/// their path. `None` for an empty remote.
pub fn remote_key(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url
        .strip_suffix(".git")
        .unwrap_or(url)
        .trim_end_matches('/');
    if url.is_empty() {
        return None;
    }
    let (host, path) = if let Some((_, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit('@').next().unwrap_or(authority);
        let host = host.split(':').next().unwrap_or(host);
        (host.to_owned(), path.to_owned())
    } else if let Some((before, path)) = url.split_once(':')
        && !before.contains('/')
        && before.len() > 1
    {
        let host = before.rsplit('@').next().unwrap_or(before);
        (host.to_owned(), path.trim_start_matches('/').to_owned())
    } else {
        return Some(url.replace('\\', "/").to_lowercase());
    };
    let key = if path.is_empty() {
        host
    } else {
        format!("{host}/{path}")
    };
    Some(key.to_lowercase())
}

struct Known {
    kind: WorkspaceKind,
    contexts: BTreeSet<String>,
    organizations: BTreeSet<String>,
    /// Project ids with their remote key.
    projects: Vec<(String, Option<String>)>,
}

fn known(root: &Path) -> Result<Known, String> {
    let scan = space::scan(root)?;
    let kind = scan
        .kind
        .ok_or("the workspace marker is invalid; run `igris space check`")?;
    let ids = |file_type: FileType| -> BTreeSet<String> {
        scan.entries
            .iter()
            .filter(|entry| entry.file_type == file_type)
            .filter_map(|entry| entry.id.clone())
            .collect()
    };
    let mut projects = Vec::new();
    for entry in scan
        .entries
        .iter()
        .filter(|entry| entry.file_type == FileType::Project)
    {
        let Ok(text) = fs::read_to_string(root.join(&entry.path)) else {
            continue;
        };
        if let Ok(project) = toml::from_str::<ProjectFile>(&text) {
            projects.push((project.id.clone(), remote_key(&project.remote)));
        }
    }
    Ok(Known {
        kind,
        contexts: ids(FileType::Context),
        organizations: ids(FileType::Organization),
        projects,
    })
}

/// What to do with each checkout found: join the workspace project with
/// the same remote, create one under a guessed owner, or skip it.
/// `checkouts` are those this machine already records.
pub fn propose(
    root: &Path,
    found: &[Found],
    checkouts: &[Checkout],
) -> Result<Vec<Proposal>, String> {
    let known = known(root)?;
    let mut taken: BTreeSet<String> = known.projects.iter().map(|(id, _)| id.clone()).collect();
    // Remotes this scan already proposes as new projects.
    let mut proposed: Vec<(String, String)> = Vec::new();
    let mut proposals = Vec::new();
    for checkout in found {
        let key = checkout.remote.as_deref().and_then(remote_key);
        let earlier = key.as_ref().and_then(|key| {
            proposed
                .iter()
                .find(|(remote, _)| remote == key)
                .map(|(_, id)| id.clone())
        });
        let action = if checkouts.iter().any(|recorded| {
            recorded
                .path
                .replace('\\', "/")
                .eq_ignore_ascii_case(&checkout.path)
        }) {
            Action::Skip("already recorded on this machine".to_owned())
        } else if checkout.worktree {
            Action::Skip("a Git worktree: its main checkout is the project".to_owned())
        } else if let Some(id) = earlier {
            Action::Skip(format!("same remote as `{id}`"))
        } else if let Some(key) = key {
            match known
                .projects
                .iter()
                .find(|(_, remote)| remote.as_deref() == Some(key.as_str()))
            {
                Some((id, _)) if checkouts.iter().any(|recorded| &recorded.project == id) => {
                    Action::Skip(format!("`{id}` already has a checkout on this machine"))
                }
                Some((id, _)) => Action::Join {
                    project: id.clone(),
                },
                None => {
                    let (owner, guessed) = guess_owner(&known, &checkout.path, &key);
                    let project = unique_id(&checkout.path, &mut taken);
                    proposed.push((key.clone(), project.clone()));
                    Action::Create {
                        project,
                        owner,
                        guessed,
                    }
                }
            }
        } else {
            Action::Skip("no `origin` remote: another machine could not find it".to_owned())
        };
        proposals.push(Proposal {
            path: checkout.path.clone(),
            remote: checkout.remote.clone(),
            action,
        });
    }
    Ok(proposals)
}

/// The remote's owner, then the parent folders, matched against the
/// workspace's contexts and organizations; else the personal context or
/// the first one, marked as guessed.
fn guess_owner(known: &Known, path: &str, key: &str) -> (String, bool) {
    let all: Vec<&String> = known.contexts.iter().chain(&known.organizations).collect();
    if known.kind == WorkspaceKind::Organization
        && let Some(id) = known.organizations.iter().next()
    {
        return (id.clone(), false);
    }
    let remote_owner = key.split('/').nth(1).map(space::slug);
    let parents = path.rsplit('/').skip(1).take(2).map(space::slug);
    for candidate in remote_owner.into_iter().chain(parents) {
        if let Some(id) = all.iter().find(|id| ***id == candidate) {
            return ((*id).clone(), false);
        }
    }
    let fallback = if known.contexts.contains("personal") {
        "personal".to_owned()
    } else {
        all.first()
            .map(|id| (*id).clone())
            .unwrap_or_else(|| "personal".to_owned())
    };
    (fallback, true)
}

fn unique_id(path: &str, taken: &mut BTreeSet<String>) -> String {
    let base = space::slug(path.rsplit('/').next().unwrap_or(path));
    let mut id = base.clone();
    let mut counter = 2;
    while taken.contains(&id) {
        id = format!("{base}-{counter}");
        counter += 1;
    }
    taken.insert(id.clone());
    id
}

/// What [`apply`] did: its steps, and the workspace files it wrote.
#[derive(Debug, Default)]
pub struct Applied {
    pub steps: Vec<String>,
    /// Relative to the workspace root, with `/`.
    pub files: Vec<String>,
}

/// Writes the project files the proposals create and records this
/// machine's checkouts for those it joins or creates.
pub fn apply(root: &Path, registry_path: &Path, proposals: &[Proposal]) -> Result<Applied, String> {
    let known = known(root)?;
    let mut steps = Vec::new();
    let mut files = Vec::new();
    for proposal in proposals {
        let Action::Create { project, owner, .. } = &proposal.action else {
            continue;
        };
        let remote = proposal
            .remote
            .as_deref()
            .unwrap_or_default()
            .replace(['"', '\\', '\n'], "");
        let branch = git::branch(Path::new(&proposal.path))
            .unwrap_or_else(|| "main".to_owned())
            .replace(['"', '\\', '\n'], "");
        let (relative, link) = if known.kind == WorkspaceKind::Organization {
            (
                format!("projects/{project}.toml"),
                format!("organization = \"{owner}\""),
            )
        } else if known.organizations.contains(owner) && !known.contexts.contains(owner) {
            (
                format!("organizations/{owner}/projects/{project}.toml"),
                format!("organization = \"{owner}\""),
            )
        } else {
            (
                format!("contexts/{owner}/projects/{project}.toml"),
                format!("context = \"{owner}\""),
            )
        };
        let path = root.join(&relative);
        if path.exists() {
            return Err(format!("{relative} already exists"));
        }
        write(
            &path,
            &format!(
                "type = \"project\"\nschema = {SCHEMA}\nid = \"{project}\"\nremote = \"{remote}\"\nbranch = \"{branch}\"\n{link}\n"
            ),
        )?;
        steps.push(format!("write project `{project}` to {relative}"));
        files.push(relative);
    }
    space::check(root)?;
    let joined: Vec<(&str, &str)> = proposals
        .iter()
        .filter_map(|proposal| match &proposal.action {
            Action::Join { project } | Action::Create { project, .. } => {
                Some((project.as_str(), proposal.path.as_str()))
            }
            Action::Skip(_) => None,
        })
        .collect();
    record_checkouts(registry_path, &joined)?;
    for (project, path) in joined {
        steps.push(format!("record checkout of `{project}` at {path}"));
    }
    Ok(Applied { steps, files })
}

/// Adds `[[checkouts]]` entries to the registry, skipping projects it
/// already records.
pub fn record_checkouts(registry_path: &Path, checkouts: &[(&str, &str)]) -> Result<(), String> {
    if checkouts.is_empty() {
        return Ok(());
    }
    registry_file::update(registry_path, |document| {
        let mut tables = match document.remove("checkouts") {
            Some(toml_edit::Item::ArrayOfTables(tables)) => tables,
            _ => toml_edit::ArrayOfTables::new(),
        };
        for (project, path) in checkouts {
            let recorded = tables.iter().any(|table| {
                table.get("project").and_then(|value| value.as_str()) == Some(*project)
            });
            if recorded {
                continue;
            }
            let mut table = toml_edit::Table::new();
            table.insert("project", toml_edit::value(*project));
            table.insert("path", toml_edit::value(*path));
            tables.push(table);
        }
        document.insert("checkouts", toml_edit::Item::ArrayOfTables(tables));
        Ok(())
    })
}

/// Adds a context (a company, a client, a side project) to a personal
/// workspace; returns its id.
pub fn add_context(root: &Path, name: &str, kind: &str) -> Result<String, String> {
    let name = clean_name(name)?;
    if !CONTEXT_KINDS.contains(&kind) {
        return Err(format!(
            "context kind `{kind}`: use {}",
            CONTEXT_KINDS.join(", ")
        ));
    }
    let known = known(root)?;
    if known.kind != WorkspaceKind::Personal {
        return Err("contexts belong to a personal workspace".to_owned());
    }
    let id = space::slug(name);
    if known.contexts.contains(&id) {
        return Err(format!("the context `{id}` already exists"));
    }
    write(
        &root.join(format!("contexts/{id}/context.toml")),
        &format!(
            "type = \"context\"\nschema = {SCHEMA}\nid = \"{id}\"\nkind = \"{kind}\"\nname = \"{name}\"\n"
        ),
    )?;
    write(
        &root.join(format!("contexts/{id}/AGENTS.md")),
        &space::rules(
            &format!("context:{id}"),
            &format!("Rules for {name}"),
            &format!("Rules that apply only to the projects of {name}."),
        ),
    )?;
    space::check(root)?;
    Ok(id)
}

/// [`add_context`], keeping a context that already exists with the same
/// kind, so `space start` can run again; `true` when it was added.
pub fn ensure_context(root: &Path, name: &str, kind: &str) -> Result<(String, bool), String> {
    let id = space::slug(clean_name(name)?);
    let file = root.join(format!("contexts/{id}/context.toml"));
    if let Ok(text) = fs::read_to_string(&file) {
        let existing = toml::from_str::<toml::Table>(&text)
            .ok()
            .and_then(|table| {
                table
                    .get("kind")
                    .and_then(|kind| kind.as_str().map(str::to_owned))
            })
            .unwrap_or_default();
        if existing == kind {
            return Ok((id, false));
        }
        return Err(format!(
            "the context `{id}` already exists as {existing}, not {kind}"
        ));
    }
    add_context(root, name, kind).map(|id| (id, true))
}

/// [`add_organization`], keeping one that already exists; `true` when it
/// was added.
pub fn ensure_organization(root: &Path, name: &str) -> Result<(String, bool), String> {
    let id = space::slug(clean_name(name)?);
    if root
        .join(format!("organizations/{id}/organization.toml"))
        .is_file()
    {
        return Ok((id, false));
    }
    add_organization(root, name).map(|id| (id, true))
}

/// Adds an organization the person works with to a personal workspace;
/// returns its id.
pub fn add_organization(root: &Path, name: &str) -> Result<String, String> {
    let name = clean_name(name)?;
    let known = known(root)?;
    if known.kind != WorkspaceKind::Personal {
        return Err("an organization workspace is the organization itself".to_owned());
    }
    let id = space::slug(name);
    if known.organizations.contains(&id) {
        return Err(format!("the organization `{id}` already exists"));
    }
    write(
        &root.join(format!("organizations/{id}/organization.toml")),
        &format!("type = \"organization\"\nschema = {SCHEMA}\nid = \"{id}\"\nname = \"{name}\"\n"),
    )?;
    space::check(root)?;
    Ok(id)
}

fn clean_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.contains(['"', '\n', '\\']) {
        return Err("give a name, without quotes or line breaks".to_owned());
    }
    Ok(name)
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    fs::write(path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))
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
        let dir = std::env::temp_dir().join(format!("igris-start-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        TempDir(dir)
    }

    fn repo(path: &Path, remote: Option<&str>) {
        fs::create_dir_all(path).expect("repo dir");
        Command::new("git")
            .arg("-C")
            .arg(path)
            .args(["init", "-q"])
            .status()
            .expect("git");
        if let Some(remote) = remote {
            Command::new("git")
                .arg("-C")
                .arg(path)
                .args(["remote", "add", "origin", remote])
                .status()
                .expect("git");
        }
    }

    #[test]
    fn remotes_are_recognized_whatever_their_form() {
        let key = |url: &str| remote_key(url).expect(url);
        assert_eq!(
            key("https://github.com/Doni/app.git"),
            "github.com/doni/app"
        );
        assert_eq!(key("git@github.com:Doni/app"), "github.com/doni/app");
        assert_eq!(
            key("ssh://git@github.com/doni/app.git/"),
            "github.com/doni/app"
        );
        assert_eq!(
            key("https://user@gitlab.com/group/sub/app"),
            "gitlab.com/group/sub/app"
        );
        assert_eq!(remote_key(""), None);
    }

    #[test]
    fn checkouts_are_found_without_entering_repositories_or_dependencies() {
        let dir = scratch("find");
        repo(
            &dir.0.join("code/app"),
            Some("https://github.com/doni/app.git"),
        );
        repo(&dir.0.join("code/app/libs/inner"), Some("https://x/inner"));
        repo(
            &dir.0.join("code/clients/acme/site"),
            Some("git@github.com:acme/site.git"),
        );
        repo(&dir.0.join("code/node_modules/dep"), Some("https://x/dep"));
        repo(&dir.0.join("code/.hidden/repo"), Some("https://x/hidden"));
        repo(&dir.0.join("code/scratch"), None);
        let found = find_repos(&[dir.0.join("code")], 3);
        let names: Vec<&str> = found
            .iter()
            .map(|found| found.path.rsplit('/').next().unwrap_or(""))
            .collect();
        assert_eq!(names, ["app", "site", "scratch"], "{found:?}");
        assert_eq!(found[2].remote, None);
    }

    #[test]
    fn a_second_machine_finds_its_checkouts_and_proposes_new_projects() {
        let dir = scratch("join");
        let root = dir.0.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        let gurren = add_context(&root, "Gurren", "employer").expect("context");
        assert_eq!(gurren, "gurren");
        fs::create_dir_all(root.join("contexts/personal/projects")).expect("folder");
        fs::write(
            root.join("contexts/personal/projects/app.toml"),
            "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"https://github.com/doni/app.git\"\ncontext = \"personal\"\n",
        )
        .expect("project");
        space::check(&root).expect("check");
        repo(&dir.0.join("code/app"), Some("git@github.com:Doni/app"));
        repo(
            &dir.0.join("code/site"),
            Some("https://github.com/gurren/site"),
        );
        repo(&dir.0.join("code/notes"), None);

        let found = find_repos(&[dir.0.join("code")], 3);
        let proposals = propose(&root, &found, &[]).expect("propose");
        let action = |name: &str| {
            proposals
                .iter()
                .find(|proposal| proposal.path.ends_with(name))
                .map(|proposal| proposal.action.clone())
                .expect(name)
        };
        assert_eq!(
            action("app"),
            Action::Join {
                project: "app".into()
            }
        );
        assert_eq!(
            action("site"),
            Action::Create {
                project: "site".into(),
                owner: "gurren".into(),
                guessed: false
            }
        );
        assert!(matches!(action("notes"), Action::Skip(_)));

        let registry_path = dir.0.join("registry.toml");
        fs::write(
            &registry_path,
            format!(
                "schema_version = 1\n[machine]\nid = \"b\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
                root.display()
            ),
        )
        .expect("registry");
        apply(&root, &registry_path, &proposals).expect("apply");
        let registry = crate::application::registry::load(&registry_path).expect("load");
        let mut ids: Vec<&str> = registry
            .projects
            .iter()
            .map(|project| project.id.as_str())
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, ["app", "site"]);
        assert!(root.join("contexts/gurren/projects/site.toml").is_file());
        let again = propose(&root, &found, &registry.checkouts).expect("again");
        assert!(
            again
                .iter()
                .all(|proposal| matches!(proposal.action, Action::Skip(_))),
            "{again:?}"
        );
    }

    #[test]
    fn a_second_checkout_of_the_same_remote_is_not_a_second_project() {
        let dir = scratch("same-remote");
        let root = dir.0.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        repo(
            &dir.0.join("code/api"),
            Some("https://github.com/gurren/api"),
        );
        repo(
            &dir.0.join("code/api-copy"),
            Some("git@github.com:gurren/api.git"),
        );
        let found = find_repos(&[dir.0.join("code")], 3);
        let proposals = propose(&root, &found, &[]).expect("propose");
        assert!(
            matches!(proposals[0].action, Action::Create { .. }),
            "{proposals:?}"
        );
        assert_eq!(
            proposals[1].action,
            Action::Skip("same remote as `api`".to_owned())
        );
    }

    #[test]
    fn a_git_worktree_is_skipped() {
        let dir = scratch("worktree");
        let root = dir.0.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        let linked = dir.0.join("code/api-cors");
        fs::create_dir_all(&linked).expect("folder");
        fs::write(
            linked.join(".git"),
            "gitdir: ../api/.git/worktrees/api-cors\n",
        )
        .expect("file");
        let found = find_repos(&[dir.0.join("code")], 3);
        assert!(found[0].worktree, "{found:?}");
        let proposals = propose(&root, &found, &[]).expect("propose");
        assert_eq!(
            proposals[0].action,
            Action::Skip("a Git worktree: its main checkout is the project".to_owned())
        );
    }

    #[test]
    fn an_existing_context_of_the_same_kind_is_kept() {
        let dir = scratch("rerun");
        let root = dir.0.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        assert_eq!(
            ensure_context(&root, "Gurren", "employer").expect("first"),
            ("gurren".to_owned(), true)
        );
        assert_eq!(
            ensure_context(&root, "Gurren", "employer").expect("again"),
            ("gurren".to_owned(), false)
        );
        let error = ensure_context(&root, "Gurren", "client").expect_err("other kind");
        assert!(error.contains("already exists as employer"), "{error}");
        assert_eq!(
            ensure_organization(&root, "Acme").expect("first"),
            ("acme".to_owned(), true)
        );
        assert_eq!(
            ensure_organization(&root, "Acme").expect("again"),
            ("acme".to_owned(), false)
        );
    }
}
