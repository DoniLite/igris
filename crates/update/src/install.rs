//! What is installed (spec 0015 E1): `igris.install.toml` beside the
//! executable it describes, machine state that never goes into the
//! workspace. It says which channel updates follow and what a rollback
//! goes back to. Kept with the executable, not the registry, so another
//! registry never makes an evolved executable look stable.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Which releases an install follows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Verified upstream releases, downloaded as they are.
    #[default]
    Stable,
    /// Upstream releases rebuilt with this owner's evolutions.
    Evolved,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Evolved => "evolved",
        }
    }
}

/// The executable a rollback goes back to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Previous {
    pub path: String,
    pub version: String,
    /// The channel and evolutions of that executable, restored with it.
    #[serde(default)]
    pub channel: Channel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_set: Option<String>,
}

/// What is installed here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    #[serde(default)]
    pub channel: Channel,
    /// The active version, once an update or activation recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The evolutions built into the active executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_set: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Previous>,
}

impl Install {
    /// The state once another executable (`version`, on `channel`, with
    /// `patch_set`) replaced this one, which is kept at `previous_path`.
    pub fn replaced(
        &self,
        previous_path: &str,
        version: &str,
        channel: Channel,
        patch_set: Option<&str>,
    ) -> Install {
        Install {
            channel,
            version: Some(version.to_owned()),
            patch_set: patch_set.map(str::to_owned),
            previous: Some(Previous {
                path: previous_path.to_owned(),
                version: self
                    .version
                    .clone()
                    .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned()),
                channel: self.channel,
                patch_set: self.patch_set.clone(),
            }),
        }
    }

    /// The state once a rollback put the kept executable back: its own
    /// version, channel, and evolutions, with this one kept in turn.
    pub fn rolled_back(&self, previous_path: &str) -> Install {
        match &self.previous {
            Some(previous) => self.replaced(
                previous_path,
                &previous.version,
                previous.channel,
                previous.patch_set.as_deref(),
            ),
            None => self.clone(),
        }
    }

    /// Whether `igris update` may download a release over this install:
    /// never over an evolved one, which a release would silently undo.
    pub fn may_download(&self) -> Result<(), String> {
        match self.channel {
            Channel::Stable => Ok(()),
            Channel::Evolved => Err(format!(
                "this install is evolved ({}): a downloaded release would drop your evolutions, so `igris update` leaves it as it is; new releases are rebuilt with them through `igris evolve`, or switch back with `igris evolve channel stable`",
                self.patch_set
                    .as_deref()
                    .map_or("no patch set recorded".to_owned(), |set| format!(
                        "patch set {set}"
                    ))
            )),
        }
    }
}

/// The install state of the executable at `exe`.
pub fn path(exe: &Path) -> PathBuf {
    exe.with_file_name("igris.install.toml")
}

/// The install state; a stable install when the file does not exist. A
/// file that cannot be read is an error, never taken for stable.
pub fn load(file: &Path) -> Result<Install, String> {
    match fs::read_to_string(file) {
        Ok(text) => {
            toml::from_str(&text).map_err(|error| format!("{} is invalid: {error}", file.display()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Install::default()),
        Err(error) => Err(format!("cannot read {}: {error}", file.display())),
    }
}

/// Writes the install state, replacing the file in one step.
pub fn save(file: &Path, install: &Install) -> Result<(), String> {
    let text = toml::to_string(install).map_err(|error| error.to_string())?;
    let new = file.with_extension("toml.new");
    fs::write(&new, text).map_err(|error| format!("cannot write {}: {error}", new.display()))?;
    fs::rename(&new, file).map_err(|error| format!("cannot write {}: {error}", file.display()))
}

/// Appends one line to `igris.install.log` beside the executable `exe`:
/// every update, activation, and rollback, with who confirmed it.
pub fn record(
    exe: &Path,
    action: &str,
    from: &str,
    to: &str,
    patch_set: Option<&str>,
    confirmed: &str,
) -> Result<(), String> {
    use std::io::Write;
    let file = exe.with_file_name("igris.install.log");
    let line = serde_json::json!({
        "time": igris::adapters::clock::now(),
        "action": action,
        "from": from,
        "to": to,
        "patch_set": patch_set,
        "confirmed": confirmed,
    });
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .and_then(|mut log| writeln!(log, "{line}"))
        .map_err(|error| format!("cannot write {}: {error}", file.display()))
}

/// Activations a harness asked for, waiting for a person to confirm them
/// in a terminal (`igris evolve confirm ID`), for harnesses whose rules
/// cannot ask the person themselves.
pub mod pending {
    use serde::{Deserialize, Serialize};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// How long a request waits, in seconds.
    const WAIT: u64 = 600;
    const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct Pending {
        pub id: String,
        /// The candidate worktree.
        pub candidate: String,
        /// The checked binary's digest: what the person confirms is what runs.
        pub digest: String,
        pub version: String,
        /// Unix time after which the request is refused.
        pub expires: u64,
    }

    fn dir(registry_path: &Path) -> PathBuf {
        registry_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("pending-activations")
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default()
    }

    fn file(registry_path: &Path, id: &str) -> Result<PathBuf, String> {
        if id.len() != 8 || !id.bytes().all(|byte| ALPHABET.contains(&byte)) {
            return Err(format!("no pending activation `{id}`"));
        }
        Ok(dir(registry_path).join(format!("{id}.json")))
    }

    /// Records a request; returns its id.
    pub fn create(
        registry_path: &Path,
        candidate: &str,
        digest: &str,
        version: &str,
    ) -> Result<String, String> {
        let id: String = (0..8)
            .map(|_| {
                ALPHABET[igris::adapters::clock::random_u16() as usize % ALPHABET.len()] as char
            })
            .collect();
        let pending = Pending {
            id: id.clone(),
            candidate: candidate.to_owned(),
            digest: digest.to_owned(),
            version: version.to_owned(),
            expires: now() + WAIT,
        };
        let folder = dir(registry_path);
        fs::create_dir_all(&folder)
            .map_err(|error| format!("cannot create {}: {error}", folder.display()))?;
        let path = file(registry_path, &id)?;
        let text = serde_json::to_string(&pending).map_err(|error| error.to_string())?;
        fs::write(&path, text)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        Ok(id)
    }

    /// A request still waiting; an expired one is deleted and refused.
    pub fn load(registry_path: &Path, id: &str) -> Result<Pending, String> {
        let path = file(registry_path, id)?;
        let text =
            fs::read_to_string(&path).map_err(|_| format!("no pending activation `{id}`"))?;
        let pending: Pending = serde_json::from_str(&text)
            .map_err(|error| format!("{} is invalid: {error}", path.display()))?;
        if pending.expires < now() {
            let _ = fs::remove_file(&path);
            return Err(format!(
                "the activation request `{id}` expired; ask for it again"
            ));
        }
        Ok(pending)
    }

    pub fn remove(registry_path: &Path, id: &str) {
        if let Ok(path) = file(registry_path, id) {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("igris-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn a_rollback_brings_back_the_whole_install_it_replaced() {
        let stable = Install {
            version: Some("0.1.0".to_owned()),
            ..Install::default()
        };
        let a = stable.replaced("igris.previous", "0.1.0", Channel::Evolved, Some("aaa"));
        let b = a.replaced("igris.previous", "0.1.0", Channel::Evolved, Some("bbb"));
        let back = b.rolled_back("igris.previous");
        assert_eq!(back.channel, Channel::Evolved);
        assert_eq!(back.patch_set.as_deref(), Some("aaa"));
        // Rolling back from the first activation is a stable install again,
        // which updates may download over.
        let back = a.rolled_back("igris.previous");
        assert_eq!(back.channel, Channel::Stable);
        assert_eq!(back.patch_set, None);
        assert!(back.may_download().is_ok());
        // And a second rollback undoes the first.
        assert_eq!(
            back.rolled_back("igris.previous").patch_set.as_deref(),
            Some("aaa")
        );
        assert_eq!(back.rolled_back("igris.previous").channel, Channel::Evolved);
    }

    #[test]
    fn a_machine_without_install_state_follows_stable_releases() {
        let dir = scratch("default");
        let file = path(&dir.join("igris.exe"));
        assert_eq!(file, dir.join("igris.install.toml"));
        let install = load(&file).expect("load");
        assert_eq!(install.channel, Channel::Stable);
        assert!(install.previous.is_none());
        assert!(install.may_download().is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn every_activation_and_rollback_is_recorded() {
        let dir = scratch("log");
        let exe = dir.join("igris.exe");
        record(
            &exe,
            "activate",
            "0.1.0",
            "0.1.0+evolved",
            Some("p-3"),
            "terminal",
        )
        .expect("record");
        record(&exe, "rollback", "0.1.0+evolved", "0.1.0", None, "terminal").expect("record");
        let text = std::fs::read_to_string(dir.join("igris.install.log")).expect("log");
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("json"))
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["action"], "activate");
        assert_eq!(lines[0]["patch_set"], "p-3");
        assert_eq!(lines[0]["confirmed"], "terminal");
        assert_eq!(lines[1]["from"], "0.1.0+evolved");
        assert!(lines[1]["time"].is_string());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_pending_activation_waits_for_a_person_and_expires() {
        let dir = scratch("pending");
        let registry = dir.join("registry.toml");
        let id = pending::create(&registry, "C:/cand", "sha256:ab", "0.1.0+e").expect("create");
        assert_eq!(id.len(), 8);
        let found = pending::load(&registry, &id).expect("load");
        assert_eq!(found.candidate, "C:/cand");
        assert_eq!(found.digest, "sha256:ab");
        assert!(pending::load(&registry, "../x").is_err(), "ids are plain");
        pending::remove(&registry, &id);
        assert!(pending::load(&registry, &id).is_err());
        let old = pending::create(&registry, "C:/cand", "sha256:ab", "0.1.0+e").expect("create");
        let file = dir.join("pending-activations").join(format!("{old}.json"));
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).expect("file")).expect("json");
        value["expires"] = serde_json::json!(0);
        std::fs::write(&file, value.to_string()).expect("age it");
        let expired = pending::load(&registry, &old).expect_err("expired");
        assert!(expired.contains("expired"), "{expired}");
        assert!(!file.exists(), "an expired request is deleted");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_evolved_install_is_kept_and_never_downloaded_over() {
        let dir = scratch("evolved");
        let file = dir.join("install.toml");
        let install = Install {
            channel: Channel::Evolved,
            version: Some("0.1.0".to_owned()),
            patch_set: Some("p-3".to_owned()),
            previous: Some(Previous {
                path: "C:/igris/igris.exe.previous".to_owned(),
                version: "0.1.0".to_owned(),
                channel: Channel::Stable,
                patch_set: None,
            }),
        };
        save(&file, &install).expect("save");
        let loaded = load(&file).expect("load");
        assert_eq!(loaded, install);
        let refused = loaded.may_download().expect_err("evolved");
        assert!(refused.contains("evolved"), "{refused}");
        assert!(refused.contains("p-3"), "{refused}");
        assert!(refused.contains("igris evolve channel stable"), "{refused}");
        std::fs::write(&file, "channel = \"nightly\"\n").expect("bad");
        assert!(
            load(&file).is_err(),
            "an unknown channel is an error, not stable"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
