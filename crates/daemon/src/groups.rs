//! Group boards across nodes (spec 0014 M2). The node that launched a
//! group's tasks on peers keeps the board in step with them: it fetches
//! each peer's own entries and sends the ones they lack, with the `tasks`
//! grant it already holds there. A node behind NAT starts every exchange
//! itself; the peers never need to reach it. Boards belong to an
//! organization, so a group name used in two never mixes them.

use igris::adapters::board;
use igris::application::registry;
use igris::domain::board::Entry;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// How long one peer has to answer each request of an exchange.
const PEER_TIMEOUT: Duration = Duration::from_secs(5);
/// How often boards with active tasks are kept in step.
pub(crate) const ROUND: Duration = Duration::from_secs(15);
/// Largest batch of entries sent in one request, below the peer API's
/// body limit.
const BATCH_BYTES: usize = 192 * 1024;

/// Boards known to have no active task anywhere, as `organization/group`:
/// not exchanged again until something is written here.
fn quiet() -> &'static Mutex<HashSet<String>> {
    static QUIET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    QUIET.get_or_init(|| Mutex::new(HashSet::new()))
}

fn key(organization: &str, group: &str) -> String {
    format!("{organization}/{group}")
}

/// Marks a board as worth exchanging again.
pub(crate) fn wake(organization: &str, group: &str) {
    if let Ok(mut quiet) = quiet().lock() {
        quiet.remove(&key(organization, group));
    }
}

/// Records that `node` took a task of `group` in `organization` launched
/// from here: its board is kept in step with that node's from now on.
pub(crate) fn launched(
    registry_path: &Path,
    organization: Option<&str>,
    group: Option<&str>,
    node: &str,
) {
    if let (Some(organization), Some(group)) = (organization, group)
        && let Ok(dir) = board::dir(registry_path, organization)
    {
        let _ = board::add_member(&dir, group, node);
        wake(organization, group);
    }
}

/// Exchanges the board in the background, so a note never waits for a
/// slow peer.
pub(crate) fn exchange_soon(registry_path: PathBuf, organization: String, group: String) {
    std::thread::spawn(move || exchange(&registry_path, &organization, &group));
}

/// Exchanges the board of `group` in `organization` with every peer this
/// node launched its tasks on. Answers whether a task of the group is
/// active on any of them; a peer that does not answer counts as active,
/// to try again.
pub(crate) fn exchange(registry_path: &Path, organization: &str, group: &str) -> bool {
    let Ok(dir) = board::dir(registry_path, organization) else {
        return false;
    };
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
        let path = format!("/peer/v1/groups/{group}/notes?organization={organization}");
        let theirs =
            match crate::peer::request_within(&identity, peer, "GET", &path, None, PEER_TIMEOUT) {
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
        let known: HashSet<String> = entries.iter().map(|entry| entry.id.clone()).collect();
        // Only what the peer's own tasks wrote: every other entry came
        // from here, so one claiming another node is not taken.
        let _ = board::merge(
            &dir,
            group,
            entries
                .into_iter()
                .filter(|entry| entry.node == node)
                .collect(),
        );
        let missing: Vec<Entry> = board::load(&dir, group)
            .into_iter()
            .filter(|entry| !known.contains(&entry.id))
            .collect();
        for batch in batches(missing) {
            let body = json!({ "entries": batch }).to_string();
            if crate::peer::request_within(
                &identity,
                peer,
                "POST",
                &path,
                Some(&body),
                PEER_TIMEOUT,
            )
            .is_err()
            {
                active = true;
                break;
            }
        }
    }
    active
}

/// `entries` cut into batches each small enough for one request.
fn batches(entries: Vec<Entry>) -> Vec<Vec<Entry>> {
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut size = 0;
    for entry in entries {
        let bytes = serde_json::to_string(&entry).map_or(0, |text| text.len()) + 1;
        if !batch.is_empty() && size + bytes > BATCH_BYTES {
            batches.push(std::mem::take(&mut batch));
            size = 0;
        }
        size += bytes;
        batch.push(entry);
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

/// One round: every board this node keeps in step that is not quiet,
/// given whether a task of the group is active here.
pub(crate) fn round(registry_path: &Path, active_here: impl Fn(&str, &str) -> bool) {
    for (organization, group) in board::kept_in_step(&board::base(registry_path)) {
        let name = key(&organization, &group);
        if quiet()
            .lock()
            .map(|quiet| quiet.contains(&name))
            .unwrap_or(false)
        {
            continue;
        }
        let active =
            exchange(registry_path, &organization, &group) || active_here(&organization, &group);
        if !active && let Ok(mut quiet) = quiet().lock() {
            quiet.insert(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use igris::domain::board::Kind;

    #[test]
    fn a_large_board_is_sent_in_batches_under_the_body_limit() {
        let text = "x".repeat(4000);
        let entries: Vec<Entry> = (0..500)
            .map(|n| {
                Entry::new(
                    &format!("e{n:03}"),
                    "m",
                    "t",
                    "2026",
                    Kind::Note,
                    &text,
                    &[],
                )
                .expect("entry")
            })
            .collect();
        let batches = batches(entries);
        assert!(batches.len() > 1);
        assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), 500);
        for batch in &batches {
            let body = json!({ "entries": batch }).to_string();
            assert!(body.len() < 256 * 1024, "{}", body.len());
        }
    }
}
