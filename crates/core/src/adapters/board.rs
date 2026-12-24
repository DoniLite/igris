//! Group boards on disk: `groups/<group>.jsonl` next to the registry, and
//! `groups/<group>.members` listing the peer nodes this node launched the
//! group's tasks on, which it keeps the board in step with. The daemon
//! writes; a task's MCP server only reads, for the news it shows.

use crate::domain::board::{self, Entry};
use crate::domain::task::is_group_name;
use std::fs;
use std::path::{Path, PathBuf};

/// The boards folder of the registry at `registry_path`.
pub fn dir(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("groups")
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
    if load(dir, group).len() >= board::BOARD_LIMIT {
        return Err(format!(
            "the board of `{group}` is full ({} entries)",
            board::BOARD_LIMIT
        ));
    }
    match merge(dir, group, vec![entry])? {
        1 => Ok(()),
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

/// The groups that have members: the boards this node keeps in step.
pub fn kept_in_step(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut groups: Vec<String> = entries
        .filter_map(|entry| entry.ok())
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
    groups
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

        assert!(kept_in_step(&dir).is_empty());
        add_member(&dir, "g1", "vps").expect("member");
        add_member(&dir, "g1", "vps").expect("again");
        add_member(&dir, "g1", "cloud").expect("member");
        assert_eq!(members(&dir, "g1"), ["vps", "cloud"]);
        assert!(add_member(&dir, "g1", "a/b").is_err());
        assert_eq!(kept_in_step(&dir), ["g1"]);
        let _ = fs::remove_dir_all(dir);
    }
}
