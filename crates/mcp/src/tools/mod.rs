//! The MCP tools, one module per group: each holds its handlers, its
//! `tools/list` descriptions, and its tests.

pub(crate) mod evolve;
pub(crate) mod focus;
pub(crate) mod grants;
pub(crate) mod groups;
pub(crate) mod ideas;
pub(crate) mod kits;
pub(crate) mod memory;
pub(crate) mod messages;
pub(crate) mod sessions;
pub(crate) mod space;
pub(crate) mod tasks;
pub(crate) mod workspace;

use serde_json::Value;

/// Every tool description, in the order `tools/list` gives them.
pub(crate) fn all() -> Vec<Value> {
    let mut tools = sessions::tools();
    tools.extend(focus::tools());
    tools.extend(ideas::tools());
    tools.extend(memory::tools());
    tools.extend(space::tools());
    tools.extend(tasks::tools());
    tools.extend(grants::tools());
    tools.extend(messages::tools());
    tools.extend(groups::tools());
    tools.extend(workspace::tools());
    tools.extend(kits::tools());
    tools.extend(evolve::tools());
    tools
}
