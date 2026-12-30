//! Public IEC 60870-5-104 controlled station: substation SS-01 ([`crate::utility`]) on the
//! Explorers' own station (`mt-iec104`), run on loopback behind the admission proxy.
//! Common address 1; IOA 3 octets, COT 2 octets (the 104 standard sizes).
//!
//! | IOA | Type | Content |
//! |---|---|---|
//! | 1001-1007 | M_DP (double point; spontaneous M_DP_TB_1) | breakers, closed = ON |
//! | 1101-1107 | M_SP (single point; M_SP_TB_1) | indications |
//! | 2001-2015 | M_ME_NC (short float; M_ME_TF_1) | measurements, with deadbands |
//! | 3001-3004 | M_IT (integrated totals, counter interrogation) | counters |
//! | 1901 / 2901 | M_DP / M_ME_NC | sandbox breaker CB-99 and set point feedback |
//!
//! Commands: C_DC_NA_1 to the real breakers (5001-5007) answer a negative confirmation (the
//! station refuses remote control of plant breakers). The sandbox breaker CB-99 (C_DC_NA_1 5901,
//! select before operate) and the sandbox set point (C_SE_NC_1 6901) are accepted, travel and
//! terminate like real equipment, and reset every sandbox period. Clock synchronisation is
//! confirmed but never moves the station clock.

use std::net::SocketAddr;
use std::sync::Mutex;

use anyhow::{Context, Result};
use mt_iec104::{
    ControlPoint, Dpi, Outstation, OutstationConfig, OutstationHandle, Point, PointValue, TypeId,
};

use crate::utility::{self, ANALOGS, BREAKERS, COUNTERS, NA, SINGLES};

pub const CA: u16 = 1;
pub const BREAKER_IOA: u32 = 1001;
pub const SINGLE_IOA: u32 = 1101;
pub const FLOAT_IOA: u32 = 2001;
pub const COUNTER_IOA: u32 = 3001;
pub const SANDBOX_BREAKER: u32 = 1901;
pub const SANDBOX_SETPOINT: u32 = 2901;

fn point(ioa: u32, name: &str, value: PointValue, deadband: f64) -> Point {
    Point {
        ca: CA,
        ioa,
        name: name.to_owned(),
        value,
        quality: 0,
        time_tagged: true,
        deadband,
        group: 0,
        cyclic: false,
    }
}

fn control(
    ioa: u32,
    name: &str,
    type_id: TypeId,
    feedback: Option<u32>,
    refuse: bool,
) -> ControlPoint {
    ControlPoint {
        ca: CA,
        ioa,
        name: name.to_owned(),
        type_id,
        select_required: feedback.is_some() && type_id == TypeId::C_DC_NA_1,
        feedback_ioa: feedback,
        refuse,
        operate_ms: 800,
    }
}

/// The running station and the measurement values it was last given.
pub struct Station {
    handle: OutstationHandle,
    floats: Mutex<[f64; NA]>,
}

pub async fn start(internal: SocketAddr) -> Result<Station> {
    let mut points = Vec::new();
    for (i, (tag, what)) in BREAKERS.iter().enumerate() {
        points.push(point(
            BREAKER_IOA + i as u32,
            &format!("{tag} {what}"),
            PointValue::Double(Dpi::On),
            0.0,
        ));
    }
    for (i, name) in SINGLES.iter().enumerate() {
        points.push(point(
            SINGLE_IOA + i as u32,
            name,
            PointValue::Single(false),
            0.0,
        ));
    }
    for (i, (name, _, deadband)) in ANALOGS.iter().enumerate() {
        points.push(point(
            FLOAT_IOA + i as u32,
            name,
            PointValue::Float(0.0),
            *deadband,
        ));
    }
    for (i, (name, _)) in COUNTERS.iter().enumerate() {
        let mut p = point(COUNTER_IOA + i as u32, name, PointValue::Counter(0), 0.0);
        p.group = 1; // counter group 1
        points.push(p);
    }
    points.push(point(
        SANDBOX_BREAKER,
        "CB-99 sandbox breaker",
        PointValue::Double(Dpi::Off),
        0.0,
    ));
    points.push(point(
        SANDBOX_SETPOINT,
        "Sandbox set point",
        PointValue::Float(0.0),
        0.0,
    ));

    let mut controls = Vec::new();
    for (i, (tag, what)) in BREAKERS.iter().enumerate() {
        controls.push(control(
            5001 + i as u32,
            &format!("{tag} {what}"),
            TypeId::C_DC_NA_1,
            None,
            true,
        ));
    }
    controls.push(control(
        5901,
        "CB-99 sandbox breaker",
        TypeId::C_DC_NA_1,
        Some(SANDBOX_BREAKER),
        false,
    ));
    controls.push(control(
        6901,
        "Sandbox set point",
        TypeId::C_SE_NC_1,
        Some(SANDBOX_SETPOINT),
        false,
    ));

    let config = OutstationConfig {
        bind_addr: internal.ip().to_string(),
        port: internal.port(),
        points,
        controls,
        // Spontaneous events with no connection started are not kept for later (nobody owns them).
        event_capacity: 50,
        accept_clock_sync: false,
        ..OutstationConfig::default()
    };
    let (handle, mut events) = Outstation::start(config, None)
        .await
        .with_context(|| format!("IEC 104 station on {internal}"))?;
    // The event stream is an unbounded channel: drain it.
    tokio::spawn(async move { while events.recv().await.is_some() {} });
    Ok(Station {
        handle,
        floats: Mutex::new([0.0; NA]),
    })
}

/// Copy the substation into the station (spontaneous reports follow the deadbands).
pub fn update(station: &Station, model: &utility::Shared) {
    let snap = model.read().unwrap().snap.clone();
    let handle = &station.handle;
    for (i, closed) in snap.breakers.iter().enumerate() {
        let dpi = if *closed { 2.0 } else { 1.0 };
        handle.set_value(CA, BREAKER_IOA + i as u32, dpi);
    }
    for (i, on) in snap.singles.iter().enumerate() {
        handle.set_value(CA, SINGLE_IOA + i as u32, f64::from(u8::from(*on)));
    }
    // A measurement moves only past its deadband from the value last given (the station compares
    // with its stored value, so slow drifts would otherwise never be reported).
    let mut floats = station.floats.lock().unwrap();
    for (i, v) in snap.analogs.iter().enumerate() {
        if (floats[i] - v).abs() >= ANALOGS[i].2 {
            floats[i] = *v;
            handle.set_value(CA, FLOAT_IOA + i as u32, *v);
        }
    }
    for (i, v) in snap.counters.iter().enumerate() {
        handle.set_value(CA, COUNTER_IOA + i as u32, *v);
    }
}

pub fn reset_sandbox(station: &Station) {
    let handle = &station.handle;
    handle.set_value(CA, SANDBOX_BREAKER, 1.0);
    handle.set_value(CA, SANDBOX_SETPOINT, 0.0);
}
