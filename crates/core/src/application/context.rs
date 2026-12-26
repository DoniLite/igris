//! Context resolution: the bounded package a harness reads at the start of a
//! session, built from the registry, the context policy, Git, and the
//! project's session records. Only data of the project's organization is
//! read.

use crate::adapters::git;
use crate::application::{policy, project_files, session, space};
pub use crate::domain::context::CONTEXT_PLACE;
use crate::domain::context::{self, Checkout, ContextPackage, Instruction, Sources};
use crate::domain::path::is_within;
use crate::domain::registry::Project;
use crate::domain::space::{Entry, FileType, Scope};
use std::io::Read;
use std::path::{Component, Path};

/// Bytes read from one instruction or workspace file; the package carries
/// far less, so a larger file is cut, never loaded whole.
const READ_LIMIT: u64 = 64 * 1024;

/// The one line a harness gets outside a registered project.
pub const OUTSIDE_PROJECT: &str =
    "This directory is not inside a project of the Igris registry; Igris has no context for it.";

/// Instruction files harnesses load; the package copies them verbatim
/// within its budget.
pub const INSTRUCTION_FILES: &[&str] = &[
    "AGENTS.md",
    "AGENTS.override.md",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "GEMINI.md",
    ".cursorrules",
    ".hermes.md",
    ".github/copilot-instructions.md",
];

pub struct Inputs<'a> {
    pub memory_root: &'a Path,
    pub policies_dir: &'a Path,
    pub project: &'a Project,
    /// Where the harness works; instruction files are looked up from here
    /// to the project root.
    pub cwd: &'a Path,
    /// The asking session's own record, left out of the handoff.
    pub current_session: Option<&'a str>,
    /// The registry's workspace root, for its rules and documents.
    pub space: Option<&'a Path>,
    /// The package size, in bytes: `Registry::package_limit`.
    pub limit: usize,
    /// The registry, for news about Igris on this machine (a release that
    /// could not be rebuilt with the owner's evolutions).
    pub registry_path: Option<&'a Path>,
}

/// Whether `project` stands for a context place rather than a checkout.
pub fn is_context_place(project: &Project) -> bool {
    project.id == CONTEXT_PLACE
}

/// The context place that holds `dir` (spec 0027 C1): inside the
/// workspace's `contexts/<folder>/` (or `organizations/<folder>/`) whose
/// own `context` (or `organization`) file sits directly in that folder.
/// It stands as a project of id `CONTEXT_PLACE` in that context, rooted at
/// the folder. Any other folder is none.
pub fn context_place(space_root: &Path, dir: &Path) -> Result<Option<Project>, String> {
    let root_text = space_root.display().to_string();
    if !is_within(&root_text, &dir.display().to_string()) {
        return Ok(None);
    }
    let parts: Vec<String> = dir
        .components()
        .skip(space_root.components().count())
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let (wanted, kind) = match parts.first().map(String::as_str) {
        Some("contexts") => (FileType::Context, "contexts"),
        Some("organizations") => (FileType::Organization, "organizations"),
        _ => return Ok(None),
    };
    let Some(folder) = parts.get(1) else {
        return Ok(None);
    };
    let prefix = format!("{kind}/{folder}/");
    let found = space::entries(space_root)?.into_iter().find(|entry| {
        entry.file_type == wanted
            && entry
                .path
                .strip_prefix(&prefix)
                .is_some_and(|rest| !rest.contains('/'))
    });
    Ok(found.and_then(|entry| place_of(space_root, entry)))
}

/// The context place of context (or organization) `id`: the folder its
/// own file sits in, when that folder is `contexts/<folder>/` or
/// `organizations/<folder>/`; none otherwise.
pub fn context_place_named(space_root: &Path, id: &str) -> Result<Option<Project>, String> {
    Ok(space::entries(space_root)?
        .into_iter()
        .filter(|entry| matches!(entry.file_type, FileType::Context | FileType::Organization))
        .filter(|entry| entry.id.as_deref() == Some(id))
        .find_map(|entry| place_of(space_root, entry)))
}

/// Every context place of the workspace, one per context (or
/// organization) whose own file sits directly in its folder.
pub fn context_places(space_root: &Path) -> Result<Vec<Project>, String> {
    Ok(space::entries(space_root)?
        .into_iter()
        .filter_map(|entry| place_of(space_root, entry))
        .collect())
}

/// The place an entry's context file stands for, when it sits directly in
/// a folder of `contexts/` (a context) or `organizations/` (an
/// organization).
fn place_of(space_root: &Path, entry: Entry) -> Option<Project> {
    let kind = match entry.file_type {
        FileType::Context => "contexts",
        FileType::Organization => "organizations",
        _ => return None,
    };
    let mut parts = entry.path.split('/');
    let (Some(top), Some(folder), Some(_file), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if top != kind {
        return None;
    }
    Some(Project {
        id: CONTEXT_PLACE.to_owned(),
        organization: entry.id?,
        remote: String::new(),
        revision: String::new(),
        path: space_root.join(kind).join(folder).display().to_string(),
        active: true,
    })
}

pub fn resolve(inputs: &Inputs<'_>) -> Result<ContextPackage, String> {
    let project = inputs.project;
    if is_context_place(project) {
        return resolve_place(inputs);
    }
    let root = Path::new(&project.path);
    let records: Vec<_> = session::list(inputs.memory_root, &project.organization, &project.id)?
        .into_iter()
        .filter(|record| Some(record.id.as_str()) != inputs.current_session)
        .collect();
    let commits_since = records
        .first()
        .and_then(|latest| latest.facts.current_commit.as_deref())
        .map(|base| git::commits_since(root, base, 100))
        .unwrap_or_default();
    let checkout = Checkout {
        branch: git::branch(root),
        head: git::head(root),
        uncommitted: git::changed_files(root, None),
        commits_since,
    };
    let rules = policy::load_rules(inputs.policies_dir, &project.organization)?;
    let mut files = instruction_files(root, inputs.cwd);
    // The repository's `.igris/` rules are its own (layer 4), after the
    // instruction files harnesses load themselves.
    files.extend(project_files::rules_path(root));
    let instructions: Vec<Instruction> = files
        .into_iter()
        .map(|path| {
            let mut text = read_bounded(&root.join(&path)).unwrap_or_default();
            // Harnesses never read `.igris/` themselves: Igris would be the
            // one sending a secret there to the model.
            if path.starts_with(".igris/") && crate::domain::session::looks_like_secret(&text) {
                text =
                    "(left out: it looks like it holds a secret; `igris project check` shows it)"
                        .to_owned();
            }
            Instruction {
                text,
                label: "project".to_owned(),
                path,
            }
        })
        .collect();
    let (workspace_rules, documents, ideas_waiting) = match inputs.space {
        Some(space_root) => workspace_layers(space_root, project)?,
        None => (Vec::new(), Vec::new(), 0),
    };
    let workspace = inputs
        .space
        .map(|space_root| space_root.display().to_string().replace('\\', "/"));
    let mut carried = project_files::listed(root);
    match project_files::read(root) {
        Ok(Some(found)) => {
            if let Some(node) = found.node {
                carried.push(format!(
                    "- names organization node `{}` at `{}`: Igris contacts it only after the user accepts it once (`igris project check` asks)",
                    node.id, node.address
                ));
            }
        }
        Ok(None) => {}
        Err(message) => carried.push(format!(
            "- {message} (`igris project check` shows every problem)"
        )),
    }
    let skills_line = inputs.space.and_then(|space_root| {
        let copies = crate::application::skills::untracked_copies(space_root, project);
        (!copies.is_empty()).then(|| {
            format!(
                "Igris added skills to this checkout that Git does not track yet: {}. Tell the person: they may commit them, add them to .gitignore, or run `igris skill sync --hide {}`.",
                copies.join(", "),
                project.path
            )
        })
    });
    let notice = inputs
        .registry_path
        .and_then(crate::application::rebuild::notice);
    let problem_lines: Vec<String> = inputs
        .registry_path
        .map(|registry| {
            crate::application::problems::load(&crate::application::problems::beside(registry))
        })
        .unwrap_or_default()
        .iter()
        .map(crate::application::problems::Problem::line)
        .collect();
    Ok(context::package(&Sources {
        project,
        checkout: &checkout,
        policy: rules.as_ref(),
        instructions: &instructions,
        workspace_rules: &workspace_rules,
        documents: &documents,
        project_files: &carried,
        workspace: workspace.as_deref(),
        ideas_waiting,
        kits: crate::application::kits::list(inputs.space, Some(root)).len(),
        evolution: notice.as_deref(),
        skills: skills_line.as_deref(),
        problems: &problem_lines,
        records: &records,
        limit: inputs.limit,
    }))
}

/// The package of a context place: the context's workspace rules,
/// documents, ideas, policy and sessions, without checkout facts, project
/// instruction files, or project kits.
fn resolve_place(inputs: &Inputs<'_>) -> Result<ContextPackage, String> {
    let project = inputs.project;
    let records: Vec<_> = session::list(inputs.memory_root, &project.organization, &project.id)?
        .into_iter()
        .filter(|record| Some(record.id.as_str()) != inputs.current_session)
        .collect();
    let rules = policy::load_rules(inputs.policies_dir, &project.organization)?;
    let (workspace_rules, documents, ideas_waiting) = match inputs.space {
        Some(space_root) => workspace_layers(space_root, project)?,
        None => (Vec::new(), Vec::new(), 0),
    };
    let workspace = inputs
        .space
        .map(|space_root| space_root.display().to_string().replace('\\', "/"));
    let notice = inputs
        .registry_path
        .and_then(crate::application::rebuild::notice);
    let problem_lines: Vec<String> = inputs
        .registry_path
        .map(|registry| {
            crate::application::problems::load(&crate::application::problems::beside(registry))
        })
        .unwrap_or_default()
        .iter()
        .map(crate::application::problems::Problem::line)
        .collect();
    Ok(context::package(&Sources {
        project,
        checkout: &Checkout::default(),
        policy: rules.as_ref(),
        instructions: &[],
        workspace_rules: &workspace_rules,
        documents: &documents,
        project_files: &[],
        workspace: workspace.as_deref(),
        ideas_waiting,
        kits: crate::application::kits::list(inputs.space, None).len(),
        evolution: notice.as_deref(),
        skills: None,
        problems: &problem_lines,
        records: &records,
        limit: inputs.limit,
    }))
}

/// Whether `scope` applies to `project`, as for rules.
pub fn covers(scope: &Scope, project: &Project) -> bool {
    rank(scope, project).is_some()
}

/// How narrow a scope is for `project`, or `None` when it does not apply:
/// another project's or another context's files never reach the package.
pub(crate) fn rank(scope: &Scope, project: &Project) -> Option<(u8, String)> {
    match scope {
        Scope::Project(id) if *id == project.id => Some((0, format!("project {id}"))),
        Scope::Context(id) if *id == project.organization => Some((1, format!("context {id}"))),
        Scope::Organization(id) if *id == project.organization => {
            Some((1, format!("organization {id}")))
        }
        Scope::All => Some((2, "you".to_owned())),
        _ => None,
    }
}

/// The workspace rules (verbatim, narrowest scope first), documents
/// (listed with their title), and the number of ideas waiting for review
/// that apply to `project`.
fn workspace_layers(
    root: &Path,
    project: &Project,
) -> Result<(Vec<Instruction>, Vec<String>, usize), String> {
    let mut rules = Vec::new();
    let mut documents = Vec::new();
    let mut ideas_waiting = 0;
    for entry in space::entries(root)? {
        let Entry {
            file_type,
            scope: Some(scope),
            path,
            title,
            status,
            ..
        } = entry
        else {
            continue;
        };
        let Some((order, label)) = rank(&scope, project) else {
            continue;
        };
        let Some(file) = inside(root, &path) else {
            // Left on the remote by a partial checkout: listed, not read.
            let safe = Path::new(&path)
                .components()
                .all(|part| matches!(part, Component::Normal(_)));
            let absent = safe && !root.join(&path).exists();
            if absent && file_type == FileType::Document {
                let title = title.map(|title| format!(": {title}")).unwrap_or_default();
                documents.push((
                    order,
                    format!("- `{path}`{title} (on the remote: `igris_space_read` fetches it)"),
                ));
            }
            if absent
                && file_type == FileType::Idea
                && status.is_some_and(|status| {
                    crate::domain::space::IDEAS_WAITING.contains(&status.as_str())
                })
            {
                ideas_waiting += 1;
            }
            continue;
        };
        match file_type {
            FileType::Rules => {
                let text = read_bounded(&file).unwrap_or_default();
                let text = crate::domain::space::body(&text).trim().to_owned();
                if !text.is_empty() {
                    rules.push((order, Instruction { path, label, text }));
                }
            }
            FileType::Document => {
                let text = read_bounded(&file).unwrap_or_default();
                let title = crate::domain::space::body(&text)
                    .lines()
                    .find_map(|line| line.strip_prefix("# "))
                    .map(|title| format!(": {}", title.trim()))
                    .unwrap_or_default();
                documents.push((order, format!("- `{path}`{title}")));
            }
            FileType::Idea => {
                let text = read_bounded(&file).unwrap_or_default();
                if crate::application::ideas::status_of(&text).is_some_and(|status| {
                    crate::domain::space::IDEAS_WAITING.contains(&status.as_str())
                }) {
                    ideas_waiting += 1;
                }
            }
            _ => {}
        }
    }
    rules.sort_by_key(|(order, _)| *order);
    documents.sort_by_key(|(order, _)| *order);
    Ok((
        rules.into_iter().map(|(_, rule)| rule).collect(),
        documents.into_iter().map(|(_, line)| line).collect(),
        ideas_waiting,
    ))
}

/// `relative` under `root` when it stays inside it and names a regular
/// file; a symbolic link is not followed.
fn inside(root: &Path, relative: &str) -> Option<std::path::PathBuf> {
    let path = Path::new(relative);
    if !path
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let file = root.join(path);
    std::fs::symlink_metadata(&file)
        .is_ok_and(|metadata| metadata.file_type().is_file())
        .then_some(file)
}

/// The start of a text file, at most `READ_LIMIT` bytes.
fn read_bounded(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(READ_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Instruction files present between the project root and `cwd`, root
/// first, as `/`-separated paths relative to the root. Symbolic links are
/// not followed.
fn instruction_files(root: &Path, cwd: &Path) -> Vec<String> {
    let root_text = root.display().to_string();
    let depth = root.components().count();
    let mut dirs = Vec::new();
    let mut dir = Some(cwd);
    while let Some(current) = dir {
        if !is_within(&root_text, &current.display().to_string()) {
            break;
        }
        dirs.push(current);
        dir = current.parent();
    }
    dirs.reverse();
    let mut files = Vec::new();
    for dir in dirs {
        let prefix: Vec<String> = dir
            .components()
            .skip(depth)
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        for name in INSTRUCTION_FILES {
            let is_file = std::fs::symlink_metadata(dir.join(name))
                .is_ok_and(|metadata| metadata.file_type().is_file());
            if is_file {
                let mut parts = prefix.clone();
                parts.push((*name).to_owned());
                files.push(parts.join("/"));
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::session;
    use crate::domain::session::{SessionFacts, SessionUpdate};
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("igris-context-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .expect("git runs");
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn commit(dir: &Path, file: &str, message: &str) -> String {
        fs::write(dir.join(file), message).expect("write");
        git(dir, &["add", file]);
        git(dir, &["commit", "-q", "-m", message]);
        git(dir, &["rev-parse", "--short", "HEAD"])
    }

    fn project(id: &str, organization: &str, path: &Path) -> Project {
        Project {
            id: id.into(),
            organization: organization.into(),
            remote: "r".into(),
            revision: "main".into(),
            path: path.display().to_string(),
            active: true,
        }
    }

    fn save(memory: &Path, id: &str, project: &Project, goal: &str, commit: &str, now: &str) {
        let facts = SessionFacts {
            harness: "codex".into(),
            project: project.id.clone(),
            organization: project.organization.clone(),
            current_commit: Some(commit.into()),
            ..SessionFacts::default()
        };
        let update = SessionUpdate {
            goal: Some(goal.into()),
            ..SessionUpdate::default()
        };
        session::update(memory, id, &update, facts, now).expect("save");
    }

    struct Fixture {
        dir: TempDir,
        checkout: PathBuf,
        project: Project,
        space: Option<PathBuf>,
    }

    fn fixture(name: &str) -> Fixture {
        let dir = TempDir::new(name);
        let checkout = dir.0.join("app");
        fs::create_dir_all(checkout.join("crates/core")).expect("checkout");
        git(&checkout, &["init", "-q", "-b", "main"]);
        let project = project("app", "Gurren", &checkout);
        Fixture {
            dir,
            checkout,
            project,
            space: None,
        }
    }

    impl Fixture {
        fn memory(&self) -> PathBuf {
            self.dir.0.join("memory")
        }

        fn resolve(&self, cwd: &Path, current: Option<&str>) -> String {
            resolve(&Inputs {
                memory_root: &self.memory(),
                policies_dir: &self.dir.0.join("policies"),
                project: &self.project,
                cwd,
                current_session: current,
                space: self.space.as_deref(),
                limit: crate::domain::context::PACKAGE_LIMIT,
                registry_path: None,
            })
            .expect("resolve")
            .render()
        }
    }

    #[test]
    fn a_handoff_from_another_harness_comes_with_the_git_changes_since() {
        let fx = fixture("handoff");
        let start = commit(&fx.checkout, "a.txt", "first");
        save(
            &fx.memory(),
            "older",
            &fx.project,
            "ship S1",
            &start,
            "2026-12-20T09:00:00Z",
        );
        let handoff = commit(&fx.checkout, "b.txt", "second");
        save(
            &fx.memory(),
            "latest",
            &fx.project,
            "ship S2",
            &handoff,
            "2026-12-21T09:00:00Z",
        );
        commit(&fx.checkout, "c.txt", "add context resolve");
        fs::write(fx.checkout.join("wip.txt"), "wip").expect("wip");
        let text = fx.resolve(&fx.checkout, None);
        for expected in [
            "ship S2",
            "add context resolve",
            "wip.txt",
            "`older`",
            "branch `main`",
        ] {
            assert!(
                text.to_lowercase().contains(&expected.to_lowercase()),
                "missing {expected}:\n{text}"
            );
        }
        assert!(
            !text.contains("- ") || !text.contains(" second\n"),
            "commit before the handoff listed:\n{text}"
        );
    }

    #[test]
    fn the_asking_session_is_not_its_own_handoff() {
        let fx = fixture("own");
        let head = commit(&fx.checkout, "a.txt", "first");
        save(
            &fx.memory(),
            "previous",
            &fx.project,
            "earlier work",
            &head,
            "2026-12-20T09:00:00Z",
        );
        save(
            &fx.memory(),
            "mine",
            &fx.project,
            "my own work",
            &head,
            "2026-12-21T09:00:00Z",
        );
        let text = fx.resolve(&fx.checkout, Some("mine"));
        assert!(
            text.contains("earlier work") && !text.contains("my own work"),
            "{text}"
        );
    }

    #[test]
    fn other_organizations_records_and_policies_never_appear() {
        let fx = fixture("scope");
        let head = commit(&fx.checkout, "a.txt", "first");
        let other = project("api", "OBAAS", &fx.dir.0.join("api"));
        save(
            &fx.memory(),
            "theirs",
            &other,
            "their secret plans",
            &head,
            "2026-12-22T09:00:00Z",
        );
        fs::create_dir_all(fx.dir.0.join("policies")).expect("policies");
        fs::write(
            fx.dir.0.join("policies/OBAAS.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"obaas-only/**\"]\n",
        )
        .expect("policy");
        fs::write(
            fx.dir.0.join("policies/Gurren.toml"),
            "schema_version = 1\n[commands]\nask = [\"git push*\"]\n",
        )
        .expect("policy");
        let text = fx.resolve(&fx.checkout, None);
        assert!(
            !text.contains("their secret plans") && !text.contains("obaas-only"),
            "{text}"
        );
        assert!(
            text.contains("git push*") && !text.contains("Latest handoff"),
            "{text}"
        );
    }

    #[test]
    fn instruction_files_are_listed_from_the_cwd_to_the_project_root() {
        let fx = fixture("files");
        commit(&fx.checkout, "AGENTS.md", "rules");
        fs::write(fx.checkout.join("crates/core/CLAUDE.md"), "local").expect("nested");
        fs::write(fx.dir.0.join("AGENTS.md"), "outside the project").expect("outside");
        let text = fx.resolve(&fx.checkout.join("crates/core"), None);
        assert!(
            text.contains("`AGENTS.md`") && text.contains("`crates/core/CLAUDE.md`"),
            "{text}"
        );
        assert_eq!(text.matches("AGENTS.md").count(), 1, "{text}");
    }

    #[test]
    fn the_project_s_igris_files_reach_the_package_labeled_with_the_project() {
        let fx = fixture("dotigris");
        commit(&fx.checkout, "AGENTS.md", "root rules");
        let put = |path: &str, text: &str| {
            let file = fx.checkout.join(path);
            fs::create_dir_all(file.parent().expect("parent")).expect("dir");
            fs::write(file, text).expect("write");
        };
        put(
            ".igris/AGENTS.md",
            "# Contributing\n\nRun `just check` before a PR.\n",
        );
        put(
            ".igris/documents/glossary.md",
            "# Glossary\n\nA ledger is...\n",
        );
        put(
            ".igris/project.toml",
            "type = \"project\"\nschema = 1\nid = \"app\"\n[organization_node]\nid = \"acme-hq\"\naddress = \"igris.acme.example:7443\"\n",
        );
        let text = fx.resolve(&fx.checkout, None);
        let instructions = text.find("Run `just check` before a PR.").expect("rules");
        assert!(
            text.find("root rules").expect("root") < instructions,
            "{text}"
        );
        assert!(text.contains("`.igris/AGENTS.md`"), "{text}");
        assert!(
            text.contains("`.igris/documents/glossary.md`: Glossary"),
            "{text}"
        );
        assert!(text.contains("acme-hq"), "{text}");
        assert!(
            !text.contains("A ledger is"),
            "documents are listed, not copied: {text}"
        );

        let token = format!("ghp_{}", "a1".repeat(18));
        put(".igris/AGENTS.md", &format!("Deploy with {token}\n"));
        let text = fx.resolve(&fx.checkout, None);
        assert!(!text.contains(&token), "{text}");
        assert!(text.contains("looks like it holds a secret"), "{text}");
    }

    #[test]
    fn a_context_folder_of_the_workspace_gets_that_context_s_package_only() {
        use crate::domain::space::WorkspaceKind;
        let fx = fixture("place");
        let space = fx.dir.0.join("space");
        crate::application::space::init(&space, WorkspaceKind::Personal, "Doni").expect("init");
        fs::write(
            space.join("me/AGENTS.md"),
            "---\ntype: rules\nschema: 1\n---\nAnswer in French.\n",
        )
        .expect("person");
        for context in ["gurren", "acme"] {
            let folder = space.join(format!("contexts/{context}"));
            fs::create_dir_all(folder.join("documents/sub")).expect("folder");
            fs::write(
                folder.join("context.toml"),
                format!(
                    "type = \"context\"\nschema = 1\nid = \"{context}\"\nkind = \"employer\"\n"
                ),
            )
            .expect("context");
            fs::write(
                folder.join("AGENTS.md"),
                format!("---\ntype: rules\nschema: 1\nscope: context:{context}\n---\n{context} house rules.\n"),
            )
            .expect("rules");
            fs::write(
                folder.join("documents/notes.md"),
                format!("---\ntype: document\nschema: 1\nscope: context:{context}\n---\n# {context} notes\n"),
            )
            .expect("notes");
        }
        // A context file deeper down does not make its parents a place.
        let deeper = space.join("contexts/group/inner");
        fs::create_dir_all(&deeper).expect("deeper");
        fs::write(
            deeper.join("context.toml"),
            "type = \"context\"\nschema = 1\nid = \"inner\"\nkind = \"client\"\n",
        )
        .expect("inner context");
        // A context file in an organization's folder stands for nothing.
        let odd = space.join("organizations/odd");
        fs::create_dir_all(&odd).expect("odd");
        fs::write(
            odd.join("context.toml"),
            "type = \"context\"\nschema = 1\nid = \"odd\"\nkind = \"client\"\n",
        )
        .expect("odd context");
        crate::application::space::check(&space).expect("check");
        let inside = space.join("contexts/gurren/documents/sub");
        let place = context_place(&space, &inside)
            .expect("place")
            .expect("a context folder is a place");
        assert_eq!(place.organization, "gurren");
        assert!(is_context_place(&place));
        assert_eq!(
            Path::new(&place.path),
            space.join("contexts/gurren"),
            "the place is the context's folder"
        );
        let named = context_place_named(&space, "gurren")
            .expect("named")
            .expect("gurren has a folder");
        assert_eq!(named.path, place.path);
        assert!(
            context_place_named(&space, "inner")
                .expect("named")
                .is_none(),
            "a context file deeper down has no place"
        );
        assert!(
            context_place_named(&space, "nobody")
                .expect("named")
                .is_none()
        );
        assert!(context_place_named(&space, "odd").expect("named").is_none());
        let mut all: Vec<String> = context_places(&space)
            .expect("places")
            .into_iter()
            .map(|place| place.organization)
            .collect();
        all.sort();
        assert_eq!(
            all,
            ["acme", "gurren", "personal"],
            "inner and odd stand for no place"
        );
        for elsewhere in [
            space.join("me"),
            space.join("contexts"),
            space.join("contexts/nobody"),
            space.join("contexts/group"),
            fx.dir.0.clone(),
            // The same shape outside the workspace.
            fx.dir.0.join("copy/contexts/gurren"),
        ] {
            assert!(
                context_place(&space, &elsewhere).expect("place").is_none(),
                "{} is no context place",
                elsewhere.display()
            );
        }
        let text = resolve(&Inputs {
            memory_root: &fx.memory(),
            policies_dir: &fx.dir.0.join("policies"),
            project: &place,
            cwd: &inside,
            current_session: None,
            space: Some(&space),
            limit: crate::domain::context::PACKAGE_LIMIT,
            registry_path: None,
        })
        .expect("resolve")
        .render();
        assert!(
            text.contains("Context `gurren` (from your workspace, no project)"),
            "{text}"
        );
        assert!(
            text.contains("gurren house rules.") && text.contains("Answer in French."),
            "{text}"
        );
        assert!(text.contains("gurren notes"), "{text}");
        assert!(
            !text.contains("acme"),
            "another context's items reached the package: {text}"
        );
        assert!(
            !text.contains("Project instructions") && !text.contains("uncommitted"),
            "a context place is not a checkout: {text}"
        );
        // Its sessions are filed under the context.
        save(
            &fx.memory(),
            "s1",
            &place,
            "Draft the offer",
            "abc",
            "2026-12-26T10:00:00Z",
        );
        let again = resolve(&Inputs {
            memory_root: &fx.memory(),
            policies_dir: &fx.dir.0.join("policies"),
            project: &place,
            cwd: &inside,
            current_session: None,
            space: Some(&space),
            limit: crate::domain::context::PACKAGE_LIMIT,
            registry_path: None,
        })
        .expect("resolve")
        .render();
        assert!(again.contains("Draft the offer"), "{again}");
        assert!(
            !again.contains("Since then"),
            "no Git facts since the last session: {again}"
        );
        assert!(
            fx.memory()
                .join("sessions/gurren")
                .join(CONTEXT_PLACE)
                .join("s1")
                .is_dir()
        );
    }

    #[test]
    fn workspace_rules_follow_the_project_s_own_and_stay_in_their_context() {
        use crate::domain::space::WorkspaceKind;
        let mut fx = fixture("layers");
        fs::write(
            fx.checkout.join("AGENTS.md"),
            "Run `cargo fmt` before every commit.\n",
        )
        .expect("project rules");
        let space = fx.dir.0.join("space");
        crate::application::space::init(&space, WorkspaceKind::Personal, "Doni").expect("init");
        fs::write(
            space.join("me/AGENTS.md"),
            "---\ntype: rules\nschema: 1\n---\nAnswer in French.\n",
        )
        .expect("person");
        for context in ["Gurren", "Acme"] {
            let folder = space.join(format!("contexts/{context}"));
            fs::create_dir_all(folder.join("documents")).expect("folder");
            fs::write(
                folder.join("context.toml"),
                format!(
                    "type = \"context\"\nschema = 1\nid = \"{context}\"\nkind = \"employer\"\n"
                ),
            )
            .expect("context");
            fs::write(
                folder.join("AGENTS.md"),
                format!("---\ntype: rules\nschema: 1\nscope: context:{context}\n---\n{context} secret sauce rules.\n"),
            )
            .expect("rules");
            fs::write(
                folder.join("documents/notes.md"),
                format!("---\ntype: document\nschema: 1\nscope: context:{context}\n---\n# {context} internal notes\n"),
            )
            .expect("notes");
        }
        crate::application::space::check(&space).expect("check");
        let mut waiting = Vec::new();
        for context in ["Gurren", "Acme"] {
            let idea = crate::application::ideas::add(
                &space,
                &format!("{context} idea"),
                "later",
                &Scope::Context(context.to_owned()),
                "test",
                "2026-12-23",
            )
            .expect("idea");
            waiting.push(idea.path);
        }
        let done = crate::application::ideas::add(
            &space,
            "Old one",
            "",
            &Scope::All,
            "test",
            "2026-12-23",
        )
        .expect("idea");
        crate::application::ideas::set_status(
            &space,
            &done.id,
            crate::application::ideas::Status::Dropped("done".into()),
        )
        .expect("drop");
        // A document and an idea the catalog lists but this machine does
        // not hold yet (spec 0025 R0).
        fs::remove_file(space.join("contexts/Gurren/documents/notes.md")).expect("lazy");
        fs::remove_file(space.join(&waiting[0])).expect("lazy idea");
        fx.space = Some(space);
        let text = fx.resolve(&fx.checkout, None);
        assert!(
            text.contains(
                "`contexts/Gurren/documents/notes.md`: Gurren internal notes (on the remote: `igris_space_read` fetches it)"
            ),
            "a document left on the remote must stay listed: {text}"
        );
        let project_at = text
            .find("Run `cargo fmt`")
            .expect("project rules verbatim");
        let context_at = text.find("Gurren secret sauce").expect("context rules");
        let person_at = text.find("Answer in French.").expect("person rules");
        assert!(project_at < context_at && context_at < person_at, "{text}");
        assert!(
            text.contains("1 idea waits for review"),
            "only this context's waiting ideas are counted: {text}"
        );
        assert!(
            !text.contains("Gurren idea"),
            "an idea's content reached the package: {text}"
        );
        assert!(
            !text.contains("Acme"),
            "another context's rules or notes reached this package: {text}"
        );
        assert!(
            !text.contains("type: rules"),
            "front matter was copied: {text}"
        );
    }

    #[test]
    fn a_stopped_rebuild_on_this_machine_reaches_every_session() {
        let dir = TempDir::new("rebuild");
        let project = project("app", "Gurren", &dir.0);
        let registry = dir.0.join("igris.toml");
        crate::application::rebuild::record(
            &registry,
            &crate::application::rebuild::Rebuild {
                version: "0.2.0".to_owned(),
                commit: "a".repeat(40),
                from_set: "b".repeat(40),
                candidate: "cache/candidates/x-v0.2.0".to_owned(),
                problem: Some("patch conflict".to_owned()),
            },
        )
        .expect("record");
        let text = |registry_path| {
            resolve(&Inputs {
                memory_root: &dir.0.join("memory"),
                policies_dir: &dir.0.join("policies"),
                project: &project,
                cwd: &dir.0,
                current_session: None,
                space: None,
                limit: crate::domain::context::PACKAGE_LIMIT,
                registry_path,
            })
            .expect("package")
            .render()
        };
        assert!(text(Some(&registry)).contains("Igris 0.2.0 could not be rebuilt"));
        assert!(!text(None).contains("could not be rebuilt"));
    }

    #[test]
    fn the_daemon_s_problems_reach_the_package() {
        use crate::application::problems::{self, Problem};
        let dir = TempDir::new("problems");
        let project = project("app", "Gurren", &dir.0);
        let registry = dir.0.join("igris.toml");
        let text = || {
            resolve(&Inputs {
                memory_root: &dir.0.join("memory"),
                policies_dir: &dir.0.join("policies"),
                project: &project,
                cwd: &dir.0,
                current_session: None,
                space: None,
                limit: crate::domain::context::PACKAGE_LIMIT,
                registry_path: Some(&registry),
            })
            .expect("package")
            .render()
        };
        assert!(!text().contains("## Workspace problems"));
        let state = problems::beside(&registry);
        problems::replace(
            &state,
            "workspace:",
            vec![Problem::new(
                "workspace:round",
                "a sync conflict",
                "run `igris space sync`",
            )],
            "t",
        )
        .expect("problems");
        let shown = text();
        assert!(shown.contains("## Workspace problems"), "{shown}");
        assert!(
            shown.contains("- a sync conflict; run `igris space sync` (since t)"),
            "{shown}"
        );
        problems::replace(&state, "workspace:", Vec::new(), "t").expect("cleared");
        assert!(!text().contains("## Workspace problems"));
    }

    #[test]
    fn a_project_without_git_or_records_still_resolves() {
        let dir = TempDir::new("bare");
        let project = project("app", "Gurren", &dir.0);
        let text = resolve(&Inputs {
            memory_root: &dir.0.join("memory"),
            policies_dir: &dir.0.join("policies"),
            project: &project,
            cwd: &dir.0,
            current_session: None,
            space: None,
            limit: crate::domain::context::PACKAGE_LIMIT,
            registry_path: None,
        })
        .expect("resolve")
        .render();
        assert!(
            text.contains("Project `app`") && text.contains("No policy"),
            "{text}"
        );
    }
}
