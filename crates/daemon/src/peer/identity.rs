//! This node's identity: an Ed25519 key and a self-signed certificate in
//! `node/` next to the registry. Peers pin the certificate's fingerprint;
//! no certificate authority is involved.

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Identity {
    pub certificate: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
}

impl Clone for Identity {
    fn clone(&self) -> Self {
        Identity {
            certificate: self.certificate.clone(),
            key: self.key.clone_key(),
        }
    }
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
        if dir.join("cert.pem").exists() || dir.join("key.pem").exists() {
            return Err(format!(
                "{} already holds a node identity; peers pinned it, so it is not replaced",
                dir.display()
            ));
        }
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)
            .map_err(|error| format!("cannot generate the node key: {error}"))?;
        let params = rcgen::CertificateParams::new(vec![format!("{node_id}.igris")])
            .map_err(|error| format!("invalid node id for a certificate: {error}"))?;
        let certificate = params
            .self_signed(&key)
            .map_err(|error| format!("cannot sign the node certificate: {error}"))?;
        fs::create_dir_all(dir)
            .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
        write_private(&dir.join("key.pem"), &key.serialize_pem())?;
        fs::write(dir.join("cert.pem"), certificate.pem())
            .map_err(|error| format!("cannot write the node certificate: {error}"))?;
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
        let key = PrivateKeyDer::from_pem_file(dir.join("key.pem"))
            .map_err(|error| missing("key", error.to_string()))?;
        Ok(Identity { certificate, key })
    }

    pub fn exists(dir: &Path) -> bool {
        dir.join("cert.pem").is_file() && dir.join("key.pem").is_file()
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

/// Writes a file only the user can read.
fn write_private(path: &Path, contents: &str) -> Result<(), String> {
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
        file.write_all(contents.as_bytes())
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
}
