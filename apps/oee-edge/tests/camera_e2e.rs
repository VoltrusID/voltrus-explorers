//! End to end: `run` with one fake camera (synthetic parts at 20 fps) against a tiny HTTP server that
//! stands in for OEE Line's camera API and its ingest. Checks that count events carry the camera source,
//! id and rising totals, that the total was saved before each event left, and that a still and the
//! count snapshots arrived.
#![cfg(feature = "camera")]

use oee_edge::camera::state::{CameraState, camera_dir};
use oee_edge::config::Config;
use oee_edge::machine::Event;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Default)]
struct Seen {
    tokens: Vec<String>,
    events: Vec<Event>,
    /// The saved total when each event arrived.
    saved_at_event: Vec<u64>,
    health: Vec<serde_json::Value>,
    stills: Vec<Vec<u8>>,
    snapshots: Vec<(String, usize)>,
}

const CONFIG: &str = r#"{"camera":{"id":"c1","name":"Packing cam","machine":"PACK-1"},
  "active":true,"inactive_reason":null,"config_rev":3,
  "config":{"roi":{"x":0.0,"y":0.0,"w":1.0,"h":1.0},"mode":"line",
            "line":{"x1":0.5,"y1":0.0,"x2":0.5,"y2":1.0},"direction":1,"process_width":96}}"#;

async fn serve(listener: TcpListener, seen: Arc<Mutex<Seen>>, state_dir: PathBuf) {
    loop {
        let (mut sock, _) = listener.accept().await.unwrap();
        let (seen, state_dir) = (seen.clone(), state_dir.clone());
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            let (head_end, length) = loop {
                let n = sock.read(&mut chunk).await.unwrap_or(0);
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
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap_or(0usize);
                    break (i + 4, len);
                }
            };
            while buf.len() < head_end + length {
                let n = sock.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
            }
            let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
            let body = &buf[head_end..head_end + length];
            let target = head.split_whitespace().nth(1).unwrap_or("").to_string();
            let header = |name: &str| {
                head.lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
                    })
                    .unwrap_or_default()
            };
            let reply = {
                let mut s = seen.lock().unwrap();
                let path = target.split('?').next().unwrap_or("");
                if path.starts_with("/line/api/camera/") {
                    s.tokens.push(header("x-camera-token"));
                }
                match path {
                    "/line/api/camera/config" => CONFIG.to_string(),
                    "/line/api/camera/health" => {
                        s.health.push(serde_json::from_slice(body).unwrap());
                        r#"{"config_rev":3,"still_requested":false,"active":true}"#.into()
                    }
                    "/line/api/camera/still" => {
                        assert_eq!(header("content-type"), "image/jpeg");
                        s.stills.push(body.to_vec());
                        r#"{"ok":true}"#.into()
                    }
                    "/line/api/camera/snapshot" => {
                        s.snapshots.push((target.clone(), body.len()));
                        r#"{"ok":true}"#.into()
                    }
                    "/line/api/ingest" => {
                        assert_eq!(header("x-api-key"), "vlk_test");
                        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
                        let saved = CameraState::load(&camera_dir(&state_dir, "c1"))
                            .unwrap()
                            .total;
                        for e in v["events"].as_array().unwrap() {
                            s.events.push(serde_json::from_value(e.clone()).unwrap());
                            s.saved_at_event.push(saved);
                        }
                        r#"{"accepted":1,"ignored":[]}"#.into()
                    }
                    other => panic!("unexpected request {other}"),
                }
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });
    }
}

#[tokio::test]
async fn fake_camera_counts_reach_the_ingest_with_snapshots_and_a_still() {
    let state_dir = std::env::temp_dir().join(format!("oee-edge-cam-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state_dir);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    tokio::spawn(serve(listener, seen.clone(), state_dir.clone()));

    let cfg: Config = serde_yaml::from_str(&format!(
        r#"
output: {{ kind: http, url: "http://127.0.0.1:{port}", api_key: vlk_test }}
state_dir: {}
cameras:
  - token: vlc_test_token
    source: {{ kind: fake, fps: 20, width: 160, height: 120, period_ms: 700 }}
"#,
        state_dir.display()
    ))
    .unwrap();
    cfg.validate().unwrap();
    let (stop_tx, stop) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(oee_edge::run::run(cfg, stop));

    let mut done = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let s = seen.lock().unwrap();
        let top = s
            .events
            .iter()
            .filter_map(|e| e.good_total)
            .max()
            .unwrap_or(0);
        if top >= 3 && s.snapshots.len() >= 3 && !s.stills.is_empty() {
            done = true;
            break;
        }
    }
    stop_tx.send(true).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), task).await;

    let s = seen.lock().unwrap();
    assert!(
        done,
        "timed out: events {:?}, snapshots {}, stills {}, health {:?}",
        s.events,
        s.snapshots.len(),
        s.stills.len(),
        s.health
    );
    assert!(s.tokens.iter().all(|t| t == "vlc_test_token"));
    assert!(s.stills[0].starts_with(&[0xFF, 0xD8]));
    for e in &s.events {
        assert_eq!(e.machine, "PACK-1");
        assert_eq!(e.source.as_deref(), Some("camera"));
        assert_eq!(e.camera.as_deref(), Some("c1"));
        assert!(e.uid.starts_with("cam-c1-"));
        assert!(e.run.is_none() && e.shots_total.is_none());
    }
    let totals: Vec<u64> = s.events.iter().map(|e| e.good_total.unwrap()).collect();
    assert!(
        totals.windows(2).all(|w| w[0] <= w[1]),
        "totals never go down: {totals:?}"
    );
    for (e, saved) in s.events.iter().zip(&s.saved_at_event) {
        assert!(
            *saved >= e.good_total.unwrap(),
            "total saved before the event"
        );
    }
    let mut uids: Vec<&str> = s.events.iter().map(|e| e.uid.as_str()).collect();
    uids.sort();
    uids.dedup();
    assert_eq!(uids.len(), s.events.len());
    for (target, len) in &s.snapshots {
        assert!(
            target.contains("kind=count") && target.contains("uid=cam-c1-"),
            "{target}"
        );
        assert!(*len > 0 && *len <= 64 * 1024);
    }
    let states: Vec<&str> = s
        .health
        .iter()
        .filter_map(|h| h["state"].as_str())
        .collect();
    assert!(states.contains(&"ok"), "health states {states:?}");
    drop(s);
    let saved = CameraState::load(&camera_dir(&state_dir, "c1")).unwrap();
    assert!(saved.total >= 3 && saved.config_rev == Some(3) && saved.reference.is_some());
    let _ = std::fs::remove_dir_all(&state_dir);
}
