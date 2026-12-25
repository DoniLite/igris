//! The workspace's MCP servers in harness configuration (spec 0018 S3):
//! `all`-scope servers in each harness's user setup.

use harness::mcp::Server;
use igris::application::{mcp, registry};
use igris::domain::space::Scope;
use std::path::PathBuf;

use super::{locations, option_value};

/// The workspace root, when there is one.
fn workspace(args: &[String]) -> Result<Option<PathBuf>, String> {
    if let Some(dir) = option_value(args, "--dir") {
        return Ok(Some(PathBuf::from(dir)));
    }
    let places = locations(args)?;
    Ok(registry::load_if_exists(&places.registry)?
        .and_then(|loaded| loaded.space_root().map(std::path::Path::to_path_buf)))
}

/// The workspace's `all`-scope servers; none without a workspace (their
/// entries would only fail: `igris mcp run` needs the workspace).
pub(super) fn user_servers(args: &[String]) -> Result<Vec<Server>, String> {
    let Some(root) = workspace(args)? else {
        return Ok(Vec::new());
    };
    Ok(mcp::servers(&root)?
        .into_iter()
        .filter(|(entry, _)| entry.scope.clone().unwrap_or(Scope::All) == Scope::All)
        .map(|(_, file)| Server {
            id: file.id,
            url: file.url,
        })
        .collect())
}

#[cfg(test)]
mod tests;
