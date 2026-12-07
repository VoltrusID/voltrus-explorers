//! The Connect AI assistant (console `/api/connect/ai/*`, contract: voltrus-console docs/connect-ai.md).
//!
//! The app never talks to a model provider and holds no provider key: it sends one task request with its
//! Connect token and gets validated JSON back. The assistant only reads and suggests; nothing here can
//! write to a device. The UI shows every result as a proposal the user confirms.

use std::time::Duration;

use reqwest::Method;
use serde::Serialize;
use serde_json::Value;

use crate::api::RawResponse;
use crate::error::ConnectError;
use crate::session::Session;

/// Image requests on the vision model can take half a minute.
const AI_TIMEOUT: Duration = Duration::from_secs(90);

/// UI task name -> console path. Anything else is refused, so a script bug can not reach other endpoints.
const TASKS: [(&str, &str); 7] = [
    ("register_map", "/api/connect/ai/register-map"),
    // Voltrus Tools' assistant: a dropped PDF manual's register rows and page text.
    ("assist_extract", "/api/connect/ai/assist/extract"),
    // One chat turn; the answer is a `text/event-stream` body (see `run_text`).
    ("assist_turn", "/api/connect/ai/assist/turn"),
    ("manual_blocks", "/api/connect/ai/manual-blocks"),
    ("diagnose", "/api/connect/ai/diagnose"),
    ("decode", "/api/connect/ai/decode"),
    ("ask", "/api/connect/ai/ask"),
];

/// What the UI needs to explain a failed request: the console's `error` code (`quota_exceeded`,
/// `entitlement_required`, `ai_unavailable`, ...), its message, and the quota when it sent one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AiFailure {
    /// HTTP status; 0 when the server could not be reached.
    pub status: u16,
    pub code: String,
    pub message: String,
    pub quota: Option<Value>,
}

impl AiFailure {
    fn new(status: u16, code: &str, message: impl Into<String>) -> Self {
        Self { status, code: code.into(), message: message.into(), quota: None }
    }

    fn from_error(e: ConnectError) -> Self {
        match e {
            ConnectError::NotSignedIn => Self::new(401, "not_signed_in", e.to_string()),
            ConnectError::Network(_) => Self::new(0, "network", e.to_string()),
            ConnectError::Api { status, code, message } => Self::new(status, code.as_deref().unwrap_or("error"), message),
            other => Self::new(0, "error", other.to_string()),
        }
    }
}

/// `GET /api/connect/ai/availability` (no sign-in): `{ available }`, true when the assistant is open to everyone.
/// Signed-out apps use it to decide whether to mention the Assistant at all.
pub async fn availability(session: &Session) -> Result<Value, AiFailure> {
    let res = session.api().send(Method::GET, "/api/connect/ai/availability", None, None).await.map_err(AiFailure::from_error)?;
    res.json().map_err(AiFailure::from_error)
}

/// `GET /api/connect/ai/status`: `{ enabled: false }` or `{ enabled, entitled, models, quota }`.
pub async fn status(session: &Session) -> Result<Value, AiFailure> {
    let res = session.request(Method::GET, "/api/connect/ai/status", None).await.map_err(AiFailure::from_error)?;
    res.json().map_err(AiFailure::from_error)
}

/// Runs one task with its JSON payload and returns the console's JSON (`result`, `quota`, `usage`, ...).
pub async fn run(session: &Session, task: &str, payload: &Value) -> Result<Value, AiFailure> {
    let path = task_path(task)?;
    let res = session.request_within(Method::POST, path, Some(payload), Some(AI_TIMEOUT)).await.map_err(AiFailure::from_error)?;
    if res.ok() {
        return res.json().map_err(AiFailure::from_error);
    }
    // The error body carries the quota (429) that the generic error type drops.
    Err(refusal(res))
}

/// [`run`] for tasks that answer with text instead of JSON (the assistant's chat turn streams
/// `text/event-stream`): the whole body once the answer is complete. Refusals come back as for
/// [`run`].
pub async fn run_text(session: &Session, task: &str, payload: &Value) -> Result<String, AiFailure> {
    let mut body = String::new();
    run_stream(session, task, payload, &mut |piece| {
        body.push_str(piece);
        true
    })
    .await?;
    Ok(body)
}

/// A whole chat turn may stream this long.
const STREAM_TIMEOUT: Duration = Duration::from_secs(120);

/// [`run_text`] read as it arrives: each piece of the body goes to `chunk` (whole UTF-8 characters
/// only), which returns `false` to stop reading; the connection is then dropped and this returns
/// `Ok`. A connection that breaks mid-answer is an `Err` with code `network`; the pieces delivered
/// before it stand. Refusals (any status but 2xx) come back as for [`run`], before any piece.
pub async fn run_stream(
    session: &Session,
    task: &str,
    payload: &Value,
    chunk: &mut dyn FnMut(&str) -> bool,
) -> Result<(), AiFailure> {
    let path = task_path(task)?;
    let mut res = session.open_within(Method::POST, path, Some(payload), STREAM_TIMEOUT).await.map_err(AiFailure::from_error)?;
    let status = res.status().as_u16();
    if !(200..300).contains(&status) {
        let body = res.text().await.unwrap_or_default();
        return Err(refusal(RawResponse { status, body }));
    }
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let piece = res.chunk().await.map_err(|e| AiFailure::new(0, "network", format!("The connection broke: {}", e.without_url())))?;
        let Some(piece) = piece else { break };
        pending.extend_from_slice(&piece);
        let text = take_utf8(&mut pending);
        if !text.is_empty() && !chunk(&text) {
            return Ok(());
        }
    }
    if !pending.is_empty() {
        chunk(&String::from_utf8_lossy(&pending));
    }
    Ok(())
}

/// The complete characters at the front of `bytes`, taken out; a character split across pieces
/// waits for the rest, invalid bytes become U+FFFD.
fn take_utf8(bytes: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                out.push_str(text);
                bytes.clear();
                return out;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                out.push_str(std::str::from_utf8(&bytes[..valid]).unwrap_or_default());
                match e.error_len() {
                    // Cut mid-character: keep the start for the next piece.
                    None => {
                        bytes.drain(..valid);
                        return out;
                    }
                    Some(len) => {
                        out.push(char::REPLACEMENT_CHARACTER);
                        bytes.drain(..valid + len);
                    }
                }
            }
        }
    }
}

/// [`run`] with a raw body instead of JSON (a PDF manual up to 24 MB: no base64), `query` appended to
/// the task's path (`?mode=pdf_rows`). The timeout grows with the upload.
pub async fn run_bytes(session: &Session, task: &str, query: &str, content_type: &str, bytes: &[u8]) -> Result<Value, AiFailure> {
    let path = format!("{}{query}", task_path(task)?);
    // 90 s for the reading, plus the upload at a slow 128 KB/s.
    let timeout = AI_TIMEOUT + Duration::from_secs((bytes.len() / (128 * 1024)) as u64);
    let res = session.request_bytes_within(&path, content_type, bytes, timeout).await.map_err(AiFailure::from_error)?;
    if res.ok() {
        return res.json().map_err(AiFailure::from_error);
    }
    Err(refusal(res))
}

fn task_path(task: &str) -> Result<&'static str, AiFailure> {
    TASKS
        .iter()
        .find(|(name, _)| *name == task)
        .map(|(_, path)| *path)
        .ok_or_else(|| AiFailure::new(0, "unknown_task", format!("Unknown assistant task: {task}")))
}

/// A refused request: the console's code and message, and the quota it sent.
fn refusal(res: RawResponse) -> AiFailure {
    let body: Value = serde_json::from_str(&res.body).unwrap_or(Value::Null);
    let code = body.get("error").and_then(Value::as_str).unwrap_or("error");
    let message = body.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| res.error().to_string());
    AiFailure { quota: body.get("quota").cloned(), ..AiFailure::new(res.status, code, message) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Api;
    use crate::testutil::{MockServer, json};
    use crate::vault::MemoryVault;
    use serde_json::json;

    fn session(base: &str) -> Session {
        let s = Session::with_clock(Api::new(base).unwrap(), Box::new(MemoryVault::default()), "modbus-poll", "voltrus-modbus-poll://connect", "test", || 10_000);
        s.seed_tokens_for_test("a1", "r1", 99_999);
        s
    }

    #[tokio::test]
    async fn status_and_tasks_use_the_bearer_and_the_whitelisted_paths() {
        let server = MockServer::start(|req| match req.path.as_str() {
            "/api/connect/ai/status" => json(200, json!({ "enabled": true, "entitled": true })),
            "/api/connect/ai/diagnose" => json(200, json!({ "task": "diagnose", "result": { "summary": "x" } })),
            _ => json(404, json!({ "error": "not_found" })),
        })
        .await;
        let s = session(&server.base);
        assert_eq!(status(&s).await.unwrap()["enabled"], true);
        let out = run(&s, "diagnose", &json!({ "protocol": "modbus" })).await.unwrap();
        assert_eq!(out["result"]["summary"], "x");
        let reqs = server.requests.lock();
        assert_eq!(reqs[1].authorization.as_deref(), Some("Bearer a1"));
        assert_eq!(reqs[1].json()["protocol"], "modbus");
    }

    #[tokio::test]
    async fn a_chat_turn_returns_the_event_stream_text() {
        let server = MockServer::start(|req| match req.path.as_str() {
            "/api/connect/ai/assist/turn" => {
                crate::testutil::Reply(200, "event: done\ndata: {\"stop_reason\":\"end_turn\"}\n\n".into())
            }
            _ => json(404, json!({ "error": "not_found" })),
        })
        .await;
        let s = session(&server.base);
        let body = run_text(&s, "assist_turn", &json!({ "messages": [] })).await.unwrap();
        assert!(body.contains("end_turn"));
    }

    #[tokio::test]
    async fn a_pdf_goes_as_a_raw_body_with_its_mode() {
        let server = MockServer::start(|req| match req.path.as_str() {
            "/api/connect/ai/assist/extract?mode=pdf_rows" => json(200, json!({ "rows": [], "size": req.body.len() })),
            _ => json(404, json!({ "error": "not_found" })),
        })
        .await;
        let s = session(&server.base);
        let pdf = b"%PDF-1.7 fake";
        let out = run_bytes(&s, "assist_extract", "?mode=pdf_rows", "application/pdf", pdf).await.unwrap();
        assert_eq!(out["size"], pdf.len());
        assert_eq!(server.requests.lock()[0].authorization.as_deref(), Some("Bearer a1"));
        let refused = run_bytes(&s, "nope", "", "application/pdf", pdf).await.unwrap_err();
        assert_eq!(refused.code, "unknown_task");
    }

    /// A server that answers in pieces, `pause` apart, and records when each was sent.
    async fn trickle(status: u16, pieces: Vec<Vec<u8>>, pause: std::time::Duration) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let mut buf = vec![0u8; 65536];
            let mut seen = Vec::new();
            while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                seen.extend_from_slice(&buf[..n]);
            }
            let head = format!("HTTP/1.1 {status} X\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n");
            let _ = sock.write_all(head.as_bytes()).await;
            for piece in pieces {
                let _ = sock.write_all(format!("{:x}\r\n", piece.len()).as_bytes()).await;
                let _ = sock.write_all(&piece).await;
                let _ = sock.write_all(b"\r\n").await;
                let _ = sock.flush().await;
                tokio::time::sleep(pause).await;
            }
            let _ = sock.write_all(b"0\r\n\r\n").await;
        });
        base
    }

    #[tokio::test]
    async fn a_chat_turn_streams_piece_by_piece() {
        // "é" split across two pieces.
        let e = "é".as_bytes();
        let pieces = vec![
            b"event: text\ndata: {\"delta\":\"caf".to_vec(),
            [&e[..1]].concat(),
            [&e[1..], b"\"}\n\n".as_slice()].concat(),
            b"event: done\ndata: {\"stop_reason\":\"end_turn\"}\n\n".to_vec(),
        ];
        let base = trickle(200, pieces, std::time::Duration::from_millis(150)).await;
        let s = session(&base);
        let started = std::time::Instant::now();
        let mut seen: Vec<(String, std::time::Duration)> = Vec::new();
        run_stream(&s, "assist_turn", &json!({ "messages": [] }), &mut |piece| {
            seen.push((piece.to_string(), started.elapsed()));
            true
        })
        .await
        .unwrap();
        let body: String = seen.iter().map(|(piece, _)| piece.as_str()).collect();
        assert!(body.contains("café"), "{body}");
        assert!(seen.len() >= 3, "{seen:?}");
        // The first piece arrived well before the last: nothing waited for the whole body.
        assert!(seen.last().unwrap().1 - seen[0].1 >= std::time::Duration::from_millis(300), "{seen:?}");
    }

    #[tokio::test]
    async fn a_stopped_stream_reads_no_further() {
        let pieces = (0..20).map(|i| format!("event: text\ndata: {{\"delta\":\"{i} \"}}\n\n").into_bytes()).collect();
        let base = trickle(200, pieces, std::time::Duration::from_millis(20)).await;
        let s = session(&base);
        let mut count = 0;
        run_stream(&s, "assist_turn", &json!({}), &mut |_| {
            count += 1;
            count < 2
        })
        .await
        .unwrap();
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn a_refused_turn_is_a_failure_before_any_piece() {
        let base = trickle(402, vec![br#"{"error":"ai_plus_required","message":"needs AI Plus"}"#.to_vec()], std::time::Duration::ZERO).await;
        let s = session(&base);
        let mut called = false;
        let err = run_stream(&s, "assist_turn", &json!({}), &mut |_| {
            called = true;
            true
        })
        .await
        .unwrap_err();
        assert_eq!((err.status, err.code.as_str()), (402, "ai_plus_required"));
        assert!(!called);
    }

    #[test]
    fn utf8_split_across_pieces_waits_for_the_rest() {
        let mut bytes = "ab€".as_bytes().to_vec();
        bytes.pop();
        assert_eq!(take_utf8(&mut bytes), "ab");
        assert_eq!(bytes.len(), 2);
        bytes.push("€".as_bytes()[2]);
        assert_eq!(take_utf8(&mut bytes), "€");
        let mut bad = vec![b'a', 0xff, b'b'];
        assert_eq!(take_utf8(&mut bad), "a\u{fffd}b");
    }

    #[tokio::test]
    async fn availability_needs_no_sign_in() {
        let server = MockServer::start(|req| {
            if req.authorization.is_some() {
                json(400, json!({ "error": "unexpected_auth" }))
            } else {
                json(200, json!({ "available": false }))
            }
        })
        .await;
        let s = Session::with_clock(Api::new(&server.base).unwrap(), Box::new(MemoryVault::default()), "modbus-poll", "voltrus-modbus-poll://connect", "test", || 1);
        assert_eq!(availability(&s).await.unwrap()["available"], false);
    }

    #[tokio::test]
    async fn an_unknown_task_never_leaves_the_app() {
        let server = MockServer::start(|_| json(200, json!({}))).await;
        let s = session(&server.base);
        let err = run(&s, "../../profiles", &json!({})).await.unwrap_err();
        assert_eq!(err.code, "unknown_task");
        assert!(server.requests.lock().is_empty());
    }

    #[tokio::test]
    async fn a_refusal_keeps_the_code_message_and_quota() {
        let server = MockServer::start(|_| {
            json(429, json!({ "error": "quota_exceeded", "message": "monthly text request limit reached", "quota": { "text": { "used": 300 } } }))
        })
        .await;
        let s = session(&server.base);
        let err = run(&s, "ask", &json!({})).await.unwrap_err();
        assert_eq!((err.status, err.code.as_str()), (429, "quota_exceeded"));
        assert_eq!(err.quota.unwrap()["text"]["used"], 300);
    }

    #[tokio::test]
    async fn signed_out_is_reported_as_such() {
        let server = MockServer::start(|_| json(200, json!({}))).await;
        let s = Session::with_clock(Api::new(&server.base).unwrap(), Box::new(MemoryVault::default()), "modbus-poll", "voltrus-modbus-poll://connect", "test", || 1);
        assert_eq!(status(&s).await.unwrap_err().code, "not_signed_in");
    }
}
