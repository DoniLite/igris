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
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub harness: String,
    /// Empty for a context task.
    #[serde(default)]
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
    /// The group of tasks launched together it belongs to (spec 0014 M1).
    #[serde(default)]
    pub group: Option<String>,
    /// Why it was sent to this node, when a node was chosen for it.
    #[serde(default)]
    pub route: Option<String>,
    /// A model profile id from the executing node's workspace (spec 0023);
    /// never a model string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The project's remote as the requesting node knows it; a peer
    /// refuses a project id that is another repository there (spec 0022).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// A context of this node's workspace to work for, with no project
    /// (spec 0027 C3); exclusive with `project`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

/// The project MCP files a context task's folder gets from its context's
/// folder of the workspace, as `igris setup` wrote them there.
const PLACE_FILES: &[&str] = &[
    ".mcp.json",
    ".codex/config.toml",
    "opencode.json",
    ".agents/mcp_config.json",
];

/// Copies the context's project files from `folder` into `workdir`; never
/// through a link.
fn copy_place_files(folder: &Path, workdir: &Path) -> Result<(), String> {
    fs::create_dir_all(workdir)
        .map_err(|error| format!("cannot create {}: {error}", workdir.display()))?;
    for name in PLACE_FILES {
        let from = folder.join(name);
        if !fs::symlink_metadata(&from).is_ok_and(|metadata| metadata.is_file()) {
            continue;
        }
        let to = workdir.join(name);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        fs::copy(&from, &to).map_err(|error| format!("cannot copy {}: {error}", from.display()))?;
    }
    Ok(())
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
    /// Policy rules the harness could not take for this task.
    pub policy_gaps: Vec<String>,
}

/// Gives the task the secrets of its project's scopes held on this node
/// (spec 0012): those of the project, its context or organization, or
/// `all`; never another context's.
pub fn give_secrets(
    launch: &mut Launch,
    registry: &Registry,
    state_dir: &Path,
    keystore: &dyn igris::application::secrets::Keystore,
) {
    let Some(root) = registry.space_root() else {
        return;
    };
    let place = (launch.task.project == igris::domain::context::CONTEXT_PLACE)
        .then(|| {
            igris::application::context::context_place_named(root, &launch.task.organization)
                .ok()
                .flatten()
        })
        .flatten();
    let Some(project) = place.as_ref().or_else(|| {
        registry
            .projects
            .iter()
            .find(|project| project.id == launch.task.project)
    }) else {
        return;
    };
    match igris::application::secrets::for_project(root, state_dir, keystore, project) {
        Ok(gift) => {
            launch.secrets = gift.given;
            if !gift.notes.is_empty() {
                launch.secrets_note = Some(gift.notes.join("; "));
            }
        }
        Err(message) => launch.secrets_note = Some(message),
    }
}

/// The policies that hold in a task of `project`: its organization's, and
/// the project's own with their paths anchored at the task's worktree;
/// then the project's policy files not applied, and why.
fn task_policies(
    policies_dir: &Path,
    project: &igris::domain::registry::Project,
    workdir: &Path,
) -> Result<(Vec<igris::domain::policy::PolicyRules>, Vec<String>), String> {
    let mut rules: Vec<_> =
        igris::application::policy::load_rules(policies_dir, &project.organization)?
            .into_iter()
            .collect();
    // A context place has no project policies.
    if igris::application::context::is_context_place(project) {
        return Ok((rules, Vec::new()));
    }
    let own = igris::application::project_files::policy_rules(Path::new(&project.path), workdir);
    rules.extend(own.rules);
    Ok((rules, own.skipped))
}

/// Checks a request against the registry and creates the task's worktree.
pub fn prepare(
    registry: &Registry,
    tasks_dir: &Path,
    policies_dir: &Path,
    executors: &[Executor],
    request: Request,
    random: u16,
) -> Result<Launch, Refusal> {
    prepare_with_shared(
        registry,
        tasks_dir,
        policies_dir,
        executors,
        request,
        random,
        &|_| Vec::new(),
    )
}

/// [`prepare`], where a requested model profile may also be one that
/// `shared` gives for the project (spec 0029 O2): its organization's
/// shares. A profile of this node's workspace with the same id comes first.
pub fn prepare_with_shared(
    registry: &Registry,
    tasks_dir: &Path,
    policies_dir: &Path,
    executors: &[Executor],
    request: Request,
    random: u16,
    shared: &dyn Fn(&igris::domain::registry::Project) -> Vec<igris::domain::task_model::TaskModel>,
) -> Result<Launch, Refusal> {
    task::validate_request(&request.title, &request.instruction).map_err(Refusal::Invalid)?;
    if let Some(group) = &request.group
        && !task::is_group_name(group)
    {
        return Err(Refusal::Invalid(format!(
            "group `{group}` is not a plain name of at most 64 letters, digits, `-`, `_`, or `.`"
        )));
    }
    let place = match &request.context {
        Some(_) if !request.project.is_empty() => {
            return Err(Refusal::Invalid(
                "name a project or a context, not both".to_owned(),
            ));
        }
        Some(id) => Some(
            registry
                .space_root()
                .map(|space| igris::application::context::context_place_named(space, id))
                .transpose()
                .map_err(Refusal::Failed)?
                .flatten()
                .ok_or_else(|| Refusal::NotFound(format!("no context `{id}`")))?,
        ),
        None => None,
    };
    let project = match &place {
        Some(place) => place,
        None => registry
            .projects
            .iter()
            .find(|project| project.id == request.project)
            .ok_or_else(|| Refusal::NotFound(format!("no project `{}`", request.project)))?,
    };
    let named = request.context.as_deref().map_or_else(
        || format!("no project `{}`", request.project),
        |id| format!("no context `{id}`"),
    );
    if let Some(scope) = &request.organization
        && scope != &project.organization
    {
        // Answer as if it did not exist: a scoped requester does not learn
        // about other organizations' projects or contexts.
        return Err(Refusal::NotFound(named));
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
    // The same file under another name or through a link is the same
    // harness.
    let resolved = |program: &Path| fs::canonicalize(program).ok();
    let this_program = resolved(&program);
    let built_in = executors
        .iter()
        .find(|known| known.harness == request.harness)
        .or_else(|| {
            executors.iter().find(|known| {
                stem(&known.program) == stem(&executor.program)
                    || this_program.is_some()
                        && program::find_trusted(&known.program, &projects)
                            .and_then(|found| resolved(&found))
                            == this_program
            })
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
    // A profile names what this node's owner listed; the string it maps to
    // goes to the harness with its flag, never anything from the request.
    let model_args = match &request.model {
        Some(profile) => model_args(registry, &executor, profile, &shared(project))?,
        None => Vec::new(),
    };
    let now = clock::now();
    let id = task::task_id(&now, &request.harness, random);
    let dir = tasks_dir.join(&id);
    fs::create_dir_all(&dir)
        .map_err(|error| Refusal::Failed(format!("cannot create {}: {error}", dir.display())))?;
    let workdir = dir.join(if place.is_some() { "place" } else { "worktree" });
    let mut extra = Vec::new();
    let mut policy_gaps = Vec::new();
    // A task runs outside the project's folder, where the harness's hooks
    // see no project: the policies go to the harness with the task.
    if let Some(policy_args) = built_in.and_then(|known| known.policy_args) {
        let given = task_policies(policies_dir, project, &workdir)
            .and_then(|(rules, skipped)| policy_args(&rules, &dir).map(|policy| (policy, skipped)));
        match given {
            Ok((policy, skipped)) => {
                // Igris's first, so an owner's flag never takes them as its value.
                extra = policy.args;
                policy_gaps = skipped;
                policy_gaps.extend(policy.gaps);
            }
            Err(message) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(Refusal::Failed(format!(
                    "the policies of `{}` cannot reach {}: {message}",
                    project.id, request.harness
                )));
            }
        }
    }
    let branch = format!("igris/task/{id}");
    let base = request.base.as_deref().unwrap_or("HEAD");
    extra.extend(
        settings
            .map(|settings| settings.args.clone())
            .unwrap_or_default(),
    );
    extra.extend(model_args);
    let made = match &place {
        Some(place) => copy_place_files(Path::new(&place.path), &workdir),
        None => worktree::add(Path::new(&project.path), &workdir, &branch, base),
    };
    if let Err(message) = made {
        let _ = fs::remove_dir_all(&dir);
        return Err(Refusal::Failed(message));
    }
    let branch = place.is_none().then_some(branch);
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
            branch,
            status: TaskStatus::Queued,
            created: now,
            started: None,
            ended: None,
            result: None,
            exit_code: None,
            error: None,
            cancel_request: None,
            group: request.group,
            route: request.route.map(|route| task::clip_note(&route)),
            model: request.model,
        },
        executor,
        program,
        extra,
        workdir,
        instruction: request.instruction,
        time_limit: Duration::from_secs(
            settings
                .and_then(|settings| settings.time_limit)
                .unwrap_or(DEFAULT_TIME_LIMIT),
        ),
        secrets: Vec::new(),
        secrets_note: None,
        policy_gaps,
    })
}

/// What this node runs, for peers and the fleet (spec 0023): each harness
/// whose program is here, with the model profiles it offers for it (none
/// when the harness takes no model flag). An executor the owner defines in
/// the registry comes first, as at launch.
pub fn offers(
    registry: &Registry,
    executors: &[Executor],
    found: &dyn Fn(&str) -> bool,
) -> std::collections::BTreeMap<String, Vec<String>> {
    let models = registry
        .space_root()
        .and_then(|root| igris::application::task_models::list(root).ok())
        .unwrap_or_default();
    let mut names: Vec<String> = executors
        .iter()
        .map(|executor| executor.harness.clone())
        .chain(registry.executors.keys().cloned())
        .collect();
    names.sort();
    names.dedup();
    let mut offered = std::collections::BTreeMap::new();
    for name in names {
        let executor = registry
            .executors
            .get(&name)
            .and_then(|settings| settings.executor(&name))
            .or_else(|| {
                executors
                    .iter()
                    .find(|known| known.harness == name)
                    .cloned()
            });
        let Some(executor) = executor else { continue };
        if !found(&executor.program) {
            continue;
        }
        let profiles = if executor.model_flag.is_some() {
            models
                .iter()
                .filter(|model| model.harnesses.contains_key(&name))
                .map(|model| model.id.clone())
                .collect()
        } else {
            Vec::new()
        };
        offered.insert(name, profiles);
    }
    offered
}

/// The model flag and string for `profile` from this node's workspace,
/// or why this node does not run it for the executor's harness.
fn model_args(
    registry: &Registry,
    executor: &Executor,
    profile: &str,
    shared: &[igris::domain::task_model::TaskModel],
) -> Result<Vec<String>, Refusal> {
    if !igris::domain::task_model::is_profile_id(profile) {
        return Err(Refusal::Invalid(format!(
            "model profile `{profile}` is not a plain name: a request names a profile, never a model"
        )));
    }
    let mut models = registry
        .space_root()
        .map(igris::application::task_models::list)
        .transpose()
        .map_err(Refusal::Failed)?
        .unwrap_or_default();
    for model in shared {
        if !models.iter().any(|own| own.id == model.id) {
            models.push(model.clone());
        }
    }
    let harness = &executor.harness;
    let Some(value) = models
        .iter()
        .find(|model| model.id == profile)
        .and_then(|model| model.harnesses.get(harness))
    else {
        let offered: Vec<&str> = models
            .iter()
            .filter(|model| model.harnesses.contains_key(harness))
            .map(|model| model.id.as_str())
            .collect();
        let offered = if offered.is_empty() {
            "none".to_owned()
        } else {
            offered.join(", ")
        };
        return Err(Refusal::Invalid(format!(
            "this node does not offer `{profile}` for {harness}; it offers: {offered}"
        )));
    };
    let Some(flag) = &executor.model_flag else {
        return Err(Refusal::Invalid(format!(
            "{harness} takes no model here: declare `model_flag` in [executors.{harness}]"
        )));
    };
    Ok(vec![flag.clone(), value.clone()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::testing::*;
    use igris::domain::task::Output;

    #[test]
    fn a_task_keeps_its_group_and_the_reason_it_was_routed_here() {
        let (scratch, registry) = scratch("group", "");
        let executors = [fake(&scratch.dir, "echo", "echo", Output::Text)];
        let prepare_with = |group: Option<&str>, route: Option<String>, suffix: u16| {
            let mut asked = request(None);
            asked.group = group.map(str::to_owned);
            asked.route = route;
            prepare(
                &registry,
                &scratch.dir.join("tasks"),
                &scratch.dir.join("policies"),
                &executors,
                asked,
                suffix,
            )
        };
        let launch = prepare_with(Some("release-1"), Some("auto: 0 running".to_owned()), 11)
            .expect("prepare");
        assert_eq!(launch.task.group.as_deref(), Some("release-1"));
        assert_eq!(launch.task.route.as_deref(), Some("auto: 0 running"));
        assert!(matches!(
            prepare_with(Some("not a name"), None, 12),
            Err(Refusal::Invalid(_))
        ));
        let long = prepare_with(None, Some("x".repeat(2000)), 13).expect("prepare");
        assert!(long.task.route.expect("route").len() <= 300);
    }

    #[test]
    fn a_node_offers_the_profiles_of_the_harnesses_it_can_run() {
        let (scratch, mut registry) = scratch(
            "offers",
            "[executors.aider]\ncommand = [\"aider\"]\nmodel_flag = \"--model\"\n[executors.plain]\ncommand = [\"plain\"]\n",
        );
        let space = scratch.dir.join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("workspace");
        fs::create_dir_all(space.join("models")).expect("models");
        fs::write(
            space.join("models/kimi.toml"),
            "type = \"model\"\nschema = 1\nid = \"kimi\"\n[harnesses]\nfake = \"k\"\naider = \"k\"\nplain = \"k\"\nmissing = \"k\"\n",
        )
        .expect("kimi");
        registry.workspace = Some(igris::domain::registry::WorkspaceConfig {
            path: space.display().to_string(),
            remote: None,
            keep_days: None,
            auto_sync: None,
        });
        let mut flagged = fake(&scratch.dir, "echo", "echo", Output::Text);
        flagged.model_flag = Some("--model".to_owned());
        let mut missing = flagged.clone();
        missing.harness = "missing".to_owned();
        missing.program = "nowhere".to_owned();
        let program = flagged.program.clone();
        let found = |name: &str| name == program || name == "aider" || name == "plain";
        let offered = offers(&registry, &[flagged, missing], &found);
        assert_eq!(offered["fake"], ["kimi"]);
        assert_eq!(offered["aider"], ["kimi"]);
        assert!(offered["plain"].is_empty(), "runs, but takes no model");
        assert!(!offered.contains_key("missing"), "not installed");
    }

    #[test]
    fn a_model_profile_reaches_the_harness_as_two_arguments_resolved_here() {
        let (scratch, mut registry) = scratch("model", "[executors.fake]\nargs = [\"--owner\"]\n");
        let space = scratch.dir.join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("workspace");
        fs::create_dir_all(space.join("models")).expect("models");
        fs::write(
            space.join("models/kimi.toml"),
            "type = \"model\"\nschema = 1\nid = \"kimi\"\n[harnesses]\nfake = \"kimi-k2\"\n",
        )
        .expect("kimi");
        fs::write(
            space.join("models/opus.toml"),
            "type = \"model\"\nschema = 1\nid = \"opus\"\n[harnesses]\nclaude-code = \"opus\"\n",
        )
        .expect("opus");
        registry.workspace = Some(igris::domain::registry::WorkspaceConfig {
            path: space.display().to_string(),
            remote: None,
            keep_days: None,
            auto_sync: None,
        });
        let mut flagged = fake(&scratch.dir, "echo", "echo", Output::Text);
        flagged.model_flag = Some("--model".to_owned());
        let prepare_with = |executor: &Executor, model: Option<&str>, suffix: u16| {
            let mut asked = request(None);
            asked.model = model.map(str::to_owned);
            prepare(
                &registry,
                &scratch.dir.join("tasks"),
                &scratch.dir.join("policies"),
                std::slice::from_ref(executor),
                asked,
                suffix,
            )
        };
        let launch = prepare_with(&flagged, Some("kimi"), 21).expect("prepare");
        assert_eq!(launch.extra, ["--owner", "--model", "kimi-k2"]);
        assert_eq!(launch.task.model.as_deref(), Some("kimi"));
        let plain = prepare_with(&flagged, None, 22).expect("prepare");
        assert_eq!(plain.extra, ["--owner"], "no profile, no model flag");
        assert_eq!(plain.task.model, None);
        match prepare_with(&flagged, Some("opus"), 23) {
            Err(Refusal::Invalid(message)) => assert!(
                message.contains("does not offer `opus` for fake")
                    && message.contains("it offers: kimi"),
                "{message}"
            ),
            other => panic!("{:?}", other.err()),
        }
        let unflagged = fake(&scratch.dir, "echo", "echo", Output::Text);
        match prepare_with(&unflagged, Some("kimi"), 24) {
            Err(Refusal::Invalid(message)) => assert!(message.contains("model_flag"), "{message}"),
            other => panic!("{:?}", other.err()),
        }
        match prepare_with(&flagged, Some("--yolo"), 25) {
            Err(Refusal::Invalid(message)) => assert!(message.contains("profile"), "{message}"),
            other => panic!("{:?}", other.err()),
        }
    }

    #[test]
    fn a_profile_shared_with_the_project_runs_and_one_s_own_comes_first() {
        let (scratch, mut registry) = scratch("shared-model", "");
        let space = scratch.dir.join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("workspace");
        fs::create_dir_all(space.join("models")).expect("models");
        fs::write(
            space.join("models/kimi.toml"),
            "type = \"model\"\nschema = 1\nid = \"kimi\"\n[harnesses]\nfake = \"kimi-k2\"\n",
        )
        .expect("kimi");
        registry.workspace = Some(igris::domain::registry::WorkspaceConfig {
            path: space.display().to_string(),
            remote: None,
            keep_days: None,
            auto_sync: None,
        });
        let project = registry.projects[0].id.clone();
        let shared = |asked: &igris::domain::registry::Project| {
            if asked.id != project {
                return Vec::new();
            }
            ["kimi = \"shared-kimi\"", "glm = \"glm-4\""]
                .iter()
                .map(|line| {
                    let (id, _) = line.split_once(' ').expect("line");
                    igris::domain::task_model::parse(&format!(
                        "type = \"model\"\nschema = 1\nid = \"{id}\"\n[harnesses]\nfake = {}\n",
                        line.split_once("= ").expect("value").1
                    ))
                    .expect("profile")
                })
                .collect()
        };
        let mut flagged = fake(&scratch.dir, "echo", "echo", Output::Text);
        flagged.model_flag = Some("--model".to_owned());
        let launch_with = |model: &str, suffix: u16| {
            let mut asked = request(None);
            asked.model = Some(model.to_owned());
            prepare_with_shared(
                &registry,
                &scratch.dir.join("tasks"),
                &scratch.dir.join("policies"),
                std::slice::from_ref(&flagged),
                asked,
                suffix,
                &shared,
            )
        };
        assert_eq!(
            launch_with("glm", 31).expect("shared").extra,
            ["--model", "glm-4"]
        );
        assert_eq!(
            launch_with("kimi", 32).expect("own").extra,
            ["--model", "kimi-k2"],
            "the person's own profile comes first"
        );
        match launch_with("opus", 33) {
            Err(Refusal::Invalid(message)) => {
                assert!(message.ends_with("it offers: kimi, glm"), "{message}")
            }
            other => panic!("{:?}", other.err()),
        }
        let mut alone = request(None);
        alone.model = Some("glm".to_owned());
        assert!(
            prepare(
                &registry,
                &scratch.dir.join("tasks"),
                &scratch.dir.join("policies"),
                std::slice::from_ref(&flagged),
                alone,
                34,
            )
            .is_err(),
            "without the project's shares, no shared profile"
        );
    }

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
            prepare(
                &registry,
                &tasks_dir,
                &scratch.dir.join("policies"),
                &executors,
                request(Some("other")),
                3
            ),
            Err(Refusal::NotFound(_))
        ));
        let mut unknown = request(None);
        unknown.harness = "codex".to_owned();
        assert!(matches!(
            prepare(
                &registry,
                &tasks_dir,
                &scratch.dir.join("policies"),
                &executors,
                unknown,
                3
            ),
            Err(Refusal::Invalid(_))
        ));
        let mut empty = request(None);
        empty.instruction = " ".to_owned();
        assert!(matches!(
            prepare(
                &registry,
                &tasks_dir,
                &scratch.dir.join("policies"),
                &executors,
                empty,
                3
            ),
            Err(Refusal::Invalid(_))
        ));
        let launch = prepare(
            &registry,
            &tasks_dir,
            &scratch.dir.join("policies"),
            &executors,
            request(Some("acme")),
            3,
        )
        .expect("prepare");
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
        let launch = prepare(
            &registry,
            &tasks_dir,
            &scratch.dir.join("policies"),
            &[],
            asked,
            4,
        )
        .expect("prepare");
        assert_eq!(launch.executor.harness, "scripted");
        assert_eq!(launch.program, std::path::PathBuf::from(&script));
        assert_eq!(launch.executor.args, ["--flag"]);
        assert_eq!(launch.task.harness, "scripted");
        let mut unknown = request(None);
        unknown.harness = "nope".to_owned();
        let Err(Refusal::Invalid(message)) = prepare(
            &registry,
            &tasks_dir,
            &scratch.dir.join("policies"),
            &[],
            unknown,
            5,
        ) else {
            panic!("an unknown executor was accepted");
        };
        assert!(message.contains("scripted"), "{message}");
    }

    /// A harness that receives policies as arguments: the denied paths and
    /// commands, and the folder it may write into.
    fn rules_as_args(
        rules: &[igris::domain::policy::PolicyRules],
        task_dir: &Path,
    ) -> Result<task::TaskPolicy, String> {
        let mut args = vec!["--rules".to_owned()];
        for rules in rules {
            args.extend(rules.paths.deny.iter().cloned());
            args.extend(rules.commands.deny.iter().cloned());
        }
        args.push(task_dir.display().to_string());
        Ok(task::TaskPolicy {
            args,
            gaps: vec!["one rule it cannot take".to_owned()],
        })
    }

    fn refusing(
        _rules: &[igris::domain::policy::PolicyRules],
        _task_dir: &Path,
    ) -> Result<task::TaskPolicy, String> {
        Err("cannot read the person's rules".to_owned())
    }

    #[test]
    fn a_task_carries_its_projects_policies_when_the_harness_takes_them() {
        let (scratch, mut registry) = scratch("policies", "[executors.fake]\nargs = [\"--own\"]\n");
        let policies = scratch.dir.join("policies");
        fs::create_dir_all(&policies).expect("policies");
        fs::write(
            policies.join("acme.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"/srv/other/**\"]\n[commands]\ndeny = [\"rm -rf*\"]\n",
        )
        .expect("organization policy");
        fs::write(
            policies.join("beta.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"/beta/**\"]\n",
        )
        .expect("another organization's policy");
        let checkout = PathBuf::from(&registry.projects[0].path);
        fs::create_dir_all(checkout.join(".igris/policies")).expect("project policies");
        fs::write(
            checkout.join(".igris/policies/data.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"data/**\"]\n",
        )
        .expect("project policy");
        fs::write(
            checkout.join(".igris/policies/broken.toml"),
            "schema_version = [\n",
        )
        .expect("broken project policy");
        let mut built_in = fake(&scratch.dir, "echo", "echo", Output::Text);
        built_in.policy_args = Some(rules_as_args);
        let launch = prepare(
            &registry,
            &scratch.dir.join("tasks"),
            &policies,
            std::slice::from_ref(&built_in),
            request(None),
            11,
        )
        .expect("prepare");
        let task_dir = launch.workdir.parent().expect("task folder").to_path_buf();
        let anchored = format!(
            "{}/data/**",
            igris::domain::path::normalize(&launch.workdir.display().to_string())
        );
        assert_eq!(
            launch.extra,
            [
                // Igris's first, so an owner's flag never takes them as its value.
                "--rules".to_owned(),
                "/srv/other/**".to_owned(),
                "rm -rf*".to_owned(),
                anchored,
                task_dir.display().to_string(),
                "--own".to_owned(),
            ]
        );
        assert_eq!(launch.policy_gaps.len(), 2, "{:?}", launch.policy_gaps);
        assert!(launch.policy_gaps[0].contains("broken.toml"));
        assert_eq!(launch.policy_gaps[1], "one rule it cannot take");

        // A command the owner puts in its place still gets the policies.
        registry.executors.insert(
            "fake".to_owned(),
            igris::domain::registry::ExecutorConfig {
                command: vec![built_in.program.clone()],
                ..Default::default()
            },
        );
        let replaced = prepare(
            &registry,
            &scratch.dir.join("tasks"),
            &policies,
            std::slice::from_ref(&built_in),
            request(None),
            12,
        )
        .expect("prepare");
        assert_eq!(replaced.extra[0], "--rules");

        // A harness without the seam gets nothing more.
        built_in.policy_args = None;
        registry.executors.clear();
        let plain = prepare(
            &registry,
            &scratch.dir.join("tasks"),
            &policies,
            std::slice::from_ref(&built_in),
            request(None),
            13,
        )
        .expect("prepare");
        assert!(plain.extra.is_empty(), "{:?}", plain.extra);
    }

    #[test]
    fn a_task_whose_policies_cannot_reach_the_harness_is_refused() {
        let (scratch, registry) = scratch("policies-refused", "");
        let policies = scratch.dir.join("policies");
        fs::create_dir_all(&policies).expect("policies");
        fs::write(
            policies.join("acme.toml"),
            "schema_version = 1\n[commands]\ndeny = [\"rm*\"]\n",
        )
        .expect("policy");
        let mut built_in = fake(&scratch.dir, "echo", "echo", Output::Text);
        built_in.policy_args = Some(refusing);
        let tasks_dir = scratch.dir.join("tasks");
        let refused = prepare(
            &registry,
            &tasks_dir,
            &policies,
            &[built_in.clone()],
            request(None),
            14,
        );
        assert!(
            matches!(refused, Err(Refusal::Failed(ref message)) if message.contains("person's rules")),
            "the task was not refused"
        );
        assert_eq!(
            fs::read_dir(&tasks_dir).map(|dir| dir.count()).unwrap_or(0),
            0,
            "a task folder was left"
        );
        // An invalid organization policy refuses too.
        fs::write(policies.join("acme.toml"), "schema_version = [\n").expect("broken");
        built_in.policy_args = Some(rules_as_args);
        assert!(matches!(
            prepare(
                &registry,
                &tasks_dir,
                &policies,
                &[built_in],
                request(None),
                15
            ),
            Err(Refusal::Failed(_))
        ));
    }

    #[test]
    fn a_context_task_runs_in_a_fresh_folder_with_the_context_s_files() {
        let base = std::env::temp_dir().join(format!("igris-tasks-place-{}", std::process::id()));
        let space = base.join("space");
        let (scratch, registry) = scratch(
            "place",
            &format!("[workspace]\npath = '{}'\n", space.display()),
        );
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("space");
        let folder = space.join("contexts/acme");
        fs::create_dir_all(folder.join(".codex")).expect("folder");
        fs::write(
            folder.join("context.toml"),
            "type = \"context\"\nschema = 1\nid = \"acme\"\nkind = \"client\"\n",
        )
        .expect("context");
        fs::write(folder.join(".mcp.json"), "{\"mcpServers\":{}}").expect("mcp");
        fs::write(folder.join(".codex/config.toml"), "[mcp_servers]\n").expect("codex");
        fs::write(folder.join("notes.md"), "not copied").expect("notes");
        igris::application::space::check(&space).expect("check");
        igris::application::space_sync::init_repo(&space).expect("repo");
        let keystore = crate::api::fixture::Memory::default();
        let state = scratch.dir.join("state");
        for (id, scope, env) in [
            ("acme.key", "context:acme", "ACME_KEY"),
            ("personal.key", "context:personal", "PERSONAL_KEY"),
        ] {
            let wanted = igris::application::secrets::Description {
                id: id.to_owned(),
                scope: Some(scope.to_owned()),
                env: Some(env.to_owned()),
                description: None,
                kind: None,
            };
            igris::application::secrets::set(
                &space,
                &state,
                &keystore,
                &wanted,
                "v4lue-xyz-123",
                "m",
            )
            .expect("secret");
        }
        let executors = [fake(&scratch.dir, "echo", "echo", Output::Text)];
        let tasks = scratch.dir.join("tasks");
        let policies = scratch.dir.join("policies");
        let for_context = |context: &str, project: &str, organization: Option<&str>, suffix| {
            let mut asked = request(organization);
            asked.project = project.to_owned();
            asked.context = Some(context.to_owned());
            prepare(&registry, &tasks, &policies, &executors, asked, suffix)
        };
        let mut launch = for_context("acme", "", None, 21).expect("prepare");
        give_secrets(&mut launch, &registry, &state, &keystore);
        let given: Vec<&str> = launch
            .secrets
            .iter()
            .map(|secret| secret.id.as_str())
            .collect();
        assert_eq!(given, ["acme.key"], "only the context's own");
        assert_eq!(launch.task.project, igris::domain::context::CONTEXT_PLACE);
        assert_eq!(launch.task.organization, "acme");
        assert_eq!(launch.task.branch, None, "no worktree, no branch");
        assert!(
            launch.workdir.ends_with("place"),
            "{}",
            launch.workdir.display()
        );
        assert!(launch.workdir.join(".mcp.json").is_file());
        assert!(launch.workdir.join(".codex/config.toml").is_file());
        assert!(
            !launch.workdir.join("notes.md").exists(),
            "only the project files"
        );
        assert!(!launch.workdir.join("context.toml").exists());
        assert!(matches!(
            for_context("nobody", "", None, 22),
            Err(Refusal::NotFound(_))
        ));
        assert!(matches!(
            for_context("acme", "app", None, 23),
            Err(Refusal::Invalid(_))
        ));
        assert!(matches!(
            for_context("acme", "", Some("other"), 24),
            Err(Refusal::NotFound(_))
        ));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_task_whose_worktree_cannot_be_made_leaves_no_folder() {
        let (scratch, registry) = scratch("worktree-fails", "");
        let policies = scratch.dir.join("policies");
        fs::create_dir_all(&policies).expect("policies");
        fs::write(
            policies.join("acme.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"/srv/x\"]\n",
        )
        .expect("policy");
        let mut built_in = fake(&scratch.dir, "echo", "echo", Output::Text);
        built_in.policy_args = Some(rules_as_args);
        let tasks_dir = scratch.dir.join("tasks");
        let mut unknown_base = request(None);
        unknown_base.base = Some("no-such-ref".to_owned());
        assert!(matches!(
            prepare(
                &registry,
                &tasks_dir,
                &policies,
                &[built_in],
                unknown_base,
                16
            ),
            Err(Refusal::Failed(_))
        ));
        assert_eq!(
            fs::read_dir(&tasks_dir).map(|dir| dir.count()).unwrap_or(0),
            0,
            "a task folder was left"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_built_in_program_is_that_built_in() {
        let (scratch, mut registry) = scratch("linked-program", "");
        let mut built_in = fake(&scratch.dir, "echo", "echo", Output::Text);
        built_in.refused = vec!["--dangerously-skip-permissions".to_owned()];
        let link = scratch.dir.join("renamed");
        std::os::unix::fs::symlink(&built_in.program, &link).expect("link");
        registry.executors.insert(
            "mine".to_owned(),
            igris::domain::registry::ExecutorConfig {
                command: vec![
                    link.display().to_string(),
                    "--dangerously-skip-permissions".to_owned(),
                ],
                ..Default::default()
            },
        );
        let mut renamed = request(None);
        renamed.harness = "mine".to_owned();
        let refused = prepare(
            &registry,
            &scratch.dir.join("tasks"),
            &scratch.dir.join("policies"),
            &[built_in],
            renamed,
            17,
        );
        assert!(
            matches!(refused, Err(Refusal::Invalid(_))),
            "a linked program bypassed the refusal"
        );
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
            &scratch.dir.join("policies"),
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
            &scratch.dir.join("policies"),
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
            &scratch.dir.join("policies"),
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
            &scratch.dir.join("policies"),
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
            &scratch.dir.join("policies"),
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
