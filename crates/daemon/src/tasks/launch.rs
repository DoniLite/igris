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
    let executor = executors
        .iter()
        .find(|executor| executor.harness == request.harness)
        .ok_or_else(|| {
            Refusal::Invalid(format!(
                "no executor for `{}`; known: {}",
                request.harness,
                executors
                    .iter()
                    .map(|executor| executor.harness.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;
    let program = program::find(&executor.program)
        .ok_or_else(|| Refusal::Failed(format!("`{}` is not on PATH", executor.program)))?;
    let settings = registry.executors.get(&request.harness);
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
        executor: executor.clone(),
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
}
