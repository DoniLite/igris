//! A minimal loopback HTTP client for the CLI to talk to its daemon.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Sends one request to the daemon on `port`; returns status and body.
pub fn request(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    request_within(port, method, path, token, body, Duration::from_secs(30))
}

/// [`request`] with its own time limit for connecting, sending, and reading.
pub fn request_within(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
    limit: Duration,
) -> Result<(u16, String), String> {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, limit)
        .map_err(|error| format!("cannot reach the daemon on {address}: {error}"))?;
    let address = address.to_string();
    let timeout = Some(limit);
    stream
        .set_read_timeout(timeout)
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(timeout)
        .map_err(|error| error.to_string())?;
    exchange(&mut stream, &address, method, path, token, body)
}

/// Maximum HTTP answer size, including headers.
const ANSWER_LIMIT: usize = 8 * 1024 * 1024;

/// Sends one HTTP/1.1 request on `stream` and reads the whole answer.
pub(crate) fn exchange(
    stream: &mut (impl Read + Write),
    host: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    exchange_as(stream, host, method, path, token, None, body)
}

/// The header naming the task or session a peer request is made for.
pub(crate) const SESSION_HEADER: &str = "x-igris-session";

/// [`exchange`] naming, in [`SESSION_HEADER`], the task or session the
/// request is made for; refused unless it is a task id, so nothing else
/// reaches the headers.
pub(crate) fn exchange_as(
    stream: &mut (impl Read + Write),
    host: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    session: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    exchange_versioned(stream, host, method, path, token, session, None, None, body)
        .map(|(status, body, _)| (status, body))
}

/// [`exchange_as`] that says `version` in the version header and
/// `workspace` in the workspace header, when given, and returns the version
/// the answer said, if any (specs 0020, 0022).
#[allow(clippy::too_many_arguments)]
pub(crate) fn exchange_versioned(
    stream: &mut (impl Read + Write),
    host: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    session: Option<&str>,
    version: Option<&str>,
    workspace: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String, Option<String>), String> {
    if let Some(session) = session
        && !igris::domain::task::is_task_id(session)
    {
        return Err(format!("`{session}` is not a task or session id"));
    }
    let body = body.unwrap_or("");
    let mut text = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(token) = token {
        text.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if let Some(session) = session {
        text.push_str(&format!("{SESSION_HEADER}: {session}\r\n"));
    }
    if let Some(version) = version {
        let header = igris::domain::peer_version::HEADER;
        text.push_str(&format!("{header}: {version}\r\n"));
    }
    if let Some(workspace) = workspace {
        let header = igris::domain::peer::WORKSPACE_HEADER;
        text.push_str(&format!("{header}: {workspace}\r\n"));
    }
    text.push_str("\r\n");
    text.push_str(body);
    stream
        .write_all(text.as_bytes())
        .map_err(|error| format!("cannot send the request: {error}"))?;
    let mut response = Vec::new();
    let read = (&mut *stream)
        .take((ANSWER_LIMIT + 1) as u64)
        .read_to_end(&mut response);
    if response.len() > ANSWER_LIMIT {
        return Err("answer is too large (maximum 8 MiB)".to_owned());
    }
    if let Err(error) = read {
        // A peer may close TLS without notice once the answer is sent.
        if error.kind() != std::io::ErrorKind::UnexpectedEof || response.is_empty() {
            return Err(format!("cannot read the answer: {error}"));
        }
    }
    let response = String::from_utf8_lossy(&response);
    let (head, payload) = response.split_once("\r\n\r\n").ok_or("malformed answer")?;
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or("malformed status")?;
    let said = head.lines().skip(1).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case(igris::domain::peer_version::HEADER)
            .then(|| value.trim().to_owned())
    });
    let chunked = head.lines().any(|line| {
        line.to_ascii_lowercase()
            .starts_with("transfer-encoding: chunked")
    });
    let payload = if chunked {
        dechunk(payload)
    } else {
        payload.to_owned()
    };
    Ok((status, payload, said))
}

fn dechunk(mut payload: &str) -> String {
    let mut body = String::new();
    while let Some((size, rest)) = payload.split_once("\r\n") {
        let Ok(size) = usize::from_str_radix(size.trim(), 16) else {
            break;
        };
        if size == 0 || rest.len() < size {
            break;
        }
        body.push_str(&rest[..size]);
        payload = rest[size..].trim_start_matches("\r\n");
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn refuses_an_answer_larger_than_the_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let address = listener.local_addr().expect("address");
        let peer = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = [0; 1024];
            let _ = stream.read(&mut request);
            let body = vec![b'x'; 8 * 1024 * 1024 + 1];
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .expect("header");
            let _ = stream.write_all(&body);
        });
        let mut stream = TcpStream::connect(address).expect("connect");
        let error = exchange(&mut stream, "localhost", "GET", "/", None, None)
            .expect_err("oversized answer must fail");
        assert!(error.contains("answer is too large"), "{error}");
        peer.join().expect("peer");
    }
}
