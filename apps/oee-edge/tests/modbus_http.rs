//! End to end: a Modbus TCP slave (mt-modbus) stands in for the PLC, a tiny HTTP server for OEE Line's
//! ingest. The first delivery is answered 503, so the outbox must retry and keep the order.

mod common;

use common::{Received, fake_ingest, free_port, wait_for};
use oee_edge::config::Config;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;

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
    tokio::spawn(fake_ingest(http, seen.clone(), true));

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
    let state = tempdir("modbus-http");
    let cfg = Config {
        state_dir: state.clone(),
        ..cfg
    };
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
    // Everything delivered: nothing waits in the outbox for the next start.
    drop(r);
    let o = oee_edge::outbox::Outbox::open(&state.join("outbox"), 100).unwrap();
    assert!(o.is_empty());
    std::fs::remove_dir_all(&state).unwrap();
}

fn tempdir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("oee-edge-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}
