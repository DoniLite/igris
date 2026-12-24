//! Runtime files: `daemon.json` (who runs, on which port) and `token`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Where one registry's daemon keeps its runtime files.
#[derive(Debug, Clone)]
pub struct Paths {
    pub dir: PathBuf,
}

impl Paths {
    pub fn for_registry(registry_path: &Path) -> Result<Self, String> {
        let parent = registry_path
            .parent()
            .ok_or_else(|| "registry path has no parent directory".to_owned())?;
        Ok(Paths {
            dir: parent.join("daemon"),
        })
    }

    pub fn info(&self) -> PathBuf {
        self.dir.join("daemon.json")
    }

    pub fn token(&self) -> PathBuf {
        self.dir.join("token")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    pub pid: u32,
    pub port: u16,
    pub version: String,
    pub started: String,
    /// Where the node listens for peers, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_address: Option<String>,
    /// This machine's state folder, so the CLI can tell whether its
    /// `--state` reaches the running daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_dir: Option<PathBuf>,
    /// The policies folder of this daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policies_dir: Option<PathBuf>,
}

pub fn read_info(paths: &Paths) -> Result<Option<Info>, String> {
    match fs::read_to_string(paths.info()) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!("invalid {}: {error}", paths.info().display())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {}: {error}", paths.info().display())),
    }
}

pub fn read_token(paths: &Paths) -> Result<String, String> {
    fs::read_to_string(paths.token())
        .map(|token| token.trim().to_owned())
        .map_err(|error| format!("cannot read {}: {error}", paths.token().display()))
}

/// A fresh random token, 32 bytes as hex.
pub fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| format!("cannot generate a token: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Writes the token readable by the user only, then `daemon.json`.
pub fn write(paths: &Paths, info: &Info, token: &str) -> Result<(), String> {
    fs::create_dir_all(&paths.dir)
        .map_err(|error| format!("cannot create {}: {error}", paths.dir.display()))?;
    write_private(&paths.token(), token)?;
    let text = serde_json::to_string_pretty(info).map_err(|error| error.to_string())?;
    fs::write(paths.info(), text + "\n")
        .map_err(|error| format!("cannot write {}: {error}", paths.info().display()))
}

pub fn remove(paths: &Paths) {
    let _ = fs::remove_file(paths.info());
    let _ = fs::remove_file(paths.token());
}

fn write_private(path: &Path, contents: &str) -> Result<(), String> {
    let _ = fs::remove_file(path);
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        file.write_all(contents.as_bytes())
            .map_err(|error| format!("cannot write {}: {error}", path.display()))
    }
    #[cfg(not(unix))]
    {
        // The config directory is in the user's profile, whose ACL already
        // keeps other users out.
        fs::write(path, contents)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))
    }
}
