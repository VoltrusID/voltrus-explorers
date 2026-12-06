//! The CAN simulator: `mt-can`'s genset (J1939 engine ECU, generator
//! controller, pump drive, CANopen I/O node, OBD-II answers, CAN FD battery
//! pack) on a virtual bus in this app, or on a real bus through an SLCAN,
//! gs_usb or SocketCAN adapter.
//!
//! Its points are the controls an operator has (running, throttle, breaker,
//! pump, fault, message rate, the FD battery) followed by what the machine
//! is doing. A write to a control acts on the machine at once, as a write to
//! another simulator's point does. On a virtual bus a second node listens to
//! every frame for the traffic view; on an adapter the simulator's own node
//! reports what it sends and receives (the adapter opens only once). An
//! adapter is never opened listen-only: the genset acknowledges frames, as
//! a real ECU does. A missing or unplugged adapter is retried, and the
//! controls carry over.

use std::time::Duration;

use mt_can::sim::{SimAction, SimState, Simulator};
use mt_can::{BusEvent, CanError, Dbc};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use vt_protocol::{
    CanAdapter, CanClientSpec, CanSimulatorSpec, Direction, LogLevel, PointInfo, Quality, Reading,
    SessionState, Stats, TrafficFrame, ValueFrame,
};

use super::{BusClaim, DEMO_DBC, interface, status_text, traffic_frame, virtual_bus};
use crate::Control;
use crate::emit::{Emitter, now_ms};

/// How often the machine's values and the bus traffic go to the app.
pub(crate) const TICK: Duration = Duration::from_millis(250);
/// How long a new simulator waits for one closing on the same bus.
const CLAIM_WAIT: Duration = Duration::from_secs(3);
/// Wait between attempts to open a missing or busy adapter.
const RETRY: Duration = Duration::from_secs(2);
/// Why a control can't be written while the adapter is away.
const NOT_OPEN: &str = "The adapter is not open";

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
fn readings(state: &SimState, sent: u64) -> Vec<Reading> {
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
        sent as f64,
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
    control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    match spec.hardware().cloned() {
        Some(adapter) => run_on_adapter(&spec, &adapter, control, out).await,
        None => run_on_virtual_bus(&spec, control, out).await,
    }
}

async fn run_on_virtual_bus(
    spec: &CanSimulatorSpec,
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
        format!("Genset on virtual bus {}: {}", spec.bus, nodes(spec.fd)),
    );
    let mut stats = Stats::default();
    play(
        &simulator,
        &mut frames,
        Tap::Listener,
        &mut control,
        out,
        &mut stats,
    )
    .await;
    simulator.stop().await;
    listener.close().await;
    drop(claim);
    out.state(SessionState::Closed { error: None });
}

/// The ECUs on the bus, for the log.
fn nodes(fd: bool) -> String {
    format!(
        "J1939 engine ECU, generator, pump drive, CANopen I/O node 0x11, OBD-II on 7DF/7E0{}",
        if fd {
            ", CAN FD battery pack on 4A0"
        } else {
            ""
        }
    )
}

async fn run_on_adapter(
    spec: &CanSimulatorSpec,
    adapter: &CanAdapter,
    mut control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    // The genset is a node on the bus: it acknowledges and sends.
    let config = interface(&CanClientSpec {
        adapter: adapter.clone(),
        bitrate: spec.bitrate,
        data_bitrate: spec.data_bitrate.filter(|_| adapter.has_bitrate()),
        listen_only: false,
        ..CanClientSpec::default()
    });
    let unused = mt_can::VirtualBus::new();
    out.points(points());
    out.state(SessionState::Connecting);
    let mut stats = Stats::default();
    // The operator's controls, carried over when the adapter comes back.
    let mut controls: Option<SimState> = None;
    let mut attempt: u32 = 0;
    let mut last_reason = String::new();
    loop {
        let reason = match mt_can::open(&config, &unused).await {
            Ok(handle) => {
                attempt = 0;
                last_reason.clear();
                let description = handle.description.clone();
                let fd = spec.fd && handle.sender().fd();
                let (simulator, mut events) = Simulator::start_tapped(handle);
                match &controls {
                    Some(state) => restore(&simulator, state, fd).await,
                    None if !fd => {
                        simulator
                            .apply(SimAction::SetFdBattery { enabled: false })
                            .await;
                    }
                    None => {}
                }
                out.state(SessionState::Listening {
                    address: description.clone(),
                });
                out.log(
                    LogLevel::Info,
                    format!("Genset on {description}: {}", nodes(fd)),
                );
                if spec.fd && !fd {
                    out.log(
                        LogLevel::Info,
                        "The bus is classic CAN here, so the CAN FD battery frame stays off",
                    );
                }
                let ended = play(
                    &simulator,
                    &mut events,
                    Tap::Node,
                    &mut control,
                    out,
                    &mut stats,
                )
                .await;
                controls = Some(simulator.state().await);
                simulator.stop().await;
                match ended {
                    Ended::Closed => break,
                    Ended::Lost(reason) => reason,
                }
            }
            Err(CanError::Unsupported(message)) => {
                out.log(LogLevel::Error, message.clone());
                out.state(SessionState::Closed {
                    error: Some(message),
                });
                return;
            }
            Err(error) => error.to_string(),
        };
        // Say why once, not at every attempt while the adapter stays away.
        if reason != last_reason {
            out.log(LogLevel::Warn, reason.clone());
            last_reason.clone_from(&reason);
        }
        attempt = attempt.saturating_add(1);
        stats.errors += 1;
        out.stats(stats);
        out.state(SessionState::Reconnecting {
            attempt,
            retry_in_ms: u64::try_from(RETRY.as_millis()).unwrap_or(u64::MAX),
            reason,
        });
        if !wait(&mut control, out).await {
            break;
        }
    }
    out.state(SessionState::Closed { error: None });
}

/// Put a fresh simulator's controls back where the operator left them.
async fn restore(simulator: &Simulator, state: &SimState, fd: bool) {
    for action in [
        SimAction::SetRunning {
            running: state.running,
        },
        SimAction::SetThrottle {
            value: state.throttle,
        },
        SimAction::SetBreaker {
            closed: state.breaker_closed,
        },
        SimAction::SetPump {
            enabled: state.pump_enabled,
            setpoint: state.pump_setpoint,
        },
        SimAction::SetFault {
            active: state.fault,
        },
        SimAction::SetRate { rate: state.rate },
        SimAction::SetFdBattery {
            enabled: fd && state.fd_battery,
        },
    ] {
        simulator.apply(action).await;
    }
}

/// Between attempts to open the adapter: answer the app until it is time to
/// try again. `false` once the app closed the session.
async fn wait(control: &mut mpsc::UnboundedReceiver<Control>, out: &Emitter) -> bool {
    let retry = tokio::time::sleep(RETRY);
    tokio::pin!(retry);
    loop {
        tokio::select! {
            () = &mut retry => return true,
            command = control.recv() => match command {
                None | Some(Control::Close) => return false,
                Some(Control::Write { point, .. }) => out.written(point, Err(NOT_OPEN.into())),
                Some(Control::Lock { point, .. }) => out.locked(point, false),
                Some(_) => {}
            },
        }
    }
}

/// Where the traffic view's frames come from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tap {
    /// A second node on a virtual bus: it hears everything as received, so
    /// the DBC tells who sent it.
    Listener,
    /// The simulator's own node on an adapter: each frame says whether it
    /// sent or received it.
    Node,
}

enum Ended {
    /// The app closed the session.
    Closed,
    /// The bus went away (an unplugged adapter, an interface taken down).
    Lost(String),
}

/// Run the genset until the app closes the session or the bus goes away:
/// values and traffic to the app every [`TICK`], control writes to the
/// machine.
async fn play(
    simulator: &Simulator,
    frames: &mut mpsc::UnboundedReceiver<BusEvent>,
    tap: Tap,
    control: &mut mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
    stats: &mut Stats,
) -> Ended {
    let dbc = Dbc::parse(DEMO_DBC).ok();
    let mut traffic: Vec<TrafficFrame> = Vec::new();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // Frames sent before this run, so the count goes on after a reconnect.
    let sent_before = stats.frames;
    let ended = loop {
        tokio::select! {
            event = frames.recv() => match event {
                Some(BusEvent::Frame(timed)) => {
                    let message = dbc.as_ref().and_then(|dbc| dbc.message_for(&timed.frame));
                    let from_client = match tap {
                        // The simulator sends what its ECUs transmit; requests
                        // and commands come from the clients (the "Tester").
                        Tap::Listener => message.is_none_or(|message| message.transmitter == "Tester"),
                        Tap::Node => timed.dir == mt_can::Direction::Rx,
                    };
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
                Some(BusEvent::Error(text)) => {
                    stats.errors += 1;
                    out.log(LogLevel::Warn, text);
                }
                Some(BusEvent::Errors { count, latest }) => {
                    stats.errors += u64::from(count);
                    out.log(LogLevel::Warn, format!("{count} errors, the last: {latest}"));
                }
                Some(BusEvent::Status(status)) => {
                    out.log(LogLevel::Info, format!("Controller: {}", status_text(&status)));
                }
                Some(BusEvent::Info(text)) => out.log(LogLevel::Info, text),
                Some(BusEvent::Closed(Some(reason))) => break Ended::Lost(reason),
                Some(BusEvent::Closed(None)) | None => match tap {
                    Tap::Listener => break Ended::Closed,
                    Tap::Node => break Ended::Lost("the adapter closed".into()),
                },
            },
            _ = tick.tick() => {
                let state = simulator.state().await;
                stats.frames = sent_before + state.sent;
                out.values(ValueFrame {
                    at_ms: now_ms(),
                    latency_us: 0,
                    readings: readings(&state, stats.frames),
                });
                out.traffic(std::mem::take(&mut traffic));
                out.stats(*stats);
            }
            command = control.recv() => match command {
                None | Some(Control::Close) => break Ended::Closed,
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
    };
    out.traffic(traffic);
    ended
}
