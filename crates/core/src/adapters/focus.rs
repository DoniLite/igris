//! The project each harness session works on, its focus (spec 0011): one
//! small file per session in `focus/` next to the registry, keyed by the
//! session's task id (`o-<harness>-<session>` or `t-...`). The MCP server
//! writes it; the session's hooks read it. It holds a project id, never
//! content.

use crate::domain::peer::is_plain_name;
use crate::domain::task::is_task_id;
use std::fs;
use std::path::{Path, PathBuf};

/// The focus folder of the registry at `registry_path`.
pub fn dir(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("focus")
}

fn file(dir: &Path, session: &str) -> Result<PathBuf, String> {
    if !is_task_id(session) {
        return Err(format!("invalid session id `{session}`"));
    }
    Ok(dir.join(format!("{session}.txt")))
}

/// The project `session` focuses on, if it chose one.
pub fn get(dir: &Path, session: &str) -> Option<String> {
    let text = fs::read_to_string(file(dir, session).ok()?).ok()?;
    let project = text.trim();
    is_plain_name(project).then(|| project.to_owned())
}

/// Records that `session` works on `project`.
pub fn set(dir: &Path, session: &str, project: &str) -> Result<(), String> {
    if !is_plain_name(project) {
        return Err(format!("invalid project id `{project}`"));
    }
    let path = file(dir, session)?;
    fs::create_dir_all(dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    let partial = path.with_extension("txt.partial");
    fs::write(&partial, format!("{project}\n"))
        .and_then(|()| fs::rename(&partial, &path))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Forgets the focus of `session`.
pub fn clear(dir: &Path, session: &str) -> Result<(), String> {
    match fs::remove_file(file(dir, session)?) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("cannot clear the focus of {session}: {error}"))
        }
        _ => Ok(()),
    }
}

/// Every session with a focus, and its project, sorted by session.
pub fn list(dir: &Path) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let session = name.strip_suffix(".txt")?.to_owned();
            let project = get(dir, &session)?;
            Some((session, project))
        })
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_keeps_one_focus_until_cleared() {
        let dir = std::env::temp_dir().join(format!("igris-focus-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let session = "o-claude-code-5f1c";
        assert_eq!(get(&dir, session), None);
        set(&dir, session, "app").expect("set");
        set(&dir, session, "site").expect("switch");
        assert_eq!(get(&dir, session).as_deref(), Some("site"));
        assert_eq!(list(&dir), [(session.to_owned(), "site".to_owned())]);
        assert!(
            set(&dir, "../x", "app").is_err(),
            "a session id cannot leave the folder"
        );
        assert!(
            set(&dir, session, "../app").is_err(),
            "a project id is plain"
        );
        clear(&dir, session).expect("clear");
        clear(&dir, session).expect("clearing twice is fine");
        assert_eq!(get(&dir, session), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
