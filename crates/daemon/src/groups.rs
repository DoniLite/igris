//! Group boards across nodes (spec 0014 M2). The node that launched a
//! group's tasks on peers keeps the board in step with them: it fetches
//! each peer's entries and sends the ones they lack, with the `tasks`
//! grant it already holds there. A node behind NAT starts every exchange
//! itself; the peers never need to reach it.

use igris::adapters::board;
use igris::application::registry;
use igris::domain::board::Entry;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// How long one peer has to answer an exchange.
const PEER_TIMEOUT: Duration = Duration::from_secs(5);
/// How often boards with active tasks are kept in step.
pub(crate) const ROUND: Duration = Duration::from_secs(15);

/// Groups known to have no active task anywhere: not exchanged again
/// until something is written here.
fn quiet() -> &'static Mutex<HashMap<String, bool>> {
    static QUIET: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    QUIET.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Marks `group` as worth exchanging again.
pub(crate) fn wake(group: &str) {
    if let Ok(mut quiet) = quiet().lock() {
        quiet.remove(group);
    }
}

/// Records that `node` took a task of `group` launched from here: its
/// board is kept in step with that node's from now on.
pub(crate) fn launched(registry_path: &Path, group: Option<&str>, node: &str) {
    if let Some(group) = group {
        let _ = board::add_member(&board::dir(registry_path), group, node);
        wake(group);
    }
}

/// Exchanges the board of `group` with every peer this node launched its
/// tasks on. Answers whether a task of the group is active on any of
/// them; a peer that does not answer counts as active, to try again.
pub(crate) fn exchange(registry_path: &Path, group: &str) -> bool {
    let dir = board::dir(registry_path);
    let Ok(Some(registry)) = registry::load_if_exists(registry_path) else {
        return false;
    };
    let Ok(identity) =
        crate::peer::Identity::dir(registry_path).and_then(|dir| crate::peer::Identity::load(&dir))
    else {
        return false;
    };
    let mut active = false;
    for node in board::members(&dir, group) {
        let Some(peer) = registry.peer(&node) else {
            continue;
        };
        let path = format!("/peer/v1/groups/{group}/notes");
        let theirs = match crate::peer::request_within(&identity, peer, "GET", &path, PEER_TIMEOUT)
        {
            Ok((200, text)) => serde_json::from_str::<Value>(&text).unwrap_or_default(),
            Ok(_) => continue,
            Err(_) => {
                active = true;
                continue;
            }
        };
        active |= theirs["active"].as_u64().unwrap_or(0) > 0;
        let entries: Vec<Entry> =
            serde_json::from_value(theirs["entries"].clone()).unwrap_or_default();
        let known: Vec<String> = entries.iter().map(|entry| entry.id.clone()).collect();
        let _ = board::merge(&dir, group, entries);
        let missing: Vec<Entry> = board::load(&dir, group)
            .into_iter()
            .filter(|entry| !known.contains(&entry.id))
            .collect();
        if !missing.is_empty() {
            let body = json!({ "entries": missing }).to_string();
            let _ = crate::peer::request_as(&identity, peer, "POST", &path, Some(&body), None);
        }
    }
    active
}

/// One round: every board this node keeps in step that is not quiet,
/// given whether `group` has an active task here.
pub(crate) fn round(registry_path: &Path, active_here: impl Fn(&str) -> bool) {
    let dir = board::dir(registry_path);
    for group in board::kept_in_step(&dir) {
        if quiet()
            .lock()
            .map(|quiet| quiet.contains_key(&group))
            .unwrap_or(false)
        {
            continue;
        }
        let active = exchange(registry_path, &group) || active_here(&group);
        if !active && let Ok(mut quiet) = quiet().lock() {
            quiet.insert(group, true);
        }
    }
}
