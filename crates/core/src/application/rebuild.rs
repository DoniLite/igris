//! A release being rebuilt with the owner's evolutions on this machine
//! (spec 0015 E4): kept beside the evolution cache until it is saved, so
//! a stopped rebuild can be resumed and every session hears of it in one
//! line. Machine state, never synced.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rebuild {
    /// The release version.
    pub version: String,
    /// The source commit the verified release records.
    pub commit: String,
    /// The workspace's evolution it was rebuilt from.
    pub from_set: String,
    /// The candidate folder.
    pub candidate: String,
    /// Why it stopped (a patch conflict or failed checks), if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// `cache/evolution/rebuild.toml` next to the registry.
pub fn path(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("cache")
        .join("evolution")
        .join("rebuild.toml")
}

pub fn record(registry_path: &Path, rebuild: &Rebuild) -> Result<(), String> {
    let file = path(registry_path);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let text = toml::to_string(rebuild).map_err(|error| error.to_string())?;
    fs::write(&file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))
}

pub fn load(registry_path: &Path) -> Option<Rebuild> {
    let text = fs::read_to_string(path(registry_path)).ok()?;
    toml::from_str(&text).ok()
}

pub fn clear(registry_path: &Path) {
    let _ = fs::remove_file(path(registry_path));
}

/// One line for the context package while a rebuild is stopped.
pub fn notice(registry_path: &Path) -> Option<String> {
    let rebuild = load(registry_path)?;
    rebuild.problem.as_ref()?;
    let candidate = crate::domain::task::printable(&rebuild.candidate);
    Some(format!(
        "Igris {} could not be rebuilt with the owner's evolutions; the running Igris is unchanged. When the owner asks, resolve it in `{candidate}` (`igris evolve continue|skip|abort --candidate {candidate}`, then `igris evolve save`); `igris evolve status` says what stopped.",
        crate::domain::task::printable(&rebuild.version)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_stopped_rebuild_is_announced() {
        let dir = std::env::temp_dir().join(format!("igris-rebuild-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let registry = dir.join("igris.toml");
        assert_eq!(notice(&registry), None);
        let mut rebuild = Rebuild {
            version: "0.2.0".to_owned(),
            commit: "a".repeat(40),
            from_set: "b".repeat(40),
            candidate: "C:/cache/candidates/x-v0.2.0".to_owned(),
            problem: None,
        };
        record(&registry, &rebuild).expect("record");
        assert_eq!(load(&registry), Some(rebuild.clone()));
        assert_eq!(notice(&registry), None, "a rebuild in progress is not news");
        rebuild.problem = Some("patch conflict".to_owned());
        record(&registry, &rebuild).expect("record");
        let line = notice(&registry).expect("notice");
        assert!(
            line.contains("0.2.0") && line.contains("x-v0.2.0"),
            "{line}"
        );
        clear(&registry);
        assert_eq!(notice(&registry), None);
        let _ = fs::remove_dir_all(dir);
    }
}
