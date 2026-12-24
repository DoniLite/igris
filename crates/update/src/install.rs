//! What is installed on this machine (spec 0015 E1): `install.toml` beside
//! the registry, machine state that never goes into the workspace. It says
//! which channel updates follow and what a rollback goes back to.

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

/// `install.toml` beside the registry at `registry_path`.
pub fn path(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("install.toml")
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
    fn a_machine_without_install_state_follows_stable_releases() {
        let dir = scratch("default");
        let file = path(&dir.join("registry.toml"));
        assert_eq!(file, dir.join("install.toml"));
        let install = load(&file).expect("load");
        assert_eq!(install.channel, Channel::Stable);
        assert!(install.previous.is_none());
        assert!(install.may_download().is_ok());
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
