//! Public DNP3 outstation: substation SS-01 ([`crate::utility`]) on the Explorers' own outstation
//! (`mt-dnp3`), run on loopback behind the admission proxy. Outstation address 10; any master
//! address is answered.
//!
//! Points: binary inputs 0-6 the breakers, 7-13 the indications; analog inputs 0-14; counters
//! 0-3 (all read-only: they follow the plant). Controls (CROB g12, analog output blocks g41) are
//! accepted and act on a sandbox of output status points only (g10 0-7, g40 0-1), which resets
//! every sandbox period; nothing a master sends reaches the inputs or the plant.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use mt_dnp3::{OutstationConfig, OutstationState};

use crate::utility::{self, ANALOGS, NA, NB, NC, NS};

pub const OUTSTATION: u16 = 10;
pub const BINARY_OUTPUTS: usize = 8;
pub const ANALOG_OUTPUTS: usize = 2;

pub type State = Arc<Mutex<OutstationState>>;

pub async fn start(internal: SocketAddr) -> Result<State> {
    let config = OutstationConfig {
        port: internal.port(),
        bind_addr: internal.ip().to_string(),
        master_address: 1,
        outstation_address: OUTSTATION,
        analog_count: NA as u16,
        binary_count: (NB + NS) as u16,
        counter_count: NC as u16,
    };
    let (state, mut log, shutdown) = mt_dnp3::start_outstation_server(config)
        .await
        .with_context(|| format!("DNP3 outstation on {internal}"))?;
    // Keep the server running for good (dropping the sender would not stop it, but keep it
    // anyway), and drain its log: it is an unbounded channel.
    std::mem::forget(shutdown);
    tokio::spawn(async move { while log.recv().await.is_some() {} });
    {
        let mut st = state.lock().unwrap();
        st.configure_outputs(BINARY_OUTPUTS, ANALOG_OUTPUTS);
        // Events from many visitors share one buffer; keep it modest.
        st.event_capacity = 400;
    }
    Ok(state)
}

/// Copy the substation into the outstation. Analog values move only past their deadband, so an
/// analog event means a real change (as a field RTU reports it).
pub fn update(state: &State, model: &utility::Shared) {
    let snap = model.read().unwrap().snap.clone();
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    for (i, v) in snap.breakers.iter().chain(snap.singles.iter()).enumerate() {
        st.binary_values[i] = *v;
    }
    for (i, v) in snap.analogs.iter().enumerate() {
        if (st.analog_values[i] - v).abs() >= ANALOGS[i].2 {
            st.analog_values[i] = *v;
        }
    }
    for (i, v) in snap.counters.iter().enumerate() {
        st.counter_values[i] = *v;
    }
    st.detect_events();
    // The uptime counter changes every second: serve it on reads, drop its events.
    let uptime = (NC - 1) as u16;
    st.events.retain(|e| !(e.group == 20 && e.index == uptime));
}

/// Sandbox reset: output status back to off / 0.
pub fn reset_outputs(state: &State) {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    for i in 0..BINARY_OUTPUTS {
        st.set_binary_output(i, false);
    }
    for i in 0..ANALOG_OUTPUTS {
        st.set_analog_output(i, 0.0);
    }
}
