//! A tiny stand-in for OEE Line's HTTP ingest, shared by the end-to-end tests.
#![allow(dead_code)]

use oee_edge::machine::Event;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Default)]
pub struct Received {
    pub keys: Vec<String>,
    pub events: Vec<Event>,
    pub requests: usize,
}

/// Records the key and the events of every request it accepts. With `fail_first`, the first request is
/// answered 503 (and its events are not recorded).
pub async fn fake_ingest(listener: TcpListener, seen: Arc<Mutex<Received>>, fail_first: bool) {
    loop {
        let (mut sock, _) = listener.accept().await.unwrap();
        let seen = seen.clone();
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let (head_end, length) = loop {
                let n = sock.read(&mut chunk).await.unwrap();
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    break (i + 4, len);
                }
            };
            while buf.len() < head_end + length {
                let n = sock.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
            }
            let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
            let body: serde_json::Value =
                serde_json::from_slice(&buf[head_end..head_end + length]).unwrap();
            let status = {
                let mut r = seen.lock().unwrap();
                r.requests += 1;
                if fail_first && r.requests == 1 {
                    "503 Service Unavailable"
                } else {
                    let key = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .starts_with("x-api-key:")
                                .then(|| l[10..].trim().to_string())
                        })
                        .unwrap_or_default();
                    r.keys.push(key);
                    for e in body["events"].as_array().unwrap() {
                        r.events.push(serde_json::from_value(e.clone()).unwrap());
                    }
                    "200 OK"
                }
            };
            let reply = r#"{"accepted":1,"ignored":[]}"#;
            let resp = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });
    }
}

pub async fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

pub async fn wait_for(seen: &Arc<Mutex<Received>>, pred: impl Fn(&Received) -> bool) {
    for _ in 0..150 {
        if pred(&seen.lock().unwrap()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out; got {:?}", seen.lock().unwrap().events);
}
