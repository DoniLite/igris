//! Preparing a launched task: the request checked against the registry
//! and the owner's executor settings, and its Git worktree created.

use igris::adapters::{clock, program, worktree};
use igris::domain::registry::Registry;
use igris::domain::task::{self, DEFAULT_TIME_LIMIT, Executor, Task, TaskKind, TaskStatus};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What a requester asks for. `organization`, when given, is the scope the
/// requester is limited to: an agent's own organization.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub harness: String,
    pub project: String,
    pub title: String,
    pub instruction: String,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub organization: Option<String>,
    #[serde(default)]
    pub created_by: Option<String>,
    /// A cancel then waits for a person to confirm it.
    #[serde(default)]
    pub protected: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Invalid(String),
    NotFound(String),
    Failed(String),
}

/// Everything needed to start one task.
pub struct Launch {
    pub task: Task,
    pub executor: Executor,
    pub program: PathBuf,
    /// The owner's extra arguments from `[executors.<harness>]`.
    pub extra: Vec<String>,
    pub workdir: PathBuf,
    pub instruction: String,
    pub time_limit: Duration,
    /// The local secrets of the project's scopes, given as variables and
    /// replaced by `[secret ID]` in everything the task returns. Never
    /// saved.
    pub secrets: Vec<igris::application::secrets::Given>,
    /// Why no secret could be given, for the task's log.
    pub secrets_note: Option<String>,
}

/// Gives the task the secrets of its project's scopes held on this node
/// (spec 0012): those of the project, its context or organization, or
/// `all`; never another context's.
pub fn give_secrets(
    launch: &mut Launch,
    registry: &Registry,
    registry_path: &Path,
    keystore: &dyn igris::application::secrets::Keystore,
) {
    let Some(root) = registry.space_root() else {
        return;
    };
    let Some(project) = registry
        .projects
        .iter()
        .find(|project| project.id == launch.task.project)
    else {
        return;
    };
    let state = registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("state");
    match igris::application::secrets::for_project(root, &state, keystore, project) {
        Ok(gift) => {
            launch.secrets = gift.given;
            if !gift.notes.is_empty() {
                launch.secrets_note = Some(gift.notes.join("; "));
            }
        }
        Err(message) => launch.secrets_note = Some(message),
    }
}

/// Checks a request against the registry and creates the task's worktree.
pub fn prepare(
    registry: &Registry,
    tasks_dir: &Path,
    executors: &[Executor],
    request: Request,
    random: u16,
) -> Result<Launch, Refusal> {
    task::validate_request(&request.title, &request.instruction).map_err(Refusal::Invalid)?;
    let project = registry
        .projects
        .iter()
        .find(|project| project.id == request.project)
        .ok_or_else(|| Refusal::NotFound(format!("no project `{}`", request.project)))?;
    if let Some(scope) = &request.organization
        && scope != &project.organization
    {
        // Answer as if it did not exist: a scoped requester does not learn
        // about other organizations' projects.
        return Err(Refusal::NotFound(format!(
            "no project `{}`",
            request.project
        )));
    }
    // An alias names the built-in harness it stands for.
    let mut request = request;
    if let Some(named) = executors
        .iter()
        .find(|executor| executor.aliases.contains(&request.harness))
    {
        request.harness = named.harness.clone();
    }
    // An executor the owner defines in the registry, read at each request,
    // comes first: it adds a harness or replaces a built-in's command.
    let defined = registry
        .executors
        .get(&request.harness)
        .and_then(|settings| settings.executor(&request.harness));
    let executor = defined
        .or_else(|| {
            executors
                .iter()
                .find(|executor| executor.harness == request.harness)
                .cloned()
        })
        .ok_or_else(|| {
            let mut known: Vec<&str> = executors
                .iter()
                .map(|executor| executor.harness.as_str())
                .chain(
                    registry
                        .executors
                        .iter()
                        .filter(|(_, settings)| !settings.command.is_empty())
                        .map(|(name, _)| name.as_str()),
                )
                .collect();
            known.sort_unstable();
            known.dedup();
            Refusal::Invalid(format!(
                "no executor for `{}`; known: {}",
                request.harness,
                known.join(", ")
            ))
        })?;
    // Never a program from a project or the current folder.
    let projects: Vec<PathBuf> = registry
        .projects
        .iter()
        .map(|project| PathBuf::from(&project.path))
        .collect();
    let program = program::find_trusted(&executor.program, &projects).ok_or_else(|| {
        Refusal::Failed(format!(
            "`{}` is not on PATH, outside the projects",
            executor.program
        ))
    })?;
    let settings = registry.executors.get(&request.harness);
    // What would bypass Igris's policies never passes, even from the owner,
    // even under another name for the same program.
    let stem = |program: &str| {
        Path::new(program)
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
    };
    let built_in = executors
        .iter()
        .find(|known| known.harness == request.harness)
        .or_else(|| {
            executors
                .iter()
                .find(|known| stem(&known.program) == stem(&executor.program))
        });
    if let Some(refused) = built_in.and_then(|built_in| {
        let mut given = executor.args.clone();
        given.extend(
            settings
                .map(|settings| settings.args.clone())
                .unwrap_or_default(),
        );
        task::refused_in(&built_in.refused, &given)
    }) {
        return Err(Refusal::Invalid(format!(
            "`{refused}` would bypass Igris's policies for {}: remove it from [executors.{}]",
            request.harness, request.harness
        )));
    }
    let now = clock::now();
    let id = task::task_id(&now, &request.harness, random);
    let dir = tasks_dir.join(&id);
    fs::create_dir_all(&dir)
        .map_err(|error| Refusal::Failed(format!("cannot create {}: {error}", dir.display())))?;
    let workdir = dir.join("worktree");
    let branch = format!("igris/task/{id}");
    let base = request.base.as_deref().unwrap_or("HEAD");
    worktree::add(Path::new(&project.path), &workdir, &branch, base).map_err(Refusal::Failed)?;
    Ok(Launch {
        task: Task {
            id,
            kind: TaskKind::Launched,
            harness: request.harness.clone(),
            project: project.id.clone(),
            organization: project.organization.clone(),
            title: request.title.trim().to_owned(),
            protected: request.protected,
            created_by: request.created_by.unwrap_or_else(|| "cli".to_owned()),
            parent: None,
            worktree: Some(workdir.display().to_string()),
            branch: Some(branch),
            status: TaskStatus::Queued,
            created: now,
            started: None,
            ended: None,
            result: None,
            exit_code: None,
            error: None,
            cancel_request: None,
        },
        executor,
        program,
        extra: settings
            .map(|settings| settings.args.clone())
            .unwrap_or_default(),
        workdir,
        instruction: request.instruction,
        time_limit: Duration::from_secs(
            settings
                .and_then(|settings| settings.time_limit)
                .unwrap_or(DEFAULT_TIME_LIMIT),
        ),
        secrets: Vec::new(),
        secrets_note: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::testing::*;
    use igris::domain::task::Output;

    #[test]
    fn owner_settings_apply_and_scoped_requests_stay_in_their_organization() {
        let (scratch, registry) = scratch(
            "prepare",
            "[executors.fake]\nargs = [\"--yolo\"]\ntime_limit = 60\n",
        );
        let executor = fake(&scratch.dir, "echo", "echo", Output::Text);
        let tasks_dir = scratch.dir.join("tasks");
        let executors = [executor];
        assert!(matches!(
            prepare(&registry, &tasks_dir, &executors, request(Some("other")), 3),
            Err(Refusal::NotFound(_))
        ));
        let mut unknown = request(None);
        unknown.harness = "codex".to_owned();
        assert!(matches!(
            prepare(&registry, &tasks_dir, &executors, unknown, 3),
            Err(Refusal::Invalid(_))
        ));
        let mut empty = request(None);
        empty.instruction = " ".to_owned();
        assert!(matches!(
            prepare(&registry, &tasks_dir, &executors, empty, 3),
            Err(Refusal::Invalid(_))
        ));
        let launch =
            prepare(&registry, &tasks_dir, &executors, request(Some("acme")), 3).expect("prepare");
        assert_eq!(launch.extra, ["--yolo"]);
        assert_eq!(launch.time_limit, Duration::from_secs(60));
        assert!(launch.workdir.join(".git").exists());
    }

    #[test]
    fn an_executor_defined_in_the_registry_runs_without_a_rebuild() {
        let (scratch, mut registry) = scratch("data-executor", "");
        let script = fake(&scratch.dir, "echo", "echo", Output::Text).program;
        registry.executors.insert(
            "scripted".to_owned(),
            igris::domain::registry::ExecutorConfig {
                command: vec![script.clone(), "--flag".to_owned()],
                input: Some(igris::domain::task::Input::LastArgument),
                ..Default::default()
            },
        );
        let tasks_dir = scratch.dir.join("tasks");
        let mut asked = request(None);
        asked.harness = "scripted".to_owned();
        let launch = prepare(&registry, &tasks_dir, &[], asked, 4).expect("prepare");
        assert_eq!(launch.executor.harness, "scripted");
        assert_eq!(launch.program, std::path::PathBuf::from(&script));
        assert_eq!(launch.executor.args, ["--flag"]);
        assert_eq!(launch.task.harness, "scripted");
        let mut unknown = request(None);
        unknown.harness = "nope".to_owned();
        let Err(Refusal::Invalid(message)) = prepare(&registry, &tasks_dir, &[], unknown, 5) else {
            panic!("an unknown executor was accepted");
        };
        assert!(message.contains("scripted"), "{message}");
    }

    #[test]
    fn a_registry_command_replaces_a_built_in_executor() {
        let (scratch, mut registry) = scratch("override-executor", "");
        let built_in = fake(&scratch.dir, "echo", "echo", Output::Text);
        let mut command = vec![built_in.program.clone(), "--fixed".to_owned()];
        registry.executors.insert(
            "fake".to_owned(),
            igris::domain::registry::ExecutorConfig {
                command: std::mem::take(&mut command),
                ..Default::default()
            },
        );
        let launch = prepare(
            &registry,
            &scratch.dir.join("tasks"),
            &[built_in],
            request(None),
            6,
        )
        .expect("prepare");
        assert_eq!(launch.executor.args, ["--fixed"]);
    }

    #[test]
    fn an_alias_names_the_harness_and_refused_arguments_never_pass() {
        let (scratch, mut registry) = scratch("refused", "");
        let mut built_in = fake(&scratch.dir, "echo", "echo", Output::Text);
        built_in.aliases = vec!["fk".to_owned()];
        built_in.refused = vec![
            "--dangerously-skip-permissions".to_owned(),
            "--mode=auto".to_owned(),
        ];
        let tasks_dir = scratch.dir.join("tasks");
        let mut aliased = request(None);
        aliased.harness = "fk".to_owned();
        let launch = prepare(
            &registry,
            &tasks_dir,
            std::slice::from_ref(&built_in),
            aliased,
            7,
        )
        .expect("alias");
        assert_eq!(launch.task.harness, "fake");
        assert!(launch.task.id.contains("-fake-"), "{}", launch.task.id);
        // From the owner's extra arguments...
        registry.executors.insert(
            "fake".to_owned(),
            igris::domain::registry::ExecutorConfig {
                args: vec!["--mode".to_owned(), "auto".to_owned()],
                ..Default::default()
            },
        );
        let refused = prepare(
            &registry,
            &tasks_dir,
            std::slice::from_ref(&built_in),
            request(None),
            8,
        );
        assert!(
            matches!(refused, Err(Refusal::Invalid(ref message)) if message.contains("--mode=auto"))
        );
        // ...and from a command that replaces the built-in.
        registry.executors.insert(
            "fake".to_owned(),
            igris::domain::registry::ExecutorConfig {
                command: vec![
                    built_in.program.clone(),
                    "--dangerously-skip-permissions".to_owned(),
                ],
                ..Default::default()
            },
        );
        let mut by_alias = request(None);
        by_alias.harness = "fk".to_owned();
        let refused = prepare(
            &registry,
            &tasks_dir,
            std::slice::from_ref(&built_in),
            by_alias,
            9,
        );
        assert!(
            matches!(refused, Err(Refusal::Invalid(_))),
            "a replaced command bypassed the refusal"
        );
        // ...and from another name for the same program.
        registry.executors.insert(
            "mine".to_owned(),
            igris::domain::registry::ExecutorConfig {
                command: vec![
                    built_in.program.clone(),
                    "--dangerously-skip-permissions".to_owned(),
                ],
                ..Default::default()
            },
        );
        let mut renamed = request(None);
        renamed.harness = "mine".to_owned();
        let refused = prepare(
            &registry,
            &tasks_dir,
            std::slice::from_ref(&built_in),
            renamed,
            10,
        );
        assert!(
            matches!(refused, Err(Refusal::Invalid(_))),
            "a renamed executor bypassed the refusal"
        );
    }
}
