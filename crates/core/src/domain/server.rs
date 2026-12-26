//! A server declared in the workspace (spec 0028 A3): where and how to
//! reach it over SSH, its pinned host key, and the id of the `ssh-key`
//! secret that opens it. Never a key or a password.

use crate::domain::peer::is_plain_name;
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServerFile {
    pub id: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub user: String,
    /// The `ssh-key` secret that opens the server.
    pub key: String,
    #[serde(default)]
    pub scope: Option<String>,
    /// The server's public host key, `<type> <base64>`; `igris server pin`
    /// records it.
    #[serde(default)]
    pub host_key: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

fn default_port() -> u16 {
    22
}

/// Host key types `ssh` accepts here.
const HOST_KEY_TYPES: [&str; 5] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "ssh-rsa",
];

/// Reads and checks a `server` file.
pub fn validate(text: &str) -> Result<ServerFile, String> {
    let file: ServerFile =
        toml::from_str(text).map_err(|error| format!("server: {}", error.message()))?;
    if !is_plain_name(&file.id) {
        return Err(format!(
            "id `{}` must be a plain id: letters, digits, `-`, `_`, `.`",
            file.id
        ));
    }
    if !valid_host(&file.host) {
        return Err(format!(
            "host `{}`: give a name or an address (letters, digits, `.`, `-`, `:`, `[` `]`), not starting with `-`",
            file.host
        ));
    }
    if file.port == 0 {
        return Err("port must be 1 to 65535".to_owned());
    }
    if !is_plain_name(&file.user) || file.user.starts_with('-') {
        return Err(format!(
            "user `{}` must be a plain name, not starting with `-`",
            file.user
        ));
    }
    if !is_plain_name(&file.key) {
        return Err(format!(
            "key `{}` names an ssh-key secret by its plain id",
            file.key
        ));
    }
    if let Some(host_key) = &file.host_key {
        valid_host_key(host_key)?;
    }
    if file
        .description
        .as_deref()
        .is_some_and(crate::domain::session::looks_like_secret)
    {
        return Err("`description` looks like it holds a secret value".to_owned());
    }
    Ok(file)
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
}

/// Checks a public host key line: `<type> <base64>`.
pub fn valid_host_key(line: &str) -> Result<(), String> {
    let mut words = line.split_whitespace();
    let (Some(kind), Some(blob), None) = (words.next(), words.next(), words.next()) else {
        return Err("host_key is `<type> <base64>`, such as `ssh-ed25519 AAAA...`".to_owned());
    };
    if !HOST_KEY_TYPES.contains(&kind) {
        return Err(format!(
            "host_key type `{kind}`: use {}",
            HOST_KEY_TYPES.join(", ")
        ));
    }
    if blob.len() < 16
        || !blob
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
    {
        return Err("host_key: the key is not base64".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

    fn file(extra: &str) -> String {
        format!(
            "type = \"server\"\nschema = 1\nid = \"stalwart\"\nhost = \"51.75.247.130\"\nuser = \"igris-audit\"\nkey = \"mail.ssh\"\n{extra}"
        )
    }

    #[test]
    fn a_server_says_where_and_how_to_connect() {
        let server = validate(&file(&format!(
            "port = 2222\nscope = \"context:gurren-software\"\nhost_key = \"{KEY}\"\ndescription = \"Stalwart mail server\"\n"
        )))
        .expect("valid");
        assert_eq!(server.port, 2222);
        assert_eq!(server.host_key.as_deref(), Some(KEY));
        assert_eq!(
            validate(&file("")).expect("valid").port,
            22,
            "port 22 by default"
        );
        validate(&file("").replace("51.75.247.130", "mail.example.com")).expect("a name");
        validate(&file("").replace("51.75.247.130", "[2001:db8::1]")).expect("ipv6");
    }

    #[test]
    fn nothing_that_reaches_the_ssh_command_line_may_look_like_an_option() {
        for (from, to, expected) in [
            ("51.75.247.130", "-oProxyCommand=x", "host"),
            ("51.75.247.130", "-oProxyJump", "host"),
            ("51.75.247.130", "a b", "host"),
            ("51.75.247.130", "", "host"),
            ("igris-audit", "-oX", "user"),
            ("igris-audit", "a b", "user"),
            ("mail.ssh", "../key", "key"),
            ("id = \"stalwart\"", "id = \"a/b\"", "id"),
        ] {
            let error = validate(&file("").replace(from, to)).expect_err(to);
            assert!(error.contains(expected), "{to}: {error}");
        }
    }

    #[test]
    fn a_pinned_host_key_is_a_known_type_in_base64() {
        for (key, expected) in [
            ("ssh-ed25519", "<type> <base64>"),
            ("ssh-dss AAAAB3NzaC1kc3MAAACBAP", "type"),
            ("ssh-ed25519 not*base64*at*all!", "base64"),
            ("ssh-ed25519 AAAA AAAA", "<type> <base64>"),
            ("ssh-ed25519 AAAAC3Nz", "base64"),
        ] {
            let error = validate(&file(&format!("host_key = \"{key}\"\n"))).expect_err(key);
            assert!(error.contains(expected), "{key}: {error}");
        }
        assert!(validate(&file("port = 0\n")).unwrap_err().contains("port"));
    }
}
