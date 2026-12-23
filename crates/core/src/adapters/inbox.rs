//! Messages queued for tasks: one JSON Lines file per task in `messages/`
//! next to the registry. The daemon appends; the task's own Igris MCP
//! server and hooks take them locally, so a queued message is delivered
//! even when the daemon is down.

use crate::domain::task::{Message, is_task_id};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Messages a task may hold before it reads them.
pub const PENDING_LIMIT: usize = 20;

/// The messages folder of the registry at `registry_path`.
pub fn dir(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("messages")
}

fn file(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_task_id(id) {
        return Err(format!("invalid task id `{id}`"));
    }
    Ok(dir.join(format!("{id}.jsonl")))
}

/// Messages waiting for `id`.
pub fn pending(dir: &Path, id: &str) -> usize {
    file(dir, id)
        .ok()
        .and_then(|path| fs::read_to_string(path).ok())
        .map_or(0, |text| {
            text.lines().filter(|line| !line.trim().is_empty()).count()
        })
}

/// Queues `message` for `id`; refused when the task already holds
/// [`PENDING_LIMIT`] unread messages.
pub fn push(dir: &Path, id: &str, message: &Message) -> Result<(), String> {
    let path = file(dir, id)?;
    if pending(dir, id) >= PENDING_LIMIT {
        return Err(format!(
            "the inbox of `{id}` is full ({PENDING_LIMIT} unread messages)"
        ));
    }
    fs::create_dir_all(dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    let line = serde_json::to_string(message).map_err(|error| error.to_string())?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{line}"))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Takes every message queued for `id`, oldest first; each is delivered
/// once. The file is moved aside before it is read, so a message queued
/// meanwhile waits for the next call. Damaged lines are dropped.
pub fn take(dir: &Path, id: &str) -> Vec<Message> {
    let Ok(path) = file(dir, id) else {
        return Vec::new();
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.subsec_nanos());
    let taking = path.with_extension(format!("{}-{nanos}.taking", std::process::id()));
    if fs::rename(&path, &taking).is_err() {
        return Vec::new();
    }
    let text = fs::read_to_string(&taking).unwrap_or_default();
    let _ = fs::remove_file(&taking);
    text.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(text: &str) -> Message {
        Message::new("session:s1", text, "2026-12-23T10:00:00Z").expect("message")
    }

    #[test]
    fn messages_queue_until_taken_once() {
        let dir = std::env::temp_dir().join(format!("igris-inbox-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(take(&dir, "o-codex-s1").is_empty());
        push(&dir, "o-codex-s1", &message("first")).expect("push");
        push(&dir, "o-codex-s1", &message("second")).expect("push");
        assert_eq!(pending(&dir, "o-codex-s1"), 2);
        let taken = take(&dir, "o-codex-s1");
        assert_eq!(
            taken.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert!(take(&dir, "o-codex-s1").is_empty(), "delivered twice");
        assert!(push(&dir, "../x", &message("x")).is_err());
        assert!(take(&dir, "../x").is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_full_inbox_refuses_more_and_skips_damaged_lines() {
        let dir = std::env::temp_dir().join(format!("igris-inbox-full-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for index in 0..PENDING_LIMIT {
            push(&dir, "t-1", &message(&format!("m{index}"))).expect("push");
        }
        let error = push(&dir, "t-1", &message("one more")).unwrap_err();
        assert!(error.contains("full"), "{error}");
        fs::write(dir.join("t-2.jsonl"), "not json\n").expect("damaged");
        push(&dir, "t-2", &message("kept")).expect("push");
        assert_eq!(take(&dir, "t-2").len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
