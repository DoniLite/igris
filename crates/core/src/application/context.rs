//! Context resolution: the bounded package a harness reads at the start of a
//! session, built from the registry, the context policy, Git, and the
//! project's session records. Only data of the project's organization is
//! read.

use crate::adapters::git;
use crate::application::{policy, session};
use crate::domain::context::{self, Checkout, ContextPackage, Sources};
use crate::domain::path::is_within;
use crate::domain::registry::Project;
use std::path::Path;

/// The one line a harness gets outside a registered project.
pub const OUTSIDE_PROJECT: &str =
    "This directory is not inside a project of the Igris registry; Igris has no context for it.";

/// Instruction files harnesses load; listed by path, never copied.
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
}

pub fn resolve(inputs: &Inputs<'_>) -> Result<ContextPackage, String> {
    let project = inputs.project;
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
    let files = instruction_files(root, inputs.cwd);
    Ok(context::package(&Sources {
        project,
        checkout: &checkout,
        policy: rules.as_ref(),
        context_files: &files,
        records: &records,
    }))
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
    fn a_project_without_git_or_records_still_resolves() {
        let dir = TempDir::new("bare");
        let project = project("app", "Gurren", &dir.0);
        let text = resolve(&Inputs {
            memory_root: &dir.0.join("memory"),
            policies_dir: &dir.0.join("policies"),
            project: &project,
            cwd: &dir.0,
            current_session: None,
        })
        .expect("resolve")
        .render();
        assert!(
            text.contains("Project `app`") && text.contains("No policy"),
            "{text}"
        );
    }
}
