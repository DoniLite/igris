//! Problems the daemon found in the background (spec 0025 R3): an invalid
//! workspace file, a sync conflict, a harness to connect, lines to paste.
//! Each comes from one source and is replaced whenever that source runs
//! again, so a problem no longer found is cleared.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One problem, with what to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    /// Stable while the problem lasts, such as `setup:connect:opencode`.
    pub id: String,
    /// When it was first found.
    #[serde(default)]
    pub at: String,
    pub message: String,
    pub fix: String,
}

impl Problem {
    pub fn new(id: impl Into<String>, message: impl Into<String>, fix: impl Into<String>) -> Self {
        Problem {
            id: id.into(),
            at: String::new(),
            message: message.into(),
            fix: fix.into(),
        }
    }
}

impl Problem {
    /// One line for a terminal or the context package.
    pub fn line(&self) -> String {
        let message = self
            .message
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if self.at.is_empty() {
            format!("{message}; {}", self.fix)
        } else {
            format!("{message}; {} (since {})", self.fix, self.at)
        }
    }
}

/// The daemon's default state folder for a registry, where readers that
/// have no `--state` (the context package) find its problems.
pub fn beside(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .map(|config| config.join("state"))
        .unwrap_or_else(|| PathBuf::from("state"))
}

/// The file in the daemon's state folder.
pub fn path(state_dir: &Path) -> PathBuf {
    state_dir.join("problems.json")
}

/// The problems on record, oldest first; none when the file is missing.
pub fn load(state_dir: &Path) -> Vec<Problem> {
    std::fs::read_to_string(path(state_dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Replaces the problems whose id starts with `source` (such as `setup:`)
/// by `found`; a problem already on record keeps the date it was first
/// found. Returns the problems that are new.
pub fn replace(
    state_dir: &Path,
    source: &str,
    found: Vec<Problem>,
    now: &str,
) -> Result<Vec<Problem>, String> {
    let mut known = load(state_dir);
    let mut fresh = Vec::new();
    let mut kept: Vec<Problem> = known
        .iter()
        .filter(|problem| !problem.id.starts_with(source))
        .cloned()
        .collect();
    for mut problem in found {
        match known.iter().position(|old| old.id == problem.id) {
            Some(at) => problem.at = known.remove(at).at,
            None => {
                problem.at = now.to_owned();
                fresh.push(problem.clone());
            }
        }
        kept.push(problem);
    }
    let file = path(state_dir);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(&kept).map_err(|error| error.to_string())?;
    std::fs::write(&file, text)
        .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_s_problems_are_replaced_and_keep_their_first_date() {
        let dir = std::env::temp_dir().join(format!("igris-problems-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let connect = Problem::new(
            "setup:connect:opencode",
            "opencode is not connected",
            "igris setup",
        );
        let conflict = Problem::new("workspace:conflict", "a conflict", "igris space sync");
        let fresh = replace(&dir, "setup:", vec![connect.clone()], "day 1").expect("setup");
        assert_eq!(fresh.len(), 1);
        replace(&dir, "workspace:", vec![conflict.clone()], "day 1").expect("workspace");
        // Found again later: not new, first date kept.
        assert!(
            replace(&dir, "setup:", vec![connect.clone()], "day 2")
                .expect("again")
                .is_empty()
        );
        let all = load(&dir);
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|problem| problem.at == "day 1"), "{all:?}");
        // No longer found: cleared, the other source's stays.
        replace(&dir, "setup:", Vec::new(), "day 3").expect("cleared");
        let ids: Vec<String> = load(&dir).into_iter().map(|problem| problem.id).collect();
        assert_eq!(ids, ["workspace:conflict"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_problem_reads_as_one_line_with_its_fix_and_since_when() {
        let mut problem = Problem::new(
            "workspace:round",
            "a conflict\nin two lines",
            "run `igris space sync`",
        );
        problem.at = "2026-12-26T10:00:00Z".to_owned();
        assert_eq!(
            problem.line(),
            "a conflict in two lines; run `igris space sync` (since 2026-12-26T10:00:00Z)"
        );
        assert_eq!(
            beside(Path::new("C:/cfg/registry.toml")),
            Path::new("C:/cfg/state")
        );
    }
}
