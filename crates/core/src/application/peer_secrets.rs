//! Which foreign peers may have this node's secrets given to the tasks
//! they ask for, per project (spec 0022 N3). Kept in this node's state
//! folder (`peer-secrets.toml`), never in `registry.toml`, which older
//! versions must keep reading.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

const FILE: &str = "peer-secrets.toml";

#[derive(Debug, Default, Deserialize, Serialize)]
struct Store {
    #[serde(default)]
    allow: Vec<Allow>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Allow {
    peer: String,
    projects: Vec<String>,
}

/// Lets tasks `peer` asks for on `projects` receive this node's secrets.
pub fn allow(state_dir: &Path, peer: &str, projects: &[String]) -> Result<(), String> {
    if projects.is_empty() {
        return Err("secrets are allowed per project: name them with --project".to_owned());
    }
    let mut store = read(state_dir)?;
    match store.allow.iter_mut().find(|entry| entry.peer == peer) {
        Some(entry) => {
            for project in projects {
                if !entry.projects.contains(project) {
                    entry.projects.push(project.clone());
                }
            }
        }
        None => store.allow.push(Allow {
            peer: peer.to_owned(),
            projects: projects.to_vec(),
        }),
    }
    write(state_dir, &store)
}

fn read(state_dir: &Path) -> Result<Store, String> {
    match fs::read_to_string(state_dir.join(FILE)) {
        Ok(text) => toml::from_str(&text).map_err(|error| format!("{FILE}: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
        Err(error) => Err(format!("cannot read {FILE}: {error}")),
    }
}

fn write(state_dir: &Path, store: &Store) -> Result<(), String> {
    fs::create_dir_all(state_dir)
        .map_err(|error| format!("cannot create {}: {error}", state_dir.display()))?;
    let text = toml::to_string(store).map_err(|error| error.to_string())?;
    fs::write(state_dir.join(FILE), text).map_err(|error| format!("cannot write {FILE}: {error}"))
}

/// Takes every such permission of `peer` away; whether there was one.
pub fn revoke(state_dir: &Path, peer: &str) -> Result<bool, String> {
    let mut store = read(state_dir)?;
    let before = store.allow.len();
    store.allow.retain(|entry| entry.peer != peer);
    if store.allow.len() == before {
        return Ok(false);
    }
    write(state_dir, &store)?;
    Ok(true)
}

/// Whether tasks `peer` asks for on `project` may receive secrets.
pub fn allows(state_dir: &Path, peer: &str, project: &str) -> bool {
    read(state_dir).is_ok_and(|store| {
        store
            .allow
            .iter()
            .any(|entry| entry.peer == peer && entry.projects.iter().any(|known| known == project))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("igris-peer-secrets-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn secrets_go_only_to_the_projects_allowed_for_a_peer() {
        let state = dir("allow");
        assert!(!allows(&state, "vps", "app"), "nothing allowed by default");
        allow(&state, "vps", &["app".to_owned()]).unwrap();
        allow(&state, "vps", &["web".to_owned(), "app".to_owned()]).unwrap();
        assert!(allows(&state, "vps", "app") && allows(&state, "vps", "web"));
        assert!(!allows(&state, "vps", "other"));
        assert!(!allows(&state, "laptop", "app"));
        assert!(allow(&state, "vps", &[]).unwrap_err().contains("--project"));
        assert!(revoke(&state, "vps").unwrap());
        assert!(!allows(&state, "vps", "app"));
        assert!(!revoke(&state, "vps").unwrap());
        let _ = fs::remove_dir_all(&state);
    }

    #[test]
    fn an_unreadable_store_allows_nothing() {
        let state = dir("broken");
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join(FILE), "not = [toml").unwrap();
        assert!(!allows(&state, "vps", "app"));
        let _ = fs::remove_dir_all(&state);
    }
}
