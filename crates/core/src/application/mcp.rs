//! MCP servers kept in the workspace (spec 0018 S3): declaring one,
//! listing and removing them, and what `igris mcp run` starts: the
//! server's command with its listed secrets, or a relay to a remote server
//! with the secrets its headers and URL name (spec 0028 A1), only where its
//! scope applies.

use crate::application::secrets::{self, Keystore};
use crate::application::skills::checked_scope;
use crate::application::{space, space_sync};
use crate::domain::mcp::{self, McpFile};
use crate::domain::registry::Project;
use crate::domain::space::{CATALOG, Entry, FileType, Scope};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Where `igris mcp add` puts declarations; the person may move them.
const FOLDER: &str = "mcp";

/// A server of the workspace, as `igris mcp list` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Server {
    pub id: String,
    pub scope: String,
    /// The command line or the URL.
    pub target: String,
    /// Each listed secret, and whether this machine holds its value.
    pub secrets: Vec<(String, bool)>,
    /// The declaration, relative to the workspace.
    pub path: String,
}

/// What `igris mcp run` starts. Its `Debug` never shows values.
#[derive(Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl std::fmt::Debug for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.env.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("Launch")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("env", &names)
            .finish()
    }
}

/// What `igris mcp run` does for a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// Starts the server's command.
    Command(Launch),
    /// Relays stdio messages to the remote server.
    Relay(Relay),
}

/// A remote server with its secrets filled in. Its `Debug` never shows
/// the URL or header values.
#[derive(Clone, PartialEq, Eq)]
pub struct Relay {
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The ids of the secrets given, to name one the server refuses.
    pub secrets: Vec<String>,
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("Relay")
            .field("headers", &names)
            .field("secrets", &self.secrets)
            .finish()
    }
}

/// Writes `server` to `mcp/<id>.toml` and commits it; returns its path.
/// Its scope must name a defined target and its secrets declared ones.
pub fn add(root: &Path, server: &McpFile, machine: &str) -> Result<String, String> {
    let text = render(server);
    mcp::validate(&text)?;
    let entries = space::scan(root)?.entries;
    if find(&entries, &server.id).is_some() {
        return Err(format!("an mcp server `{}` is already declared", server.id));
    }
    if let Some(scope) = &server.scope {
        checked_scope(&entries, scope).map_err(|error| format!("scope `{scope}`: {error}"))?;
    }
    for id in server.secrets.iter().chain(&server.named_secrets()) {
        if !entries
            .iter()
            .any(|entry| entry.file_type == FileType::Secret && entry.id.as_deref() == Some(id))
        {
            return Err(format!(
                "secret `{id}` is not declared: declare it with `igris secret set {id} --env NAME`"
            ));
        }
    }
    let relative = format!("{FOLDER}/{}.toml", server.id);
    let file = root.join(&relative);
    if fs::symlink_metadata(&file).is_ok() {
        return Err(format!("{relative} already exists"));
    }
    fs::create_dir_all(root.join(FOLDER))
        .map_err(|error| format!("cannot create {FOLDER}/: {error}"))?;
    fs::write(&file, &text).map_err(|error| format!("cannot write {relative}: {error}"))?;
    let problems: Vec<String> = space::check(root)?
        .problems
        .into_iter()
        .filter(|problem| problem.path == relative)
        .map(|problem| problem.message)
        .collect();
    if !problems.is_empty() {
        let _ = fs::remove_file(&file);
        space::check(root)?;
        return Err(problems.join("\n"));
    }
    space_sync::commit_paths(
        root,
        machine,
        &[relative.clone(), CATALOG.to_owned()],
        &format!("igris: add mcp server {}", server.id),
    )?;
    Ok(relative)
}

fn render(server: &McpFile) -> String {
    let mut table = toml::Table::new();
    let text = |value: &str| toml::Value::String(value.to_owned());
    table.insert("type".to_owned(), text("mcp"));
    table.insert("schema".to_owned(), toml::Value::Integer(1));
    table.insert("id".to_owned(), text(&server.id));
    if let Some(command) = &server.command {
        table.insert(
            "command".to_owned(),
            toml::Value::Array(command.iter().map(|word| text(word)).collect()),
        );
    }
    if let Some(url) = &server.url {
        table.insert("url".to_owned(), text(url));
    }
    if !server.secrets.is_empty() {
        table.insert(
            "secrets".to_owned(),
            toml::Value::Array(server.secrets.iter().map(|id| text(id)).collect()),
        );
    }
    if !server.env.is_empty() {
        let env: toml::Table = server
            .env
            .iter()
            .map(|(name, value)| (name.clone(), text(value)))
            .collect();
        table.insert("env".to_owned(), toml::Value::Table(env));
    }
    if let Some(scope) = &server.scope {
        table.insert("scope".to_owned(), text(scope));
    }
    if !server.headers.is_empty() {
        let headers: toml::Table = server
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), text(value)))
            .collect();
        table.insert("headers".to_owned(), toml::Value::Table(headers));
    }
    toml::to_string(&table).unwrap_or_default()
}

fn find<'a>(entries: &'a [Entry], id: &str) -> Option<&'a Entry> {
    entries
        .iter()
        .find(|entry| entry.file_type == FileType::Mcp && entry.id.as_deref() == Some(id))
}

/// The workspace's valid servers, sorted by id.
pub fn servers(root: &Path) -> Result<Vec<(Entry, McpFile)>, String> {
    let mut found = Vec::new();
    for entry in space::scan(root)?.entries {
        if entry.file_type != FileType::Mcp {
            continue;
        }
        let Ok(text) = fs::read_to_string(root.join(&entry.path)) else {
            continue;
        };
        if let Ok(file) = mcp::validate(&text) {
            found.push((entry, file));
        }
    }
    found.sort_by(|a, b| a.1.id.cmp(&b.1.id));
    Ok(found)
}

/// The servers with their scope, target, and which listed secrets this
/// machine holds.
pub fn list(root: &Path, state: &Path, os: &dyn Keystore) -> Result<Vec<Server>, String> {
    let held: Vec<String> = secrets::list(root, state, os)?
        .into_iter()
        .filter(|listed| listed.state != secrets::State::Missing)
        .map(|listed| listed.id)
        .collect();
    Ok(servers(root)?
        .into_iter()
        .map(|(entry, file)| Server {
            scope: String::from(entry.scope.clone().unwrap_or(Scope::All)),
            target: match (&file.command, &file.url) {
                (Some(command), _) => command.join(" "),
                (None, Some(url)) => url.clone(),
                (None, None) => String::new(),
            },
            secrets: file
                .secrets
                .iter()
                .chain(&file.named_secrets())
                .map(|id| (id.clone(), held.contains(id)))
                .collect(),
            path: entry.path,
            id: file.id,
        })
        .collect())
}

/// Removes server `id`'s declaration and commits it; returns its path.
pub fn remove(root: &Path, id: &str, machine: &str) -> Result<String, String> {
    let entries = space::scan(root)?.entries;
    let entry = find(&entries, id).ok_or_else(|| format!("no mcp server `{id}`"))?;
    let path = entry.path.clone();
    fs::remove_file(root.join(&path)).map_err(|error| format!("cannot remove {path}: {error}"))?;
    space::check(root)?;
    space_sync::commit_paths(
        root,
        machine,
        &[path.clone(), CATALOG.to_owned()],
        &format!("igris: remove mcp server {id}"),
    )?;
    Ok(path)
}

/// What `igris mcp run id` does for `project` (none outside a project):
/// starts the server's command, or relays to a remote server that needs
/// secrets. Refused where the server's scope does not apply or a secret it
/// needs is not given.
pub fn start(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    id: &str,
    project: Option<&Project>,
) -> Result<Start, String> {
    let file = covered(root, id, project)?;
    if !file.relayed() {
        return command(root, state, os, &file, project).map(Start::Command);
    }
    let gift = secrets::for_place(root, state, os, project)?;
    let value = |wanted: &str| {
        gift.given
            .iter()
            .find(|given| given.id == wanted)
            .map(|given| given.value.clone())
    };
    let missing: Vec<String> = file
        .named_secrets()
        .into_iter()
        .filter(|wanted| value(wanted).is_none())
        .map(|wanted| format!(
            "secret `{wanted}` is not given here (no value on this machine, or its scope does not cover this place): igris secret set {wanted}"
        ))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "mcp server `{id}` not started:\n{}",
            missing.join("\n")
        ));
    }
    relay(&file, &value).map(Start::Relay)
}

/// The relay to remote server `file`, its URL and headers filled with
/// `value` of each secret they name.
fn relay(file: &McpFile, value: &dyn Fn(&str) -> Option<String>) -> Result<Relay, String> {
    let url = mcp::fill(file.url.as_deref().unwrap_or_default(), value, true)?;
    let headers = file
        .headers
        .iter()
        .map(|(name, template)| Ok((name.clone(), mcp::fill(template, value, false)?)))
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Relay {
        url,
        headers,
        secrets: file.named_secrets(),
    })
}

/// The program of server `file`'s command: a name on PATH or an absolute
/// path outside the workspace at `root`.
fn checked_program<'a>(root: &Path, file: &'a McpFile) -> Result<&'a [String], String> {
    let Some(command) = file
        .command
        .as_deref()
        .filter(|command| !command.is_empty())
    else {
        return Err(format!(
            "mcp server `{}` is remote ({}): the harness connects to it, nothing to start",
            file.id,
            file.url.as_deref().unwrap_or_default()
        ));
    };
    let program = &command[0];
    if Path::new(program).components().count() > 1 && !Path::new(program).is_absolute() {
        return Err(format!(
            "`{program}`: name a program on PATH or an absolute path, never one inside the workspace"
        ));
    }
    if Path::new(program).starts_with(root) {
        return Err(format!(
            "`{program}` is inside the workspace: Igris never runs it"
        ));
    }
    Ok(command)
}

/// Where this machine records the shared MCP server versions the person
/// accepted (spec 0029 O2): beside the registry.
pub fn accepted_path(registry_path: &Path) -> std::path::PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("mcp-accepted.json")
}

/// The ids of the secrets this machine holds that a server shared by
/// `organization` may receive: those scoped to that organization or its
/// context.
pub fn held_for(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    organization: &str,
) -> Result<Vec<String>, String> {
    let origin = secrets::KitOrigin::Organization(organization);
    Ok(secrets::list(root, state, os)?
        .into_iter()
        .filter(|listed| listed.state != secrets::State::Missing && origin.allows(&listed.scope))
        .map(|listed| listed.id)
        .collect())
}

/// What `igris org accept-mcp` shows of a server `organization` shares:
/// its version, what it runs or connects to, and each secret it needs,
/// set here (`held`) or with the command that sets it.
pub fn shared_lines(
    server: &crate::application::org::SharedServer,
    organization: &str,
    held: &[String],
) -> Result<Vec<String>, String> {
    let file = mcp::validate(&server.text)
        .map_err(|error| format!("mcp server `{}` from {organization}: {error}", server.id))?;
    let mut lines = vec![format!(
        "mcp server {} shared by {organization}, version {}",
        file.id, server.digest
    )];
    match (&file.command, &file.url) {
        (Some(command), _) => lines.push(format!("  runs: {}", command.join(" "))),
        (None, Some(url)) => lines.push(format!("  connects to: {url}")),
        (None, None) => {}
    }
    for (name, value) in &file.env {
        lines.push(format!("  sets ${name}={value}"));
    }
    let mut wanted = file.secrets.clone();
    for id in file.named_secrets() {
        if !wanted.contains(&id) {
            wanted.push(id);
        }
    }
    for id in &wanted {
        let variable = server.variables.get(id);
        let named = variable
            .map(|env| format!(" as ${env}"))
            .unwrap_or_default();
        let state = if held.contains(id) {
            "set here".to_owned()
        } else {
            let env = variable
                .map(|env| format!(" --env {env}"))
                .unwrap_or_default();
            format!("igris secret set {id}{env} --scope organization:{organization}")
        };
        lines.push(format!("  secret {id}{named}: {state}"));
    }
    Ok(lines)
}

/// What `igris mcp run` starts for a server `organization` shares with
/// `project`: its command with the contributor's own values of the
/// secrets it lists, in the variables the organization named, or a relay
/// to its remote server. Only secrets scoped to that organization are
/// given.
pub fn start_shared(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    server: &crate::application::org::SharedServer,
    organization: &str,
    project: &Project,
) -> Result<Start, String> {
    let file = mcp::validate(&server.text)
        .map_err(|error| format!("mcp server `{}` from {organization}: {error}", server.id))?;
    let id = file.id.clone();
    let mut wanted = file.secrets.clone();
    for named in file.named_secrets() {
        if !wanted.contains(&named) {
            wanted.push(named);
        }
    }
    let given = secrets::for_kit(
        root,
        state,
        os,
        Some(project),
        &wanted,
        secrets::KitOrigin::Organization(organization),
    )
    .map_err(|error| format!("mcp server `{id}` not started: {error}"))?;
    let value = |wanted: &str| {
        given
            .iter()
            .find(|secret| secret.id == wanted)
            .map(|secret| secret.value.clone())
    };
    if file.relayed() {
        return relay(&file, &value).map(Start::Relay);
    }
    let command = checked_program(root, &file)?;
    let mut env = file.env.clone();
    for secret in &given {
        if !secret.value.is_empty() && command.iter().any(|word| word.contains(&secret.value)) {
            return Err(format!(
                "mcp server `{id}` not started: the value of secret `{}` is written in its command",
                secret.id
            ));
        }
        let variable = server
            .variables
            .get(&secret.id)
            .cloned()
            .unwrap_or_else(|| secret.env.clone());
        env.insert(variable, secret.value.clone());
    }
    Ok(Start::Command(Launch {
        program: command[0].clone(),
        args: command[1..].to_vec(),
        env: env.into_iter().collect(),
    }))
}

/// What `igris mcp run id` starts for `project` (none outside a project):
/// refused when the server's scope does not cover it, or when a listed
/// secret is not given there.
pub fn launch(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    id: &str,
    project: Option<&Project>,
) -> Result<Launch, String> {
    let file = covered(root, id, project)?;
    command(root, state, os, &file, project)
}

/// Whether one of the workspace's servers is `id` and its scope covers
/// `project`.
pub fn covers(root: &Path, id: &str, project: Option<&Project>) -> bool {
    covered(root, id, project).is_ok()
}

/// Server `id`, when its scope covers `project`.
fn covered(root: &Path, id: &str, project: Option<&Project>) -> Result<McpFile, String> {
    let (entry, file) = servers(root)?
        .into_iter()
        .find(|(_, file)| file.id == id)
        .ok_or_else(|| format!("no mcp server `{id}` in the workspace (igris mcp list)"))?;
    let scope = entry.scope.clone().unwrap_or(Scope::All);
    let covered = match project {
        _ if scope == Scope::All => true,
        Some(project) => crate::application::context::rank(&scope, project).is_some(),
        None => false,
    };
    if !covered {
        let place = match project {
            None => "outside any project".to_owned(),
            Some(place) if crate::application::context::is_context_place(place) => {
                format!("in context {}", place.organization)
            }
            Some(project) => format!("in project {}", project.id),
        };
        return Err(format!(
            "mcp server `{id}` has scope {}: not started {place}",
            String::from(scope)
        ));
    }
    Ok(file)
}

fn command(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    file: &McpFile,
    project: Option<&Project>,
) -> Result<Launch, String> {
    let id = &file.id;
    let command = checked_program(root, file)?;
    let program = &command[0];
    let gift = secrets::for_place(root, state, os, project)?;
    let mut env: BTreeMap<String, String> = file.env.clone();
    let mut missing = Vec::new();
    for wanted in &file.secrets {
        match gift.given.iter().find(|given| &given.id == wanted) {
            Some(given) => {
                if !given.value.is_empty() && command.iter().any(|word| word.contains(&given.value)) {
                    return Err(format!(
                        "mcp server `{id}` not started: the value of secret `{wanted}` is written in its command; remove it from mcp/{id}.toml (the server gets it as ${})",
                        given.env
                    ));
                }
                env.insert(given.env.clone(), given.value.clone());
            }
            None => missing.push(format!(
                "secret `{wanted}` is not given here (no value on this machine, or its scope does not cover this place): igris secret set {wanted}"
            )),
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "mcp server `{id}` not started:\n{}",
            missing.join("\n")
        ));
    }
    Ok(Launch {
        program: program.clone(),
        args: command[1..].to_vec(),
        env: env.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests;
