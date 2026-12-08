//! The IPC-CFX line simulator and a client over loopback through the engine, the way the app drives them: the
//! stream, the stations as points, point-to-point requests, a broken message, publishing, and a refused sign-in.

mod common;
use common::free_port;

use std::time::{Duration, Instant};

use vt_protocol::{
    CfxClientSpec, CfxEvent, CfxMessage, CfxReply, CfxRequest, CfxRequestKind, CfxSeverity,
    CfxSimulatorSpec, CfxStation, Command, Event, EventKind, PointInfo, Quality, Reading,
    SessionId, SessionSpec, SessionState,
};

#[derive(Default)]
struct Seen {
    state: Option<SessionState>,
    points: Vec<PointInfo>,
    readings: Vec<Reading>,
    messages: Vec<CfxMessage>,
    stations: Vec<CfxStation>,
    replies: Vec<(String, CfxRequestKind, Result<Box<CfxReply>, String>)>,
    written: Vec<(u32, Result<(), String>)>,
    published: Vec<(String, Result<(), String>)>,
    traffic: Vec<String>,
    log: Vec<String>,
}

impl Seen {
    fn apply(&mut self, kind: EventKind) {
        match kind {
            EventKind::State(state) => self.state = Some(state),
            EventKind::Points(points) => {
                self.readings = vec![Reading::bad(); points.len()];
                self.points = points;
            }
            EventKind::PointsAdded(points) => {
                for (offset, point) in points.iter().enumerate() {
                    assert_eq!(
                        point.id as usize,
                        self.points.len() + offset,
                        "ids continue in order"
                    );
                }
                self.points.extend(points);
            }
            EventKind::Values(frame) => self.readings = frame.readings,
            EventKind::Cfx(CfxEvent::Messages(messages)) => self.messages.extend(messages),
            EventKind::Cfx(CfxEvent::Stations(stations)) => self.stations = stations,
            EventKind::Cfx(CfxEvent::Reply {
                target,
                kind,
                result,
            }) => self.replies.push((target, kind, result)),
            EventKind::Written { point, result } => self.written.push((point, result)),
            EventKind::Published { topic, result } => self.published.push((topic, result)),
            EventKind::Traffic(frames) => {
                self.traffic.extend(frames.into_iter().map(|f| f.summary))
            }
            EventKind::Log(entry) => self.log.push(entry.message),
            _ => {}
        }
    }

    fn value(&self, name: &str) -> Option<f64> {
        let point = self.points.iter().find(|point| point.name == name)?;
        let reading = self.readings.get(point.id as usize)?;
        (reading.quality == Quality::Good && reading.value.is_finite()).then_some(reading.value)
    }

    fn point(&self, name: &str) -> Option<u32> {
        self.points
            .iter()
            .find(|point| point.name == name)
            .map(|point| point.id)
    }

    fn station(&self, handle: &str) -> Option<&CfxStation> {
        self.stations
            .iter()
            .find(|station| station.handle == handle)
    }
}

struct Engine {
    engine: vt_engine::EngineHandle,
    events: async_channel::Receiver<Event>,
    sim: Seen,
    client: Seen,
}

const SIM: SessionId = SessionId(1);
const CLIENT: SessionId = SessionId(2);

impl Engine {
    fn start() -> Self {
        let (engine, events) = vt_engine::start().expect("the engine starts");
        Self {
            engine,
            events,
            sim: Seen::default(),
            client: Seen::default(),
        }
    }

    fn send(&self, command: Command) {
        assert!(self.engine.send(command), "the engine is running");
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}\nclient log: {:?}\nsimulator log: {:?}",
                self.client.log,
                self.sim.log
            );
            match self.events.try_recv() {
                Ok(event) if event.session == SIM => self.sim.apply(event.kind),
                Ok(event) if event.session == CLIENT => self.client.apply(event.kind),
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

fn simulator(port: u16) -> CfxSimulatorSpec {
    CfxSimulatorSpec {
        port,
        takt_ms: CfxSimulatorSpec::MIN_TAKT_MS,
        ..CfxSimulatorSpec::default()
    }
}

#[test]
fn a_client_watches_the_simulated_line_and_asks_its_stations() {
    let mut engine = Engine::start();
    let spec = simulator(free_port());
    engine.send(Command::Open {
        session: SIM,
        spec: SessionSpec::CfxSimulator(Box::new(spec.clone())),
    });
    engine.until("the simulator to listen", |engine| {
        matches!(engine.sim.state, Some(SessionState::Listening { .. }))
            && !engine.sim.points.is_empty()
    });
    assert_eq!(
        engine.sim.points.len(),
        10 + 3 * 7,
        "controls, then seven points per station"
    );
    // Only the faults this test raises by hand: the line's random faults (a feeder running low, a
    // conveyor jam in the oven) come on their own clock, and a slow runner gives them time to land.
    let random = engine.sim.point("Random faults").expect("control");
    engine.send(Command::Write {
        session: SIM,
        point: random,
        value: 0.0,
    });
    engine.until("random faults off", |engine| {
        engine.sim.value("Random faults") == Some(0.0)
    });

    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CfxClient(Box::new(spec.client())),
    });
    engine.until("boards through the line", |engine| {
        engine
            .client
            .station("LINE1.SMT.AOI01")
            .is_some_and(|station| station.work_completed >= 2)
    });
    let client = &engine.client;
    assert_eq!(client.state, Some(SessionState::Connected));
    assert!(
        client.messages.iter().all(|message| message.valid),
        "the simulator sends only valid messages"
    );
    for name in [
        "StationStateChanged",
        "WorkStarted",
        "WorkCompleted",
        "MaterialsInstalled",
        "UnitsProcessed",
        "IdentifiersRead",
    ] {
        assert!(
            client.messages.iter().any(|m| m.short_name() == name),
            "no {name}"
        );
    }
    assert!(
        client
            .value("PLACER01 › Completed")
            .is_some_and(|done| done >= 2.0)
    );
    assert!(
        client
            .value("AOI01 › State")
            .is_some_and(|state| state >= 1000.0)
    );
    assert!(
        client
            .traffic
            .iter()
            .any(|line| line.starts_with("PLACER01 · WorkStarted"))
    );
    let placer = client.station("LINE1.SMT.PLACER01").expect("placer");
    assert!(placer.availability.is_some_and(|a| a > 0.5), "{placer:?}");
    assert_eq!(
        placer.request_uri,
        spec.client().url,
        "EndpointConnected said where to send requests"
    );

    // A request to a station, sent where its EndpointConnected said.
    engine.send(Command::Cfx {
        session: CLIENT,
        request: CfxRequest::Request {
            uri: String::new(),
            target: "LINE1.SMT.REFLOW01".into(),
            kind: CfxRequestKind::GetEndpointInformation,
            timeout_ms: 5000,
        },
    });
    engine.until("the endpoint information", |engine| {
        !engine.client.replies.is_empty()
    });
    let (target, kind, result) = &engine.client.replies[0];
    assert_eq!(
        (target.as_str(), *kind),
        ("LINE1.SMT.REFLOW01", CfxRequestKind::GetEndpointInformation)
    );
    let reply = result.as_ref().expect("answered");
    assert!(reply.response.valid, "{:?}", reply.response.issues);
    assert_eq!(
        reply.response.short_name(),
        "GetEndpointInformationResponse"
    );
    engine.until("the station to know its information", |engine| {
        engine
            .client
            .station("LINE1.SMT.REFLOW01")
            .is_some_and(|station| station.friendly_name == "Reflow oven (simulated)")
    });
    assert!(
        engine
            .sim
            .log
            .iter()
            .any(|line| line.starts_with("GetEndpointInformationRequest from VOLTRUS.TOOLS"))
    );

    // A broken message from the simulator arrives with its errors.
    let broken = engine.sim.point("Send a broken message").expect("control");
    engine.send(Command::Write {
        session: SIM,
        point: broken,
        value: 1.0,
    });
    engine.until("the broken message", |engine| {
        engine.client.messages.iter().any(|m| !m.valid)
    });
    let bad = engine
        .client
        .messages
        .iter()
        .find(|m| !m.valid)
        .expect("invalid");
    assert!(bad.count(CfxSeverity::Error) >= 2, "{:?}", bad.issues);
    assert!(
        bad.issues
            .iter()
            .any(|issue| issue.path == "MessageBody.NewState")
    );

    // A fault raised on the oven stops it: the client sees the state and the open fault.
    let open_before = engine.client.value("REFLOW01 › Open faults").unwrap_or(0.0);
    let fault = engine.sim.point("Reflow oven fault").expect("control");
    engine.send(Command::Write {
        session: SIM,
        point: fault,
        value: 1.0,
    });
    engine.until("the oven in repair with its fault", |engine| {
        engine
            .client
            .station("LINE1.SMT.REFLOW01")
            .is_some_and(|station| station.state == Some(5300) && !station.faults.is_empty())
    });
    assert_eq!(
        engine.client.value("REFLOW01 › Open faults"),
        Some(open_before + 1.0)
    );

    // Publishing to the endpoint: a valid envelope goes, one with errors is refused with them.
    engine.send(Command::Cfx {
        session: CLIENT,
        request: CfxRequest::Publish {
            address: "cfx".into(),
            json: r#"{"MessageName":"CFX.Heartbeat","Version":"2.1","TimeStamp":"2026-12-08T11:25:18+07:00","UniqueID":"9a1d2c3b-4e5f-4a6b-8c7d-0e1f2a3b4c5d","Source":"VOLTRUS.TOOLS","MessageBody":{"CFXHandle":"VOLTRUS.TOOLS","HeartbeatFrequency":"00:00:10"}}"#.into(),
        },
    });
    engine.send(Command::Cfx {
        session: CLIENT,
        request: CfxRequest::Publish {
            address: "cfx".into(),
            json: r#"{"MessageName":"CFX.Heartbeat"}"#.into(),
        },
    });
    engine.until("both publishes answered", |engine| {
        engine.client.published.len() >= 2
    });
    assert_eq!(engine.client.published[0].1, Ok(()));
    let refused = engine.client.published[1].1.clone().expect_err("refused");
    assert!(refused.starts_with("Not sent: 3 errors"), "{refused}");

    engine.send(Command::Close { session: CLIENT });
    engine.send(Command::Close { session: SIM });
    engine.until("both closed", |engine| {
        matches!(engine.client.state, Some(SessionState::Closed { .. }))
            && matches!(engine.sim.state, Some(SessionState::Closed { .. }))
    });
}

#[test]
fn a_wrong_password_is_reported_and_retried() {
    let mut engine = Engine::start();
    let spec = CfxSimulatorSpec {
        username: "cfx".into(),
        password: "s3cret".into(),
        ..simulator(free_port())
    };
    engine.send(Command::Open {
        session: SIM,
        spec: SessionSpec::CfxSimulator(Box::new(spec.clone())),
    });
    engine.until("the simulator to listen", |engine| {
        matches!(engine.sim.state, Some(SessionState::Listening { .. }))
    });
    let client = CfxClientSpec {
        password: "wrong".into(),
        ..spec.client()
    };
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CfxClient(Box::new(client)),
    });
    engine.until("the refusal", |engine| {
        matches!(&engine.client.state, Some(SessionState::Reconnecting { reason, .. }) if reason.contains("sign-in refused"))
    });
    assert!(
        engine
            .client
            .log
            .iter()
            .any(|line| line.contains("sign-in refused")),
        "{:?}",
        engine.client.log
    );
    engine.send(Command::Close { session: CLIENT });
    engine.send(Command::Close { session: SIM });
    engine.until("both closed", |engine| {
        matches!(engine.client.state, Some(SessionState::Closed { .. }))
            && matches!(engine.sim.state, Some(SessionState::Closed { .. }))
    });
}

#[test]
fn requests_without_a_session_are_answered_not_connected() {
    let mut engine = Engine::start();
    engine.send(Command::Cfx {
        session: CLIENT,
        request: CfxRequest::Request {
            uri: String::new(),
            target: "X".into(),
            kind: CfxRequestKind::AreYouThere,
            timeout_ms: 1000,
        },
    });
    engine.until("the refusal", |engine| !engine.client.replies.is_empty());
    assert_eq!(engine.client.replies[0].2, Err("Not connected".into()));
}

/// A simulator on AMQPS from its own CA, requiring client certificates.
fn encrypted(port: u16) -> CfxSimulatorSpec {
    let (ca_pem, ca_key) = vt_engine::cfx_tls::new_ca("Session test line").expect("CA");
    CfxSimulatorSpec {
        tls: true,
        ca_pem,
        ca_key,
        require_client_cert: true,
        ..simulator(port)
    }
}

fn open_both(engine: &mut Engine, spec: &CfxSimulatorSpec, client: CfxClientSpec) {
    engine.send(Command::Open {
        session: SIM,
        spec: SessionSpec::CfxSimulator(Box::new(spec.clone())),
    });
    engine.until("the simulator to listen", |engine| {
        matches!(engine.sim.state, Some(SessionState::Listening { .. }))
    });
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CfxClient(Box::new(client)),
    });
}

fn close_both(engine: &mut Engine) {
    engine.send(Command::Close { session: CLIENT });
    engine.send(Command::Close { session: SIM });
    engine.until("both closed", |engine| {
        matches!(engine.client.state, Some(SessionState::Closed { .. }))
            && matches!(engine.sim.state, Some(SessionState::Closed { .. }))
    });
}

#[test]
fn an_encrypted_line_with_client_certificates_runs_and_answers_requests() {
    let mut engine = Engine::start();
    let spec = encrypted(free_port());
    let mut client = spec.client();
    assert!(
        client.url.starts_with("amqps://localhost:"),
        "{}",
        client.url
    );
    vt_engine::cfx_tls::issue_client(&spec, &mut client, "line-1-client").expect("issued");
    open_both(&mut engine, &spec, client);
    engine.until("boards through the encrypted line", |engine| {
        engine
            .client
            .station("LINE1.SMT.AOI01")
            .is_some_and(|station| station.work_completed >= 1)
    });
    assert_eq!(engine.client.state, Some(SessionState::Connected));
    assert!(
        engine
            .sim
            .log
            .iter()
            .any(|line| line.contains("amqps://") && line.contains("client certificates required")),
        "{:?}",
        engine.sim.log
    );
    assert!(
        engine
            .sim
            .log
            .iter()
            .any(|line| line.contains("with the client certificate “line-1-client”")),
        "{:?}",
        engine.sim.log
    );
    // A request goes to the station's amqps:// request address, signed in with the same certificate.
    engine.send(Command::Cfx {
        session: CLIENT,
        request: CfxRequest::Request {
            uri: String::new(),
            target: "LINE1.SMT.PLACER01".into(),
            kind: CfxRequestKind::AreYouThere,
            timeout_ms: 5000,
        },
    });
    engine.until("the answer", |engine| !engine.client.replies.is_empty());
    let reply = engine.client.replies[0]
        .2
        .as_ref()
        .expect("answered over mTLS");
    assert_eq!(reply.response.short_name(), "AreYouThereResponse");
    close_both(&mut engine);
}

#[test]
fn an_encrypted_line_refuses_a_client_without_a_certificate_or_trusting_another_ca() {
    let mut engine = Engine::start();
    let spec = encrypted(free_port());
    // No certificate: the simulator requires one.
    open_both(&mut engine, &spec, spec.client());
    engine.until("the refusal", |engine| {
        matches!(&engine.client.state, Some(SessionState::Reconnecting { reason, .. }) if reason.contains("require a client certificate") || reason.contains("requires a client certificate"))
    });
    engine.until("the simulator to say why", |engine| {
        engine
            .sim
            .log
            .iter()
            .any(|line| line.contains("sent no certificate"))
    });
    engine.send(Command::Close { session: CLIENT });
    engine.until("the client closed", |engine| {
        matches!(engine.client.state, Some(SessionState::Closed { .. }))
    });

    // Trusting another simulator's CA: this one's certificate is not trusted.
    let (other_ca, _) = vt_engine::cfx_tls::new_ca("Another line").expect("CA");
    let mut client = spec.client();
    vt_engine::cfx_tls::issue_client(&spec, &mut client, "line-1-client").expect("issued");
    client.ca_pem = other_ca;
    engine.client = Seen::default();
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::CfxClient(Box::new(client)),
    });
    engine.until("the refusal", |engine| {
        matches!(&engine.client.state, Some(SessionState::Reconnecting { reason, .. }) if reason.contains("does not trust"))
    });
    close_both(&mut engine);
}
