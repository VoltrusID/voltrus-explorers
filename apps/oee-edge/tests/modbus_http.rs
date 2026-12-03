//! End to end: a Modbus TCP slave (mt-modbus) stands in for the PLC, a tiny HTTP server for OEE Line's
//! ingest. The first delivery is answered 503, so the outbox must retry and keep the order.

use oee_edge::config::Config;
use oee_edge::machine::Event;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Default)]
struct Received {
    keys: Vec<String>,
    events: Vec<Event>,
    requests: usize,
}

/// Answers the first request 503, the rest 200; records the key and the events it accepted.
async fn fake_ingest(listener: TcpListener, seen: Arc<Mutex<Received>>) {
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
                if r.requests == 1 {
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

async fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn wait_for(seen: &Arc<Mutex<Received>>, pred: impl Fn(&Received) -> bool) {
    for _ in 0..100 {
        if pred(&seen.lock().unwrap()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out; got {:?}", seen.lock().unwrap().events);
}

#[tokio::test]
async fn modbus_signals_reach_the_ingest_in_order() {
    // The PLC: holding register 0 = run, 10-11 = shot counter (uint32), 12 = rejects, 13 = fault code.
    let plc_port = free_port().await;
    let (plc, _log, _shutdown) = mt_modbus::start_slave_server(plc_port, "127.0.0.1", 50, 1)
        .await
        .unwrap();
    let set = |i: usize, v: u16| plc.lock().unwrap().registers[i] = v;
    set(0, 1);
    set(11, 100);

    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_port = http.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Received::default()));
    tokio::spawn(fake_ingest(http, seen.clone()));

    let cfg: Config = serde_yaml::from_str(&format!(
        r#"
output: {{ kind: http, url: "http://127.0.0.1:{http_port}/", api_key: vlk_test_key }}
heartbeat_sec: 3600
devices:
  - {{ name: press-plc, protocol: modbus_tcp, host: 127.0.0.1, port: {plc_port}, timeout_ms: 1000 }}
machines:
  - code: P1
    device: press-plc
    poll_ms: 100
    run: {{ address: "hr:0" }}
    shots_total: {{ address: "hr:10", type: uint32 }}
    reject_total: {{ address: "hr:12" }}
    fault: {{ address: "hr:13", reasons: {{ "7": breakdown }} }}
"#
    ))
    .unwrap();
    cfg.validate().unwrap();
    let (stop_tx, stop) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(oee_edge::run::run(cfg, stop));

    // The first report goes out after the 503 retry.
    wait_for(&seen, |r| !r.events.is_empty()).await;
    set(11, 105);
    set(12, 2);
    wait_for(&seen, |r| {
        r.events.iter().any(|e| e.shots_total == Some(105))
    })
    .await;
    set(13, 7);
    wait_for(&seen, |r| r.events.iter().any(|e| e.state.is_some())).await;
    set(13, 0);
    set(0, 0);
    wait_for(&seen, |r| r.events.iter().any(|e| e.run == Some(false))).await;
    stop_tx.send(true).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), task).await;

    let r = seen.lock().unwrap();
    assert!(r.requests >= 2, "the 503 was retried");
    assert!(r.keys.iter().all(|k| k == "vlk_test_key"));
    let e = &r.events;
    assert_eq!(
        (
            e[0].machine.as_str(),
            e[0].run,
            e[0].shots_total,
            e[0].reject_total
        ),
        ("P1", Some(true), Some(100), Some(0))
    );
    let shots = e.iter().position(|x| x.shots_total == Some(105)).unwrap();
    assert_eq!(e[shots].reject_total, Some(2));
    let down = e
        .iter()
        .position(|x| x.state.as_deref() == Some("down"))
        .unwrap();
    assert_eq!(
        (e[down].reason.as_deref(), e[down].run),
        (Some("breakdown"), None)
    );
    let stopped = e.iter().position(|x| x.run == Some(false)).unwrap();
    assert!(shots < down && down < stopped, "events keep their order");
    // Every event has its own uid (a resend would repeat it).
    let mut uids: Vec<&str> = e.iter().map(|x| x.uid.as_str()).collect();
    uids.dedup();
    assert_eq!(uids.len(), e.len());
}
