//! An MQTT broker simulator and a client talking over loopback through the
//! engine, the way the app drives them.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use vt_protocol::{
    Command, Event, EventKind, MqttBrokerSpec, MqttClientSpec, MqttQos, MqttSubscription,
    PointInfo, Quality, Reading, SessionId, SessionSpec, SessionState,
};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .expect("a free loopback port")
}

/// What one session has reported so far.
#[derive(Default)]
struct Seen {
    state: Option<SessionState>,
    points: Vec<PointInfo>,
    readings: Vec<Reading>,
    /// Every values frame, oldest first.
    frames: Vec<Vec<Reading>>,
    written: Vec<(u32, Result<(), String>)>,
    published: Vec<(String, Result<(), String>)>,
    locked: Vec<(u32, bool)>,
    traffic: Vec<String>,
    log: Vec<String>,
    errors: u64,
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
            EventKind::Values(frame) => {
                self.readings = frame.readings.clone();
                self.frames.push(frame.readings);
            }
            EventKind::Written { point, result } => self.written.push((point, result)),
            EventKind::Published { topic, result } => self.published.push((topic, result)),
            EventKind::Locked { point, locked } => self.locked.push((point, locked)),
            EventKind::Traffic(frames) => self.traffic.extend(
                frames
                    .into_iter()
                    .map(|frame| format!("{} {}", frame.summary, frame.detail)),
            ),
            EventKind::Log(entry) => self.log.push(entry.message),
            EventKind::Stats(stats) => self.errors = stats.errors,
            _ => {}
        }
    }

    fn point(&self, name: &str) -> Option<&PointInfo> {
        self.points.iter().find(|point| point.name == name)
    }

    fn value(&self, name: &str) -> Option<f64> {
        let point = self.point(name)?;
        let reading = self.readings.get(point.id as usize)?;
        (reading.quality == Quality::Good).then_some(reading.value)
    }
}

struct Engine {
    engine: vt_engine::EngineHandle,
    events: async_channel::Receiver<Event>,
    broker: Seen,
    client: Seen,
}

const BROKER: SessionId = SessionId(1);
const CLIENT: SessionId = SessionId(2);

impl Engine {
    fn start() -> Self {
        let (engine, events) = vt_engine::start().expect("the engine starts");
        Self {
            engine,
            events,
            broker: Seen::default(),
            client: Seen::default(),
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
                "timed out waiting for {what}; the client is {:?} and logged {:?}, the broker logged {:?}",
                self.client.state,
                self.client.log,
                self.broker.log
            );
            match self.events.try_recv() {
                Ok(event) if event.session == BROKER => self.broker.apply(event.kind),
                Ok(event) if event.session == CLIENT => self.client.apply(event.kind),
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

#[test]
fn a_client_watches_and_publishes_to_the_simulated_broker() {
    let mut engine = Engine::start();
    let port = free_port();
    let spec = MqttBrokerSpec {
        port,
        template: Some("sma-inverter".into()),
        prefix: "plant/inverter".into(),
        publish_ms: 100,
        sparkplug: true,
        ..MqttBrokerSpec::default()
    };
    engine.send(Command::Open {
        session: BROKER,
        spec: SessionSpec::MqttBroker(spec.clone()),
    });
    engine.until("the broker to listen and report its points", |engine| {
        matches!(engine.broker.state, Some(SessionState::Listening { .. }))
            && !engine.broker.points.is_empty()
    });
    assert_eq!(
        engine.broker.points.len(),
        20,
        "one point per template value"
    );

    let mut client = spec.client();
    client.subscriptions.push(MqttSubscription {
        filter: "test/#".into(),
        qos: MqttQos::AtLeastOnce,
        json_path: String::new(),
    });
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::MqttClient(client),
    });

    // Plain topics, the JSON nameplate and the Sparkplug metrics (named and
    // given units by the births the client asks for) all become points.
    engine.until("the device's points", |engine| {
        let seen = &engine.client;
        seen.value("plant/inverter/ac_power").is_some()
            && seen.value("plant/inverter/status › online").is_some()
            && seen.value("Simulator/sma-inverter › AC Power").is_some()
    });
    let seen = &engine.client;
    assert_eq!(seen.state, Some(SessionState::Connected));
    let online = seen
        .point("plant/inverter/status › online")
        .expect("nameplate");
    assert!(
        online.boolean && !online.writable,
        "JSON fields are read-only"
    );
    assert_eq!(seen.value("plant/inverter/status › online"), Some(1.0));
    let sparkplug = seen
        .point("Simulator/sma-inverter › AC Power")
        .expect("a Sparkplug metric");
    assert_eq!(sparkplug.unit, "W", "the unit from the birth's engUnit");
    assert_eq!(sparkplug.data_type, "Double");
    let power = seen.value("plant/inverter/ac_power").expect("AC power");
    assert!((0.0..=60_000.0).contains(&power), "AC power {power}");
    assert!(
        seen.log
            .iter()
            .any(|line| line.starts_with("Asked Sparkplug node Voltrus/Simulator")),
        "the client asked the node for its births: {:?}",
        seen.log
    );
    assert!(
        engine
            .broker
            .log
            .iter()
            .any(|line| line.contains("asked for a Sparkplug rebirth")),
        "{:?}",
        engine.broker.log
    );

    // Values move as the simulation runs.
    let ac_power = engine
        .client
        .point("plant/inverter/ac_power")
        .expect("AC power")
        .id as usize;
    let first = engine.client.frames.len();
    engine.until("the values to change", |engine| {
        let frames = &engine.client.frames[first.min(engine.client.frames.len())..];
        frames
            .windows(2)
            .any(|pair| pair[0][ac_power].value != pair[1][ac_power].value)
    });

    // A write publishes to the value's topic; the simulator takes the value
    // and holds it, and the client sees it come back and stay.
    let temperature = engine
        .client
        .point("plant/inverter/temperature")
        .expect("the temperature topic")
        .clone();
    assert!(temperature.writable);
    engine.send(Command::Write {
        session: CLIENT,
        point: temperature.id,
        value: 61.5,
    });
    engine.until("the write to be held", |engine| {
        engine.client.written.contains(&(temperature.id, Ok(())))
            && engine.broker.locked.contains(&(15, true))
    });
    let held = engine.client.frames.len();
    engine.until("several frames after the hold", |engine| {
        engine.client.frames.len() >= held + 8
            && engine.client.value("plant/inverter/temperature") == Some(61.5)
    });
    assert_eq!(
        engine.client.value("plant/inverter/temperature"),
        Some(61.5)
    );

    // Publishing any topic lands on the broker and comes back to the
    // subscriber: a JSON payload's number becomes a point.
    engine.send(Command::Publish {
        session: CLIENT,
        topic: "test/limit".into(),
        payload: r#"{"kw": 42.5, "mode": "eco"}"#.into(),
        qos: MqttQos::AtLeastOnce,
        retain: true,
    });
    // The broker may forward the message to the subscriber before it acknowledges the publish
    // (PUBACK), so wait for both.
    engine.until(
        "the published message to come back and be acknowledged",
        |engine| {
            engine.client.value("test/limit › kw") == Some(42.5)
                && !engine.client.published.is_empty()
        },
    );
    assert_eq!(engine.client.published, [("test/limit".to_owned(), Ok(()))]);
    // The broker reports its traffic on its own tick, which may come later.
    engine.until("the broker to see the publish", |engine| {
        engine
            .broker
            .traffic
            .iter()
            .any(|line| line.starts_with("PUBLISH test/limit") && line.contains("retained"))
    });
    // A topic that is not one to publish to is refused before the wire.
    engine.send(Command::Publish {
        session: CLIENT,
        topic: "test/+".into(),
        payload: "1".into(),
        qos: MqttQos::AtMostOnce,
        retain: false,
    });
    engine.until("the refusal", |engine| engine.client.published.len() == 2);
    assert!(engine.client.published[1].1.is_err());

    // Stopping the broker frees its port at once: it starts again on it,
    // and the client notices the broker went away.
    engine.send(Command::Close { session: BROKER });
    engine.until("the broker to stop", |engine| {
        matches!(
            engine.broker.state,
            Some(SessionState::Closed { error: None })
        )
    });
    engine.until("the client to lose the broker", |engine| {
        matches!(engine.client.state, Some(SessionState::Reconnecting { .. }))
    });
    engine.broker = Seen::default();
    engine.send(Command::Open {
        session: BROKER,
        spec: SessionSpec::MqttBroker(spec),
    });
    engine.until("the broker to listen again", |engine| {
        matches!(engine.broker.state, Some(SessionState::Listening { .. }))
    });
    engine.until("the client to reconnect", |engine| {
        engine.client.state == Some(SessionState::Connected)
    });

    engine.send(Command::Close { session: CLIENT });
    engine.send(Command::Close { session: BROKER });
    engine.until("both to stop", |engine| {
        matches!(engine.client.state, Some(SessionState::Closed { .. }))
            && matches!(engine.broker.state, Some(SessionState::Closed { .. }))
    });
    engine.send(Command::Shutdown);
}

#[test]
fn a_client_without_a_broker_keeps_retrying() {
    let mut engine = Engine::start();
    let mut client = MqttBrokerSpec {
        port: free_port(),
        ..MqttBrokerSpec::default()
    }
    .client();
    client.keep_alive_s = 5;
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::MqttClient(client),
    });
    engine.until("a retry", |engine| {
        matches!(engine.client.state, Some(SessionState::Reconnecting { .. }))
    });
    engine.send(Command::Publish {
        session: CLIENT,
        topic: "a/b".into(),
        payload: "1".into(),
        qos: MqttQos::AtMostOnce,
        retain: false,
    });
    engine.until("the publish to be refused", |engine| {
        !engine.client.published.is_empty()
    });
    assert_eq!(
        engine.client.published[0],
        ("a/b".to_owned(), Err("Not connected".to_owned()))
    );
    engine.send(Command::Close { session: CLIENT });
    engine.until("it to stop", |engine| {
        engine.client.state == Some(SessionState::Closed { error: None })
    });
}

/// A broker that accepts the first connection and then falls silent: no
/// PINGRESP, nothing. Later connections are accepted at the TCP level but
/// never answered, like a broker that hangs or a link that drops packets.
/// Each read or connect then fails only after a timeout, which the client
/// must wait out rather than drop on its next tick.
fn silent_broker() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let port = listener.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        let mut held: Vec<TcpStream> = Vec::new();
        for (index, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { return };
            if index == 0 {
                // CONNECT in, CONNACK (session not present, accepted) out.
                let mut connect = [0u8; 256];
                if stream.read(&mut connect).is_ok() {
                    let _ = stream.write_all(&[0x20, 0x02, 0x00, 0x00]);
                }
                let mut reader = stream.try_clone().expect("a second handle");
                std::thread::spawn(move || {
                    let mut sink = [0u8; 1024];
                    while matches!(reader.read(&mut sink), Ok(read) if read > 0) {}
                });
            }
            held.push(stream);
        }
    });
    port
}

#[test]
fn a_client_notices_a_broker_that_stops_answering() {
    let mut engine = Engine::start();
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::MqttClient(MqttClientSpec {
            port: silent_broker(),
            keep_alive_s: 1,
            subscriptions: Vec::new(),
            ..MqttClientSpec::default()
        }),
    });
    engine.until("the client to connect", |engine| {
        engine.client.state == Some(SessionState::Connected)
    });
    // The missing PINGRESP shows within a couple of keep-alives, well before
    // `until` gives up.
    let connected = Instant::now();
    engine.until("the client to notice the silence", |engine| {
        matches!(engine.client.state, Some(SessionState::Reconnecting { .. }))
    });
    assert!(connected.elapsed() < Duration::from_secs(8));
    assert!(
        engine
            .client
            .log
            .iter()
            .any(|line| line.starts_with("Lost the connection")),
        "the loss is logged: {:?}",
        engine.client.log
    );
    assert_eq!(engine.client.errors, 1);

    // The next attempt connects at the TCP level and hears nothing: it times
    // out, is counted and retried, and the client never claims to be connected.
    engine.until("the attempt to time out", |engine| {
        engine.client.errors >= 2
    });
    assert!(
        matches!(
            engine.client.state,
            Some(SessionState::Connecting | SessionState::Reconnecting { .. })
        ),
        "{:?}",
        engine.client.state
    );

    engine.send(Command::Close { session: CLIENT });
    engine.until("it to stop", |engine| {
        engine.client.state == Some(SessionState::Closed { error: None })
    });
    engine.send(Command::Shutdown);
}

/// CONNECT as MQTT 3.1.1 with a clean session, a keep-alive and a will.
fn connect_packet(client: &str, keep_alive_s: u16, will_topic: &str, will: &str) -> Vec<u8> {
    fn string(out: &mut Vec<u8>, text: &str) {
        out.extend_from_slice(&u16::try_from(text.len()).expect("short").to_be_bytes());
        out.extend_from_slice(text.as_bytes());
    }
    let mut body = Vec::new();
    string(&mut body, "MQTT");
    body.push(4);
    // Clean session and a will at QoS 0, not retained.
    body.push(0x02 | 0x04);
    body.extend_from_slice(&keep_alive_s.to_be_bytes());
    string(&mut body, client);
    string(&mut body, will_topic);
    string(&mut body, will);
    let mut packet = vec![0x10, u8::try_from(body.len()).expect("under 128 bytes")];
    packet.extend(body);
    packet
}

/// A raw client that has connected to the broker and been accepted.
fn raw_client(port: u16, client: &str, keep_alive_s: u16) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("a connection");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("a timeout");
    stream
        .write_all(&connect_packet(
            client,
            keep_alive_s,
            &format!("lost/{client}"),
            "0",
        ))
        .expect("CONNECT sent");
    let mut connack = [0u8; 4];
    stream.read_exact(&mut connack).expect("a CONNACK");
    assert_eq!(connack, [0x20, 0x02, 0x00, 0x00], "accepted");
    stream
}

#[test]
fn the_broker_drops_clients_that_vanish_and_keeps_serving_the_others() {
    let mut engine = Engine::start();
    let port = free_port();
    let spec = MqttBrokerSpec {
        port,
        template: Some("sma-inverter".into()),
        prefix: "plant/inverter".into(),
        publish_ms: 100,
        ..MqttBrokerSpec::default()
    };
    engine.send(Command::Open {
        session: BROKER,
        spec: SessionSpec::MqttBroker(spec.clone()),
    });
    engine.until("the broker to listen", |engine| {
        matches!(engine.broker.state, Some(SessionState::Listening { .. }))
    });
    let mut watcher = spec.client();
    watcher
        .subscriptions
        .push(MqttSubscription::new("lost/#".to_owned()));
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::MqttClient(watcher),
    });
    engine.until("the watcher to read the device", |engine| {
        engine.client.value("plant/inverter/ac_power").is_some()
    });

    // A client whose socket closes without DISCONNECT: the broker drops its
    // session at once and sends its will.
    let abrupt = raw_client(port, "panel-a", 60);
    engine.until("the broker to see panel-a", |engine| {
        engine.broker.log.iter().any(|line| {
            line == &format!(
                "panel-a connected from {}",
                abrupt.local_addr().expect("its address")
            )
        })
    });
    drop(abrupt);
    engine.until("the broker to drop panel-a", |engine| {
        engine
            .broker
            .log
            .iter()
            .any(|line| line.starts_with("panel-a ") && !line.contains("connected"))
    });
    engine.until("panel-a's will", |engine| {
        engine.client.point("lost/panel-a").is_some()
    });

    // A client that falls silent with its socket open (power lost, cable
    // pulled) is dropped once it misses one and a half keep-alives.
    let silent = raw_client(port, "panel-b", 1);
    let started = Instant::now();
    engine.until("the broker to drop panel-b", |engine| {
        engine
            .broker
            .log
            .iter()
            .any(|line| line.starts_with("panel-b ") && !line.contains("connected"))
    });
    assert!(started.elapsed() < Duration::from_secs(10));
    engine.until("panel-b's will", |engine| {
        engine.client.point("lost/panel-b").is_some()
    });

    // The watcher was served all along, and still is.
    assert_eq!(engine.client.state, Some(SessionState::Connected));
    let frames = engine.client.frames.len();
    engine.until("more values", |engine| {
        engine.client.frames.len() > frames + 2
    });

    // Only the watcher is still a client when the broker stops.
    engine.send(Command::Close { session: BROKER });
    engine.until("the broker to stop", |engine| {
        matches!(engine.broker.state, Some(SessionState::Closed { .. }))
    });
    assert!(
        engine
            .broker
            .log
            .iter()
            .any(|line| line == "Stopped; 1 client disconnected"),
        "{:?}",
        engine.broker.log
    );
    drop(silent);
    engine.send(Command::Close { session: CLIENT });
    engine.until("the watcher to stop", |engine| {
        engine.client.state == Some(SessionState::Closed { error: None })
    });
    engine.send(Command::Shutdown);
}

#[test]
fn a_broker_on_a_taken_port_says_so_and_never_listens() {
    let mut engine = Engine::start();
    let taken = TcpListener::bind("127.0.0.1:0").expect("a port to hold");
    let port = taken.local_addr().expect("its address").port();
    engine.send(Command::Open {
        session: BROKER,
        spec: SessionSpec::MqttBroker(MqttBrokerSpec {
            port,
            ..MqttBrokerSpec::default()
        }),
    });
    engine.until("the broker to give up", |engine| {
        assert!(
            !matches!(engine.broker.state, Some(SessionState::Listening { .. })),
            "listening on a taken port"
        );
        matches!(engine.broker.state, Some(SessionState::Closed { .. }))
    });
    assert_eq!(
        engine.broker.state,
        Some(SessionState::Closed {
            error: Some(format!("TCP port {port} is in use by another program")),
        })
    );
    drop(taken);
    engine.send(Command::Shutdown);
}
