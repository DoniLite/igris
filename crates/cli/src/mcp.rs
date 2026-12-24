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
    let context =
        super::context::locate(&registry_path, &root)?.map(|(registry, project, root)| {
            ProjectContext {
                registry_path: registry_path.clone(),
                memory_root: session::memory_root(&registry, &registry_path),
                policies_dir: policies_dir.clone(),
                space: registry.space_root().map(Path::to_path_buf),
                package_limit: registry.package_limit(),
                start_commit: session::current_commit(Path::new(&project.path)),
                project,
                root,
            }
        });
    let paths = ::daemon::runtime::Paths::for_registry(&registry_path)?;
    let daemon: ::mcp::Daemon =
        Box::new(move |method, path, body| ::daemon::lifecycle::call(&paths, method, path, body));
    let variable = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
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
            .with_inbox(inbox, ids),
    )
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
