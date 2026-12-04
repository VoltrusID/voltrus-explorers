//! The CAN simulator: `mt-can`'s genset (J1939 engine ECU, generator
//! controller, pump drive, CANopen I/O node, OBD-II answers, CAN FD battery
//! pack) on a virtual bus in this app.
//!
//! Its points are the controls an operator has (running, throttle, breaker,
//! pump, fault, message rate, the FD battery) followed by what the machine
//! is doing. A write to a control acts on the machine at once, as a write to
//! another simulator's point does. A second node on the bus listens to every
//! frame for the traffic view.

use std::time::Duration;

use mt_can::sim::{SimAction, SimState, Simulator};
use mt_can::{BusEvent, Dbc};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use vt_protocol::{
    CanSimulatorSpec, Direction, LogLevel, PointInfo, Quality, Reading, SessionState, Stats,
    TrafficFrame, ValueFrame,
};

use super::{BusClaim, DEMO_DBC, traffic_frame, virtual_bus};
use crate::Control;
use crate::emit::{Emitter, now_ms};

/// How often the machine's values and the bus traffic go to the app.
pub(crate) const TICK: Duration = Duration::from_millis(250);
/// How long a new simulator waits for one closing on the same bus.
const CLAIM_WAIT: Duration = Duration::from_secs(3);

/// The points, in order: (name, unit, writable, boolean).
const POINTS: [(&str, &str, bool, bool); 19] = [
    ("Engine running", "", true, true),
    ("Throttle", "%", true, false),
    ("Breaker closed", "", true, true),
    ("Pump enabled", "", true, true),
    ("Pump setpoint", "rpm", true, false),
    ("Coolant fault (DM1)", "", true, true),
    ("Message rate", "×", true, false),
    ("CAN FD battery frame", "", true, true),
    ("Engine speed", "rpm", false, false),
    ("Coolant temperature", "°C", false, false),
    ("Oil pressure", "kPa", false, false),
    ("Generator load", "kW", false, false),
    ("Frequency", "Hz", false, false),
    ("Pump speed", "rpm", false, false),
    ("Engine hours", "h", false, false),
    ("Battery state of charge", "%", false, false),
    ("Battery voltage", "V", false, false),
    ("Battery current", "A", false, false),
    ("Frames sent", "", false, false),
];

fn points() -> Vec<PointInfo> {
    POINTS
        .iter()
        .enumerate()
        .map(|(index, (name, unit, writable, boolean))| PointInfo {
            id: u32::try_from(index).unwrap_or(u32::MAX),
            name: (*name).to_owned(),
            address: if *writable { "Control" } else { "Machine" }.to_owned(),
            data_type: if *boolean { "Bool" } else { "Number" }.to_owned(),
            unit: (*unit).to_owned(),
            writable: *writable,
            boolean: *boolean,
            states: Vec::new(),
        })
        .collect()
}

#[allow(clippy::cast_precision_loss)]
fn readings(state: &SimState) -> Vec<Reading> {
    let flag = |on: bool| if on { 1.0 } else { 0.0 };
    [
        flag(state.running),
        state.throttle,
        flag(state.breaker_closed),
        flag(state.pump_enabled),
        state.pump_setpoint,
        flag(state.fault),
        state.rate,
        flag(state.fd_battery),
        state.rpm,
        state.coolant,
        state.oil_pressure,
        state.load_kw,
        state.frequency,
        state.pump_speed,
        state.hours,
        state.soc,
        state.pack_voltage,
        state.pack_current,
        state.sent as f64,
    ]
    .into_iter()
    .map(|value| Reading {
        value,
        raw: [0; 4],
        raw_len: 0,
        quality: Quality::Good,
    })
    .collect()
}

/// What a write to control `point` does to the machine.
fn action(point: u32, value: f64, state: &SimState) -> Result<SimAction, String> {
    let on = value != 0.0;
    Ok(match point {
        0 => SimAction::SetRunning { running: on },
        1 => SimAction::SetThrottle { value },
        2 => SimAction::SetBreaker { closed: on },
        3 => SimAction::SetPump {
            enabled: on,
            setpoint: state.pump_setpoint,
        },
        4 => SimAction::SetPump {
            enabled: state.pump_enabled,
            setpoint: value,
        },
        5 => SimAction::SetFault { active: on },
        6 => SimAction::SetRate { rate: value },
        7 => SimAction::SetFdBattery { enabled: on },
        _ => return Err("The machine's values follow its controls; write a control".into()),
    })
}

pub(crate) async fn run(
    spec: CanSimulatorSpec,
    mut control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    // A simulator restarted on its bus waits for the old one to let go.
    let deadline = Instant::now() + CLAIM_WAIT;
    let claim = loop {
        if let Some(claim) = BusClaim::take(&spec.bus) {
            break claim;
        }
        if Instant::now() >= deadline {
            let error = format!("Another simulator plays on virtual bus {}", spec.bus);
            out.log(LogLevel::Error, error.clone());
            out.state(SessionState::Closed { error: Some(error) });
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let dbc = Dbc::parse(DEMO_DBC).ok();
    let bus = virtual_bus(&spec.bus);
    // The listener attaches first, so it sees the CANopen boot-up message.
    let mut listener = bus.attach();
    let Some(mut frames) = listener.take_events() else {
        out.state(SessionState::Closed {
            error: Some("The virtual bus gave no frames".into()),
        });
        return;
    };
    let simulator = Simulator::start(&bus);
    if !spec.fd {
        simulator
            .apply(SimAction::SetFdBattery { enabled: false })
            .await;
    }
    out.points(points());
    out.state(SessionState::Listening {
        address: format!("virtual {}", spec.bus),
    });
    out.log(
        LogLevel::Info,
        format!(
            "Genset on virtual bus {}: J1939 engine ECU, generator, pump drive, CANopen I/O node 0x11, OBD-II on 7DF/7E0{}",
            spec.bus,
            if spec.fd { ", CAN FD battery pack on 4A0" } else { "" }
        ),
    );
    let mut stats = Stats::default();
    let mut traffic: Vec<TrafficFrame> = Vec::new();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            event = frames.recv() => match event {
                Some(BusEvent::Frame(timed)) => {
                    let message = dbc.as_ref().and_then(|dbc| dbc.message_for(&timed.frame));
                    // The simulator sends what its ECUs transmit; requests
                    // and commands come from the clients (the "Tester").
                    let from_client = message.is_none_or(|message| message.transmitter == "Tester");
                    let direction = if from_client { Direction::Rx } else { Direction::Tx };
                    if from_client {
                        stats.polls += 1;
                    }
                    traffic.push(traffic_frame(
                        timed.ts_us,
                        direction,
                        &timed.frame,
                        message.map(|message| message.name.as_str()),
                    ));
                }
                Some(BusEvent::Error(text)) => out.log(LogLevel::Warn, text),
                Some(_) => {}
                None => break,
            },
            _ = tick.tick() => {
                let state = simulator.state().await;
                stats.frames = state.sent;
                out.values(ValueFrame {
                    at_ms: now_ms(),
                    latency_us: 0,
                    readings: readings(&state),
                });
                out.traffic(std::mem::take(&mut traffic));
                out.stats(stats);
            }
            command = control.recv() => match command {
                None | Some(Control::Close) => break,
                Some(Control::Write { point, value }) => {
                    let state = simulator.state().await;
                    match action(point, value, &state) {
                        Ok(action) => {
                            simulator.apply(action).await;
                            out.written(point, Ok(()));
                        }
                        Err(error) => out.written(point, Err(error)),
                    }
                }
                Some(Control::Lock { point, .. }) => out.locked(point, false),
                Some(_) => {}
            },
        }
    }
    simulator.stop().await;
    listener.close().await;
    drop(claim);
    out.state(SessionState::Closed { error: None });
}
