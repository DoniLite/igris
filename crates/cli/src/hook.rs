use ::hooks::{self, Harness, Identity};
use igris::adapters::{focus, inbox, signals};
use igris::application::{policy, registry};
use igris::domain::task;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

/// How long a hook waits for the daemon before going on without it.
const REPORT_LIMIT: Duration = Duration::from_millis(1500);

/// The stop signal for this call: the subagent's first, then its session's.
fn stop_signal(registry_path: &Path, harness: Harness, who: &Identity) -> Option<task::Signal> {
    let dir = signals::dir(registry_path);
    let session = task::observed_id(harness.name(), &who.session)?;
    let agent = who
        .agent
        .as_deref()
        .and_then(|agent| task::agent_id(&session, agent));
    agent
        .and_then(|agent| signals::read(&dir, &agent))
        .or_else(|| signals::read(&dir, &session))
}

/// The project the session chose with `igris_focus` (spec 0011); its
/// subagents share it.
fn session_focus(registry_path: &Path, harness: Harness, who: &Identity) -> Option<String> {
    let session = task::observed_id(harness.name(), &who.session)?;
    focus::get(&focus::dir(registry_path), &session)
}

/// Tells the daemon what the hook saw, when it runs; never fails the hook.
/// With `once`, only when the session or subagent is not recorded yet.
fn report(registry_path: &Path, harness: Harness, who: &Identity, once: bool) {
    let Some(session) = task::observed_id(harness.name(), &who.session) else {
        return;
    };
    let id = match who.agent.as_deref() {
        Some(agent) => task::agent_id(&session, agent).unwrap_or(session),
        None => session,
    };
    let Some(config) = registry_path.parent() else {
        return;
    };
    if once && config.join("tasks").join(&id).join("task.json").is_file() {
        return;
    }
    let Ok(paths) = ::daemon::runtime::Paths::for_registry(registry_path) else {
        return;
    };
    let body = serde_json::json!({
        "harness": harness.name(),
        "session": who.session,
        "agent": who.agent,
        "agent_type": who.agent_type,
        "cwd": who.cwd,
        "event": who.event,
    });
    let _ = ::daemon::lifecycle::notify(&paths, "/v1/observe", &body.to_string(), REPORT_LIMIT);
}

/// Reports a session or subagent event (`SubagentStart`, `SubagentStop`,
/// `SessionEnd`) to the daemon. Prints nothing and never fails.
pub(super) fn observe(args: &[String]) -> Result<(), String> {
    let harness = Harness::parse(
        &option_value(args, "--harness")
            .ok_or_else(|| "hook observe requires --harness NAME".to_owned())?,
    )?;
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| format!("cannot read hook payload: {error}"))?;
    if let Some(who) = hooks::identity(&input) {
        let registry_path = super::parse_path(args)?;
        report(&registry_path, harness, &who, false);
        // A session's focus ends with it; a subagent's end leaves it.
        if who.event == "SessionEnd"
            && who.agent.is_none()
            && let Some(session) = task::observed_id(harness.name(), &who.session)
        {
            let _ = focus::clear(&focus::dir(&registry_path), &session);
        }
    }
    Ok(())
}

use super::option_value;

/// Answers a harness pre-tool hook. Errors exit with status 1, so the
/// harness's own failure setting decides whether the call proceeds; for a
/// harness that lets calls through on a failing hook (Antigravity), Igris
/// answers with a block instead.
pub(super) fn pre_tool_use(args: &[String]) -> Result<(), String> {
    let harness = Harness::parse(
        &option_value(args, "--harness")
            .ok_or_else(|| "hook pre-tool-use requires --harness NAME".to_owned())?,
    )?;
    match decide_pre_tool(args, harness) {
        Err(error) => match hooks::render_failure(harness, &error) {
            Some(answer) => {
                print!("{answer}");
                Ok(())
            }
            None => Err(error),
        },
        done => done,
    }
}

fn decide_pre_tool(args: &[String], harness: Harness) -> Result<(), String> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| format!("cannot read hook payload: {error}"))?;
    let request = hooks::parse(harness, &input)?;

    let super::Locations {
        registry: registry_path,
        policies: policies_dir,
        ..
    } = super::locations(args)?;
    let mut focused = None;
    if let Some(who) = hooks::identity(&input) {
        if let Some(signal) = stop_signal(&registry_path, harness, &who) {
            print!("{}", hooks::render_stop(harness, &signal.message()));
            return Ok(());
        }
        report(&registry_path, harness, &who, true);
        focused = session_focus(&registry_path, harness, &who);
    }
    let decision = match registry::load_if_exists(&registry_path)? {
        Some(registry) => {
            let actions: Vec<_> = request
                .actions
                .iter()
                .map(|action| action.as_action())
                .collect();
            policy::decide_all(
                &registry,
                &policies_dir,
                &request.cwd,
                focused.as_deref(),
                &actions,
            )?
        }
        None => igris::domain::policy::Decision::NoObjection,
    };
    print!("{}", hooks::render(harness, &decision));
    Ok(())
}

/// Answers a session-start hook with the context package, so the model
/// starts with the latest handoff. Outside a registered project the hook
/// adds nothing but the messages queued for the session.
pub(super) fn session_start(args: &[String]) -> Result<(), String> {
    let harness = Harness::parse(
        &option_value(args, "--harness")
            .ok_or_else(|| "hook session-start requires --harness NAME".to_owned())?,
    )?;
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| format!("cannot read hook payload: {error}"))?;
    let cwd = std::path::PathBuf::from(hooks::session_start_cwd(harness, &input)?);
    let super::Locations {
        registry: registry_path,
        policies: policies_dir,
        ..
    } = super::locations(args)?;
    let mut messages = String::new();
    let mut focused = None;
    if let Some(who) = hooks::identity(&input) {
        report(&registry_path, harness, &who, false);
        if let Some(id) = task::observed_id(harness.name(), &who.session) {
            messages = task::render_messages(&inbox::take(&inbox::dir(&registry_path), &id));
        }
        focused = session_focus(&registry_path, harness, &who);
    }
    // A focus the session chose wins over the folder, as in the MCP server.
    let located = match focused.and_then(|id| {
        registry::load_if_exists(&registry_path)
            .ok()
            .flatten()
            .and_then(|registry| {
                let project = registry
                    .projects
                    .iter()
                    .find(|known| known.id == id)?
                    .clone();
                let root = std::path::PathBuf::from(&project.path);
                Some((registry, project, root))
            })
    }) {
        Some(found) => Some(found),
        None => super::context::locate(&registry_path, &cwd)?,
    };
    let package = match located {
        Some((registry, project, cwd)) => {
            let mut package =
                igris::application::context::resolve(&igris::application::context::Inputs {
                    memory_root: &igris::application::session::memory_root(
                        &registry,
                        &registry_path,
                    ),
                    policies_dir: &policies_dir,
                    project: &project,
                    cwd: &cwd,
                    current_session: None,
                    space: registry.space_root(),
                    // The harness drops what goes past its cap; the messages
                    // below share it.
                    limit: registry.package_limit().min(
                        harness
                            .session_context_limit()
                            .saturating_sub(messages.len())
                            .max(igris::domain::context::MIN_LIMIT),
                    ),
                    registry_path: Some(&registry_path),
                })?;
            if let Some(shares) = ::daemon::peer::organization_shares(
                &registry_path,
                std::path::Path::new(&project.path),
            ) {
                package.add_organization(&shares);
            }
            package.render()
        }
        None => String::new(),
    };
    let text = [package, messages]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if !text.is_empty() {
        print!("{}", hooks::render_session_start(harness, &text));
    }
    Ok(())
}
