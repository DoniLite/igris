use igris_core::application::workspace::Workspace;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::Path;

/// Runs the MCP stdio protocol over newline-delimited JSON-RPC messages.
pub fn serve_stdio(root: &Path) -> Result<(), String> {
    let workspace = Workspace::open(root)?;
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
        if let Some(response) = handle(&request, &workspace) {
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

fn handle(request: &Value, workspace: &Workspace) -> Option<Value> {
    let id = request.get("id")?.clone();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    let result = match method {
        "initialize" => Ok(
            json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"igris","version":env!("CARGO_PKG_VERSION")}}),
        ),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tool_list()),
        "tools/call" => call_tool(&params, workspace),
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

fn tool_list() -> Value {
    json!({"tools":[
        {"name":"igris_workspace_search","description":"Search source text in the active project workspace. Respects project ignore rules, skips generated trees and secrets, and supports files larger than 1 MB. Read only.","inputSchema":{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":100}},"required":["query"]}},
        {"name":"igris_file_read","description":"Read a bounded line window from a UTF-8 text file in the active project workspace. Use start_line and line_count to navigate large files. Read only.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer","minimum":1},"line_count":{"type":"integer","minimum":1,"maximum":500}},"required":["path"]}},
        {"name":"igris_workspace_files","description":"List source-like text file paths in the active project workspace, honoring .gitignore and .ignore. Read only.","inputSchema":{"type":"object","properties":{"limit":{"type":"integer","minimum":1,"maximum":100}},"required":[]}}
    ]})
}

fn call_tool(params: &Value, workspace: &Workspace) -> Result<Value, String> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or("missing tool name")?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let text = match name {
        "igris_file_read" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or("path is required")?;
            let start_line = args.get("start_line").and_then(Value::as_u64).unwrap_or(1) as usize;
            let line_count = args
                .get("line_count")
                .and_then(Value::as_u64)
                .unwrap_or(200) as usize;
            workspace.read(path, start_line, line_count)?
        }
        "igris_workspace_search" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or("query is required")?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(30) as usize;
            let matches = workspace.search(query, limit)?;
            if matches.is_empty() {
                "No matches found.".into()
            } else {
                matches.join("\n")
            }
        }
        "igris_workspace_files" => {
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(100) as usize;
            workspace.files(limit).join("\n")
        }
        _ => return Err(format!("unknown Igris tool: {name}")),
    };
    Ok(json!({"content":[{"type":"text","text":text}]}))
}
