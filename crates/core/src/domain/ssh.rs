//! SSH keys kept as Igris secrets (spec 0028 A3): an OpenSSH private key
//! is checked and its public key read from the key's own unencrypted
//! header, so Igris never implements SSH cryptography.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sha2::{Digest, Sha256};

const BEGIN: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";
const END: &str = "-----END OPENSSH PRIVATE KEY-----";
const MAGIC: &[u8] = b"openssh-key-v1\0";

/// The public half of a private key, which may be shown and shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    /// `<type> <base64>`, the line a server's `authorized_keys` takes.
    pub line: String,
    /// `SHA256:<base64>`, as `ssh-keygen -l` prints it.
    pub fingerprint: String,
}

/// The public key of an OpenSSH private key without a passphrase.
pub fn public_key(private: &str) -> Result<PublicKey, String> {
    let text = private.trim();
    let body = text
        .strip_prefix(BEGIN)
        .and_then(|rest| rest.strip_suffix(END))
        .ok_or("not an OpenSSH private key: it starts with `-----BEGIN OPENSSH PRIVATE KEY-----` (convert an older key with `ssh-keygen -p -f FILE`)")?;
    let joined: String = body.split_whitespace().collect();
    let bytes = STANDARD
        .decode(joined)
        .map_err(|_| "the key is not valid base64".to_owned())?;
    let mut reader = Reader(
        bytes
            .strip_prefix(MAGIC)
            .ok_or("not an openssh-key-v1 key")?,
    );
    let cipher = reader.string()?;
    if cipher != b"none" {
        return Err(
            "this key has a passphrase, which Igris cannot type: give a key without one (`ssh-keygen -p -f FILE`) or let Igris generate one"
                .to_owned(),
        );
    }
    reader.string()?;
    reader.string()?;
    if reader.number()? != 1 {
        return Err("the file holds several keys: give one".to_owned());
    }
    let blob = reader.string()?.to_vec();
    let kind = Reader(&blob).string()?.to_vec();
    let kind = String::from_utf8(kind).map_err(|_| "the key type is not text".to_owned())?;
    Ok(PublicKey {
        line: format!("{kind} {}", STANDARD.encode(&blob)),
        fingerprint: format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&blob))),
    })
}

/// The fingerprint of a public key line, `<type> <base64> [comment]`.
pub fn fingerprint(line: &str) -> Result<String, String> {
    let blob = line
        .split_whitespace()
        .nth(1)
        .ok_or("a public key is `<type> <base64>`")?;
    let blob = STANDARD
        .decode(blob)
        .map_err(|_| "the public key is not valid base64".to_owned())?;
    Ok(format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(Sha256::digest(&blob))
    ))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn number(&mut self) -> Result<u32, String> {
        let (head, rest) = self
            .0
            .split_first_chunk::<4>()
            .ok_or("the key ends too soon")?;
        self.0 = rest;
        Ok(u32::from_be_bytes(*head))
    }

    fn string(&mut self) -> Result<&'a [u8], String> {
        let length = self.number()? as usize;
        if length > self.0.len() {
            return Err("the key ends too soon".to_owned());
        }
        let (value, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(value)
    }
}

/// A private key file for tests, built around a throwaway public key, and
/// that key's public line and fingerprint.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A throwaway key `ssh-keygen -t ed25519` made, and the fingerprint
    /// `ssh-keygen -l` printed for it.
    pub(crate) const PUBLIC: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJT65ZG03VDciRGtXoQUsPpSB8uSCYtng8lKN3Ix8MCL";
    pub(crate) const FINGERPRINT: &str = "SHA256:mQUhlOf9409o2DoZ3lD1wi3UTBQ5AVnZVKWHHK1Q3xY";

    fn string(bytes: &[u8]) -> Vec<u8> {
        let mut out = (bytes.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(bytes);
        out
    }

    /// An openssh-key-v1 file around the public key above, with a stand-in
    /// for the private part: the header is all Igris reads.
    pub(crate) fn container(cipher: &str, keys: u32) -> String {
        let blob = STANDARD
            .decode(PUBLIC.split_whitespace().nth(1).expect("blob"))
            .expect("base64");
        let mut bytes = MAGIC.to_vec();
        bytes.extend(string(cipher.as_bytes()));
        bytes.extend(string(b"none"));
        bytes.extend(string(b""));
        bytes.extend(keys.to_be_bytes());
        bytes.extend(string(&blob));
        bytes.extend(string(&[0; 64]));
        let body = STANDARD.encode(bytes);
        let lines: Vec<&str> = body
            .as_bytes()
            .chunks(70)
            .map(|chunk| std::str::from_utf8(chunk).expect("ascii"))
            .collect();
        format!("{BEGIN}\n{}\n{END}\n", lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{FINGERPRINT, PUBLIC, container};
    use super::*;

    #[test]
    fn a_fingerprint_is_the_one_ssh_shows() {
        // GitHub's published ed25519 host key and fingerprint.
        assert_eq!(
            fingerprint(
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl"
            )
            .expect("fingerprint"),
            "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU"
        );
    }

    #[test]
    fn the_public_key_and_its_fingerprint_come_from_the_key_s_header() {
        let key = public_key(&container("none", 1)).expect("key");
        assert_eq!(key.line, PUBLIC);
        assert_eq!(key.fingerprint, FINGERPRINT);
        assert_eq!(
            fingerprint(&format!("{PUBLIC} test")).expect("line"),
            FINGERPRINT
        );
    }

    #[test]
    fn a_key_igris_cannot_use_is_refused_with_what_to_do() {
        for (text, expected) in [
            (container("aes256-ctr", 1), "passphrase"),
            (container("none", 2), "several keys"),
            (
                "-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----".to_owned(),
                "ssh-keygen -p",
            ),
            (format!("{BEGIN}\n!!!\n{END}"), "base64"),
            (format!("{BEGIN}\nAAAA\n{END}"), "openssh-key-v1"),
        ] {
            let error = public_key(&text).expect_err(&text);
            assert!(error.contains(expected), "{error}");
        }
        let short = container("none", 1);
        let cut = short.len() / 2;
        let truncated = format!("{}\n{END}", &short[..cut]);
        assert!(public_key(&truncated).is_err());
    }
}
