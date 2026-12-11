//! A crash must not lose events. The real binary runs against a Modbus slave (the PLC) while the ingest is
//! down, is killed with SIGKILL once events wait in its outbox, and is started again with the ingest up:
//! every event made before the kill must arrive, in order, before the new run's events.

#![cfg(unix)]

mod common;

use common::{Received, fake_ingest, free_port, wait_for};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;

fn start(config: &std::path::Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_oee-edge"))
        .arg("--config")
        .arg(config)
        .env("RUST_LOG", "warn")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// Complete lines (events) in the outbox's segment files from the `acked` position on. Read only, as the
/// running binary owns the files.
fn waiting(dir: &std::path::Path) -> usize {
    let acked: Vec<u64> = std::fs::read_to_string(dir.join("acked"))
        .unwrap_or_else(|_| "0 0".into())
        .split_whitespace()
        .map(|v| v.parse().unwrap())
        .collect();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut n = 0;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(seg) = name
            .strip_suffix(".jsonl")
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        let lines = std::fs::read(e.path())
            .unwrap_or_default()
            .iter()
            .filter(|&&b| b == b'\n')
            .count() as u64;
        if seg > acked[0] {
            n += lines;
        } else if seg == acked[0] {
            n += lines.saturating_sub(acked[1]);
        }
    }
    n as usize
}

/// The part of a uid that names the process start (`edge-<machine>-<boot>`).
fn run_of(uid: &str) -> &str {
    uid.rsplit_once('-').map_or(uid, |(run, _)| run)
}

#[tokio::test]
async fn events_made_before_a_kill_are_delivered_after_the_restart() {
    let plc_port = free_port().await;
    let (plc, _log, _shutdown) = mt_modbus::start_slave_server(plc_port, "127.0.0.1", 50, 1)
        .await
        .unwrap();
    let set = |i: usize, v: u16| plc.lock().unwrap().registers[i] = v;
    set(0, 1);
    set(11, 100);

    let http_port = free_port().await; // nothing listens yet: the ingest is down
    let dir = std::env::temp_dir().join(format!("oee-edge-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state = dir.join("state");
    let config = dir.join("oee-edge.yaml");
    std::fs::write(
        &config,
        format!(
            r#"
output: {{ kind: http, url: "http://127.0.0.1:{http_port}/", api_key: vlk_test_key, timeout_ms: 500 }}
heartbeat_sec: 3600
state_dir: {}
devices:
  - {{ name: plc, protocol: modbus_tcp, host: 127.0.0.1, port: {plc_port}, timeout_ms: 1000 }}
machines:
  - code: P1
    device: plc
    poll_ms: 100
    run: {{ address: "hr:0" }}
    shots_total: {{ address: "hr:10", type: uint32 }}
"#,
            state.display()
        ),
    )
    .unwrap();

    // Run 1: a counter that keeps moving, nowhere to deliver.
    let mut first = start(&config);
    let outbox = state.join("outbox");
    let mut shots = 100u16;
    for _ in 0..150 {
        shots += 1;
        set(11, shots);
        tokio::time::sleep(Duration::from_millis(120)).await;
        if waiting(&outbox) >= 20 {
            break;
        }
    }
    let before_kill = waiting(&outbox);
    assert!(before_kill >= 20, "events wait on disk ({before_kill})");
    first.kill().unwrap(); // SIGKILL: no shutdown step at all
    first.wait().unwrap();
    let on_disk = waiting(&outbox);
    assert!(
        on_disk >= before_kill,
        "{on_disk} on disk after the kill, {before_kill} before"
    );
    let last_before = shots as u64;

    // Run 2: the ingest is up.
    let http = TcpListener::bind(("127.0.0.1", http_port)).await.unwrap();
    let seen = Arc::new(Mutex::new(Received::default()));
    tokio::spawn(fake_ingest(http, seen.clone(), false));
    let mut second = start(&config);
    set(11, shots + 50);
    wait_for(&seen, |r| {
        r.events
            .iter()
            .any(|e| e.shots_total == Some(shots as u64 + 50))
    })
    .await;
    second.kill().unwrap();
    second.wait().unwrap();

    let r = seen.lock().unwrap();
    let totals: Vec<u64> = r.events.iter().filter_map(|e| e.shots_total).collect();
    // The first run's events come first, counting up without a gap in what was sent, then the second's.
    let first_run: Vec<&oee_edge::machine::Event> = r
        .events
        .iter()
        .take_while(|e| run_of(&e.uid) == run_of(&r.events[0].uid))
        .collect();
    assert!(
        first_run.len() >= on_disk,
        "all {on_disk} events from before the kill arrived (got {})",
        first_run.len()
    );
    assert!(
        totals.windows(2).all(|w| w[0] <= w[1]),
        "totals in order: {totals:?}"
    );
    assert!(first_run.last().unwrap().shots_total.unwrap() <= last_before);
    assert_eq!(totals.last(), Some(&(shots as u64 + 50)));
    drop(r);
    std::fs::remove_dir_all(&dir).unwrap();
}
