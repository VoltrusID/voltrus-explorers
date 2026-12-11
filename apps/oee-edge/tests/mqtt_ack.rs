//! MQTT delivery counts only what the broker acknowledged: with the broker down a batch fails (and stays in
//! the outbox), and once a broker is up the same batch goes through and arrives.

use oee_edge::config::Output;
use oee_edge::machine::Event;
use oee_edge::sink::{SendError, Sink};
use std::sync::{Arc, Mutex};
use std::time::Duration;

async fn free_port() -> u16 {
    tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn events() -> Vec<Event> {
    (1..=5)
        .map(|n| Event {
            shots_total: Some(n),
            ..Event::new("P1", n, format!("edge-P1-test-{n}"))
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_counts_as_delivered_only_after_the_broker_acknowledged_it() {
    let port = free_port().await;
    let mut sink = Sink::new(&Output::Mqtt {
        url: format!("mqtt://127.0.0.1:{port}"),
        username: None,
        password: None,
        topic_prefix: "voltrus/oee".into(),
    })
    .unwrap();
    sink.set_mqtt_ack_timeout(Duration::from_secs(2));
    let batch = events();

    // No broker: published into the client's queue, but never acknowledged.
    match sink.send(&batch).await {
        Err(SendError::Retry(m)) => assert!(m.contains("confirmed 0 of 5"), "{m}"),
        other => panic!("expected a retry, got {:?}", other.err()),
    }

    // A broker comes up; the retry of the same batch is acknowledged and every message arrives.
    let seen: Arc<Mutex<Vec<(String, Event)>>> = Arc::default();
    let rec = seen.clone();
    // rumqttd joins its server threads forever: the broker gets its own thread and runtime, never joined.
    let (ready_tx, ready) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let r = rt.block_on(mt_mqtt::start_broker(
            mt_mqtt::MqttBrokerState::new(),
            mt_mqtt::MqttBrokerConfig {
                enabled: true,
                port,
                ..Default::default()
            },
            Some(Arc::new(move |topic, payload, _, _| {
                rec.lock()
                    .unwrap()
                    .push((topic, serde_json::from_slice(&payload).unwrap()));
            })),
        ));
        let _ = ready_tx.send(r);
        std::thread::sleep(Duration::from_secs(120));
    });
    ready
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    sink.set_mqtt_ack_timeout(Duration::from_secs(10));
    let mut sent = false;
    for _ in 0..5 {
        if sink.send(&batch).await.is_ok() {
            sent = true;
            break;
        }
    }
    assert!(sent, "delivered once the broker is up");
    // The broker acknowledges before its message hook runs: give the hook a moment.
    let arrived = |got: &[(String, Event)]| batch.iter().all(|e| got.iter().any(|(_, g)| g == e));
    for _ in 0..50 {
        if arrived(&seen.lock().unwrap()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let got = seen.lock().unwrap().clone();
    assert!(got.iter().all(|(t, _)| t == "voltrus/oee/P1/event"));
    // Each event arrived (a repeat would carry the same uid, which OEE Line ignores).
    for e in &batch {
        assert!(got.iter().any(|(_, g)| g == e), "{} arrived", e.uid);
    }
}
