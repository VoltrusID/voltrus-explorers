//! Sparkplug B edge node on the public MQTT broker (the same mosquitto as the plain MQTT feed;
//! it connects on the loopback feeder listener with the feeder user).
//!
//! Group `VoltrusDemo`, edge node `WTP-Gateway`. One device per plant area (Intake,
//! Clarification, Filtration, Disinfection, Distribution, Electrical) with that area's tags,
//! a `Status` device (heartbeat, plant live, seconds to the sandbox reset) and a `Sandbox` device
//! whose metrics anyone may write with DCMD (reset every sandbox period).
//!
//! NBIRTH/DBIRTH at connect, DDATA every 2 s with the metrics that changed (aliases after the
//! birth), NDEATH as the MQTT Will (bdSeq kept in a file). An NCMD `Node Control/Rebirth` = true
//! publishes the births again, at most once every 5 s. DCMD to the plant devices is ignored:
//! the plant is read-only. Commands are handled at most 5 per second in total.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use mt_sparkplug::{
    BrokerConfig, EdgeLink, EdgeNode, EdgeNodeConfig, LinkEvent, Outgoing, SpValue,
};

use crate::plant::{self, AREAS, TAGS};

pub const GROUP: &str = "VoltrusDemo";
pub const EDGE_NODE: &str = "WTP-Gateway";

pub struct Config {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub bd_seq_path: PathBuf,
    pub reset_period: u64,
    pub version: &'static str,
}

/// The writable sandbox device.
#[derive(Debug, Clone, PartialEq)]
struct Sandbox {
    setpoint: f64,
    enabled: bool,
    counter: i32,
    text: String,
}

impl Default for Sandbox {
    fn default() -> Self {
        Self {
            setpoint: 0.0,
            enabled: false,
            counter: 0,
            text: String::new(),
        }
    }
}

impl Sandbox {
    fn metrics(&self) -> Vec<(String, Option<SpValue>)> {
        vec![
            ("Setpoint".into(), Some(SpValue::Double(self.setpoint))),
            ("Enabled".into(), Some(SpValue::Boolean(self.enabled))),
            ("Counter".into(), Some(SpValue::Int32(self.counter))),
            ("Text".into(), Some(SpValue::String(self.text.clone()))),
        ]
    }

    /// Apply one DCMD write; false when the metric or the value type does not fit.
    fn write(&mut self, metric: &str, value: &SpValue) -> bool {
        match (metric, value) {
            ("Setpoint", v) => match v.as_f64() {
                Some(x) if x.is_finite() => self.setpoint = x,
                _ => return false,
            },
            ("Enabled", SpValue::Boolean(b)) => self.enabled = *b,
            ("Counter", v) => match v.as_f64() {
                Some(x) if x.is_finite() => {
                    self.counter = x.clamp(i32::MIN as f64, i32::MAX as f64) as i32
                }
                _ => return false,
            },
            ("Text", SpValue::String(s)) => self.text = s.chars().take(256).collect(),
            _ => return false,
        }
        true
    }
}

fn area_metrics(snap: &plant::Snapshot, area: &str) -> Vec<(String, Option<SpValue>)> {
    TAGS.iter()
        .enumerate()
        .filter(|(_, t)| t.area == area)
        .map(|(i, t)| {
            let v = snap.values[i];
            let value = if t.digital {
                SpValue::Boolean(v >= 0.5)
            } else {
                SpValue::Double((f64::from(v) * 1000.0).round() / 1000.0)
            };
            (t.key.to_owned(), Some(value))
        })
        .collect()
}

fn status_metrics(snap: &plant::Snapshot, reset_period: u64) -> Vec<(String, Option<SpValue>)> {
    vec![
        ("Heartbeat".into(), Some(SpValue::UInt32(snap.heartbeat))),
        ("PlantLive".into(), Some(SpValue::Boolean(snap.live))),
        (
            "SandboxResetIn".into(),
            Some(SpValue::UInt32(plant::reset_in(reset_period) as u32)),
        ),
    ]
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Feed every device; returns what to publish (nothing while no session is open).
fn feed(
    node: &mut EdgeNode,
    plant: &plant::Shared,
    sandbox: &Sandbox,
    reset_period: u64,
) -> Vec<Outgoing> {
    let now = now_ms();
    let snap = plant.read().unwrap();
    let mut out = Vec::new();
    for area in AREAS {
        out.extend(node.update_device(area, 0.0, area_metrics(&snap, area), now));
    }
    out.extend(node.update_device("Status", 0.0, status_metrics(&snap, reset_period), now));
    drop(snap);
    out.extend(node.update_device("Sandbox", 0.0, sandbox.metrics(), now));
    out
}

pub fn start(cfg: Config, plant: plant::Shared) {
    tokio::spawn(run(cfg, plant));
}

async fn run(cfg: Config, plant: plant::Shared) {
    let mut node = EdgeNode::new(EdgeNodeConfig {
        group_id: GROUP.into(),
        edge_node_id: EDGE_NODE.into(),
        bd_seq_path: cfg.bd_seq_path.clone(),
        node_metrics: vec![
            (
                "Properties/Hardware Make".into(),
                SpValue::String("Voltrus".into()),
            ),
            (
                "Properties/Software Version".into(),
                SpValue::String(format!("voltrus-test-servers {}", cfg.version)),
            ),
            (
                "Properties/Description".into(),
                SpValue::String(
                    "Voltrus demo water treatment plant, read-only (voltrus.id/test-servers). \
                     DCMD writes only to device Sandbox."
                        .into(),
                ),
            ),
        ],
        max_interval_ms: 0,
    });
    let mut sandbox = Sandbox::default();
    let mut reset_slot = plant::unix_secs() / cfg.reset_period;
    // Prime the devices so the first births carry values.
    let _ = feed(&mut node, &plant, &sandbox, cfg.reset_period);

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let broker = BrokerConfig {
        host: cfg.host.clone(),
        port: cfg.port,
        // A client id nobody can guess, so a visitor cannot take the session over.
        client_id: format!(
            "voltrus-demo-sparkplug-{:x}",
            nonce ^ (u128::from(std::process::id()) << 64)
        ),
        username: Some(cfg.user.clone()),
        password: Some(cfg.password.clone()),
        tls: false,
        ca_pem: None,
        keep_alive_secs: 30,
    };

    let mut logged_down = false;
    loop {
        let will = match node.prepare_session(now_ms()) {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!("Sparkplug: bdSeq file: {e}");
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
        };
        let mut link = match EdgeLink::connect(&broker, will, &node.command_filters(), None).await {
            Ok(l) => l,
            Err(e) => {
                if !logged_down {
                    tracing::warn!("Sparkplug: {e}");
                    logged_down = true;
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        logged_down = false;
        tracing::info!(
            "Sparkplug edge node spBv1.0/{GROUP}/{EDGE_NODE} online (bdSeq {})",
            node.bd_seq()
        );
        let mut ok = publish_all(&link, node.begin_session(now_ms())).await;

        let mut tick = tokio::time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_rebirth = Instant::now();
        // Command budget: 5 per second, bursts of 10.
        let (mut tokens, mut refilled) = (10.0f64, Instant::now());
        while ok {
            tokio::select! {
                _ = tick.tick() => {
                    let slot = plant::unix_secs() / cfg.reset_period;
                    if slot != reset_slot {
                        reset_slot = slot;
                        sandbox = Sandbox::default();
                    }
                    let out = feed(&mut node, &plant, &sandbox, cfg.reset_period);
                    ok = publish_all(&link, out).await;
                }
                event = link.events.recv() => match event {
                    Some(LinkEvent::Command { topic, payload }) => {
                        let now = Instant::now();
                        tokens = (tokens + now.duration_since(refilled).as_secs_f64() * 5.0).min(10.0);
                        refilled = now;
                        if tokens < 1.0 {
                            continue;
                        }
                        tokens -= 1.0;
                        // Rebirth at most once every 5 s: an NCMD sooner is dropped before it
                        // resets anything.
                        if topic == node.topic("NCMD", None)
                            && last_rebirth.elapsed() < Duration::from_secs(5)
                        {
                            continue;
                        }
                        let outcome = node.handle_command(&topic, &payload, now_ms());
                        if !outcome.publish.is_empty() {
                            last_rebirth = Instant::now();
                            tracing::debug!("Sparkplug: rebirth requested");
                            ok = publish_all(&link, outcome.publish).await;
                        }
                        let mut changed = false;
                        for w in &outcome.writes {
                            if w.device_id == "Sandbox" {
                                changed |= sandbox.write(&w.metric, &w.value);
                            }
                        }
                        if changed {
                            let out = node.update_device("Sandbox", 0.0, sandbox.metrics(), now_ms());
                            ok = ok && publish_all(&link, out).await;
                        }
                    }
                    Some(LinkEvent::HostState { .. }) => {}
                    Some(LinkEvent::Lost(reason)) => {
                        tracing::warn!("Sparkplug: connection lost: {reason}");
                        ok = false;
                    }
                    None => ok = false,
                },
            }
        }
        node.close_session();
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

async fn publish_all(link: &EdgeLink, out: Vec<Outgoing>) -> bool {
    for m in &out {
        if let Err(e) = link.publish(m).await {
            tracing::warn!("Sparkplug: {e}");
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_takes_only_its_own_types() {
        let mut s = Sandbox::default();
        assert!(s.write("Setpoint", &SpValue::Float(12.5)));
        assert!(s.write("Enabled", &SpValue::Boolean(true)));
        assert!(!s.write("Enabled", &SpValue::Int32(1)));
        assert!(!s.write("Setpoint", &SpValue::String("x".into())));
        assert!(!s.write("intake_flow", &SpValue::Double(1.0)));
        assert!(s.write("Text", &SpValue::String("é".repeat(400))));
        assert_eq!(s.text.chars().count(), 256);
        assert_eq!(s.setpoint, 12.5);
    }

    #[test]
    fn every_area_has_metrics() {
        let plant = plant::shared();
        let snap = plant.read().unwrap();
        let total: usize = AREAS.iter().map(|a| area_metrics(&snap, a).len()).sum();
        assert_eq!(total, TAGS.len());
    }
}
