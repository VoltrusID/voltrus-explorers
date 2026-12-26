//! End to end over S7, EtherNet/IP and OPC UA: the simulated device of each protocol crate stands in for the
//! PLC, and its run signal, shot counter and reject counter must reach OEE Line's ingest.
//! (Modbus is covered in `modbus_http.rs`.)

mod common;

use common::{Received, fake_ingest, free_port, wait_for};
use oee_edge::config::Config;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;

/// Runs oee-edge against `device` (YAML) and checks the first report (running, 100 shots, 0 rejects), a count
/// (105 shots, 2 rejects) and a stop. `set(run, shots, rejects)` changes the simulated PLC.
async fn signals_reach_the_ingest<F, Fut>(name: &str, device: &str, tags: [&str; 3], set: F)
where
    F: Fn(bool, i32, i32) -> Fut,
    Fut: Future<Output = ()>,
{
    set(true, 100, 0).await;
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_port = http.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Received::default()));
    tokio::spawn(fake_ingest(http, seen.clone(), false));

    let [run, shots, rejects] = tags;
    let mut cfg: Config = serde_yaml::from_str(&format!(
        r#"
output: {{ kind: http, url: "http://127.0.0.1:{http_port}/", api_key: vlk_test_key }}
heartbeat_sec: 3600
devices:
  - {{ name: plc, timeout_ms: 5000, {device} }}
machines:
  - code: P1
    device: plc
    poll_ms: 100
    run: {run}
    shots_total: {shots}
    reject_total: {rejects}
"#
    ))
    .unwrap();
    cfg.validate().unwrap();
    let state = std::env::temp_dir().join(format!("oee-edge-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    cfg.state_dir = state.clone();
    let (stop_tx, stop) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(oee_edge::run::run(cfg, stop));

    wait_for(&seen, |r| !r.events.is_empty()).await;
    {
        let r = seen.lock().unwrap();
        let e = &r.events[0];
        assert_eq!(
            (e.run, e.shots_total, e.reject_total),
            (Some(true), Some(100), Some(0)),
            "{name}: first report"
        );
    }
    set(true, 105, 2).await;
    wait_for(&seen, |r| {
        r.events.iter().any(|e| e.shots_total == Some(105))
            && r.events.iter().any(|e| e.reject_total == Some(2))
    })
    .await;
    set(false, 105, 2).await;
    wait_for(&seen, |r| r.events.iter().any(|e| e.run == Some(false))).await;

    stop_tx.send(true).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    std::fs::remove_dir_all(&state).unwrap();
}

#[tokio::test]
async fn s7_signals_reach_the_ingest() {
    use mt_s7::{S7Server, S7Tag, S7Value};
    let tag = |a: &str| S7Tag::parse_address(a).unwrap();
    let plc = S7Server::start(
        0,
        vec![
            (tag("DB10.DBX0.0"), S7Value::Bool(false)),
            (tag("DB10.DBD2"), S7Value::DWord(0)),
            (tag("DB10.DBW6"), S7Value::Word(0)),
        ],
    )
    .await
    .unwrap();
    let device = format!(
        "protocol: s7, host: 127.0.0.1, port: {}, rack: 0, slot: 1",
        plc.port()
    );
    let plc = &plc;
    signals_reach_the_ingest(
        "s7",
        &device,
        [
            r#"{ address: "DB10.DBX0.0" }"#,
            r#"{ address: "DB10.DBD2" }"#,
            r#"{ address: "DB10.DBW6" }"#,
        ],
        |run, shots, rejects| async move {
            plc.set_value(&tag("DB10.DBX0.0"), S7Value::Bool(run)).await;
            plc.set_value(&tag("DB10.DBD2"), S7Value::DWord(shots as u32))
                .await;
            plc.set_value(&tag("DB10.DBW6"), S7Value::Word(rejects as u16))
                .await;
        },
    )
    .await;
    plc.stop().await;
}

#[tokio::test]
async fn enip_signals_reach_the_ingest() {
    use mt_enip::{CipValue, EnipSimDevice, SimPointDef};
    let point = |name: &str, data_type: &str| SimPointDef {
        key: name.into(),
        name: name.into(),
        data_type: data_type.into(),
        element_count: 1,
        base: 0.0,
        variance: 0.0,
        noise: 0.0,
        period_ms: 5000,
        min: None,
        max: None,
        decimals: None,
        unit: None,
        writable: true,
        is_bool: data_type == "bool",
        source: "static".into(),
    };
    let plc = EnipSimDevice::start(
        0,
        "127.0.0.1".into(),
        vec![
            point("Press1.Running", "bool"),
            point("Press1.Shots", "dint"),
            point("Press1.Rejects", "dint"),
        ],
        vec![],
        vec![],
        |_| {},
        |_, _| {},
        |_| {},
    )
    .await
    .unwrap();
    let device = format!("protocol: enip, host: 127.0.0.1, port: {}", plc.port());
    let plc = &plc;
    signals_reach_the_ingest(
        "enip",
        &device,
        [
            r#"{ address: "Press1.Running", type: bool }"#,
            r#"{ address: "Press1.Shots" }"#,
            r#"{ address: "Press1.Rejects" }"#,
        ],
        |run, shots, rejects| async move {
            plc.set_by_name("Press1.Running", CipValue::Bool(run)).await;
            plc.set_by_name("Press1.Shots", CipValue::Dint(shots)).await;
            plc.set_by_name("Press1.Rejects", CipValue::Dint(rejects))
                .await;
        },
    )
    .await;
    plc.stop();
}

#[tokio::test]
async fn opcua_signals_reach_the_ingest() {
    use mt_opcua::server::{OpcUaServer, ServerNodeDef};
    let node = |name: &str, data_type: &str| ServerNodeDef {
        node_id: format!("ns=2;s={name}"),
        browse_name: name.into(),
        data_type: data_type.into(),
    };
    let port = free_port().await;
    let mut plc = OpcUaServer::new();
    plc.start(
        port,
        vec![
            node("Running", "Boolean"),
            node("Shots", "Int32"),
            node("Rejects", "Int32"),
        ],
    )
    .await
    .unwrap();
    let ns = plc.namespace_index();
    let tags =
        ["Running", "Shots", "Rejects"].map(|n| format!(r#"{{ address: "ns={ns};s={n}" }}"#));
    let server = &plc;
    signals_reach_the_ingest(
        "opcua",
        &format!(r#"protocol: opcua, endpoint_url: "opc.tcp://localhost:{port}""#),
        [&tags[0], &tags[1], &tags[2]],
        |run, shots, rejects| async move {
            server
                .write_node(&format!("ns={ns};s=Running"), run.into(), "Boolean")
                .unwrap();
            server
                .write_node(&format!("ns={ns};s=Shots"), shots.into(), "Int32")
                .unwrap();
            server
                .write_node(&format!("ns={ns};s=Rejects"), rejects.into(), "Int32")
                .unwrap();
        },
    )
    .await;
    plc.stop().unwrap();
}
