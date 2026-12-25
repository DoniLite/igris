//! This node's identity: an Ed25519 key and a self-signed certificate in
//! `node/` next to the registry. Peers pin the certificate's fingerprint;
//! no certificate authority is involved. The key is encrypted for the user
//! with DPAPI on Windows (`key.dpapi`) and readable only by the user
//! elsewhere (`key.pem`, mode 0600).

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Identity {
    pub certificate: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
    /// The workspace identity this node says to peers (spec 0022), when
    /// loaded with [`Identity::of_registry`] and the node follows one.
    pub workspace: Option<String>,
}

impl Clone for Identity {
    fn clone(&self) -> Self {
        Identity {
            certificate: self.certificate.clone(),
            key: self.key.clone_key(),
            workspace: self.workspace.clone(),
        }
    }
}

/// The identity of the workspace the registry at `registry_path` follows.
pub fn workspace_identity(registry_path: &Path) -> Option<String> {
    let workspace = igris::application::registry::load_if_exists(registry_path)
        .ok()
        .flatten()?
        .workspace?;
    igris::application::nodes::identity(Path::new(&workspace.path)).ok()
}

impl Identity {
    /// `node/` next to the registry.
    pub fn dir(registry_path: &Path) -> Result<PathBuf, String> {
        Ok(registry_path
            .parent()
            .ok_or_else(|| "registry path has no parent directory".to_owned())?
            .join("node"))
    }

    /// Creates a key and certificate for `node_id`. An existing identity is
    /// never replaced: peers pinned it.
    pub fn create(dir: &Path, node_id: &str) -> Result<Identity, String> {
        if dir.join("cert.pem").exists() || key_path(dir).is_some() {
            return Err(format!(
                "{} already holds a node identity; peers pinned it, so it is not replaced",
                dir.display()
            ));
        }
        fs::create_dir_all(dir)
            .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
        write_new(dir, node_id, "")?;
        Identity::load(dir)
    }

    /// Replaces the key and certificate with new ones. Every peer pinned
    /// the old fingerprint: each must pair again with `--replace`. The old
    /// files are kept as `*.retired` until the next rotation.
    pub fn rotate(dir: &Path, node_id: &str) -> Result<Identity, String> {
        if !Identity::exists(dir) {
            return Err(format!(
                "no node identity in {}; run `igris node init`",
                dir.display()
            ));
        }
        write_new(dir, node_id, ".new")?;
        for name in ["cert.pem", KEY_FILE] {
            let current = dir.join(name);
            let retired = dir.join(format!("{name}.retired"));
            let _ = fs::remove_file(&retired);
            if current.exists() {
                fs::rename(&current, &retired)
                    .map_err(|error| format!("cannot retire {}: {error}", current.display()))?;
            }
            fs::rename(dir.join(format!("{name}.new")), &current)
                .map_err(|error| format!("cannot install {}: {error}", current.display()))?;
        }
        // A plain key left from before the key was encrypted at rest.
        if KEY_FILE != "key.pem" {
            let _ = fs::remove_file(dir.join("key.pem"));
        }
        Identity::load(dir)
    }

    pub fn load(dir: &Path) -> Result<Identity, String> {
        let missing = |what: &str, error: String| {
            format!(
                "cannot read the node {what} in {}: {error}; run `igris node init`",
                dir.display()
            )
        };
        let certificate = CertificateDer::from_pem_file(dir.join("cert.pem"))
            .map_err(|error| missing("certificate", error.to_string()))?;
        let path = key_path(dir).ok_or_else(|| missing("key", "no key file".to_owned()))?;
        let bytes = fs::read(&path).map_err(|error| missing("key", error.to_string()))?;
        let pem = if path.ends_with("key.dpapi") {
            protect::unprotect(&bytes)?
        } else {
            bytes
        };
        let key = PrivateKeyDer::from_pem_slice(&pem)
            .map_err(|error| missing("key", error.to_string()))?;
        Ok(Identity {
            certificate,
            key,
            workspace: None,
        })
    }

    /// The identity of the registry at `registry_path`, with the identity
    /// of the workspace it follows, said to peers on every exchange.
    pub fn of_registry(registry_path: &Path) -> Result<Identity, String> {
        let mut identity = Identity::load(&Identity::dir(registry_path)?)?;
        identity.workspace = workspace_identity(registry_path);
        Ok(identity)
    }

    pub fn exists(dir: &Path) -> bool {
        dir.join("cert.pem").is_file() && key_path(dir).is_some()
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.certificate)
    }
}

/// `sha256:` and the lowercase hex digest of a certificate.
pub fn fingerprint(certificate: &CertificateDer<'_>) -> String {
    let digest = Sha256::digest(certificate.as_ref());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("sha256:{hex}")
}

/// The short code both sides of a pairing show: the same on both machines
/// only when each holds the other's real fingerprint. Six digits from a
/// digest of both fingerprints, in either order.
pub fn verification_code(one: &str, other: &str) -> String {
    let (low, high) = if one <= other {
        (one, other)
    } else {
        (other, one)
    };
    let digest = Sha256::digest(format!("igris-pair\n{low}\n{high}").as_bytes());
    let number = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{:03} {:03}", number / 1000, number % 1000)
}

#[cfg(windows)]
const KEY_FILE: &str = "key.dpapi";
#[cfg(not(windows))]
const KEY_FILE: &str = "key.pem";

/// The key file present: the encrypted one first, then a plain one left
/// from an older install.
fn key_path(dir: &Path) -> Option<PathBuf> {
    [KEY_FILE, "key.pem"]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

/// Generates a key and certificate into `cert.pem{suffix}` and
/// `{KEY_FILE}{suffix}`.
fn write_new(dir: &Path, node_id: &str, suffix: &str) -> Result<(), String> {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)
        .map_err(|error| format!("cannot generate the node key: {error}"))?;
    let params = rcgen::CertificateParams::new(vec![format!("{node_id}.igris")])
        .map_err(|error| format!("invalid node id for a certificate: {error}"))?;
    let certificate = params
        .self_signed(&key)
        .map_err(|error| format!("cannot sign the node certificate: {error}"))?;
    let key_file = dir.join(format!("{KEY_FILE}{suffix}"));
    let _ = fs::remove_file(&key_file);
    write_private(
        &key_file,
        &protect::protect(key.serialize_pem().as_bytes())?,
    )?;
    fs::write(dir.join(format!("cert.pem{suffix}")), certificate.pem())
        .map_err(|error| format!("cannot write the node certificate: {error}"))
}

/// Encryption of the key at rest: DPAPI for the current user on Windows,
/// none elsewhere (the file mode protects it).
mod protect {
    #[cfg(not(windows))]
    pub(super) fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
        Ok(plain.to_vec())
    }

    #[cfg(not(windows))]
    pub(super) fn unprotect(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("a DPAPI-encrypted node key can only be read on Windows".to_owned())
    }

    #[cfg(windows)]
    pub(super) fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
        transform(plain, true)
    }

    #[cfg(windows)]
    pub(super) fn unprotect(sealed: &[u8]) -> Result<Vec<u8>, String> {
        transform(sealed, false)
    }

    #[cfg(windows)]
    fn transform(input: &[u8], seal: bool) -> Result<Vec<u8>, String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        };
        let length = u32::try_from(input.len()).map_err(|_| "node key too large".to_owned())?;
        let source = CRYPT_INTEGER_BLOB {
            cbData: length,
            pbData: input.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: `source` points to `input`, alive for the call; on
        // success the system allocates `output`, copied then freed here.
        let done = unsafe {
            if seal {
                CryptProtectData(
                    &source,
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &source,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
        };
        if done == 0 {
            return Err(format!(
                "cannot {} the node key for this Windows user: {}",
                if seal { "encrypt" } else { "decrypt" },
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: on success `output` holds `cbData` bytes from LocalAlloc.
        let bytes = unsafe {
            let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            LocalFree(output.pbData.cast());
            bytes
        };
        Ok(bytes)
    }
}

/// Writes a file only the user can read.
fn write_private(path: &Path, contents: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        file.write_all(contents)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))
    }
    #[cfg(not(unix))]
    {
        // The user profile's ACLs restrict it on Windows.
        fs::write(path, contents)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use igris::domain::peer::is_fingerprint;

    #[test]
    fn an_identity_is_created_once_and_loads_with_a_stable_fingerprint() {
        let dir = std::env::temp_dir().join(format!("igris-identity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let created = Identity::create(&dir, "laptop").expect("create");
        assert!(
            is_fingerprint(&created.fingerprint()),
            "{}",
            created.fingerprint()
        );
        let loaded = Identity::load(&dir).expect("load");
        assert_eq!(loaded.fingerprint(), created.fingerprint());
        assert!(Identity::create(&dir, "laptop").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_key_is_not_stored_in_plain_text_on_windows() {
        let dir = std::env::temp_dir().join(format!("igris-identity-key-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Identity::create(&dir, "laptop").expect("create");
        let stored = fs::read(dir.join(KEY_FILE)).expect("key file");
        let plain = String::from_utf8_lossy(&stored).contains("PRIVATE KEY");
        assert_eq!(plain, cfg!(not(windows)), "plain key on disk: {plain}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(KEY_FILE))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotation_replaces_the_fingerprint_and_keeps_the_old_files_aside() {
        let dir =
            std::env::temp_dir().join(format!("igris-identity-rotate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = Identity::create(&dir, "laptop").expect("create");
        let second = Identity::rotate(&dir, "laptop").expect("rotate");
        assert_ne!(first.fingerprint(), second.fingerprint());
        assert_eq!(
            Identity::load(&dir).expect("load").fingerprint(),
            second.fingerprint()
        );
        assert!(dir.join("cert.pem.retired").is_file());
        assert!(!dir.join("cert.pem.new").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plain_key_from_an_older_install_still_loads() {
        let dir = std::env::temp_dir().join(format!("igris-identity-plain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).expect("key");
        let certificate = rcgen::CertificateParams::new(vec!["old.igris".to_owned()])
            .expect("params")
            .self_signed(&key)
            .expect("sign");
        fs::write(dir.join("key.pem"), key.serialize_pem()).expect("key");
        fs::write(dir.join("cert.pem"), certificate.pem()).expect("cert");
        assert!(Identity::exists(&dir));
        Identity::load(&dir).expect("load");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn both_sides_compute_the_same_verification_code() {
        let a = format!("sha256:{}", "ab".repeat(32));
        let b = format!("sha256:{}", "cd".repeat(32));
        let c = format!("sha256:{}", "ce".repeat(32));
        let code = verification_code(&a, &b);
        assert_eq!(code, verification_code(&b, &a));
        assert_ne!(code, verification_code(&a, &c));
        assert_eq!(code.len(), 7);
        assert!(code.chars().enumerate().all(|(i, ch)| if i == 3 {
            ch == ' '
        } else {
            ch.is_ascii_digit()
        }));
    }
}
