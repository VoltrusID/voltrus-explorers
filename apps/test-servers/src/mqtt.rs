//! Publishes the plant to the public MQTT broker (a separate mosquitto instance; this feeder is
//! its only user allowed to write under `voltrus/demo/`). QoS 0, not retained:
//! - `voltrus/demo/wtp/<tag>`   the value as text (`12.5`, `1`/`0` for on/off tags)
//! - `voltrus/demo/wtp/state`   all tags as one JSON object, with `ts` (Unix ms) and `live`
//! - `voltrus/demo/status`      `{"heartbeat":…, "live":…, "sandbox_reset_in":…}`
//! - `voltrus/demo/wtp/events`  a JSON event when intake pump P-101B trips or clears

use std::time::Duration;

use rumqttc::{AsyncClient, MqttOptions, QoS};

use crate::plant::{self, Shared, TAGS};

pub struct Config {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
}

pub struct Feeder {
    client: AsyncClient,
}

pub fn start(cfg: &Config) -> Feeder {
    // A client id nobody can guess: a visitor reusing it would otherwise take the session over.
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let id = format!(
        "voltrus-demo-feeder-{:x}",
        nonce ^ (std::process::id() as u128) << 64
    );
    let mut options = MqttOptions::new(id, cfg.host.clone(), cfg.port);
    options.set_keep_alive(Duration::from_secs(30));
    options.set_credentials(cfg.user.clone(), cfg.password.clone());
    options.set_clean_session(true);
    let (client, mut eventloop) = AsyncClient::new(options, 200);
    tokio::spawn(async move {
        let mut connected = false;
        loop {
            match eventloop.poll().await {
                Ok(rumqttc::Event::Incoming(rumqttc::Packet::ConnAck(_))) => {
                    connected = true;
                    tracing::info!("MQTT feeder connected");
                }
                Ok(_) => {}
                Err(e) => {
                    if connected {
                        tracing::warn!("MQTT feeder: {e}");
                    } else {
                        tracing::debug!("MQTT feeder: {e}");
                    }
                    connected = false;
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            }
        }
    });
    Feeder { client }
}

impl Feeder {
    fn send(&self, topic: String, payload: Vec<u8>) {
        // try_publish: a slow or absent broker never blocks the other servers.
        let _ = self
            .client
            .try_publish(topic, QoS::AtMostOnce, false, payload);
    }

    pub fn publish(&self, plant: &Shared, reset_period: u64) {
        let (values, live, heartbeat) = {
            let s = plant.read().unwrap();
            (s.values, s.live, s.heartbeat)
        };
        let mut state = serde_json::Map::new();
        state.insert("ts".into(), serde_json::json!(plant::unix_secs() * 1000));
        state.insert("live".into(), serde_json::json!(live));
        for (tag, v) in TAGS.iter().zip(values) {
            let text = if tag.digital {
                format!("{}", (v >= 0.5) as u8)
            } else {
                format!("{}", round(v))
            };
            self.send(format!("voltrus/demo/wtp/{}", tag.key), text.into_bytes());
            let json = if tag.digital {
                serde_json::json!(v >= 0.5)
            } else {
                serde_json::json!(round(v))
            };
            state.insert(tag.key.into(), json);
        }
        self.send(
            "voltrus/demo/wtp/state".into(),
            serde_json::Value::Object(state).to_string().into_bytes(),
        );
        let status = serde_json::json!({
            "heartbeat": heartbeat,
            "live": live,
            "sandbox_reset_in": plant::reset_in(reset_period),
        });
        self.send(
            "voltrus/demo/status".into(),
            status.to_string().into_bytes(),
        );
    }

    pub fn event(&self, source: &str, message: &str, severity: u16, active: bool) {
        let event = serde_json::json!({
            "ts": plant::unix_secs() * 1000,
            "source": source,
            "message": message,
            "severity": severity,
            "active": active,
        });
        self.send(
            "voltrus/demo/wtp/events".into(),
            event.to_string().into_bytes(),
        );
    }
}

/// Four significant decimals are plenty and keep payloads short.
fn round(v: f32) -> f64 {
    (v as f64 * 10_000.0).round() / 10_000.0
}
