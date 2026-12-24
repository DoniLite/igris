//! Group boards on disk, one folder per organization so a group name used
//! in two never mixes them: `groups/<organization>/<group>.jsonl` next to
//! the registry, and `groups/<organization>/<group>.members` listing the peer nodes this node launched the
//! group's tasks on, which it keeps the board in step with. The daemon
//! writes; a task's MCP server only reads, for the news it shows.

use crate::domain::board::{self, Entry};
use crate::domain::task::is_group_name;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Held around every change of a board or members file: the daemon's
/// handlers and its exchange rounds would otherwise lose each other's
/// entries. Only the daemon writes boards.
static WRITING: Mutex<()> = Mutex::new(());

/// The folder holding every organization's boards.
pub fn base(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("groups")
}

/// The boards folder of `organization`.
pub fn dir(registry_path: &Path, organization: &str) -> Result<PathBuf, String> {
    if !crate::domain::peer::is_plain_name(organization) {
        return Err(format!("`{organization}` is not an organization name"));
    }
    Ok(base(registry_path).join(organization))
}

/// The organizations under `base` holding a board or members of `group`.
pub fn organizations_of(base: &Path, group: &str) -> Vec<String> {
    folders(base)
        .into_iter()
        .filter(|organization| {
            ["jsonl", "members"].iter().any(|extension| {
                base.join(organization)
                    .join(format!("{group}.{extension}"))
                    .is_file()
            })
        })
        .collect()
}

/// The organization folders under `base`, links left out.
fn folders(base: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(base) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| crate::domain::peer::is_plain_name(name))
        .collect();
    names.sort();
    names
}

fn file(dir: &Path, group: &str, extension: &str) -> Result<PathBuf, String> {
    if !is_group_name(group) {
        return Err(format!("`{group}` is not a group name"));
    }
    Ok(dir.join(format!("{group}.{extension}")))
}

/// The board of `group`, in time order; empty when it has none.
pub fn load(dir: &Path, group: &str) -> Vec<Entry> {
    let Ok(path) = file(dir, group, "jsonl") else {
        return Vec::new();
    };
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut entries = Vec::new();
    board::merge(
        &mut entries,
        text.lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect(),
    );
    entries
}

/// Adds `incoming` to the board of `group`; answers how many were new.
pub fn merge(dir: &Path, group: &str, incoming: Vec<Entry>) -> Result<usize, String> {
    let path = file(dir, group, "jsonl")?;
    let _writing = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut entries = load(dir, group);
    let added = board::merge(&mut entries, incoming);
    if added > 0 {
        write_lines(&path, entries.iter().map(serde_json::to_string))?;
    }
    Ok(added)
}

/// Adds one entry written here, refused when the board is full.
pub fn add(dir: &Path, group: &str, entry: Entry) -> Result<(), String> {
    entry.check()?;
    let path = file(dir, group, "jsonl")?;
    let _writing = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut entries = load(dir, group);
    if entries.len() >= board::BOARD_LIMIT {
        return Err(format!(
            "the board of `{group}` is full ({} entries)",
            board::BOARD_LIMIT
        ));
    }
    match board::merge(&mut entries, vec![entry]) {
        1 => write_lines(&path, entries.iter().map(serde_json::to_string)),
        _ => Err("this entry is on the board already".to_owned()),
    }
}

/// The peer nodes this node launched tasks of `group` on.
pub fn members(dir: &Path, group: &str) -> Vec<String> {
    file(dir, group, "members")
        .ok()
        .and_then(|path| fs::read_to_string(path).ok())
        .map(|text| {
            text.lines()
                .map(str::to_owned)
                .filter(|line| !line.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Records that this node launched a task of `group` on `node`.
pub fn add_member(dir: &Path, group: &str, node: &str) -> Result<(), String> {
    let path = file(dir, group, "members")?;
    let _writing = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if node.is_empty() || node.contains(['\n', '/', '\\']) {
        return Err(format!("`{node}` is not a node id"));
    }
    let mut nodes = members(dir, group);
    if nodes.iter().any(|known| known == node) {
        return Ok(());
    }
    nodes.push(node.to_owned());
    write_lines(
        &path,
        nodes.into_iter().map(Ok::<String, serde_json::Error>),
    )
}

/// The (organization, group) pairs that have members under `base`: the
/// boards this node keeps in step.
pub fn kept_in_step(base: &Path) -> Vec<(String, String)> {
    let mut boards = Vec::new();
    for organization in folders(base) {
        let Ok(entries) = fs::read_dir(base.join(&organization)) else {
            continue;
        };
        let mut groups: Vec<String> = entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| {
                entry
                    .file_name()
                    .to_str()?
                    .strip_suffix(".members")
                    .map(str::to_owned)
            })
            .filter(|group| is_group_name(group))
            .collect();
        groups.sort();
        boards.extend(
            groups
                .into_iter()
                .map(|group| (organization.clone(), group)),
        );
    }
    boards
}

fn write_lines<E: std::fmt::Display>(
    path: &Path,
    lines: impl Iterator<Item = Result<String, E>>,
) -> Result<(), String> {
    let mut text = String::new();
    for line in lines {
        text.push_str(&line.map_err(|error| error.to_string())?);
        text.push('\n');
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    // Written aside, then renamed: a reader never sees half a board.
    let aside = path.with_extension(format!("{}.new", std::process::id()));
    // Only under WRITING: one writer at a time uses the aside file.
    fs::write(&aside, text)
        .map_err(|error| format!("cannot write {}: {error}", aside.display()))?;
    fs::rename(&aside, path).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::board::Kind;

    fn note(id: &str, at: &str) -> Entry {
        Entry::new(id, "vps", "t-1", at, Kind::Note, "hello", &[]).expect("note")
    }

    #[test]
    fn writers_at_the_same_time_lose_no_entry() {
        let dir = std::env::temp_dir().join(format!("igris-board-race-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let start = std::sync::Arc::new(std::sync::Barrier::new(16));
        let writers: Vec<_> = (0..16)
            .map(|n| {
                let dir = dir.clone();
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    for k in 0..10 {
                        let id = format!("w{n:02}-{k}");
                        let _ = merge(&dir, "g1", vec![note(&id, &format!("2026-{n:02}{k}"))]);
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().expect("writer");
        }
        assert_eq!(load(&dir, "g1").len(), 160);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_board_keeps_each_entry_once_and_its_members() {
        let dir = std::env::temp_dir().join(format!("igris-board-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(load(&dir, "g1").is_empty());
        add(&dir, "g1", note("b", "2026-2")).expect("add");
        assert!(add(&dir, "g1", note("b", "2026-2")).is_err(), "once");
        assert_eq!(
            merge(&dir, "g1", vec![note("a", "2026-1"), note("b", "2026-2")]).expect("merge"),
            1
        );
        let ids: Vec<String> = load(&dir, "g1").into_iter().map(|entry| entry.id).collect();
        assert_eq!(ids, ["a", "b"]);
        assert!(add(&dir, "../g", note("c", "2026-3")).is_err());

        let base = dir.clone();
        let dir = base.join("acme");
        assert!(kept_in_step(&base).is_empty());
        add_member(&dir, "g1", "vps").expect("member");
        add_member(&dir, "g1", "vps").expect("again");
        add_member(&dir, "g1", "cloud").expect("member");
        assert_eq!(members(&dir, "g1"), ["vps", "cloud"]);
        assert!(add_member(&dir, "g1", "a/b").is_err());
        assert_eq!(kept_in_step(&base), [("acme".to_owned(), "g1".to_owned())]);
        assert_eq!(organizations_of(&base, "g1"), ["acme"]);
        assert!(organizations_of(&base, "g2").is_empty());
        assert!(super::dir(&base.join("registry.toml"), "../x").is_err());
        let _ = fs::remove_dir_all(base);
    }
}
