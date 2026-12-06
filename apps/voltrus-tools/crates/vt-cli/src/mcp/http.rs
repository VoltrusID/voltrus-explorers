//! Streamable HTTP on this computer: `POST /mcp` carries one JSON-RPC
//! message and gets its answer as `application/json` (202 for
//! notifications). No server-sent event stream: every tool answers in one
//! response. Bound to loopback only, and requests from a web page of
//! another origin are refused (DNS rebinding).

use std::net::{IpAddr, SocketAddr, ToSocketAddrs as _};

use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::Server;
use crate::commands::Failure;

/// Largest request body accepted.
const MAX_BODY: usize = 4 * 1024 * 1024;

/// The loopback address to listen on, or why not.
pub fn loopback(text: &str) -> Result<SocketAddr, String> {
    let addresses: Vec<SocketAddr> = text
        .to_socket_addrs()
        .map_err(|error| format!("“{text}” is not host:port ({error})"))?
        .collect();
    addresses
        .iter()
        .find(|address| address.ip().is_loopback())
        .copied()
        .ok_or_else(|| {
            format!(
                "The MCP server listens on this computer only: use 127.0.0.1:PORT, not “{text}”"
            )
        })
}

/// Whether a browser `Origin` header may call the server: none (not a
/// browser), or a page on this computer.
pub fn origin_allowed(origin: Option<&str>) -> bool {
    let Some(origin) = origin else {
        return true;
    };
    let host = origin
        .split_once("://")
        .map_or(origin, |(_, rest)| rest)
        .split('/')
        .next()
        .unwrap_or("");
    let host = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(""),
        None => host.rsplit_once(':').map_or(host, |(host, _)| host),
    };
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

pub async fn serve(server: &mut Server, address: &str) -> Result<(), Failure> {
    let address = loopback(address).map_err(Failure::usage)?;
    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| Failure::device(format!("Could not listen on {address}: {error}")))?;
    let bound = listener.local_addr().unwrap_or(address);
    eprintln!("voltrus mcp: listening on http://{bound}/mcp (Ctrl-C to stop)");
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            _ = tokio::signal::ctrl_c() => return Ok(()),
        };
        let Ok((stream, peer)) = accepted else {
            continue;
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        if let Err(error) = connection(server, stream).await {
            eprintln!("voltrus mcp: {error}");
        }
    }
}

struct Request {
    method: String,
    path: String,
    origin: Option<String>,
    body: Vec<u8>,
}

async fn read_request(stream: &mut TcpStream) -> Result<Option<Request>, String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        if buffer.len() > 64 * 1024 {
            return Err("request head too large".into());
        }
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| error.to_string())?;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split_whitespace();
    let method = first.next().unwrap_or("").to_owned();
    let path = first.next().unwrap_or("").to_owned();
    let mut length = 0usize;
    let mut origin = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().map_err(|_| "bad Content-Length".to_owned())?;
        } else if name.eq_ignore_ascii_case("origin") {
            origin = Some(value.to_owned());
        }
    }
    if length > MAX_BODY {
        return Err("request body too large".into());
    }
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Ok(Some(Request {
        method,
        path,
        origin,
        body,
    }))
}

async fn respond(stream: &mut TcpStream, status: &str, body: Option<&str>) -> Result<(), String> {
    let body = body.unwrap_or("");
    let content_type = if body.is_empty() {
        String::new()
    } else {
        "Content-Type: application/json\r\n".to_owned()
    };
    let text = format!(
        "HTTP/1.1 {status}\r\n{content_type}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(text.as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    stream.flush().await.map_err(|error| error.to_string())
}

async fn connection(server: &mut Server, mut stream: TcpStream) -> Result<(), String> {
    let Some(request) = read_request(&mut stream).await? else {
        return Ok(());
    };
    if !origin_allowed(request.origin.as_deref()) {
        return respond(&mut stream, "403 Forbidden", None).await;
    }
    let path = request.path.split('?').next().unwrap_or("");
    if path != "/mcp" {
        return respond(&mut stream, "404 Not Found", None).await;
    }
    match request.method.as_str() {
        "POST" => {}
        // No event stream to offer, and no session to end.
        "GET" | "DELETE" => return respond(&mut stream, "405 Method Not Allowed", None).await,
        _ => return respond(&mut stream, "405 Method Not Allowed", None).await,
    }
    let answer = match serde_json::from_slice::<Value>(&request.body) {
        Ok(message) => server.handle(message).await,
        Err(error) => Some(serde_json::json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32700, "message": format!("Parse error: {error}") },
        })),
    };
    match answer {
        Some(answer) => respond(&mut stream, "200 OK", Some(&answer.to_string())).await,
        None => respond(&mut stream, "202 Accepted", None).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_addresses_are_served() {
        assert!(loopback("127.0.0.1:8765").is_ok());
        assert!(loopback("[::1]:8765").is_ok());
        assert!(loopback("0.0.0.0:8765").is_err());
        assert!(loopback("8765").is_err());
    }

    #[test]
    fn pages_from_other_origins_are_refused() {
        assert!(origin_allowed(None));
        assert!(origin_allowed(Some("http://localhost:3000")));
        assert!(origin_allowed(Some("http://127.0.0.1")));
        assert!(origin_allowed(Some("vscode-file://[::1]:5000")));
        assert!(!origin_allowed(Some("https://evil.example")));
        assert!(!origin_allowed(Some("http://localhost.evil.example")));
    }
}
