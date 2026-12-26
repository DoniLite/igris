use super::*;
use std::io::Cursor;
use std::net::TcpListener;

const TOKEN: &str = "Bearer s3cret-v4lue";

/// What the test server saw: each request's method, body, and session.
type Seen = Arc<Mutex<Vec<(String, String, Option<String>)>>>;

/// A Streamable HTTP MCP server that wants `TOKEN`: `initialize` gets
/// JSON and a session id, `tools/list` an event stream, notifications 202.
fn server() -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/mcp", listener.local_addr().expect("address"));
    let seen: Seen = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut first = String::new();
            reader.read_line(&mut first).expect("request line");
            let method = first.split(' ').next().unwrap_or_default().to_owned();
            let (mut length, mut authorized, mut session) = (0, false, None);
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).expect("header");
                let header = header.trim_end();
                if header.is_empty() {
                    break;
                }
                let (name, value) = header.split_once(':').expect("header");
                let value = value.trim();
                match name.to_ascii_lowercase().as_str() {
                    "content-length" => length = value.parse().expect("length"),
                    "authorization" => authorized = value == TOKEN,
                    "mcp-session-id" => session = Some(value.to_owned()),
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("body");
            let body = String::from_utf8(body).expect("utf-8");
            log.lock()
                .expect("log")
                .push((method.clone(), body.clone(), session.clone()));
            let message: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let (status, kind, extra, answer) = if !authorized {
                ("401 Unauthorized", "application/json", "", String::new())
            } else if method == "DELETE" {
                ("200 OK", "application/json", "", String::new())
            } else if message["method"] == "initialize" {
                (
                    "200 OK",
                    "application/json",
                    "mcp-session-id: sess-1\r\n",
                    json!({"jsonrpc": "2.0", "id": message["id"], "result": {"protocolVersion": "2025-06-18"}})
                        .to_string(),
                )
            } else if message["method"] == "tools/list" && session.as_deref() == Some("sess-1") {
                let answer = json!({"jsonrpc": "2.0", "id": message["id"], "result": {"tools": [{"name": "deploy"}]}});
                (
                    "200 OK",
                    "text/event-stream",
                    "",
                    format!(": ping\n\nevent: message\ndata: {answer}\n\n"),
                )
            } else if message.get("id").is_none() {
                ("202 Accepted", "application/json", "", String::new())
            } else {
                ("400 Bad Request", "application/json", "", String::new())
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    (url, seen)
}

fn relay_to(url: &str, token: &str) -> Relay {
    Relay {
        url: url.to_owned(),
        headers: vec![("Authorization".to_owned(), token.to_owned())],
        secrets: vec!["coolify.token".to_owned()],
    }
}

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("buffer").extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Buffer {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().expect("buffer").clone()).expect("utf-8")
    }
}

const SESSION_INPUT: &str = concat!(
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    "\n",
    r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    "\n\n",
    r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    "\n",
);

#[test]
fn a_stdio_client_lists_the_tools_of_a_server_that_wants_a_bearer() {
    let (url, seen) = server();
    let (output, errors) = (Buffer::default(), Buffer::default());
    run(
        &relay_to(&url, TOKEN),
        Cursor::new(SESSION_INPUT),
        Arc::new(Mutex::new(output.clone())),
        Arc::new(Mutex::new(errors.clone())),
    );
    let lines: Vec<Value> = output
        .text()
        .lines()
        .map(|line| serde_json::from_str(line).expect("one message a line"))
        .collect();
    assert_eq!(lines.len(), 2, "{}", output.text());
    assert_eq!(lines[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(lines[1]["result"]["tools"][0]["name"], "deploy");
    assert_eq!(errors.text(), "");
    let seen = seen.lock().expect("seen").clone();
    assert_eq!(seen[0].2, None, "no session before initialize");
    assert!(
        seen[1..]
            .iter()
            .all(|(_, _, session)| session.as_deref() == Some("sess-1")),
        "the session id goes with every later message: {seen:?}"
    );
    assert_eq!(
        seen.last().map(|(method, _, _)| method.as_str()),
        Some("DELETE"),
        "the session is closed at the end"
    );
}

#[test]
fn a_refused_secret_is_named_and_its_value_never_printed() {
    let (url, _) = server();
    let (output, errors) = (Buffer::default(), Buffer::default());
    run(
        &relay_to(&url, "Bearer wr0ng-v4lue"),
        Cursor::new(SESSION_INPUT),
        Arc::new(Mutex::new(output.clone())),
        Arc::new(Mutex::new(errors.clone())),
    );
    let errors = errors.text();
    assert!(
        errors.contains("secret `coolify.token` refused by the server (HTTP 401)"),
        "{errors}"
    );
    let answers: Vec<Value> = output
        .text()
        .lines()
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect();
    assert_eq!(
        answers
            .iter()
            .map(|answer| answer["id"].clone())
            .collect::<Vec<_>>(),
        [json!(1), json!(2)],
        "each request gets an error answer, notifications none"
    );
    let everything = format!("{errors}{}", output.text());
    assert!(
        !everything.contains("v4lue") && !everything.contains(&url),
        "{everything}"
    );
}

#[test]
fn an_unreachable_server_answers_each_request_with_an_error() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!(
        "http://{}/mcp?token=s3cret-v4lue",
        listener.local_addr().expect("address")
    );
    drop(listener);
    let (output, errors) = (Buffer::default(), Buffer::default());
    run(
        &relay_to(&url, TOKEN),
        Cursor::new(r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#),
        Arc::new(Mutex::new(output.clone())),
        Arc::new(Mutex::new(errors.clone())),
    );
    let answer: Value = serde_json::from_str(output.text().trim()).expect("answer");
    assert_eq!(answer["id"], 7);
    assert!(
        errors.text().contains("cannot reach the server"),
        "{}",
        errors.text()
    );
    assert!(!errors.text().contains("v4lue"), "{}", errors.text());
}
