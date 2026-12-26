//! `igris mcp run` for a remote server that needs secrets (spec 0028 A1):
//! relays JSON-RPC messages from the harness on stdin to the server over
//! Streamable HTTP, with the server's headers, and writes its answers to
//! stdout. It adds the headers and the session id and reads nothing else.
//! Nothing it prints holds the URL or a header value.

use igris::application::mcp::Relay;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};

/// The most one answer may hold.
const ANSWER_LIMIT: u64 = 64 * 1024 * 1024;
const SESSION: &str = "mcp-session-id";

type Shared = Arc<Mutex<dyn Write + Send>>;

/// Relays every message of `input` until it ends, then closes the session.
/// Requests after `initialize` go out side by side, so a long tool call
/// does not hold back the others.
pub(crate) fn run(relay: &Relay, input: impl BufRead, output: Shared, errors: Shared) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into();
    let session: Arc<Mutex<Option<String>>> = Arc::default();
    let mut running = Vec::new();
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let send = {
            let (agent, relay, session) = (agent.clone(), relay.clone(), session.clone());
            let (output, errors) = (output.clone(), errors.clone());
            move || exchange(&agent, &relay, &session, &line, &output, &errors)
        };
        if message["method"] == "initialize" {
            send();
        } else {
            running.push(std::thread::spawn(send));
        }
        running.retain(|thread| !thread.is_finished());
    }
    for thread in running {
        let _ = thread.join();
    }
    let ended = session
        .lock()
        .map(|session| session.clone())
        .unwrap_or_default();
    if let Some(id) = ended {
        let mut request = agent.delete(&relay.url).header(SESSION, &id);
        for (name, value) in &relay.headers {
            request = request.header(name, value);
        }
        let _ = request.call();
    }
}

/// Sends one message and writes what the server answers.
fn exchange(
    agent: &ureq::Agent,
    relay: &Relay,
    session: &Mutex<Option<String>>,
    line: &str,
    output: &Shared,
    errors: &Shared,
) {
    let id = serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|message| message.get("id").cloned());
    let mut request = agent
        .post(&relay.url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    for (name, value) in &relay.headers {
        request = request.header(name, value);
    }
    if let Some(known) = session.lock().ok().and_then(|known| known.clone()) {
        request = request.header(SESSION, &known);
    }
    let response = match request.send(line) {
        Ok(response) => response,
        Err(error) => {
            return refuse(
                output,
                errors,
                id,
                &format!("cannot reach the server: {}", reason(&error)),
            );
        }
    };
    let status = response.status().as_u16();
    if let Some(given) = response
        .headers()
        .get(SESSION)
        .and_then(|value| value.to_str().ok())
        && let Ok(mut known) = session.lock()
    {
        *known = Some(given.to_owned());
    }
    match status {
        202 => {}
        200..=299 => {
            let streamed = response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .is_some_and(|kind| kind.starts_with("text/event-stream"));
            let body = response.into_body().into_reader().take(ANSWER_LIMIT);
            if streamed {
                events(BufReader::new(body), output);
            } else {
                let mut text = String::new();
                if BufReader::new(body).read_to_string(&mut text).is_ok() {
                    write_message(output, &text);
                }
            }
        }
        401 | 403 => {
            let names = relay
                .secrets
                .iter()
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let noun = if relay.secrets.len() == 1 {
                "secret"
            } else {
                "secrets"
            };
            refuse(
                output,
                errors,
                id,
                &format!("{noun} {names} refused by the server (HTTP {status})"),
            );
        }
        300..=399 => refuse(
            output,
            errors,
            id,
            &format!(
                "the server redirects (HTTP {status}): Igris does not follow a redirect with secrets; fix the server's url"
            ),
        ),
        _ => refuse(
            output,
            errors,
            id,
            &format!("the server answered HTTP {status}"),
        ),
    }
}

/// Writes the data of each server-sent event as one message.
fn events(body: impl BufRead, output: &Shared) {
    let mut data: Vec<String> = Vec::new();
    for line in body.lines() {
        let Ok(line) = line else { break };
        if let Some(value) = line.strip_prefix("data:") {
            data.push(value.strip_prefix(' ').unwrap_or(value).to_owned());
        } else if line.is_empty() && !data.is_empty() {
            write_message(output, &data.join("\n"));
            data.clear();
        }
    }
    if !data.is_empty() {
        write_message(output, &data.join("\n"));
    }
}

/// Writes `text` as one line: stdio messages hold no newline.
fn write_message(output: &Shared, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let line = match serde_json::from_str::<Value>(text) {
        Ok(message) => message.to_string(),
        Err(_) => return,
    };
    if let Ok(mut output) = output.lock() {
        let _ = writeln!(output, "{line}");
        let _ = output.flush();
    }
}

/// Says why a message failed: one line on stderr, and an error answer to a
/// request, so the harness does not wait for it.
fn refuse(output: &Shared, errors: &Shared, id: Option<Value>, why: &str) {
    if let Ok(mut errors) = errors.lock() {
        let _ = writeln!(errors, "igris mcp run: {why}");
    }
    if let Some(id) = id {
        let answer = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": why}});
        write_message(output, &answer.to_string());
    }
}

/// What went wrong, without the URL a transport error may quote.
fn reason(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Io(error) => error.kind().to_string(),
        ureq::Error::Timeout(_) => "timed out".to_owned(),
        ureq::Error::HostNotFound => "host not found".to_owned(),
        ureq::Error::ConnectionFailed => "connection failed".to_owned(),
        ureq::Error::BodyExceedsLimit(_) => "answer too large".to_owned(),
        _ => "transport error".to_owned(),
    }
}

#[cfg(test)]
mod tests;
