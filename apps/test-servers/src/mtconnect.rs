//! Public MTConnect agent: a 3-axis vertical machining centre (`VMC`) from the Explorers' own agent
//! simulator (`mt-mtconnect`), run on loopback behind the admission proxy. GET only: `/probe`,
//! `/current`, `/sample` (also streaming with `?interval=`), `/assets`. Nothing a client sends
//! changes the machine: the simulator's HTTP interface has no write path, and its SHDR adapter
//! port is not opened.
//!
//! The machine runs a program (O1001) in cycles: 3 s idle (READY), then a 24 s cycle (ACTIVE)
//! with the spindle at ~8000 rpm, axis moves and feed; PART_COUNT goes up at the end of each cycle.

use std::net::SocketAddr;

use anyhow::{Result, anyhow};
use mt_mtconnect::{AgentSimulator, DeviceTemplate, SimConfig};

pub async fn start(internal: SocketAddr) -> Result<AgentSimulator> {
    let config = SimConfig {
        bind_addr: internal.ip().to_string(),
        http_port: internal.port(),
        shdr_port: None,
        template: DeviceTemplate::Vmc3Axis,
        // Observations kept for /sample (bufferSize): a few minutes at this machine's rate.
        buffer_size: 4096,
        tick_ms: 500,
        ..SimConfig::default()
    };
    AgentSimulator::start(config)
        .await
        .map_err(|e| anyhow!("MTConnect agent on {internal}: {e}"))
}
