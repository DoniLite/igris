//! Stop signals: one small JSON file per stopped task in `signals/` next to
//! the registry. The daemon writes them; pre-tool hooks read them locally,
//! so a stop holds even when the daemon is down.

use crate::domain::task::{Signal, is_task_id};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The signals folder of the registry at `registry_path`.
pub fn dir(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("signals")
}

fn file(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_task_id(id) {
        return Err(format!("invalid task id `{id}`"));
    }
    Ok(dir.join(format!("{id}.json")))
}

pub fn write(dir: &Path, id: &str, signal: &Signal) -> Result<(), String> {
    let path = file(dir, id)?;
    fs::create_dir_all(dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    let text = serde_json::to_string(signal).map_err(|error| error.to_string())?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, text)
        .and_then(|()| fs::rename(&temporary, &path))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// The signal for `id`, if any. An unreadable signal still stops: a
/// damaged file must not let a stopped session go on.
pub fn read(dir: &Path, id: &str) -> Option<Signal> {
    let path = file(dir, id).ok()?;
    match fs::read_to_string(&path) {
        Ok(text) => Some(serde_json::from_str(&text).unwrap_or_else(|_| Signal {
            by: "igris".to_owned(),
            reason: format!("unreadable stop signal {}", path.display()),
            at: String::new(),
        })),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(_) => None,
    }
}

/// Lifts the signal for `id`; whether there was one.
pub fn remove(dir: &Path, id: &str) -> Result<bool, String> {
    let path = file(dir, id)?;
    match fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot remove {}: {error}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_are_written_read_and_lifted() {
        let dir = std::env::temp_dir().join(format!("igris-signals-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(read(&dir, "o-codex-s1"), None);
        let signal = Signal {
            by: "cli".to_owned(),
            reason: "wrong branch".to_owned(),
            at: "2026-12-22T00:00:00Z".to_owned(),
        };
        write(&dir, "o-codex-s1", &signal).expect("write");
        assert_eq!(read(&dir, "o-codex-s1"), Some(signal));
        fs::write(dir.join("o-codex-s2.json"), "not json").expect("damaged");
        assert!(
            read(&dir, "o-codex-s2").is_some(),
            "a damaged signal let the session go on"
        );
        assert!(remove(&dir, "o-codex-s1").expect("remove"));
        assert!(!remove(&dir, "o-codex-s1").expect("remove again"));
        assert!(write(&dir, "../x", &read(&dir, "o-codex-s2").unwrap()).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
