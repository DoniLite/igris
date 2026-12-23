//! The operating system's credential store (spec 0012): Windows Credential
//! Manager, the macOS login Keychain, the Secret Service on Linux. A
//! machine without one (no session bus) answers `Unavailable`, and Igris
//! uses its file store instead.

use crate::application::secrets::{Keystore, StoreError};
use keyring_core::{CredentialStore, Entry, Error};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// How long Igris waits for the system's store to open: a session bus
/// that accepts a connection and never answers must not hang a command.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

/// The system store, under a service name of this registry's own.
pub struct Os {
    service: String,
}

impl Os {
    /// Secrets of the default registry live under the service `igris`;
    /// another registry (a scratch machine, a test) gets a service of its
    /// own, so the two never share values.
    pub fn for_registry(registry_path: &Path) -> Self {
        // One registry reached by two spellings (relative, a link, other
        // separators) keeps one service.
        let plain = |path: &Path| {
            let real = std::fs::canonicalize(path)
                .or_else(|_| std::path::absolute(path))
                .unwrap_or_else(|_| path.to_path_buf());
            let text = real.display().to_string();
            text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
        };
        let path = plain(registry_path);
        let default = crate::application::registry::default_path()
            .ok()
            .map(|default| plain(&default));
        let service = if default.as_deref() == Some(path.as_str()) {
            "igris".to_owned()
        } else {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(path.as_bytes());
            let short: String = digest
                .iter()
                .take(4)
                .map(|byte| format!("{byte:02x}"))
                .collect();
            format!("igris-{short}")
        };
        Os { service }
    }

    /// The service name values are kept under.
    pub fn service(&self) -> &str {
        &self.service
    }

    fn entry(&self, id: &str) -> Result<Entry, StoreError> {
        let store = store()?;
        Entry::new_in_store(&store, &self.service, id).map_err(failed)
    }
}

impl Keystore for Os {
    fn set(&self, id: &str, value: &str) -> Result<(), StoreError> {
        self.entry(id)?.set_password(value).map_err(failed)
    }

    fn get(&self, id: &str) -> Result<Option<String>, StoreError> {
        match self.entry(id)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    fn remove(&self, id: &str) -> Result<(), StoreError> {
        match self.entry(id)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(failed(error)),
        }
    }
}

fn failed(error: Error) -> StoreError {
    StoreError::Failed(error.to_string())
}

/// The system store, opened once per process; `Unavailable` when this
/// machine has none or it does not open in time. Only a store that opened
/// is kept: a failure is tried again at the next call.
fn store() -> Result<Arc<CredentialStore>, StoreError> {
    static STORE: OnceLock<Arc<CredentialStore>> = OnceLock::new();
    if let Some(store) = STORE.get() {
        return Ok(store.clone());
    }
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(open());
    });
    let opened = receive
        .recv_timeout(OPEN_TIMEOUT)
        .unwrap_or_else(|_| Err("the system's credential store did not answer".to_owned()));
    match opened {
        Ok(store) => Ok(STORE.get_or_init(|| store).clone()),
        // Windows and macOS always have a store: one that does not open is
        // a failure to report, never a reason to write a file.
        Err(message) if cfg!(any(windows, target_os = "macos")) => Err(StoreError::Failed(message)),
        Err(message) => Err(StoreError::Unavailable(message)),
    }
}

#[cfg(windows)]
fn open() -> Result<Arc<CredentialStore>, String> {
    let store: Arc<CredentialStore> =
        windows_native_keyring_store::Store::new().map_err(|error| error.to_string())?;
    Ok(store)
}

#[cfg(target_os = "macos")]
fn open() -> Result<Arc<CredentialStore>, String> {
    let store: Arc<CredentialStore> =
        apple_native_keyring_store::keychain::Store::new().map_err(|error| error.to_string())?;
    Ok(store)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open() -> Result<Arc<CredentialStore>, String> {
    // No session bus (a server, a container): the file store takes over.
    let store: Arc<CredentialStore> =
        zbus_secret_service_keyring_store::Store::new().map_err(|error| error.to_string())?;
    Ok(store)
}

#[cfg(not(any(windows, unix)))]
fn open() -> Result<Arc<CredentialStore>, String> {
    Err("this system has no credential store Igris knows".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scratch_registry_never_shares_the_default_service() {
        let scratch = Os::for_registry(Path::new("C:/tmp/scratch/registry.toml"));
        assert!(
            scratch.service().starts_with("igris-"),
            "{}",
            scratch.service()
        );
        assert_ne!(
            scratch.service(),
            Os::for_registry(Path::new("C:/tmp/other/registry.toml")).service()
        );
        assert_ne!(
            scratch.service(),
            Os::for_registry(Path::new("C:/tmp/scratch/second.toml")).service(),
            "two registries in one folder shared a service"
        );
        if let Ok(default) = crate::application::registry::default_path() {
            assert_eq!(Os::for_registry(&default).service(), "igris");
        }
    }
}
