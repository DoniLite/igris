//! MCP stdio transport. Translates JSON-RPC requests into application
//! operations; capability logic stays in `igris-core`.

use igris::application::session::ActiveSession;
use igris::domain::context::SESSION_GUIDANCE;
use igris::domain::registry::Project;
use igris::domain::registry::Registry;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

mod commands;
#[cfg(test)]
mod testing;
mod tools;

pub use tools::evolve::Evolve;

/// MCP revisions this server speaks; its tools-only surface is the same in
/// each.
const PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];
const LATEST_PROTOCOL: &str = "2025-06-18";

const TOOLS: &[&str] = &[
    "igris_context",
    "igris_session_save",
    "igris_session_read",
    "igris_project_list",
    "igris_focus",
    "igris_idea_add",
    "igris_idea_list",
    "igris_memory_search",
    "igris_space_show",
    "igris_space_check",
    "igris_space_sync",
    "igris_space_search",
    "igris_space_read",
    "igris_task_spawn",
    "igris_fleet",
    "igris_task_list",
    "igris_task_read",
    "igris_task_cancel",
    "igris_node_list",
    "igris_node_grant",
    "igris_node_revoke",
    "igris_trust_session",
    "igris_task_message",
    "igris_group_notes",
    "igris_group_note",
    "igris_workspace_files",
    "igris_workspace_search",
    "igris_file_read",
    "igris_kit_list",
    "igris_kit_call",
    "igris_kit_publish",
    "igris_evolve_status",
    "igris_evolve_start",
    "igris_evolve_save",
    "igris_evolve_build",
    "igris_evolve_activate",
];

/// Sends one request to this node's daemon: method, path, JSON body;
/// answers status and body. Given by the caller, so this crate does not
/// depend on the daemon.
pub type Daemon = Box<dyn Fn(&str, &str, Option<&str>) -> Result<(u16, String), String>>;

/// What the server knows about the project it serves, resolved at launch.
#[derive(Debug, Clone)]
pub struct ProjectContext {
    pub registry_path: PathBuf,
    pub memory_root: PathBuf,
    pub policies_dir: PathBuf,
    /// The workspace root, for its rules and documents.
    pub space: Option<PathBuf>,
    /// The context package size, in bytes.
    pub package_limit: usize,
    pub project: Project,
    /// The directory the harness works in.
    pub root: PathBuf,
    pub start_commit: Option<String>,
}

impl ProjectContext {
    /// The context of `project`, worked on in its checkout.
    pub fn for_project(
        registry_path: &Path,
        policies_dir: &Path,
        registry: &Registry,
        project: Project,
    ) -> Self {
        ProjectContext {
            registry_path: registry_path.to_path_buf(),
            memory_root: igris::application::session::memory_root(registry, registry_path),
            policies_dir: policies_dir.to_path_buf(),
            space: registry.space_root().map(Path::to_path_buf),
            package_limit: registry.package_limit(),
            start_commit: igris::application::session::current_commit(Path::new(&project.path)),
            root: PathBuf::from(&project.path),
            project,
        }
    }
}

/// Where the server finds the registry, to list projects and change focus,
/// and the ids its focus is kept under: the launched task's and the
/// harness session's, which the session's hooks know.
struct Home {
    registry_path: PathBuf,
    policies_dir: PathBuf,
    sessions: Vec<String>,
}

/// One server instance serves one harness session.
pub struct Server {
    context: Option<ProjectContext>,
    harness: Option<String>,
    session: Option<ActiveSession>,
    /// Records of the projects this session focused on before, by project.
    parked: HashMap<String, ActiveSession>,
    home: Option<Home>,
    daemon: Option<Daemon>,
    /// The task this harness runs as, from `IGRIS_TASK_ID`.
    task: Option<String>,
    /// The messages folder and the task ids whose messages this session
    /// receives.
    inbox: Option<(PathBuf, Vec<String>)>,
    /// The evolution actions, from the CLI.
    evolve: Option<Evolve>,
    /// The board of the group this task belongs to, from `IGRIS_GROUP`.
    board: Option<tools::groups::Board>,
}

impl Server {
    /// `harness` overrides the client name the harness sends in `initialize`.
    pub fn new(context: Option<ProjectContext>, harness: Option<String>) -> Self {
        Server {
            context,
            harness,
            session: None,
            parked: HashMap::new(),
            home: None,
            daemon: None,
            task: None,
            inbox: None,
            evolve: None,
            board: None,
        }
    }

    /// Enables the task tools through `daemon`; `task` is the task this
    /// session runs as, if any.
    pub fn with_daemon(mut self, daemon: Daemon, task: Option<String>) -> Self {
        self.daemon = Some(daemon);
        self.task = task;
        self
    }

    /// Lets the session list projects and change focus through the registry
    /// at `registry_path`, keeping its focus under `sessions` (spec 0011).
    /// A focus the session chose before, in an earlier process, wins over
    /// the folder the harness started in.
    pub fn with_focus(
        mut self,
        registry_path: &Path,
        policies_dir: &Path,
        sessions: Vec<String>,
    ) -> Self {
        self.home = Some(Home {
            registry_path: registry_path.to_path_buf(),
            policies_dir: policies_dir.to_path_buf(),
            sessions,
        });
        if let Some((dir, sessions)) = self.focus_files()
            && let Some(project) = sessions
                .iter()
                .find_map(|session| igris::adapters::focus::get(&dir, session))
            && self.context.as_ref().map(|context| &context.project.id) != Some(&project)
        {
            // A project removed since is ignored: the folder decides.
            let _ = self.switch(&project);
        }
        self
    }

    /// The focus folder and the ids the focus is kept under.
    pub(crate) fn focus_files(&self) -> Option<(PathBuf, Vec<String>)> {
        let home = self.home.as_ref()?;
        Some((
            igris::adapters::focus::dir(&home.registry_path),
            home.sessions.clone(),
        ))
    }

    /// Enables the evolution tools through `evolve`.
    pub fn with_evolve(mut self, evolve: Evolve) -> Self {
        self.evolve = Some(evolve);
        self
    }

    /// Shows the board of `group` to this task: the one of its project's
    /// organization, under `base`.
    pub fn with_board(mut self, base: PathBuf, group: Option<String>) -> Self {
        let organization = self
            .context
            .as_ref()
            .map(|context| context.project.organization.clone())
            .filter(|organization| igris::domain::peer::is_plain_name(organization));
        self.board = group
            .filter(|group| igris::domain::task::is_group_name(group))
            .zip(organization)
            .map(|(group, organization)| tools::groups::Board {
                dir: base.join(organization),
                group,
                seen: Default::default(),
            });
        self
    }

    /// Delivers the messages queued in `dir` for `ids`, the tasks this
    /// session is, with every tool result.
    pub fn with_inbox(mut self, dir: PathBuf, ids: Vec<String>) -> Self {
        self.inbox = (!ids.is_empty()).then_some((dir, ids));
        self
    }

    /// Answers one JSON-RPC message; notifications get no answer.
    pub fn handle(&mut self, request: &Value) -> Option<Value> {
        let id = request.get("id")?.clone();
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        let result: Result<Value, String> = match method {
            "initialize" => Ok(self.initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(tool_list(self.daemon.is_some(), self.evolve.is_some())),
            // Slash commands and mentions (spec 0025 R5): an unknown name is
            // a protocol error, not a tool result.
            "prompts/list" => Ok(self.prompt_list()),
            "resources/list" => Ok(self.resource_list()),
            "prompts/get" | "resources/read" => {
                let answer = if method == "prompts/get" {
                    self.prompt_get(&params)
                } else {
                    self.resource_read(&params)
                };
                return Some(match answer {
                    Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
                    Err(error) => {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":error}})
                    }
                });
            }
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                if !TOOLS.contains(&name)
                    || (needs_daemon(name) && self.daemon.is_none())
                    || (needs_evolve(name) && self.evolve.is_none())
                {
                    return Some(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":format!("unknown tool: `{name}`")}}),
                    );
                }
                let result = self.call_tool(&params);
                return Some(self.with_messages(id, result));
            }
            _ => {
                return Some(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":format!("unknown method: {method}")}}),
                );
            }
        };
        Some(match result {
            Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
            Err(error) => {
                json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":error}],"isError":true}})
            }
        })
    }

    /// A tool answer, followed by the messages queued for this session.
    fn with_messages(&self, id: Value, result: Result<Value, String>) -> Value {
        let mut result = match result {
            Ok(value) => value,
            Err(error) => json!({"content":[{"type":"text","text":error}],"isError":true}),
        };
        for news in [self.deliver(), self.board_news()].into_iter().flatten() {
            if let Some(content) = result["content"].as_array_mut() {
                content.push(json!({"type":"text","text":news}));
            }
        }
        json!({"jsonrpc":"2.0","id":id,"result":result})
    }

    fn initialize(&mut self, params: &Value) -> Value {
        if self.harness.is_none() {
            self.harness = params
                .pointer("/clientInfo/name")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        let instructions =
            format!("At the start of a session, call `igris_context`. {SESSION_GUIDANCE}");
        let requested = params.get("protocolVersion").and_then(Value::as_str);
        let version = requested
            .filter(|version| PROTOCOLS.contains(version))
            .unwrap_or(LATEST_PROTOCOL);
        json!({"protocolVersion":version,"capabilities":{"tools":{},"prompts":{},"resources":{}},"serverInfo":{"name":"igris","version":env!("CARGO_PKG_VERSION")},"instructions":instructions})
    }

    fn call_tool(&mut self, params: &Value) -> Result<Value, String> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or("missing tool name")?;
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let text = match name {
            "igris_context" => self.context()?,
            "igris_session_save" => self.save(&args)?,
            "igris_session_read" => self.read(&args)?,
            "igris_project_list" => self.project_list()?,
            "igris_focus" => self.focus(&args)?,
            "igris_idea_add" => self.idea_add(&args)?,
            "igris_idea_list" => self.idea_list(&args)?,
            "igris_memory_search" => self.search(&args)?,
            "igris_space_show" => self.space_show()?,
            "igris_space_check" => self.space_check()?,
            "igris_space_sync" => self.space_sync()?,
            "igris_space_search" => self.space_search(&args)?,
            "igris_space_read" => self.space_read(&args)?,
            "igris_task_spawn" => self.task_spawn(&args)?,
            "igris_task_list" => self.task_list(&args)?,
            "igris_fleet" => self.fleet(&args)?,
            "igris_node_list" => self.node_list()?,
            "igris_node_grant" => self.node_grant(&args)?,
            "igris_node_revoke" => self.node_revoke(&args)?,
            "igris_trust_session" => self.trust_session(&args)?,
            "igris_task_read" => self.task_read(&args)?,
            "igris_task_cancel" => self.task_cancel(&args)?,
            "igris_task_message" => self.task_message(&args)?,
            "igris_group_notes" => self.group_notes()?,
            "igris_group_note" => self.group_note(&args)?,
            "igris_workspace_files" => self.workspace_files(&args)?,
            "igris_workspace_search" => self.workspace_search(&args)?,
            "igris_file_read" => self.file_read(&args)?,
            "igris_kit_list" => self.kit_list()?,
            "igris_kit_call" => self.kit_call(&args)?,
            "igris_kit_publish" => self.kit_publish(&args)?,
            name if needs_evolve(name) => self.evolve(name)?,
            _ => return Err(format!("unknown Igris tool: {name}")),
        };
        Ok(json!({"content":[{"type":"text","text":text}]}))
    }
}

/// Runs the MCP stdio protocol over newline-delimited JSON-RPC messages.
pub fn serve_stdio(mut server: Server) -> Result<(), String> {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| format!("cannot read MCP input: {error}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(error) => {
                send(
                    &mut stdout,
                    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":error.to_string()}}),
                )?;
                continue;
            }
        };
        if let Some(response) = server.handle(&request) {
            send(&mut stdout, response)?;
        }
    }
    Ok(())
}

fn send(out: &mut impl Write, message: Value) -> Result<(), String> {
    serde_json::to_writer(&mut *out, &message).map_err(|error| error.to_string())?;
    out.write_all(b"\n").map_err(|error| error.to_string())?;
    out.flush().map_err(|error| error.to_string())
}

/// Whether a tool goes through the daemon: the task, fleet, node, and
/// workspace tools.
fn needs_daemon(name: &str) -> bool {
    [
        "igris_task_",
        "igris_node_",
        "igris_workspace_",
        "igris_file_",
        "igris_kit_",
        "igris_trust_",
        "igris_fleet",
        "igris_group_",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

/// Whether a tool needs the evolution actions the CLI gives.
fn needs_evolve(name: &str) -> bool {
    tools::evolve::NAMES.contains(&name)
}

/// The tools this server offers; the daemon's only with a daemon, the
/// evolution tools only with their actions.
fn tool_list(with_tasks: bool, with_evolve: bool) -> Value {
    let mut tools = all_tools();
    if let Some(list) = tools["tools"].as_array_mut() {
        list.retain(|tool| {
            let name = tool["name"].as_str().unwrap_or("");
            (with_tasks || !needs_daemon(name)) && (with_evolve || !needs_evolve(name))
        });
    }
    tools
}

/// Every tool the server can offer, as `tools/list` describes them; the
/// documentation's MCP reference is generated from this list.
pub fn tool_definitions() -> Vec<Value> {
    tools::all()
}

/// Whether a tool is offered only when the daemon runs.
pub fn tool_needs_daemon(name: &str) -> bool {
    needs_daemon(name)
}

fn all_tools() -> Value {
    json!({ "tools": tools::all() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn tool_definitions_match_tools_list() {
        let listed = tool_list(true, true)["tools"]
            .as_array()
            .expect("tools")
            .len();
        assert_eq!(tool_definitions().len(), listed);
        assert!(tool_needs_daemon("igris_task_spawn"));
        assert!(!tool_needs_daemon("igris_context"));
    }

    #[test]
    fn initialize_tells_the_agent_to_keep_its_record_current() {
        let mut server = Server::new(None, None);
        let response = server
            .handle(&json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"clientInfo":{"name":"codex"}}}))
            .expect("response");
        let instructions = response["result"]["instructions"]
            .as_str()
            .expect("instructions");
        assert!(
            instructions.contains("igris_context") && instructions.contains("igris_session_save"),
            "{instructions}"
        );
    }

    fn negotiated(requested: Option<&str>) -> String {
        let mut server = Server::new(None, None);
        let mut params = json!({"clientInfo":{"name":"codex"}});
        if let Some(version) = requested {
            params["protocolVersion"] = json!(version);
        }
        let response = server
            .handle(&json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":params}))
            .expect("response");
        response["result"]["protocolVersion"]
            .as_str()
            .expect("version")
            .to_owned()
    }

    #[test]
    fn the_protocol_version_follows_the_client_when_supported() {
        assert_eq!(negotiated(Some("2024-11-05")), "2024-11-05");
        assert_eq!(negotiated(Some("2025-06-18")), "2025-06-18");
        assert_eq!(negotiated(Some("2099-01-01")), LATEST_PROTOCOL);
        assert_eq!(negotiated(None), LATEST_PROTOCOL);
    }

    #[test]
    fn an_unknown_tool_is_a_protocol_error() {
        let mut server = Server::new(None, None);
        for name in ["igris_shell", "igris_file_read"] {
            let response = server
                .handle(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":name,"arguments":{}}}))
                .expect("response");
            assert_eq!(
                response["error"]["code"], -32602,
                "{name} without a daemon: {response}"
            );
        }
    }

    #[test]
    fn lists_only_igris_tools_and_task_tools_only_with_a_daemon() {
        let mut server = Server::new(None, None);
        let session_tools = [
            "igris_context",
            "igris_session_save",
            "igris_session_read",
            "igris_project_list",
            "igris_focus",
            "igris_idea_add",
            "igris_idea_list",
            "igris_memory_search",
            "igris_space_show",
            "igris_space_check",
            "igris_space_sync",
            "igris_space_search",
            "igris_space_read",
        ];
        assert_eq!(tool_names(&mut server), session_tools);
        let (error, text) = call(&mut server, "igris_task_list", json!({}));
        assert!(error || text.is_empty());
        let mut server = Server::new(None, None)
            .with_daemon(Box::new(|_, _, _| Err("x".into())), None)
            .with_evolve(Box::new(|_, _| Err("x".into())));
        assert_eq!(tool_names(&mut server), TOOLS);
        assert!(
            !TOOLS
                .iter()
                .any(|tool| tool.contains("confirm") || tool.contains("resume")),
            "person-only actions must never be MCP tools"
        );
    }
}
