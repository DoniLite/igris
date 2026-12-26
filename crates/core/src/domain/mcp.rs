//! An MCP server declared in the workspace (spec 0018 S3): a stdio
//! command or a remote URL, the secrets `igris mcp run` gives it, plain
//! variables, and a scope. Never a secret value: a remote server names its
//! secrets as `{secret:ID}` in `[headers]` or its `url` (spec 0028 A1), and
//! `igris mcp run` relays to it with the values filled in.

use crate::domain::peer::is_plain_name;
use crate::domain::space::{reserved_env, valid_env_name};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct McpFile {
    pub id: String,
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub scope: Option<String>,
    /// A remote server's HTTP headers; values may name `{secret:ID}`.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

impl McpFile {
    /// Whether `igris mcp run` relays to this remote server, because it
    /// needs a secret; otherwise the harness connects to its URL itself.
    pub fn relayed(&self) -> bool {
        self.url.is_some() && !self.named_secrets().is_empty()
    }

    /// The secrets named in the headers and the URL, each once.
    pub fn named_secrets(&self) -> Vec<String> {
        let mut named: Vec<String> = Vec::new();
        for text in self.url.iter().chain(self.headers.values()) {
            for id in templates(text).unwrap_or_default() {
                if !named.contains(&id) {
                    named.push(id);
                }
            }
        }
        named
    }
}

const OPEN: &str = "{secret:";

/// Headers the relay sets itself.
const RESERVED_HEADERS: [&str; 7] = [
    "host",
    "content-type",
    "content-length",
    "accept",
    "mcp-session-id",
    "transfer-encoding",
    "connection",
];

/// The secret ids `text` names as `{secret:ID}`.
pub fn templates(text: &str) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        let after = &rest[start + OPEN.len()..];
        let end = after
            .find('}')
            .ok_or("a secret is written `{secret:ID}`: a `}` is missing")?;
        let id = &after[..end];
        if !is_plain_name(id) {
            return Err(format!("`{OPEN}{id}}}`: the secret id must be a plain id"));
        }
        found.push(id.to_owned());
        rest = &after[end + 1..];
    }
    Ok(found)
}

/// `text` with each `{secret:ID}` replaced by `value(ID)`, percent-encoded
/// for a URL when `url`; the first id without a value as the error.
pub fn fill(
    text: &str,
    value: &dyn Fn(&str) -> Option<String>,
    url: bool,
) -> Result<String, String> {
    let mut filled = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        filled.push_str(&rest[..start]);
        let after = &rest[start + OPEN.len()..];
        let end = after.find('}').ok_or_else(|| after.to_owned())?;
        let id = &after[..end];
        let found = value(id).ok_or_else(|| id.to_owned())?;
        if url {
            filled.push_str(&encode(&found));
        } else {
            filled.push_str(&found);
        }
        rest = &after[end + 1..];
    }
    filled.push_str(rest);
    Ok(filled)
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// `text` without its templates.
fn without_templates(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        plain.push_str(&rest[..start]);
        rest = match rest[start..].find('}') {
            Some(end) => &rest[start + end + 1..],
            None => "",
        };
        plain.push(' ');
    }
    plain.push_str(rest);
    plain
}

/// A known token shape, or a long word mixing letters and digits.
fn plain_token(text: &str) -> bool {
    crate::domain::session::looks_like_secret(text)
        || text
            .split(|character: char| {
                !(character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.'))
            })
            .any(|word| {
                word.len() >= 16
                    && word.chars().any(|c| c.is_ascii_alphabetic())
                    && word.chars().any(|c| c.is_ascii_digit())
            })
}

/// Whether `url` speaks HTTPS, or plain HTTP to this machine.
fn safe_for_secrets(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// Reads and checks an `mcp` file.
pub fn validate(text: &str) -> Result<McpFile, String> {
    let file: McpFile =
        toml::from_str(text).map_err(|error| format!("mcp: {}", error.message()))?;
    if file.id == "igris" {
        return Err("`igris` names Igris's own server: choose another id".to_owned());
    }
    if !is_plain_name(&file.id) {
        return Err(format!(
            "id `{}` must be a plain id: letters, digits, `-`, `_`, `.`",
            file.id
        ));
    }
    match (&file.command, &file.url) {
        (Some(_), Some(_)) => {
            return Err("an mcp server has a `command` or a `url`, not both".to_owned());
        }
        (None, None) => {
            return Err("an mcp server needs a `command` (a list) or a `url`".to_owned());
        }
        (Some(command), None) if command.is_empty() || command[0].trim().is_empty() => {
            return Err("`command` names the program first".to_owned());
        }
        (None, Some(url)) if !(url.starts_with("https://") || url.starts_with("http://")) => {
            return Err("`url` must start with https:// or http://".to_owned());
        }
        (None, Some(url))
            if url
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || "\"'`<>\\".contains(c)) =>
        {
            return Err(
                "`url` holds a space, a quote, or a control character: give one plain address"
                    .to_owned(),
            );
        }
        _ => {}
    }
    if file.url.is_some() && !file.secrets.is_empty() {
        return Err(
            "a remote server names its secrets in `[headers]` or its `url`, as `{secret:ID}`: remove `secrets`"
                .to_owned(),
        );
    }
    if file.url.is_none() && !file.headers.is_empty() {
        return Err("`headers` are for a remote server: give it a `url`".to_owned());
    }
    if let Some(url) = &file.url {
        templates(url).map_err(|error| format!("`url`: {error}"))?;
        let query = without_templates(url.split_once('?').map_or("", |(_, query)| query));
        if plain_token(&query) {
            return Err(
                "`url` holds what looks like a token: write `{secret:ID}` and keep the value with `igris secret set`"
                    .to_owned(),
            );
        }
    }
    for (name, value) in &file.headers {
        if name.is_empty()
            || !name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '-')
        {
            return Err(format!(
                "`{name}` is not a header name: letters, digits, and `-`"
            ));
        }
        if RESERVED_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            return Err(format!("header `{name}` is set by Igris's relay"));
        }
        if value.chars().any(char::is_control) {
            return Err(format!("header `{name}` holds a control character"));
        }
        templates(value).map_err(|error| format!("header `{name}`: {error}"))?;
        if plain_token(&without_templates(value)) {
            return Err(format!(
                "header `{name}` holds what looks like a token: write `{{secret:ID}}` and keep the value with `igris secret set`"
            ));
        }
    }
    if file.relayed() && !safe_for_secrets(file.url.as_deref().unwrap_or_default()) {
        return Err(
            "a server given secrets needs an https:// `url` (plain http only to this machine)"
                .to_owned(),
        );
    }
    for id in &file.secrets {
        if !is_plain_name(id) {
            return Err(format!("secret id `{id}` must be a plain id"));
        }
    }
    for (name, value) in &file.env {
        if !valid_env_name(name) {
            return Err(format!("`{name}` is not a valid environment variable name"));
        }
        if reserved_env(name) {
            return Err(format!(
                "`{name}`: Igris, the system, or a program loader relies on this variable; choose another name"
            ));
        }
        if crate::domain::session::looks_like_secret(value) {
            return Err(format!(
                "env `{name}` looks like a secret value: declare a secret (igris secret set) and list it in `secrets`"
            ));
        }
    }
    if file
        .command
        .iter()
        .flatten()
        .any(|word| crate::domain::session::looks_like_secret(word))
    {
        return Err(
            "`command` holds what looks like a secret value: pass it as a secret".to_owned(),
        );
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(extra: &str) -> String {
        format!("id = \"coolify\"\nurl = \"https://coolify.example.com/mcp\"\n{extra}")
    }

    #[test]
    fn headers_name_secrets_and_make_the_server_relayed() {
        let file = validate(&remote(
            "[headers]\nAuthorization = \"Bearer {secret:coolify.token}\"\nX-Team = \"ops\"\n",
        ))
        .expect("valid");
        assert!(file.relayed());
        assert_eq!(file.named_secrets(), vec!["coolify.token".to_owned()]);
        let plain = validate(&remote("")).expect("valid");
        assert!(!plain.relayed(), "no secret: the harness connects itself");
        assert!(plain.named_secrets().is_empty());
    }

    #[test]
    fn a_secret_in_the_url_makes_the_server_relayed() {
        let file = validate(
            "id = \"penpot\"\nurl = \"https://design.example.com/mcp?token={secret:penpot}&x={secret:penpot}\"\n",
        )
        .expect("valid");
        assert!(file.relayed());
        assert_eq!(file.named_secrets(), vec!["penpot".to_owned()]);
    }

    #[test]
    fn plain_tokens_and_broken_templates_are_refused() {
        for (extra, expected) in [
            (
                "[headers]\nAuthorization = \"Bearer 9f8e7d6c5b4a39281706f5e4\"\n",
                "{secret:",
            ),
            (
                "[headers]\nAuthorization = \"Bearer ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n",
                "{secret:",
            ),
            (
                "[headers]\nAuthorization = \"Bearer {secret:coolify\"\n",
                "{secret:ID}",
            ),
            (
                "[headers]\nAuthorization = \"Bearer {secret:no way}\"\n",
                "plain id",
            ),
            (
                "[headers]\nAuthorization = \"Bearer {secret:}\"\n",
                "plain id",
            ),
            ("[headers]\n\"Bad Name\" = \"x\"\n", "header name"),
            ("[headers]\nHost = \"evil.example.com\"\n", "Host"),
            ("[headers]\nmcp-session-id = \"x\"\n", "mcp-session-id"),
            ("[headers]\nX-Line = \"a\\nb\"\n", "control"),
        ] {
            let error = validate(&remote(extra)).expect_err(extra);
            assert!(error.contains(expected), "{extra}: {error}");
        }
        let error = validate(
            "id = \"p\"\nurl = \"https://design.example.com/mcp?token=9f8e7d6c5b4a39281706f5e4\"\n",
        )
        .expect_err("plain token in the url");
        assert!(error.contains("{secret:"), "{error}");
    }

    #[test]
    fn a_relayed_server_speaks_https_or_stays_on_this_machine() {
        let error = validate(
            "id = \"c\"\nurl = \"http://coolify.example.com/mcp\"\n[headers]\nAuthorization = \"Bearer {secret:c}\"\n",
        )
        .expect_err("plain http");
        assert!(error.contains("https://"), "{error}");
        for host in ["127.0.0.1:8080", "localhost:3000", "[::1]:9000"] {
            validate(&format!(
                "id = \"c\"\nurl = \"http://{host}/mcp\"\n[headers]\nAuthorization = \"Bearer {{secret:c}}\"\n"
            ))
            .expect(host);
        }
        validate("id = \"c\"\nurl = \"http://coolify.example.com/mcp\"\n")
            .expect("a direct entry: the harness decides");
    }

    #[test]
    fn headers_belong_to_a_remote_server() {
        let error = validate(
            "id = \"c\"\ncommand = [\"npx\", \"server\"]\n[headers]\nAuthorization = \"Bearer {secret:c}\"\n",
        )
        .expect_err("stdio");
        assert!(error.contains("`url`"), "{error}");
        let error = validate(&remote("secrets = [\"c\"]\n")).expect_err("secrets on remote");
        assert!(error.contains("{secret:"), "{error}");
    }

    #[test]
    fn templates_are_filled_and_url_values_encoded() {
        let value = |id: &str| (id == "c").then(|| "a b/c".to_owned());
        assert_eq!(
            fill("Bearer {secret:c}", &value, false).expect("header"),
            "Bearer a b/c"
        );
        assert_eq!(
            fill("https://h/mcp?t={secret:c}", &value, true).expect("url"),
            "https://h/mcp?t=a%20b%2Fc"
        );
        assert_eq!(
            fill("{secret:gone}", &value, false).expect_err("missing"),
            "gone"
        );
    }
}
