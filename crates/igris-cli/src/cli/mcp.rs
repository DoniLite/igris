use igris_core::application::{registry, session};
use igris_protocol_mcp::{ProjectContext, Server};
use std::env;
use std::path::{Path, PathBuf};

/// `igris mcp serve`: one server instance per harness session.
pub(super) fn serve(args: &[String]) -> Result<(), String> {
    let root = match super::option_value(args, "--root") {
        Some(path) => PathBuf::from(path),
        None => env::current_dir().map_err(|error| error.to_string())?,
    };
    let registry_path = super::parse_path(args)?;
    let harness = super::option_value(args, "--harness");
    let context = project_context(&registry_path, &root)?;
    igris_protocol_mcp::serve_stdio(Server::new(context, harness))
}

fn project_context(registry_path: &Path, root: &Path) -> Result<Option<ProjectContext>, String> {
    let Some(registry) = registry::load_if_exists(registry_path)? else {
        return Ok(None);
    };
    let root = std::path::absolute(root)
        .map_err(|error| format!("cannot resolve {}: {error}", root.display()))?;
    let Some(project) = registry.project_containing(&root.display().to_string()) else {
        return Ok(None);
    };
    Ok(Some(ProjectContext {
        memory_root: session::memory_root(&registry, registry_path),
        start_commit: session::current_commit(Path::new(&project.path)),
        project: project.clone(),
    }))
}
