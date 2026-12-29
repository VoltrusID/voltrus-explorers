//! The other demo-plant machines the MC, FINS and BACnet endpoints show, read from the plant's Modbus
//! port once a second (FC03 only; nothing is ever written):
//! - the M3 labeller of line 2, a Mitsubishi iQ-R whose D5000..D5014 the plant serves on its Modbus port,
//! - MDP-01, the data hall's energy meters (unit 31, float32 big-endian from register 3000): the chiller
//!   CH-01 and CRAC/AHU feeders, the incomer, rack temperatures and humidity, IT load and PUE.

use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use tokio_modbus::prelude::*;

/// The labeller's registers in the plant (and in the public MC server): D5000.. (15 words).
pub const LABELLER_BASE: u16 = 5000;
pub const LABELLER_WORDS: usize = 15;

/// The labeller's values in D5000.. order: (offset, name, 32-bit, scale to engineering units).
#[allow(dead_code)] // the map the README documents; the test checks it against LABELLER_WORDS
pub const LABELLER: &[(u16, &str, bool, f64)] = &[
    (0, "running", false, 1.0),
    (1, "fault", false, 1.0),
    (2, "stop code", false, 1.0),
    (3, "speed (bottles/min)", false, 1.0),
    (4, "cycle time (ms)", false, 1.0),
    (5, "good count", true, 1.0),
    (7, "reject count", true, 1.0),
    (9, "OEE (%)", false, 0.1),
    (10, "availability (%)", false, 0.1),
    (11, "performance (%)", false, 0.1),
    (12, "quality (%)", false, 0.1),
    (13, "downtime (min)", false, 0.1),
    (14, "label reel remaining (%)", false, 1.0),
];

/// MDP-01 on the plant: unit 31, float32 from register 3000, two registers per tag in this order.
pub const MDP_UNIT: u8 = 31;
pub const MDP_BASE: u16 = 3000;
pub const MDP_TAGS: &[&str] = &[
    "em_in_v1",
    "em_in_v2",
    "em_in_v3",
    "em_in_i1",
    "em_in_i2",
    "em_in_i3",
    "em_in_kw",
    "em_in_kvar",
    "em_in_pf",
    "em_in_hz",
    "em_in_thdv",
    "em_in_thdi",
    "em_in_kwh",
    "em_in_dmd",
    "em_f1_kw",
    "em_f1_kwh",
    "em_f1_pf",
    "em_f1_i",
    "em_f1_thdi",
    "em_f2_kw",
    "em_f2_kwh",
    "em_f2_pf",
    "em_f2_i",
    "em_f2_thdi",
    "em_f3_kw",
    "em_f3_kwh",
    "em_f3_pf",
    "em_f3_i",
    "em_f3_thdi",
    "em_f4_kw",
    "em_f4_kwh",
    "em_f4_pf",
    "em_f4_i",
    "em_f4_thdi",
    "em_f5_kw",
    "em_f5_kwh",
    "em_f5_pf",
    "em_f5_i",
    "em_f5_thdi",
    "em_pdu1_i",
    "em_pdu1_kw",
    "em_pdu1_kwh",
    "em_pdu1_v",
    "em_pdu1_temp",
    "em_pdu1_rh",
    "em_pdu2_i",
    "em_pdu2_kw",
    "em_pdu2_kwh",
    "em_pdu2_v",
    "em_pdu2_temp",
    "em_pdu2_rh",
    "em_it_kw",
    "em_pue",
];

pub struct Snapshot {
    pub labeller: [u16; LABELLER_WORDS],
    pub mdp: Vec<f32>,
    pub labeller_live: bool,
    pub mdp_live: bool,
    /// +1 per second.
    pub heartbeat: u32,
}

impl Snapshot {
    pub fn mdp(&self, key: &str) -> f32 {
        MDP_TAGS
            .iter()
            .position(|k| *k == key)
            .map_or(0.0, |i| self.mdp[i])
    }
}

pub type Shared = Arc<RwLock<Snapshot>>;

pub fn shared() -> Shared {
    Arc::new(RwLock::new(Snapshot {
        labeller: [0; LABELLER_WORDS],
        mdp: vec![0.0; MDP_TAGS.len()],
        labeller_live: false,
        mdp_live: false,
        heartbeat: 0,
    }))
}

/// Float32 values (high word first, as the plant serves them) from register pairs.
pub fn floats(words: &[u16]) -> Vec<f32> {
    words
        .chunks_exact(2)
        .map(|w| {
            let v = f32::from_bits(((w[0] as u32) << 16) | w[1] as u32);
            if v.is_finite() { v } else { 0.0 }
        })
        .collect()
}

pub async fn run_poller(plant: SocketAddr, shared: Shared) {
    let mut ctx: Option<tokio_modbus::client::Context> = None;
    let (mut lab_ok, mut mdp_ok): (Option<Instant>, Option<Instant>) = (None, None);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let timeout = Duration::from_secs(2);
    loop {
        tick.tick().await;
        if ctx.is_none() {
            match tokio::time::timeout(timeout, tcp::connect_slave(plant, Slave(1))).await {
                Ok(Ok(c)) => ctx = Some(c),
                other => tracing::debug!("plant connect (sites): {other:?}"),
            }
        }
        let (mut lab, mut mdp) = (None, None);
        if let Some(c) = ctx.as_mut() {
            c.set_slave(Slave(1));
            match tokio::time::timeout(
                timeout,
                c.read_holding_registers(LABELLER_BASE, LABELLER_WORDS as u16),
            )
            .await
            {
                Ok(Ok(Ok(w))) if w.len() == LABELLER_WORDS => lab = Some(w),
                other => {
                    tracing::debug!("labeller read: {other:?}");
                    ctx = None;
                }
            }
        }
        if let Some(c) = ctx.as_mut() {
            c.set_slave(Slave(MDP_UNIT));
            let n = MDP_TAGS.len() * 2;
            match tokio::time::timeout(timeout, c.read_holding_registers(MDP_BASE, n as u16)).await
            {
                Ok(Ok(Ok(w))) if w.len() == n => mdp = Some(floats(&w)),
                other => {
                    tracing::debug!("MDP-01 read: {other:?}");
                    ctx = None;
                }
            }
        }
        let mut snap = shared.write().unwrap();
        snap.heartbeat = snap.heartbeat.wrapping_add(1);
        if let Some(w) = lab {
            snap.labeller.copy_from_slice(&w);
            lab_ok = Some(Instant::now());
        }
        if let Some(v) = mdp {
            snap.mdp = v;
            mdp_ok = Some(Instant::now());
        }
        let fresh = |at: Option<Instant>| at.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
        let (l, m) = (fresh(lab_ok), fresh(mdp_ok));
        if l != snap.labeller_live || m != snap.mdp_live {
            tracing::info!(
                "labeller {}, MDP-01 {}",
                if l { "read" } else { "unreachable" },
                if m { "read" } else { "unreachable" }
            );
        }
        snap.labeller_live = l;
        snap.mdp_live = m;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_fit() {
        let last = LABELLER.last().unwrap();
        assert_eq!(last.0 as usize + 1, LABELLER_WORDS);
        assert_eq!(MDP_TAGS.len(), 53, "MDP-01 has 53 tags in the plant");
        assert!(MDP_TAGS.len() * 2 <= 125, "one FC03 read");
        let f = floats(&[0x41C8, 0x0000, 0x7FC0, 0x0000]);
        assert_eq!(f, vec![25.0, 0.0], "NaN becomes 0");
    }
}
