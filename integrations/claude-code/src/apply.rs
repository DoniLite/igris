//! Applies a context policy to one project's Claude Code local settings.

use crate::rules;
use crate::settings::{self, Owned, Plan};
use igris_core::application::policy as policy_app;
use igris_core::domain::policy::{PolicyRules, SCHEMA_VERSION};
use igris_core::domain::registry::Registry;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where a project's generated rules and Igris's ownership record live.
#[derive(Debug, Clone)]
pub struct Target {
    pub project_root: PathBuf,
    pub settings_path: PathBuf,
    pub state_path: PathBuf,
}

impl Target {
    pub fn new(project_root: &Path, state_dir: &Path, project_id: &str) -> Result<Self, String> {
        if project_id.is_empty()
            || !project_id.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
            })
        {
            return Err(format!(
                "project id `{project_id}` must use only letters, digits, '-' or '_'"
            ));
        }
        Ok(Target {
            project_root: project_root.to_path_buf(),
            settings_path: project_root.join(".claude").join("settings.local.json"),
            state_path: state_dir
                .join("claude-code")
                .join(format!("{project_id}.json")),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum GitStatus {
    Ignored,
    NotIgnored,
    NotARepository,
}

#[derive(Debug)]
pub struct Prepared {
    pub plan: Plan,
    pub git: GitStatus,
    previous: Owned,
}

/// A prepared change for one registered project.
#[derive(Debug)]
pub struct ProjectChange {
    pub project_id: String,
    pub context: String,
    pub policy_found: bool,
    pub target: Target,
    pub prepared: Prepared,
}

/// Prepares the Claude Code rules of a registered project from the policy
/// of its organization. Writes nothing.
pub fn prepare_project(
    registry: &Registry,
    project_id: &str,
    policies_dir: &Path,
    state_dir: &Path,
) -> Result<ProjectChange, String> {
    let project = registry
        .projects
        .iter()
        .find(|project| project.id == project_id)
        .ok_or_else(|| format!("no registered project has id `{project_id}`"))?;
    let rules = policy_app::load_rules(policies_dir, &project.organization)?;
    let target = Target::new(Path::new(&project.path), state_dir, &project.id)?;
    let prepared = prepare(&target, rules.as_ref())?;
    Ok(ProjectChange {
        project_id: project.id.clone(),
        context: project.organization.clone(),
        policy_found: rules.is_some(),
        target,
        prepared,
    })
}

/// Computes the change without writing anything. A missing policy yields
/// no rules, so rules Igris added earlier are removed.
pub fn prepare(target: &Target, rules: Option<&PolicyRules>) -> Result<Prepared, String> {
    let empty = PolicyRules {
        schema_version: SCHEMA_VERSION,
        paths: Default::default(),
        commands: Default::default(),
    };
    let generated = rules::render(rules.unwrap_or(&empty))?;
    let previous = match read_if_exists(&target.state_path)? {
        Some(text) => serde_json::from_str(&text).map_err(|error| {
            format!(
                "invalid Igris state {}: {error}",
                target.state_path.display()
            )
        })?,
        None => Owned::default(),
    };
    let current = read_if_exists(&target.settings_path)?;
    let plan = settings::plan(current.as_deref(), &previous, &generated)
        .map_err(|error| format!("{}: {error}", target.settings_path.display()))?;
    Ok(Prepared {
        plan,
        git: git_status(target)?,
        previous,
    })
}

/// Writes a prepared change. Refuses when Git would track the settings file:
/// generated rules name other contexts and must not reach a shared repository.
pub fn write(target: &Target, prepared: &Prepared) -> Result<(), String> {
    if prepared.git == GitStatus::NotIgnored {
        return Err(format!(
            "refusing to write {}: Git does not ignore it, so generated rules could be committed; \
             add `.claude/settings.local.json` to the project's .gitignore or your global excludes",
            target.settings_path.display()
        ));
    }
    if prepared.plan.changes_nothing() {
        return Ok(());
    }
    // Record the union first: if writing the settings fails, no rule Igris
    // added is ever mistaken for a rule a person wrote.
    let mut union = prepared.previous.clone();
    for rule in &prepared.plan.owned.deny {
        if !union.deny.contains(rule) {
            union.deny.push(rule.clone());
        }
    }
    for rule in &prepared.plan.owned.ask {
        if !union.ask.contains(rule) {
            union.ask.push(rule.clone());
        }
    }
    write_state(&target.state_path, &union)?;
    write_atomically(&target.settings_path, &prepared.plan.settings)?;
    write_state(&target.state_path, &prepared.plan.owned)
}

fn write_state(path: &Path, owned: &Owned) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(owned)
        .map_err(|error| format!("cannot serialize Igris state: {error}"))?;
    text.push('\n');
    write_atomically(path, &text)
}

fn write_atomically(path: &Path, contents: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    let temporary = path.with_extension("igris-tmp");
    fs::write(&temporary, contents)
        .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
    fs::rename(&temporary, path)
        .map_err(|error| format!("cannot replace {}: {error}", path.display()))
}

fn read_if_exists(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

fn git_status(target: &Target) -> Result<GitStatus, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(&target.project_root)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if !output.status.success() {
        return Ok(GitStatus::NotARepository);
    }
    let status = Command::new("git")
        .arg("-C")
        .arg(&target.project_root)
        .args(["check-ignore", "-q", "--"])
        .arg(&target.settings_path)
        .status()
        .map_err(|error| format!("cannot run git: {error}"))?;
    match status.code() {
        Some(0) => Ok(GitStatus::Ignored),
        Some(1) => Ok(GitStatus::NotIgnored),
        _ => Err(format!(
            "git check-ignore failed for {}",
            target.settings_path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use igris_core::domain::policy::{CommandRules, PathRules};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("igris-claude-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?} failed");
    }

    fn policy() -> PolicyRules {
        PolicyRules {
            schema_version: SCHEMA_VERSION,
            paths: PathRules {
                deny: vec!["C:/Projects/OBAAS/**".to_owned()],
            },
            commands: CommandRules {
                ask: vec!["git push*".to_owned()],
                deny: Vec::new(),
            },
        }
    }

    fn setup(name: &str) -> (TempDir, Target) {
        let dir = TempDir::new(name);
        let project = dir.0.join("project");
        fs::create_dir_all(&project).expect("project dir");
        let target = Target::new(&project, &dir.0.join("state"), "app").expect("target");
        (dir, target)
    }

    #[test]
    fn the_target_points_at_the_project_local_settings() {
        let (dir, target) = setup("target");
        assert_eq!(
            target.settings_path,
            dir.0
                .join("project")
                .join(".claude")
                .join("settings.local.json")
        );
        assert_eq!(
            target.state_path,
            dir.0.join("state").join("claude-code").join("app.json")
        );
    }

    #[test]
    fn an_unsafe_project_id_is_rejected() {
        let dir = TempDir::new("unsafe-id");
        assert!(Target::new(&dir.0, &dir.0, "../app").is_err());
    }

    #[test]
    fn preparing_writes_nothing() {
        let (_dir, target) = setup("dry-run");
        let prepared = prepare(&target, Some(&policy())).expect("prepare");
        assert!(!prepared.plan.added.is_empty());
        assert!(!target.settings_path.exists());
        assert!(!target.state_path.exists());
    }

    #[test]
    fn outside_a_git_repository_the_rules_and_ownership_are_written() {
        let (_dir, target) = setup("no-repo");
        let prepared = prepare(&target, Some(&policy())).expect("prepare");
        assert_eq!(prepared.git, GitStatus::NotARepository);
        write(&target, &prepared).expect("write");
        let settings = fs::read_to_string(&target.settings_path).expect("settings");
        assert!(
            settings.contains("Read(//c/Projects/OBAAS/**)"),
            "{settings}"
        );
        assert!(target.state_path.exists());
        let again = prepare(&target, Some(&policy())).expect("prepare again");
        assert!(again.plan.changes_nothing());
    }

    #[test]
    fn a_settings_file_git_would_track_is_refused() {
        let (_dir, target) = setup("tracked");
        git(&target.project_root, &["init", "-q"]);
        git(
            &target.project_root,
            &["config", "core.excludesFile", "/dev/null/none"],
        );
        let prepared = prepare(&target, Some(&policy())).expect("prepare");
        assert_eq!(prepared.git, GitStatus::NotIgnored);
        let error = write(&target, &prepared).expect_err("must refuse");
        assert!(
            error.contains("gitignore") || error.contains("ignored"),
            "{error}"
        );
        assert!(!target.settings_path.exists());
    }

    #[test]
    fn a_settings_file_git_ignores_is_written() {
        let (_dir, target) = setup("ignored");
        git(&target.project_root, &["init", "-q"]);
        fs::write(
            target.project_root.join(".gitignore"),
            ".claude/settings.local.json\n",
        )
        .expect("gitignore");
        let prepared = prepare(&target, Some(&policy())).expect("prepare");
        assert_eq!(prepared.git, GitStatus::Ignored);
        write(&target, &prepared).expect("write");
        assert!(target.settings_path.exists());
    }

    #[test]
    fn without_a_policy_rules_igris_added_are_removed() {
        let (_dir, target) = setup("removed");
        let prepared = prepare(&target, Some(&policy())).expect("prepare");
        write(&target, &prepared).expect("write");
        let cleared = prepare(&target, None).expect("prepare without policy");
        assert_eq!(cleared.plan.removed.len(), 3);
        write(&target, &cleared).expect("write");
        let settings = fs::read_to_string(&target.settings_path).expect("settings");
        assert!(!settings.contains("OBAAS"), "{settings}");
    }
}
