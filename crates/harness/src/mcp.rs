//! MCP servers of the workspace in harness configuration (spec 0018 S3).
//! A stdio server's entry runs `<igris> mcp run <id>`, which adds the
//! server's secrets itself: no secret is ever written here. A remote
//! server's entry is its URL, and the harness handles any sign-in; one
//! that needs secrets has no URL here and runs through `igris mcp run`.

use crate::setup::{self, Format, PreparedFile, Registration, Setup, SetupFile};
use crate::skills::{self as installs, ProjectFile};
use crate::{ManagedKey, key_path};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

/// How a harness writes an MCP server entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpStyle {
    /// `{command, args}` or `{type: "http", url}`.
    Claude,
    /// `{command, args}` or `{url}`.
    Codex,
    /// `{type: "local", command: [..]}` or `{type: "remote", url}`.
    OpenCode,
    /// `{command, args}` or `{serverUrl}`.
    Antigravity,
    /// YAML the person adds by hand.
    Hermes,
}

/// Where and how a harness keeps MCP servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpFormat {
    pub style: McpStyle,
    /// The user file, under the configuration directory, holding servers;
    /// none when the harness's own CLI registers them (Claude Code, whose
    /// `~/.claude.json` Igris never reads) or the person does (Hermes).
    pub user_file: Option<&'static str>,
    /// The project file, in a checkout, when the harness reads one.
    pub project_file: Option<&'static str>,
    /// The keys holding servers, from the document root.
    pub key: &'static [&'static str],
}

/// A workspace server, as harness entries need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub id: String,
    /// A remote server's URL; none for a stdio server or one Igris relays.
    pub url: Option<String>,
}

/// The entry for `server`; `project` pins a stdio server to the project
/// whose file holds the entry.
/// What a project file's entries start their servers for.
#[derive(Debug, Clone, Copy)]
pub enum Place<'a> {
    /// A registered project, in its checkout.
    Project(&'a str),
    /// A context without a project (spec 0027 C2), in its folder of the
    /// workspace, whose Git repository is the checkout.
    Context { id: &'a str, folder: &'a Path },
}

pub fn entry(style: McpStyle, exe: &str, server: &Server, place: Option<Place<'_>>) -> Value {
    if let Some(url) = &server.url {
        return match style {
            McpStyle::Claude => json!({"type": "http", "url": url}),
            McpStyle::OpenCode => json!({"type": "remote", "url": url}),
            McpStyle::Antigravity => json!({"serverUrl": url}),
            McpStyle::Codex | McpStyle::Hermes => json!({"url": url}),
        };
    }
    let mut args = vec!["mcp".to_owned(), "run".to_owned(), server.id.clone()];
    match place {
        Some(Place::Project(project)) => args.extend(["--project".to_owned(), project.to_owned()]),
        Some(Place::Context { id, .. }) => args.extend(["--context".to_owned(), id.to_owned()]),
        None => {}
    }
    match style {
        McpStyle::OpenCode => {
            let mut command = vec![exe.to_owned()];
            command.extend(args);
            json!({"type": "local", "command": command})
        }
        _ => json!({"command": exe, "args": args}),
    }
}

/// The state name of a server registered through a harness's CLI.
/// Igris's own server is registered as `mcp-server`, without a suffix.
fn registration_name(id: &str) -> String {
    format!("mcp-server-{id}")
}

/// Adds the `all`-scope `servers` to the harness's user setup: keys in its
/// own file, registrations through its CLI, or a snippet for the person.
/// Servers Igris registered before and no longer wants are retired.
pub fn extend_setup(
    setup: &mut Setup,
    format: &McpFormat,
    config_dir: &Path,
    exe: &str,
    servers: &[Server],
    state_dir: &Path,
) {
    match (format.style, format.user_file) {
        (McpStyle::Hermes, _) => {
            if !servers.is_empty() {
                setup.manual.push(hermes_snippet(config_dir, exe, servers));
            }
        }
        (McpStyle::Claude, _) => claude_registrations(setup, exe, servers, state_dir),
        (style, Some(file)) => {
            let path = config_dir.join(file);
            let keys = servers.iter().map(|server| {
                let mut key = key_path(format.key);
                key.push(server.id.clone());
                ManagedKey {
                    path: key,
                    value: entry(style, exe, server, None),
                }
            });
            if let Some(found) = setup.files.iter_mut().find(|known| known.path == path) {
                found.keys.extend(keys);
            }
        }
        (_, None) => {}
    }
}

fn claude_registrations(setup: &mut Setup, exe: &str, servers: &[Server], state_dir: &Path) {
    let words = |list: &[&str]| {
        list.iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };
    let registration = |id: &str, value: Value, retired: bool| Registration {
        name: registration_name(id),
        program: "claude",
        check: words(&["mcp", "get", id]),
        add: words(&["mcp", "add-json", "--scope", "user", id, &value.to_string()]),
        remove: words(&["mcp", "remove", "--scope", "user", id]),
        value,
        retired,
    };
    for server in servers {
        let value = entry(McpStyle::Claude, exe, server, None);
        setup
            .registrations
            .push(registration(&server.id, value, false));
    }
    let recorded = state_dir.join("setup").join(setup.harness);
    let Ok(read) = std::fs::read_dir(&recorded) else {
        return;
    };
    let mut retired: Vec<String> = read
        .flatten()
        .filter_map(|item| {
            let name = item.file_name().to_string_lossy().into_owned();
            let id = name
                .strip_prefix("mcp-server-")?
                .strip_suffix(".registration.json")?
                .to_owned();
            (!servers.iter().any(|server| server.id == id)).then_some(id)
        })
        .collect();
    retired.sort();
    for id in retired {
        setup
            .registrations
            .push(registration(&id, Value::Null, true));
    }
}

fn hermes_snippet(config_dir: &Path, exe: &str, servers: &[Server]) -> String {
    let mut text = format!(
        "Add your workspace's MCP servers to {} under mcp_servers:",
        config_dir.join("config.yaml").display()
    );
    // Single-quoted YAML scalars: backslashes in Windows paths stay literal.
    let quoted = |value: &str| format!("'{}'", value.replace('\'', "''"));
    for server in servers {
        match &server.url {
            Some(url) => text.push_str(&format!("\n  {}:\n    url: {}", server.id, quoted(url))),
            None => text.push_str(&format!(
                "\n  {}:\n    command: {}\n    args: [\"mcp\", \"run\", \"{}\"]",
                server.id,
                quoted(exe),
                server.id
            )),
        }
    }
    text
}

/// The entries one harness wants in one checkout's project file.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectEntries {
    pub checkout: PathBuf,
    pub harness: &'static str,
    pub file: PathBuf,
    pub keys: Vec<ManagedKey>,
    /// Kept out of the checkout's Git when Igris creates it: a file for
    /// this machine only, in a context folder of the workspace.
    pub hidden: bool,
}

/// What happens to a project file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileStep {
    /// Igris adds or removes its own entries.
    Write,
    /// The repository tracks the file: left alone.
    Tracked,
    /// Why nothing can be written there.
    Skipped(String),
}

#[derive(Debug)]
pub struct PlannedFile {
    pub checkout: PathBuf,
    pub path: PathBuf,
    pub harness: String,
    pub step: FileStep,
    pub prepared: Option<PreparedFile>,
    /// The file does not exist yet: Igris creates it.
    pub created: bool,
    /// See `ProjectEntries::hidden`.
    pub hidden: bool,
}

/// The entries of the scoped `servers` that cover `project`, for
/// `format`'s project file in `checkout`; none when the harness reads no
/// project file.
pub fn project_entries(
    format: &McpFormat,
    harness: &'static str,
    exe: &str,
    checkout: &Path,
    place: Place<'_>,
    servers: &[Server],
) -> Option<ProjectEntries> {
    let file = match place {
        Place::Project(_) => checkout.join(format.project_file?),
        Place::Context { folder, .. } => folder.join(format.project_file?),
    };
    let keys = servers
        .iter()
        .map(|server| {
            let mut key = key_path(format.key);
            key.push(server.id.clone());
            ManagedKey {
                path: key,
                value: entry(format.style, exe, server, Some(place)),
            }
        })
        .collect();
    Some(ProjectEntries {
        checkout: checkout.to_path_buf(),
        harness,
        file,
        keys,
        hidden: matches!(place, Place::Context { .. }),
    })
}

/// Where the setup state of one checkout's files lives: apart from the
/// user files', one folder per checkout.
fn checkout_state(state_dir: &Path, checkout: &Path) -> PathBuf {
    let hash = fnv(checkout.to_string_lossy().replace('\\', "/").as_bytes());
    state_dir.join("projects").join(format!("{hash:016x}"))
}

/// FNV-1a: stable across builds, unlike the standard hasher.
fn fnv(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// The digest of a file's bytes, `None` when it cannot be read.
fn file_digest(path: &Path) -> Option<String> {
    fs::read(path)
        .ok()
        .map(|bytes| format!("{:016x}", fnv(&bytes)))
}

fn file_format(path: &Path) -> Format {
    if path
        .extension()
        .is_some_and(|extension| extension == "toml")
    {
        Format::Toml
    } else {
        Format::Json
    }
}

/// Plans each wanted project file, and the files Igris wrote before that
/// no longer want entries; with `remove`, takes Igris's entries out of all.
pub fn plan_projects(
    wanted: &[ProjectEntries],
    state_dir: &Path,
    remove: bool,
) -> Result<Vec<PlannedFile>, String> {
    let state = installs::load(state_dir)?;
    let mut all: Vec<ProjectEntries> = Vec::new();
    for item in wanted {
        match all.iter_mut().find(|known| known.file == item.file) {
            Some(known) => known.keys.extend(item.keys.iter().cloned()),
            None => all.push(item.clone()),
        }
    }
    for known in &state.project_files {
        if !all.iter().any(|item| item.file == known.path) {
            // No longer wanted: its harness name is the recorded one.
            let harness = crate_harness(&known.harness);
            all.push(ProjectEntries {
                checkout: known.checkout.clone(),
                harness,
                file: known.path.clone(),
                keys: Vec::new(),
                hidden: false,
            });
        }
    }
    let mut planned = Vec::new();
    for item in all {
        let mut step = FileStep::Write;
        let mut prepared = None;
        if let Some(reason) = installs::blocked(Some(&item.checkout), &item.file) {
            step = FileStep::Skipped(reason);
        } else if installs::tracked(Some(&item.checkout), &item.file) {
            step = FileStep::Tracked;
        } else {
            let one = Setup {
                harness: item.harness,
                files: vec![SetupFile {
                    format: file_format(&item.file),
                    path: item.file.clone(),
                    lists: Vec::new(),
                    keys: item.keys.clone(),
                }],
                registrations: Vec::new(),
                manual: Vec::new(),
                gaps: Vec::new(),
                notes: Vec::new(),
            };
            let state = checkout_state(state_dir, &item.checkout);
            prepared = setup::prepare(&one, &state, remove)?.into_iter().next();
        }
        planned.push(PlannedFile {
            created: fs::symlink_metadata(&item.file).is_err(),
            checkout: item.checkout,
            path: item.file,
            harness: item.harness.to_owned(),
            step,
            prepared,
            hidden: item.hidden,
        });
    }
    Ok(planned)
}

/// The harness names Igris knows, as `'static` names for the setup state.
fn crate_harness(name: &str) -> &'static str {
    match name {
        "claude-code" => "claude-code",
        "codex" => "codex",
        "opencode" => "opencode",
        "antigravity" => "antigravity",
        "hermes" => "hermes",
        _ => "other",
    }
}

/// Writes the planned project files and records which hold Igris's
/// entries. A file Igris created goes, with its exclude line, once Igris's
/// last entry is out of it.
pub fn apply_projects(planned: &[PlannedFile], state_dir: &Path) -> Result<(), String> {
    let mut state = installs::load(state_dir)?;
    for item in planned {
        let recorded = state
            .project_files
            .iter()
            .position(|known| known.path == item.path);
        match (&item.step, &item.prepared) {
            (FileStep::Write, Some(prepared)) => {
                // Still Igris's file only while it holds what Igris last wrote.
                let before = file_digest(&item.path);
                let still_igris_s = recorded.is_some_and(|at| {
                    let known = &state.project_files[at];
                    known.created
                        && known
                            .written
                            .as_ref()
                            .is_none_or(|written| before.as_ref() == Some(written))
                });
                setup::write(prepared)?;
                let created = still_igris_s || (item.created && item.path.exists());
                if prepared.plan.owned.keys.is_empty() {
                    if let Some(at) = recorded {
                        state.project_files.remove(at);
                    }
                    if created && is_empty_document(&item.path) {
                        fs::remove_file(&item.path).map_err(|error| {
                            format!("cannot remove {}: {error}", item.path.display())
                        })?;
                        remove_empty_parents(&item.checkout, &item.path);
                    }
                    let line = installs::file_exclude_line(&item.checkout, &item.path);
                    installs::unexclude_entry(&mut state, &item.checkout, line)?;
                } else {
                    let entry = ProjectFile {
                        checkout: item.checkout.clone(),
                        path: item.path.clone(),
                        harness: item.harness.clone(),
                        created,
                        written: file_digest(&item.path),
                    };
                    match recorded {
                        Some(at) => state.project_files[at] = entry,
                        None => state.project_files.push(entry),
                    }
                    if created && (item.hidden || state.hidden.contains(&item.checkout)) {
                        let line = installs::file_exclude_line(&item.checkout, &item.path);
                        installs::exclude_entry(&mut state, &item.checkout, line)?;
                    }
                }
            }
            (FileStep::Tracked, _) => {
                // Committed: the person's from now on.
                if let Some(at) = recorded {
                    state.project_files.remove(at);
                    let line = installs::file_exclude_line(&item.checkout, &item.path);
                    installs::unexclude_entry(&mut state, &item.checkout, line)?;
                }
            }
            _ => {}
        }
        installs::save(state_dir, &state)?;
    }
    Ok(())
}

/// Removes the folders between `file` and `checkout` that are now empty;
/// a folder holding anything stays.
fn remove_empty_parents(checkout: &Path, file: &Path) {
    let mut folder = file.parent();
    while let Some(current) = folder {
        if current == checkout || !current.starts_with(checkout) {
            break;
        }
        if fs::remove_dir(current).is_err() {
            break;
        }
        folder = current.parent();
    }
}

/// The file holds nothing but empty tables, as after Igris's last entry.
fn is_empty_document(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    fn empty_json(value: &Value) -> bool {
        match value {
            Value::Object(map) => map.values().all(empty_json),
            _ => false,
        }
    }
    fn empty_toml(value: &toml::Value) -> bool {
        match value {
            toml::Value::Table(table) => table.values().all(empty_toml),
            _ => false,
        }
    }
    if text.trim().is_empty() {
        return true;
    }
    if file_format(path) == Format::Toml {
        text.parse::<toml::Table>()
            .is_ok_and(|table| table.values().all(empty_toml))
    } else {
        serde_json::from_str::<Value>(&text).is_ok_and(|value| empty_json(&value))
    }
}

#[cfg(test)]
mod tests;
