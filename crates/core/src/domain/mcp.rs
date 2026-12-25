//! An MCP server declared in the workspace (spec 0018 S3): a stdio
//! command or a remote URL, the secrets `igris mcp run` gives it, plain
//! variables, and a scope. Never a secret value.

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
            "a remote server with a static token header is not supported yet: remove `secrets`; the harness handles the server's sign-in"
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
