//! The demo plant: the water treatment plant simulator behind demo.voltrus.id, read over Modbus
//! TCP once a second. The public servers only ever READ it; nothing a visitor writes reaches it.
//! When it cannot be read, a built-in simulation keeps the values moving (and `live` says so).

use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio_modbus::prelude::*;

/// One plant tag. Its public addresses follow its position in [`TAGS`]: Modbus float32 at
/// `2 * index`, OPC UA `ns=<demo>;s=WTP.<key>`, MQTT `voltrus/demo/wtp/<key>`.
pub struct Tag {
    pub key: &'static str,
    pub name: &'static str,
    pub area: &'static str,
    pub unit: &'static str,
    pub lo: f64,
    pub hi: f64,
    pub digital: bool,
}

const fn a(
    key: &'static str,
    name: &'static str,
    area: &'static str,
    unit: &'static str,
    lo: f64,
    hi: f64,
) -> Tag {
    Tag {
        key,
        name,
        area,
        unit,
        lo,
        hi,
        digital: false,
    }
}

const fn d(key: &'static str, name: &'static str, area: &'static str) -> Tag {
    Tag {
        key,
        name,
        area,
        unit: "",
        lo: 0.0,
        hi: 1.0,
        digital: true,
    }
}

pub const AREAS: &[&str] = &[
    "Intake",
    "Clarification",
    "Filtration",
    "Disinfection",
    "Distribution",
    "Electrical",
];

/// In the plant's register order (float32 big-endian, two words each, from address 0).
pub const TAGS: &[Tag] = &[
    a(
        "intake_flow",
        "Raw Water Intake Flow FT-101",
        "Intake",
        "m³/h",
        0.0,
        3000.0,
    ),
    a(
        "raw_tank_level",
        "Raw Water Tank T-101 Level",
        "Intake",
        "%",
        0.0,
        100.0,
    ),
    d("p101a_run", "Intake Pump P-101A Running", "Intake"),
    d("p101b_run", "Intake Pump P-101B Running", "Intake"),
    d("p101b_fault", "Intake Pump P-101B Trip", "Intake"),
    d("xv101_open", "Intake Valve XV-101 Open", "Intake"),
    a(
        "raw_turbidity",
        "Raw Water Turbidity AT-102",
        "Intake",
        "NTU",
        0.0,
        40.0,
    ),
    a("raw_ph", "Raw Water pH AT-101", "Intake", "pH", 6.0, 9.0),
    a(
        "coag_dose",
        "Coagulant Dose",
        "Clarification",
        "mg/L",
        0.0,
        60.0,
    ),
    d(
        "coag_pump_run",
        "Coagulant Dosing Pump P-201 Running",
        "Clarification",
    ),
    a(
        "coag_tank_level",
        "Coagulant Tank T-201 Level",
        "Clarification",
        "%",
        0.0,
        100.0,
    ),
    d(
        "flash_mixer_run",
        "Flash Mixer M-202 Running",
        "Clarification",
    ),
    a(
        "floc_speed",
        "Flocculator Speed",
        "Clarification",
        "rpm",
        0.0,
        10.0,
    ),
    a(
        "clarifier_turbidity",
        "Settled Water Turbidity AT-203",
        "Clarification",
        "NTU",
        0.0,
        10.0,
    ),
    d(
        "sludge_pump_run",
        "Sludge Pump P-204 Running",
        "Clarification",
    ),
    a(
        "filter1_headloss",
        "Filter F-301 Headloss",
        "Filtration",
        "m",
        0.0,
        3.0,
    ),
    a(
        "filter2_headloss",
        "Filter F-302 Headloss",
        "Filtration",
        "m",
        0.0,
        3.0,
    ),
    a(
        "filter3_headloss",
        "Filter F-303 Headloss",
        "Filtration",
        "m",
        0.0,
        3.0,
    ),
    a(
        "filter1_turbidity",
        "Filter F-301 Effluent Turbidity",
        "Filtration",
        "NTU",
        0.0,
        1.0,
    ),
    a(
        "filter2_turbidity",
        "Filter F-302 Effluent Turbidity",
        "Filtration",
        "NTU",
        0.0,
        1.0,
    ),
    a(
        "filter3_turbidity",
        "Filter F-303 Effluent Turbidity",
        "Filtration",
        "NTU",
        0.0,
        1.0,
    ),
    d("filter1_backwash", "Filter F-301 Backwash", "Filtration"),
    d("filter2_backwash", "Filter F-302 Backwash", "Filtration"),
    d("filter3_backwash", "Filter F-303 Backwash", "Filtration"),
    d(
        "backwash_pump_run",
        "Backwash Pump P-310 Running",
        "Filtration",
    ),
    d(
        "air_blower_run",
        "Air Scour Blower B-311 Running",
        "Filtration",
    ),
    a(
        "filtered_flow",
        "Filtered Water Flow FT-320",
        "Filtration",
        "m³/h",
        0.0,
        3000.0,
    ),
    a(
        "fcv201_pos",
        "Filter Effluent Valve FCV-320 Position",
        "Filtration",
        "%",
        0.0,
        100.0,
    ),
    a(
        "cl2_dose",
        "Chlorine Dose",
        "Disinfection",
        "mg/L",
        0.0,
        5.0,
    ),
    d(
        "cl2_pump_run",
        "Hypochlorite Dosing Pump P-401 Running",
        "Disinfection",
    ),
    a(
        "clearwell_level",
        "Clearwell T-401 Level",
        "Disinfection",
        "%",
        0.0,
        100.0,
    ),
    a(
        "chlorine_residual",
        "Free Chlorine Residual AT-402",
        "Disinfection",
        "mg/L",
        0.0,
        4.0,
    ),
    a(
        "treated_ph",
        "Treated Water pH AT-403",
        "Disinfection",
        "pH",
        6.0,
        9.0,
    ),
    a(
        "treated_turbidity",
        "Treated Water Turbidity AT-404",
        "Disinfection",
        "NTU",
        0.0,
        1.0,
    ),
    d("p301a_run", "High-Lift Pump P-501A Running", "Distribution"),
    d("p301b_run", "High-Lift Pump P-501B Running", "Distribution"),
    d("p301c_run", "High-Lift Pump P-501C Running", "Distribution"),
    a(
        "p301a_speed",
        "P-501A VFD Speed",
        "Distribution",
        "Hz",
        0.0,
        50.0,
    ),
    a(
        "distribution_pressure",
        "Distribution Pressure PT-501",
        "Distribution",
        "bar",
        0.0,
        8.0,
    ),
    a(
        "output_flow",
        "Treated Water Output FT-501",
        "Distribution",
        "m³/h",
        0.0,
        3000.0,
    ),
    a(
        "power_kw",
        "Plant Power Demand",
        "Electrical",
        "kW",
        0.0,
        800.0,
    ),
    a(
        "energy_kwh",
        "Energy Import",
        "Electrical",
        "kWh",
        0.0,
        10_000_000.0,
    ),
    a(
        "bus_voltage",
        "MCC Bus Voltage",
        "Electrical",
        "V",
        360.0,
        440.0,
    ),
    a("power_factor", "Power Factor", "Electrical", "", 0.7, 1.0),
    a(
        "flash_mix_level",
        "Flash Mix Tank T-202 Level",
        "Clarification",
        "%",
        0.0,
        100.0,
    ),
    d(
        "clarifier_rake_run",
        "Clarifier Rake Drive Running",
        "Clarification",
    ),
    a(
        "cl2_dose_sp",
        "Chlorine Dose Setpoint",
        "Disinfection",
        "mg/L",
        0.0,
        5.0,
    ),
];

pub const N: usize = TAGS.len();

pub fn index_of(key: &str) -> Option<usize> {
    TAGS.iter().position(|t| t.key == key)
}

/// The latest plant values and where they came from.
pub struct Snapshot {
    pub values: [f32; N],
    /// True when the values were read from the demo plant within the last few seconds.
    pub live: bool,
    /// Counts seconds since the server started (wraps).
    pub heartbeat: u32,
}

pub type Shared = Arc<RwLock<Snapshot>>;

pub fn shared() -> Shared {
    let mut values = [0f32; N];
    simulate(&mut values, 0.0);
    Arc::new(RwLock::new(Snapshot {
        values,
        live: false,
        heartbeat: 0,
    }))
}

pub fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Seconds until the next sandbox reset (sandboxes reset on wall-clock multiples of `period`).
pub fn reset_in(period: u64) -> u64 {
    let now = unix_secs();
    period - now % period
}

/// Read the plant every second; fall back to [`simulate`] while it cannot be read.
pub async fn run_poller(plant: SocketAddr, shared: Shared) {
    let start = Instant::now();
    let mut ctx: Option<tokio_modbus::client::Context> = None;
    let mut last_ok: Option<Instant> = None;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        if ctx.is_none() {
            match tokio::time::timeout(Duration::from_secs(2), tcp::connect_slave(plant, Slave(1)))
                .await
            {
                Ok(Ok(c)) => ctx = Some(c),
                Ok(Err(e)) => tracing::debug!("plant connect: {e}"),
                Err(_) => tracing::debug!("plant connect timed out"),
            }
        }
        let mut read: Option<Vec<u16>> = None;
        if let Some(c) = ctx.as_mut() {
            match tokio::time::timeout(
                Duration::from_secs(2),
                c.read_holding_registers(0, (N * 2) as u16),
            )
            .await
            {
                Ok(Ok(Ok(words))) if words.len() == N * 2 => read = Some(words),
                other => {
                    tracing::debug!("plant read failed: {other:?}");
                    ctx = None;
                }
            }
        }
        let t = start.elapsed().as_secs_f64();
        let mut snap = shared.write().unwrap();
        snap.heartbeat = snap.heartbeat.wrapping_add(1);
        if let Some(words) = read {
            for (i, value) in snap.values.iter_mut().enumerate() {
                let bits = ((words[2 * i] as u32) << 16) | words[2 * i + 1] as u32;
                let v = f32::from_bits(bits);
                *value = if v.is_finite() { v } else { 0.0 };
            }
            if !snap.live {
                tracing::info!("reading the demo plant at {plant}");
            }
            snap.live = true;
            last_ok = Some(Instant::now());
        } else if last_ok.is_none_or(|at| at.elapsed() > Duration::from_secs(5)) {
            if snap.live {
                tracing::warn!("demo plant unreachable: built-in simulation until it is back");
            }
            snap.live = false;
            simulate(&mut snap.values, t);
        }
    }
}

/// Values that move like a plant (slow waves within each tag's range), for when the demo plant
/// cannot be read.
pub fn simulate(values: &mut [f32; N], t: f64) {
    for (i, tag) in TAGS.iter().enumerate() {
        let phase = i as f64 * 0.7;
        values[i] = if tag.digital {
            // Most equipment runs; P-101B trips for 110 s every 300 s, like the real model.
            match tag.key {
                "p101b_fault" => (t % 300.0 > 190.0) as u8 as f32,
                "p101b_run" | "filter1_backwash" | "filter2_backwash" | "filter3_backwash"
                | "backwash_pump_run" | "air_blower_run" | "p301c_run" => 0.0,
                _ => 1.0,
            }
        } else if tag.key == "energy_kwh" {
            (1_250_000.0 + t * 620.0 / 3600.0) as f32
        } else {
            let span = tag.hi - tag.lo;
            let mid = tag.lo + span * 0.6;
            (mid + span * 0.15 * (t / 90.0 + phase).sin() + span * 0.02 * (t / 7.0 + phase).sin())
                as f32
        };
    }
}
