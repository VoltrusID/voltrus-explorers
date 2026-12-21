//! `MQTT Explorer --smoke [file]`: the app's own headless self-test (run by `mt_store::smoke`, see there).
//!
//! Starts the embedded broker on a free loopback port, connects a client, subscribes, publishes a message and waits
//! for it to come back through the broker.

use mt_mqtt::{MqttBrokerConfig, MqttBrokerState, MqttClientConfig, MqttClientEvent, MqttMessage, MqttPubClient, MqttQos, start_broker};

pub async fn selftest() -> Result<String, String> {
    let port = {
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| format!("loopback: {e}"))?;
        probe.local_addr().map_err(|e| e.to_string())?.port()
    };
    let broker = MqttBrokerState::new();
    let config = MqttBrokerConfig { enabled: true, port, max_connections: 4, ..Default::default() };
    tokio::time::timeout(std::time::Duration::from_secs(10), start_broker(broker.clone(), config, None))
        .await
        .map_err(|_| "broker start timed out".to_string())?
        .map_err(|e| format!("broker start: {e}"))?;

    let mut client = MqttPubClient::connect(MqttClientConfig {
        host: "127.0.0.1".into(),
        port,
        client_id: format!("smoke-{}", std::process::id()),
        ..Default::default()
    })
    .await
    .map_err(|e| format!("client connect: {e}"))?;
    let sub = client.subscribe_confirm("smoke/#", MqttQos::AtLeastOnce).await;
    if let Some(e) = sub.error {
        return Err(format!("subscribe: {e}"));
    }
    let payload = b"voltrus smoke".to_vec();
    client
        .publish(&MqttMessage { topic: "smoke/ping".into(), payload: payload.clone(), qos: MqttQos::AtLeastOnce, retained: false })
        .await
        .map_err(|e| format!("publish: {e}"))?;

    let received = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            match client.next_event().await {
                Some(MqttClientEvent::Message(m)) if m.topic == "smoke/ping" => return Ok(m.payload),
                Some(_) => continue,
                None => return Err("client stopped before the message came back".to_string()),
            }
        }
    })
    .await
    .map_err(|_| "the published message did not come back within 10 s".to_string())??;
    let _ = client.disconnect().await;
    let _ = mt_mqtt::stop_broker(broker).await;
    if received != payload {
        return Err("the message came back changed".into());
    }
    Ok(format!("embedded broker on 127.0.0.1:{port}, client subscribed, published and received smoke/ping"))
}
