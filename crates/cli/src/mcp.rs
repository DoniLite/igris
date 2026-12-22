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
                start_commit: session::current_commit(Path::new(&project.path)),
                project,
                root,
            }
        });
    let paths = ::daemon::runtime::Paths::for_registry(&registry_path)?;
    let daemon: ::mcp::Daemon =
        Box::new(move |method, path, body| ::daemon::lifecycle::call(&paths, method, path, body));
    let task = env::var("IGRIS_TASK_ID").ok().filter(|id| !id.is_empty());
    mcp::serve_stdio(Server::new(context, harness).with_daemon(daemon, task))
}
