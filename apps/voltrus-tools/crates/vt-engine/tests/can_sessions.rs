//! CAN clients and the genset simulator meeting on `mt-can`'s virtual bus
//! through the engine, the way the app drives them. There is no CAN
//! hardware on CI: the virtual bus is the same `CanHandle` an adapter gives.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use vt_protocol::{
    CanAdapter, CanClientSpec, CanDbc, CanEvent, CanRequest, CanSimulatorSpec, Command, Direction,
    Event, EventKind, PointInfo, PointText, Quality, Reading, SessionId, SessionSpec, SessionState,
    TrafficFrame,
};

/// What one session has reported so far.
#[derive(Default)]
struct Seen {
    states: Vec<SessionState>,
    points: Vec<PointInfo>,
    readings: Vec<Reading>,
    payloads: Vec<String>,
    traffic: Vec<TrafficFrame>,
    can: Vec<CanEvent>,
    written: Vec<(u32, Result<(), String>)>,
    log: Vec<String>,
}

impl Seen {
    fn apply(&mut self, kind: EventKind) {
        match kind {
            EventKind::State(state) => self.states.push(state),
            EventKind::Points(points) => {
                self.readings = vec![Reading::bad(); points.len()];
                self.payloads = vec![String::new(); points.len()];
                self.points = points;
            }
            EventKind::PointsAdded(points) => {
                for (offset, point) in points.iter().enumerate() {
                    assert_eq!(
                        point.id as usize,
                        self.points.len() + offset,
                        "ids in order"
                    );
                }
                self.points.extend(points);
                self.payloads.resize(self.points.len(), String::new());
            }
            EventKind::Values(frame) => {
                assert_eq!(
                    frame.readings.len(),
                    self.points.len(),
                    "one reading per point"
                );
                self.readings = frame.readings;
            }
            EventKind::Payloads(texts) => {
                for PointText { point, text } in texts {
                    self.payloads[point as usize] = text;
                }
            }
            EventKind::Traffic(frames) => self.traffic.extend(frames),
            EventKind::Can(event) => self.can.push(event),
            EventKind::Written { point, result } => self.written.push((point, result)),
            EventKind::Log(entry) => self.log.push(entry.message),
            _ => {}
        }
    }

    fn state(&self) -> Option<&SessionState> {
        self.states.last()
    }

    fn point(&self, name: &str) -> Option<&PointInfo> {
        self.points.iter().find(|point| point.name == name)
    }

    fn value(&self, name: &str) -> Option<f64> {
        let point = self.point(name)?;
        let reading = self.readings.get(point.id as usize)?;
        (reading.quality == Quality::Good).then_some(reading.value)
    }

    fn sent(&self) -> Vec<&Result<String, String>> {
        self.can
            .iter()
            .filter_map(|event| match event {
                CanEvent::Sent(result) => Some(result),
                _ => None,
            })
            .collect()
    }
}

const CLIENT: SessionId = SessionId(1);
const SIMULATOR: SessionId = SessionId(2);

struct Engine {
    engine: vt_engine::EngineHandle,
    events: async_channel::Receiver<Event>,
    client: Seen,
    simulator: Seen,
    other: Vec<EventKind>,
}

impl Engine {
    fn start() -> Self {
        let (engine, events) = vt_engine::start().expect("the engine starts");
        Self {
            engine,
            events,
            client: Seen::default(),
            simulator: Seen::default(),
            other: Vec::new(),
        }
    }

    fn send(&self, command: Command) {
        assert!(self.engine.send(command), "the engine is running");
    }

    /// Take events until `done` holds, or fail after 15 s.
    fn until(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; the client logged {:?}, the simulator {:?}",
                self.client.log,
                self.simulator.log
            );
            match self.events.try_recv() {
                Ok(event) if event.session == CLIENT => self.client.apply(event.kind),
                Ok(event) if event.session == SIMULATOR => self.simulator.apply(event.kind),
                Ok(event) => self.other.push(event.kind),
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.engine.send(Command::Shutdown);
    }
}

/// A bus name no other test uses: tests share the engine's virtual buses.
fn unique_bus() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!("test-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

fn simulator(bus: &str) -> SessionSpec {
    SessionSpec::CanSimulator(CanSimulatorSpec {
        bus: bus.to_owned(),
        fd: true,
        ..CanSimulatorSpec::default()
    })
}

fn client(bus: &str, dbc: CanDbc) -> CanClientSpec {
    CanClientSpec {
        adapter: CanAdapter::Virtual {
            bus: bus.to_owned(),
        },
        dbc,
        ..CanClientSpec::default()
    }
}

#[test]
fn a_client_decodes_the_simulators_frames_into_signal_points() {
    let bus = unique_bus();
    let mut engine = Engine::start();
    engine.send(Command::Open {
        session: SIMULATOR,
        spec: simulator(&bus),
    });
    engine.until("the simulator to play", |e| {
        matches!(e.simulator.state(), Some(SessionState::Listening { .. }))
    });
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CanClient(client(&bus, CanDbc::Simulator)),
    });
    engine.until("the engine speed", |e| {
        e.client.value("EngineSpeed").is_some_and(|rpm| rpm > 100.0)
    });
    assert_eq!(engine.client.state(), Some(&SessionState::Connected));
    let speed = engine.client.point("EngineSpeed").expect("a point");
    assert_eq!(speed.unit, "rpm");
    assert!(
        speed.address.starts_with("EEC1 0CF00400"),
        "{}",
        speed.address
    );
    assert!(speed.writable);
    // Points appear as their messages arrive, all through PointsAdded.
    engine.until("the generator and the FD battery", |e| {
        e.client.point("Frequency").is_some() && e.client.point("SOC").is_some()
    });
    // The DBC's messages for the send card.
    assert!(engine.client.can.iter().any(|event| matches!(
        event,
        CanEvent::Dbc(info) if info.messages.iter().any(|message| message.name == "ThrottleCommand")
    )));
    // A value table names the breaker's state in the inspector.
    engine.until("the breaker's payload", |e| {
        e.client
            .point("Breaker")
            .is_some_and(|point| e.client.payloads[point.id as usize].starts_with("Closed"))
    });
    // The traffic view names the identifier, its kind, DLC and message.
    // Each flush sends new points and payloads before its traffic, and
    // `until` stops at the event that satisfies it, so a frame whose point
    // was just added can still be one event away: wait for the trace too.
    engine.until("EEC1 and the CAN FD battery frame in the trace", |e| {
        let trace = &e.client.traffic;
        trace.iter().any(|frame| frame.summary.contains("EEC1"))
            && trace.iter().any(|frame| frame.summary.contains("FD BRS"))
    });
    let eec1 = engine
        .client
        .traffic
        .iter()
        .find(|frame| frame.summary.contains("EEC1"))
        .expect("EEC1 in the trace");
    assert!(
        eec1.summary.starts_with("0CF00400 EXT  [8]"),
        "{}",
        eec1.summary
    );
    assert_eq!(eec1.direction, Direction::Rx);
    assert_eq!(eec1.detail.split(' ').count(), 8);
}

#[test]
fn without_a_dbc_each_identifier_is_a_point_with_its_rate() {
    let bus = unique_bus();
    let mut engine = Engine::start();
    engine.send(Command::Open {
        session: SIMULATOR,
        spec: simulator(&bus),
    });
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CanClient(client(&bus, CanDbc::None)),
    });
    // EEC1 comes every 20 ms: about 50 frames a second.
    engine.until("EEC1's rate", |e| {
        e.client
            .value("0x0CF00400")
            .is_some_and(|rate| (30.0..80.0).contains(&rate))
    });
    let eec1 = engine.client.point("0x0CF00400").expect("a point");
    assert_eq!(
        (eec1.unit.as_str(), eec1.data_type.as_str()),
        ("frames/s", "Frame")
    );
    assert_eq!(eec1.address, "0CF00400 EXT");
    assert!(!eec1.writable);
    let point = eec1.id;
    let payload = &engine.client.payloads[point as usize];
    assert!(
        payload.contains("\nID 0CF00400 (29-bit) · DLC 8\n"),
        "{payload}"
    );
    // An 11-bit identifier too.
    engine.until("GenStatus", |e| e.client.point("0x321").is_some());
    // Writing a frame point is refused: it is measured.
    engine.send(Command::Write {
        session: CLIENT,
        point,
        value: 1.0,
    });
    engine.until("the refusal", |e| !e.client.written.is_empty());
    assert!(engine.client.written[0].1.is_err());
}

#[test]
fn frames_messages_and_signal_writes_reach_the_simulator() {
    let bus = unique_bus();
    let mut engine = Engine::start();
    engine.send(Command::Open {
        session: SIMULATOR,
        spec: simulator(&bus),
    });
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CanClient(client(&bus, CanDbc::Simulator)),
    });
    engine.until("both running", |e| {
        e.client.state() == Some(&SessionState::Connected)
            && e.simulator.value("Throttle").is_some()
    });

    // A DBC message by name: the simulator's engine takes the throttle.
    engine.send(Command::Can {
        session: CLIENT,
        request: CanRequest::SendMessage {
            message: "ThrottleCommand".into(),
            signals: vec![("Throttle".into(), 80.0)],
        },
    });
    engine.until("the throttle at 80", |e| {
        e.simulator.value("Throttle") == Some(80.0)
    });
    let sent = engine.client.sent();
    assert!(
        matches!(sent.as_slice(), [Ok(text)] if text.starts_with("511 STD [8] A0")),
        "{sent:?}"
    );
    // What the client sent shows in its traffic (out) and the simulator's (in).
    // The client's trace goes out on its next flush, which the simulator's
    // value need not wait for.
    engine.until("the command in the client's trace", |e| {
        e.client.traffic.iter().any(|frame| {
            frame.direction == Direction::Tx && frame.summary.contains("ThrottleCommand")
        })
    });
    engine.until("the command in the simulator's trace", |e| {
        e.simulator.traffic.iter().any(|frame| {
            frame.direction == Direction::Rx && frame.summary.contains("ThrottleCommand")
        })
    });

    // The client decodes its own command, so the signal is a point; writing
    // it encodes and sends the message again.
    engine.until("the throttle point", |e| {
        e.client.point("Throttle").is_some()
    });
    let throttle = engine.client.point("Throttle").expect("a point").id;
    engine.send(Command::Write {
        session: CLIENT,
        point: throttle,
        value: 25.0,
    });
    engine.until("the write", |e| !e.client.written.is_empty());
    assert_eq!(engine.client.written[0], (throttle, Ok(())));
    engine.until("the throttle at 25", |e| {
        e.simulator.value("Throttle") == Some(25.0)
    });

    // A raw frame: an OBD-II request for the engine speed, answered on 7E8.
    engine.send(Command::Can {
        session: CLIENT,
        request: CanRequest::Send {
            id: 0x7DF,
            extended: false,
            fd: false,
            data: vec![0x02, 0x01, 0x0C, 0x55, 0x55, 0x55, 0x55, 0x55],
        },
    });
    engine.until("the OBD-II answer", |e| {
        e.client.value("EngineRpm").is_some_and(|rpm| rpm > 100.0)
    });
    assert!(engine.client.sent().iter().all(|result| result.is_ok()));

    // Errors come back as text.
    engine.send(Command::Can {
        session: CLIENT,
        request: CanRequest::SendMessage {
            message: "NoSuchMessage".into(),
            signals: Vec::new(),
        },
    });
    engine.until("the refusal", |e| e.client.sent().len() == 3);
    assert!(engine.client.sent()[2].is_err());

    // The simulator's own controls take writes too.
    engine.send(Command::Write {
        session: SIMULATOR,
        point: 0,
        value: 0.0,
    });
    engine.until("the engine to stop", |e| {
        e.simulator.value("Engine running") == Some(0.0) && e.client.value("GenState") == Some(0.0)
    });
}

#[test]
fn a_listen_only_client_sends_nothing() {
    let bus = unique_bus();
    let mut engine = Engine::start();
    engine.send(Command::Open {
        session: SIMULATOR,
        spec: simulator(&bus),
    });
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CanClient(CanClientSpec {
            listen_only: true,
            ..client(&bus, CanDbc::Simulator)
        }),
    });
    engine.until("the engine speed", |e| {
        e.client.point("EngineSpeed").is_some()
    });
    assert!(
        !engine
            .client
            .point("EngineSpeed")
            .expect("a point")
            .writable
    );
    engine.send(Command::Can {
        session: CLIENT,
        request: CanRequest::Send {
            id: 0x123,
            extended: false,
            fd: false,
            data: vec![1],
        },
    });
    engine.until("the refusal", |e| !e.client.sent().is_empty());
    assert!(engine.client.sent()[0].is_err());
    // A request to no session is answered at once.
    engine.send(Command::Can {
        session: SessionId(99),
        request: CanRequest::Send {
            id: 0x123,
            extended: false,
            fd: false,
            data: vec![],
        },
    });
    engine.until("the answer to no session", |e| {
        e.other
            .iter()
            .any(|kind| matches!(kind, EventKind::Can(CanEvent::Sent(Err(_)))))
    });
}

#[test]
fn a_missing_adapter_is_retried_and_one_simulator_plays_per_bus() {
    let bus = unique_bus();
    let mut engine = Engine::start();
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CanClient(CanClientSpec {
            adapter: CanAdapter::Slcan {
                port: "/dev/voltrus-no-such-adapter".into(),
                serial_baud: 115_200,
            },
            ..CanClientSpec::default()
        }),
    });
    engine.until("a retry", |e| {
        matches!(e.client.state(), Some(SessionState::Reconnecting { .. }))
    });
    engine.send(Command::Close { session: CLIENT });

    engine.send(Command::Open {
        session: SIMULATOR,
        spec: simulator(&bus),
    });
    engine.until("the simulator to play", |e| {
        matches!(e.simulator.state(), Some(SessionState::Listening { .. }))
    });
    // A second simulator on the same bus gives up after waiting for it.
    engine.send(Command::Open {
        session: CLIENT,
        spec: simulator(&bus),
    });
    engine.until("the second simulator to fail", |e| {
        matches!(
            e.client.state(),
            Some(SessionState::Closed { error: Some(error) }) if error.contains(&bus)
        )
    });
    // The adapter list names the virtual bus in use.
    engine.send(Command::ListCanAdapters {
        session: SessionId(50),
    });
    engine.until("the adapter list", |e| {
        e.other.iter().any(|kind| {
            matches!(kind, EventKind::CanAdapters(Ok(found)) if found.virtual_buses.contains(&bus))
        })
    });
}

/// The genset on a real adapter that is missing: retried like a client's,
/// and its controls refuse writes until it opens.
#[test]
fn a_simulator_waits_for_its_adapter() {
    let mut engine = Engine::start();
    engine.send(Command::Open {
        session: SIMULATOR,
        spec: SessionSpec::CanSimulator(CanSimulatorSpec {
            adapter: Some(CanAdapter::Slcan {
                port: "/dev/voltrus-no-such-adapter".into(),
                serial_baud: 115_200,
            }),
            ..CanSimulatorSpec::default()
        }),
    });
    engine.until("a retry", |e| {
        matches!(e.simulator.state(), Some(SessionState::Reconnecting { .. }))
    });
    assert!(
        engine.simulator.point("Throttle").is_some(),
        "its points show meanwhile"
    );
    engine.send(Command::Write {
        session: SIMULATOR,
        point: 1,
        value: 50.0,
    });
    engine.until("the refusal", |e| !e.simulator.written.is_empty());
    assert!(engine.simulator.written[0].1.is_err());
    engine.send(Command::Close { session: SIMULATOR });
    engine.until("closed", |e| {
        e.simulator.state() == Some(&SessionState::Closed { error: None })
    });
}

/// The genset on a SocketCAN interface (the host's vcan0, when it is up), a
/// client on the same interface: what a real node on a real bus sees, frames
/// both ways, commands acting on the machine.
#[cfg(target_os = "linux")]
#[test]
fn a_simulator_plays_on_socketcan_for_a_client_on_the_same_interface() {
    let up = std::fs::read_to_string("/sys/class/net/vcan0/flags")
        .ok()
        .and_then(|flags| u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).ok())
        .is_some_and(|flags| flags & 1 != 0);
    if !up {
        eprintln!("skipped: no vcan0 that is up");
        return;
    }
    let vcan0 = CanAdapter::Socketcan {
        ifname: "vcan0".into(),
    };
    let spec = CanSimulatorSpec {
        adapter: Some(vcan0.clone()),
        ..CanSimulatorSpec::default()
    };
    let client = spec
        .in_app_client()
        .expect("a client on the same interface");
    assert_eq!(client.adapter, vcan0);
    let mut engine = Engine::start();
    engine.send(Command::Open {
        session: SIMULATOR,
        spec: SessionSpec::CanSimulator(spec),
    });
    engine.until("the simulator on vcan0", |e| {
        matches!(e.simulator.state(), Some(SessionState::Listening { address }) if address.contains("vcan0"))
    });
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CanClient(client),
    });
    engine.until("the engine speed decoded by the client", |e| {
        e.client.value("EngineSpeed").is_some()
    });
    engine.send(Command::Can {
        session: CLIENT,
        request: CanRequest::SendMessage {
            message: "ThrottleCommand".into(),
            signals: vec![("Throttle".into(), 72.5)],
        },
    });
    engine.until("the throttle at 72.5", |e| {
        e.simulator.value("Throttle") == Some(72.5)
    });
    engine.until("both directions in the simulator's trace", |e| {
        e.simulator.traffic.iter().any(|frame| {
            frame.direction == Direction::Rx && frame.summary.contains("ThrottleCommand")
        }) && e
            .simulator
            .traffic
            .iter()
            .any(|frame| frame.direction == Direction::Tx && frame.summary.contains("EEC1"))
    });
}
