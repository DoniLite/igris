use ::mcp::{ProjectContext, Server};
use igris::application::session;
use std::env;
use std::path::{Path, PathBuf};

/// `igris mcp serve`: one server instance per harness session.
pub(super) fn serve(args: &[String]) -> Result<(), String> {
    let root = match super::option_value(args, "--root") {
        Some(path) => PathBuf::from(path),
        None => env::current_dir().map_err(|error| error.to_string())?,
    };
    let super::Locations {
        registry: registry_path,
        policies: policies_dir,
        ..
    } = super::locations(args)?;
    let harness = super::option_value(args, "--harness");
    let variable = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    let located = match super::context::locate_place(&registry_path, &root)? {
        Some(located) => Some(located),
        None => igris::application::registry::load_if_exists(&registry_path)?
            .and_then(|registry| launched_project(registry, variable, &root)),
    };
    let context = located.map(|(registry, project, root)| ProjectContext {
        registry_path: registry_path.clone(),
        memory_root: session::memory_root(&registry, &registry_path),
        policies_dir: policies_dir.clone(),
        space: registry.space_root().map(Path::to_path_buf),
        package_limit: registry.package_limit(),
        start_commit: (!igris::application::context::is_context_place(&project))
            .then(|| session::current_commit(Path::new(&project.path)))
            .flatten(),
        project,
        root,
    });
    let paths = ::daemon::runtime::Paths::for_registry(&registry_path)?;
    let daemon: ::mcp::Daemon =
        Box::new(move |method, path, body| ::daemon::lifecycle::call(&paths, method, path, body));
    let task = variable("IGRIS_TASK_ID");
    let inbox = igris::adapters::inbox::dir(&registry_path);
    let ids = inbox_ids(variable);
    let evolve_args = args.to_vec();
    let evolve: ::mcp::Evolve =
        Box::new(move |action, asked| super::evolution::tool(&evolve_args, action, asked));
    mcp::serve_stdio(
        Server::new(context, harness)
            .with_daemon(daemon, task)
            .with_evolve(evolve)
            .with_focus(&registry_path, &policies_dir, ids.clone())
            .with_inbox(inbox, ids)
            .with_board(
                igris::adapters::board::base(&registry_path),
                variable("IGRIS_GROUP"),
            ),
    )
}

/// The project of the launched task this server runs in, whose worktree
/// lies outside the project's folder: the daemon names it in
/// `IGRIS_PROJECT`, with `IGRIS_TASK_ID`.
fn launched_project(
    registry: igris::domain::registry::Registry,
    variable: impl Fn(&str) -> Option<String>,
    root: &Path,
) -> Option<(
    igris::domain::registry::Registry,
    igris::domain::registry::Project,
    PathBuf,
)> {
    variable("IGRIS_TASK_ID").filter(|id| igris::domain::task::is_task_id(id))?;
    if let Some(context) = super::context::task_context(&variable) {
        let place = registry.space_root().and_then(|space| {
            igris::application::context::context_place_named(space, &context)
                .ok()
                .flatten()
        })?;
        return Some((registry, place, root.to_path_buf()));
    }
    let id = variable("IGRIS_PROJECT")?;
    let project = registry
        .projects
        .iter()
        .find(|project| project.id == id)?
        .clone();
    Some((registry, project, root.to_path_buf()))
}

/// The tasks this session is, whose messages it receives: the launched
/// task it runs as, and the observed session its harness names.
fn inbox_ids(variable: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut ids: Vec<String> = variable("IGRIS_TASK_ID")
        .filter(|id| igris::domain::task::is_task_id(id))
        .into_iter()
        .collect();
    for harness in ::hooks::Harness::ALL {
        if let Some(session) = harness.session_variable().and_then(&variable)
            && let Some(id) = igris::domain::task::observed_id(harness.name(), &session)
        {
            ids.push(id);
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launched_task_serves_its_project_from_its_worktree() {
        let file =
            std::env::temp_dir().join(format!("igris-mcp-launched-{}.toml", std::process::id()));
        std::fs::write(&file, "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"app\"\norganization = \"acme\"\nremote = \"r\"\nrevision = \"main\"\npath = \"C:/p/app\"\n").expect("write");
        let registry = igris::application::registry::load(&file).expect("registry");
        let root = Path::new("C:/state/tasks/t-1/worktree");
        let found = launched_project(
            igris::application::registry::load(&file).expect("registry"),
            |name| match name {
                "IGRIS_TASK_ID" => Some("t-20261224-100000-codex-3f2a".to_owned()),
                "IGRIS_PROJECT" => Some("app".to_owned()),
                _ => None,
            },
            root,
        )
        .expect("project");
        assert_eq!(
            (found.1.organization.as_str(), found.2.as_path()),
            ("acme", root)
        );
        let outside_a_task = launched_project(
            registry,
            |name| (name == "IGRIS_PROJECT").then(|| "app".to_owned()),
            root,
        );
        assert!(
            outside_a_task.is_none(),
            "a session outside a task named its project"
        );
    }

    #[test]
    fn a_session_receives_the_messages_of_its_task_and_its_harness_session() {
        let ids = inbox_ids(|name| match name {
            "IGRIS_TASK_ID" => Some("t-20261223-100000-codex-3f2a".to_owned()),
            "CLAUDE_CODE_SESSION_ID" => Some("5f1c-aa".to_owned()),
            _ => None,
        });
        assert_eq!(
            ids,
            ["t-20261223-100000-codex-3f2a", "o-claude-code-5f1c-aa"]
        );
        let ids = inbox_ids(|name| (name == "IGRIS_TASK_ID").then(|| "../x".to_owned()));
        assert!(ids.is_empty(), "{ids:?}");
        assert!(inbox_ids(|_| None).is_empty());
    }
}
