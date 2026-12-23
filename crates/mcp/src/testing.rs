//! Helpers for the tool tests: scratch folders, a project context, and
//! calls through the JSON-RPC surface.

use super::*;
use std::fs;
use std::path::Path;

pub(crate) struct TempDir(pub(crate) PathBuf);

impl TempDir {
    pub(crate) fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("igris-mcp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        TempDir(path)
    }
}

pub(crate) fn context(dir: &Path, project: &str) -> ProjectContext {
    ProjectContext {
        registry_path: dir.join("registry.toml"),
        memory_root: dir.join("memory"),
        policies_dir: dir.join("policies"),
        space: None,
        package_limit: igris::domain::context::PACKAGE_LIMIT,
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

pub(crate) fn call(server: &mut Server, tool: &str, arguments: Value) -> (bool, String) {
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

pub(crate) fn initialize(server: &mut Server, client: &str) {
    server.handle(&json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"clientInfo":{"name":client,"version":"1"}}}));
}

pub(crate) fn saved_id(text: &str) -> String {
    text.split_whitespace()
        .find(|word| word.starts_with("20"))
        .expect("id in reply")
        .trim_end_matches(['.', ','])
        .to_owned()
}

pub(crate) fn tool_names(server: &mut Server) -> Vec<String> {
    let response = server
        .handle(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .expect("response");
    response["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect()
}

pub(crate) type Calls = std::rc::Rc<std::cell::RefCell<Vec<(String, String, Option<Value>)>>>;

/// A daemon that records requests and answers `answer` to each.
pub(crate) fn recording(status: u16, answer: Value) -> (Daemon, Calls) {
    let calls: Calls = Calls::default();
    let seen = calls.clone();
    let daemon: Daemon = Box::new(move |method, path, body| {
        seen.borrow_mut().push((
            method.to_owned(),
            path.to_owned(),
            body.map(|body| serde_json::from_str(body).expect("json body")),
        ));
        Ok((status, answer.to_string()))
    });
    (daemon, calls)
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
