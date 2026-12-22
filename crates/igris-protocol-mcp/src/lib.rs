//! MCP stdio transport. Translates JSON-RPC requests into application
//! operations; capability logic stays in `igris-core`.

use igris_core::application::session::{self, ActiveSession};
use igris_core::application::{context, memory, registry};
use igris_core::domain::context::SESSION_GUIDANCE;
use igris_core::domain::registry::Project;
use igris_core::domain::session::{SessionUpdate, Status};
use serde_json::{Map, Value, json};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

/// MCP revisions this server speaks; its tools-only surface is the same in
/// each.
const PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];
const LATEST_PROTOCOL: &str = "2025-06-18";

const TOOLS: &[&str] = &[
    "igris_context",
    "igris_session_save",
    "igris_session_read",
    "igris_memory_search",
];
/// Hits one search returns at most.
const SEARCH_LIMIT: usize = 20;

/// What the server knows about the project it serves, resolved at launch.
#[derive(Debug, Clone)]
pub struct ProjectContext {
    pub registry_path: PathBuf,
    pub memory_root: PathBuf,
    pub policies_dir: PathBuf,
    pub project: Project,
    /// The directory the harness works in.
    pub root: PathBuf,
    pub start_commit: Option<String>,
}

/// One server instance serves one harness session.
pub struct Server {
    context: Option<ProjectContext>,
    harness: Option<String>,
    session: Option<ActiveSession>,
}

impl Server {
    /// `harness` overrides the client name the harness sends in `initialize`.
    pub fn new(context: Option<ProjectContext>, harness: Option<String>) -> Self {
        Server {
            context,
            harness,
            session: None,
        }
    }

    /// Answers one JSON-RPC message; notifications get no answer.
    pub fn handle(&mut self, request: &Value) -> Option<Value> {
        let id = request.get("id")?.clone();
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        let result = match method {
            "initialize" => Ok(self.initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(tool_list()),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                if !TOOLS.contains(&name) {
                    return Some(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":format!("unknown tool: `{name}`")}}),
                    );
                }
                self.call_tool(&params)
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
        json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"igris","version":env!("CARGO_PKG_VERSION")},"instructions":instructions})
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
            "igris_memory_search" => self.search(&args)?,
            _ => return Err(format!("unknown Igris tool: {name}")),
        };
        Ok(json!({"content":[{"type":"text","text":text}]}))
    }

    fn context(&self) -> Result<String, String> {
        let Some(project) = &self.context else {
            return Ok(context::OUTSIDE_PROJECT.to_owned());
        };
        let package = context::resolve(&context::Inputs {
            memory_root: &project.memory_root,
            policies_dir: &project.policies_dir,
            project: &project.project,
            cwd: &project.root,
            current_session: self.session.as_ref().map(|session| session.id.as_str()),
        })?;
        Ok(package.render())
    }

    fn save(&mut self, args: &Value) -> Result<String, String> {
        let update = parse_update(args)?;
        let session = self.session()?;
        let record = session.save(&update)?;
        Ok(format!(
            "Saved session {} (update {}). Keep saving as the work evolves.",
            record.id, record.updates
        ))
    }

    fn read(&mut self, args: &Value) -> Result<String, String> {
        let id = args
            .get("id")
            .and_then(Value::as_str)
            .ok_or("id is required")?;
        let session = self.session()?;
        Ok(session::describe(&session.read(id)?))
    }

    /// Searches session records and documents of this project's
    /// organization and the shared scope; never another organization's.
    fn search(&self, args: &Value) -> Result<String, String> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .ok_or("query is required")?;
        let limit = match args.get("limit") {
            None => memory::DEFAULT_LIMIT,
            Some(value) => value
                .as_u64()
                .filter(|limit| *limit > 0)
                .ok_or("limit must be a positive integer")? as usize,
        }
        .min(SEARCH_LIMIT);
        let Some(context) = &self.context else {
            return Ok(context::OUTSIDE_PROJECT.to_owned());
        };
        let registry = registry::load(&context.registry_path)?;
        let scopes = memory::scopes_for(&context.project.organization);
        let hits = memory::search(
            &registry,
            &context.registry_path,
            query,
            Some(&scopes),
            limit,
        )?;
        if hits.is_empty() {
            return Ok(format!("No memory matches `{query}`."));
        }
        let mut text = String::new();
        for hit in hits {
            let scope = match &hit.project {
                Some(project) => format!("{}/{project}", hit.scope),
                None => hit.scope.clone(),
            };
            text.push_str(&format!(
                "- {} ({}, {scope}, updated {})\n  {}\n  {}\n",
                hit.title,
                hit.kind,
                hit.updated,
                hit.path,
                hit.snippet.split_whitespace().collect::<Vec<_>>().join(" ")
            ));
        }
        Ok(text)
    }

    /// The session record is named at the first call that needs it, once
    /// the harness is known.
    fn session(&mut self) -> Result<&ActiveSession, String> {
        if self.session.is_none() {
            let context = self.context.as_ref().ok_or(
                "this workspace is not inside a project of the Igris registry; register it to keep session records",
            )?;
            let harness = self.harness.as_deref().unwrap_or("unknown");
            self.session = Some(ActiveSession::new(
                &context.memory_root,
                &context.project,
                harness,
                context.start_commit.clone(),
            ));
        }
        Ok(self.session.as_ref().expect("session was just set"))
    }
}

fn parse_update(args: &Value) -> Result<SessionUpdate, String> {
    let fields = match args {
        Value::Object(fields) => fields.clone(),
        Value::Null => Map::new(),
        _ => return Err("arguments must be an object".into()),
    };
    let mut update = SessionUpdate::default();
    for (key, value) in &fields {
        match key.as_str() {
            "title" => update.title = Some(text(key, value)?),
            "goal" => update.goal = Some(text(key, value)?),
            "notes" => update.notes = Some(text(key, value)?),
            "status" => update.status = Some(Status::parse(&text(key, value)?)?),
            "done" => update.done = texts(key, value)?,
            "decisions" => update.decisions = texts(key, value)?,
            "next_steps" => update.next_steps = Some(texts(key, value)?),
            "open_questions" => update.open_questions = Some(texts(key, value)?),
            _ => return Err(format!("unknown field `{key}`")),
        }
    }
    Ok(update)
}

fn text(key: &str, value: &Value) -> Result<String, String> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("`{key}` must be a string"))
}

fn texts(key: &str, value: &Value) -> Result<Vec<String>, String> {
    value
        .as_array()
        .ok_or_else(|| format!("`{key}` must be a list of strings"))?
        .iter()
        .map(|item| text(key, item))
        .collect()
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

fn tool_list() -> Value {
    let list = json!({"type":"array","items":{"type":"string"}});
    json!({"tools":[
        {"name":"igris_context","description":"Read where this project stands: branch, context policy, instruction files, the latest session handoff with the Git changes since, and earlier sessions. Call it at the start of a session. Bounded to about 8 KB.","inputSchema":{"type":"object","additionalProperties":false,"properties":{}}},
        {"name":"igris_session_save","description":"Update this session's living record in Igris memory so another harness can resume the work. Call it as work evolves, not only at the end: after a decision, when the plan or next steps change, and when something is done. Every field is optional; send only what changed. done and decisions are appended; the other fields replace their current value. Never include secrets, prompts, or tool output.","inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "title":{"type":"string","description":"Short name of the work (at most 80 characters)."},
            "goal":{"type":"string","description":"What the session is trying to achieve."},
            "status":{"type":"string","enum":["in_progress","blocked","done"]},
            "done":{"type":list["type"],"items":list["items"],"description":"Steps finished since the last save; appended."},
            "decisions":{"type":list["type"],"items":list["items"],"description":"Decisions taken since the last save, with their reason; appended."},
            "next_steps":{"type":list["type"],"items":list["items"],"description":"The current plan; replaces the previous one."},
            "open_questions":{"type":list["type"],"items":list["items"],"description":"Questions still open; replaces the previous list."},
            "notes":{"type":"string","description":"Anything else a successor needs; replaces the previous notes."}
        }}},
        {"name":"igris_session_read","description":"Read a session record of the current project by id, to resume work another session started.","inputSchema":{"type":"object","additionalProperties":false,"properties":{"id":{"type":"string"}},"required":["id"]}},
        {"name":"igris_memory_search","description":"Search Igris memory: session records and documented decisions of this project's organization and shared documents. Use it before deciding something that may have been decided before. Returns titles, paths, and short snippets; read a file for more.","inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "query":{"type":"string","description":"Words to find; every word must match, each also as a prefix."},
            "limit":{"type":"integer","minimum":1,"maximum":SEARCH_LIMIT,"description":"Hits to return (default 10)."}
        },"required":["query"]}}
    ]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("igris-mcp-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn context(dir: &Path, project: &str) -> ProjectContext {
        ProjectContext {
            registry_path: dir.join("registry.toml"),
            memory_root: dir.join("memory"),
            policies_dir: dir.join("policies"),
            root: dir.join("checkout"),
            project: Project {
                id: project.into(),
                organization: "Gurren".into(),
                remote: "r".into(),
                revision: "main".into(),
                path: dir.join("checkout").display().to_string(),
                active: true,
            },
            start_commit: None,
        }
    }

    fn call(server: &mut Server, tool: &str, arguments: Value) -> (bool, String) {
        let response = server
            .handle(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":arguments}}))
            .expect("response");
        let result = &response["result"];
        (
            result["isError"].as_bool().unwrap_or(false),
            result["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
        )
    }

    fn initialize(server: &mut Server, client: &str) {
        server.handle(&json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"clientInfo":{"name":client,"version":"1"}}}));
    }

    fn saved_id(text: &str) -> String {
        text.split_whitespace()
            .find(|word| word.starts_with("20"))
            .expect("id in reply")
            .trim_end_matches(['.', ','])
            .to_owned()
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
        let response = server
            .handle(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"igris_file_read","arguments":{}}}))
            .expect("response");
        assert_eq!(response["error"]["code"], -32602, "{response}");
    }

    #[test]
    fn lists_only_the_session_tools() {
        let mut server = Server::new(None, None);
        let response = server
            .handle(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
            .expect("response");
        let names: Vec<&str> = response["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert_eq!(
            names,
            [
                "igris_context",
                "igris_session_save",
                "igris_session_read",
                "igris_memory_search"
            ]
        );
    }

    #[test]
    fn memory_search_never_returns_another_organization() {
        let dir = TempDir::new("memory-search");
        let text = |path: PathBuf| path.display().to_string().replace('\\', "/");
        for (folder, body) in [
            ("gurren", "# Gurren decision\n\nloopback only\n"),
            ("obaas", "# OBAAS decision\n\nloopback for the client\n"),
            ("shared", "# Shared guide\n\nloopback everywhere\n"),
        ] {
            fs::create_dir_all(dir.0.join("docs").join(folder)).expect("docs");
            fs::write(dir.0.join("docs").join(folder).join("README.md"), body).expect("doc");
        }
        fs::write(
            dir.0.join("registry.toml"),
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[memory]\npath = \"{}\"\n[[memory.docs]]\npath = \"{}\"\nscope = \"Gurren\"\n[[memory.docs]]\npath = \"{}\"\nscope = \"OBAAS\"\n[[memory.docs]]\npath = \"{}\"\nscope = \"shared\"\n",
                text(dir.0.join("memory")),
                text(dir.0.join("docs/gurren")),
                text(dir.0.join("docs/obaas")),
                text(dir.0.join("docs/shared")),
            ),
        )
        .expect("registry");
        let mut server = Server::new(Some(context(&dir.0, "app")), Some("codex".into()));
        let (error, text) = call(
            &mut server,
            "igris_memory_search",
            json!({"query":"loopback"}),
        );
        assert!(!error, "{text}");
        assert!(text.contains("Gurren decision"), "{text}");
        assert!(text.contains("Shared guide"), "{text}");
        assert!(!text.contains("OBAAS"), "{text}");
        let (error, _) = call(&mut server, "igris_memory_search", json!({}));
        assert!(error);
    }

    #[test]
    fn saves_are_partial_updates_of_one_record_named_after_the_client() {
        let dir = TempDir::new("save");
        let mut server = Server::new(Some(context(&dir.0, "app")), None);
        initialize(&mut server, "claude-code");
        let (error, first) = call(
            &mut server,
            "igris_session_save",
            json!({"title":"Handoff","goal":"ship S2","next_steps":["wire MCP"]}),
        );
        assert!(!error, "{first}");
        let id = saved_id(&first);
        assert!(id.contains("-claude-code-"), "{id}");
        let (error, second) = call(
            &mut server,
            "igris_session_save",
            json!({"done":["wired MCP"],"status":"blocked"}),
        );
        assert!(!error, "{second}");
        assert_eq!(saved_id(&second), id);
        let (error, text) = call(&mut server, "igris_session_read", json!({"id":id}));
        assert!(!error, "{text}");
        assert!(
            text.contains("ship S2") && text.contains("wired MCP") && text.contains("wire MCP"),
            "{text}"
        );
    }

    #[test]
    fn the_harness_option_overrides_the_client_name() {
        let dir = TempDir::new("override");
        let mut server = Server::new(Some(context(&dir.0, "app")), Some("hermes".into()));
        initialize(&mut server, "some-client");
        let (_, reply) = call(&mut server, "igris_session_save", json!({"goal":"g"}));
        assert!(saved_id(&reply).contains("-hermes-"), "{reply}");
    }

    #[test]
    fn invalid_updates_are_refused_without_creating_a_record() {
        let dir = TempDir::new("invalid");
        let mut server = Server::new(Some(context(&dir.0, "app")), None);
        initialize(&mut server, "codex");
        for arguments in [
            json!({"status":"finished"}),
            json!({"done":"not a list"}),
            json!({"done":[1]}),
            json!({"unknown":"x"}),
            json!({"notes":"token = sk-ant-abcdefghijklmnopqrstuvwxyz0123456789"}),
        ] {
            let (error, text) = call(&mut server, "igris_session_save", arguments.clone());
            assert!(error, "{arguments} accepted: {text}");
        }
        assert!(!dir.0.join("memory").exists());
    }

    #[test]
    fn reading_is_limited_to_the_current_project() {
        let dir = TempDir::new("scope");
        let mut other = Server::new(Some(context(&dir.0, "api")), None);
        initialize(&mut other, "codex");
        let (_, reply) = call(
            &mut other,
            "igris_session_save",
            json!({"goal":"other plans"}),
        );
        let other_id = saved_id(&reply);
        let mut server = Server::new(Some(context(&dir.0, "app")), None);
        initialize(&mut server, "codex");
        let (error, _) = call(&mut server, "igris_session_read", json!({"id":other_id}));
        assert!(error);
        let (error, _) = call(&mut server, "igris_session_read", json!({"id":"../api"}));
        assert!(error);
    }

    #[test]
    fn context_shows_the_latest_other_session_but_not_this_one() {
        let dir = TempDir::new("context");
        fs::create_dir_all(dir.0.join("checkout")).expect("checkout");
        let mut earlier = Server::new(Some(context(&dir.0, "app")), None);
        initialize(&mut earlier, "codex");
        call(
            &mut earlier,
            "igris_session_save",
            json!({"goal":"handed over work"}),
        );
        let mut server = Server::new(Some(context(&dir.0, "app")), None);
        initialize(&mut server, "claude-code");
        call(
            &mut server,
            "igris_session_save",
            json!({"goal":"my own work"}),
        );
        let (error, text) = call(&mut server, "igris_context", json!({}));
        assert!(!error, "{text}");
        assert!(
            text.contains("handed over work") && !text.contains("my own work"),
            "{text}"
        );
    }

    #[test]
    fn context_outside_a_project_is_one_line() {
        let mut server = Server::new(None, None);
        initialize(&mut server, "codex");
        let (error, text) = call(&mut server, "igris_context", json!({}));
        assert!(!error && text.lines().count() == 1, "{text}");
    }

    #[test]
    fn without_a_registered_project_session_tools_explain_why() {
        let mut server = Server::new(None, None);
        initialize(&mut server, "codex");
        let (error, text) = call(&mut server, "igris_session_save", json!({"goal":"g"}));
        assert!(error && text.contains("registry"), "{text}");
    }
}
