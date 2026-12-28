//! Every client must notice a server it has lost, however it is lost, and
//! come back when the server does.
//!
//! Each client talks to the engine's own simulator through a loopback proxy
//! that can, at the test's word:
//! - go silent: connections stay open but nothing passes, and new ones are
//!   accepted and never answered (a server that hangs, a link that drops
//!   packets), so a read or connect fails only after a timeout;
//! - go down: every connection is closed and the port refuses new ones (a
//!   server that stops), which on Windows makes each connect slow to fail.
//!
//! A client that races its reads or connects against a timer and drops them
//! on each tick never sees either failure and stays "Connected" (the MQTT bug
//! fixed in 1.1); these tests catch that for every protocol.

mod common;
use common::free_port;

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use vt_engine::templates;
use vt_protocol::{
    BacnetClientSpec, BacnetDeviceSpec, Command, Dnp3MasterSpec, Dnp3OutstationSpec,
    EnipAdapterSpec, EnipClientSpec, Event, EventKind, FocasClientSpec, FocasProfile,
    FocasSimulatorSpec, LogLevel, ModbusSlaveSpec, MqttBrokerSpec, MqttClientSpec,
    MtconnectAgentSpec, MtconnectClientSpec, MtconnectTemplate, NatsServerSpec, OpcuaNode,
    OpcuaServerSpec, PointInfo, S7ServerSpec, SecsGemClientSpec, SecsGemSimulatorSpec, SessionId,
    SessionSpec, SessionState,
};

const SERVER: SessionId = SessionId(1);
const CLIENT: SessionId = SessionId(2);

/// Longest any one step may take before the test fails. Generous: the
/// bounds that matter are asserted separately, and CI machines are slow.
const STEP: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Forward,
    Silent,
    Down,
}

/// One proxied connection: its sockets, and whether bytes still pass.
struct Link {
    sockets: Vec<TcpStream>,
    alive: Arc<AtomicBool>,
}

#[derive(Default)]
struct Shared {
    mode: Mutex<Option<Mode>>,
    links: Mutex<Vec<Link>>,
    stop: AtomicBool,
    /// Bytes from the server replaced on their way to the client, same length.
    rewrite: Option<Rewrite>,
}

impl Shared {
    fn mode(&self) -> Mode {
        self.mode.lock().expect("the mode").unwrap_or(Mode::Forward)
    }
}

/// A loopback TCP proxy in front of a simulator.
struct Proxy {
    port: u16,
    shared: Arc<Shared>,
}

impl Proxy {
    fn start(upstream: u16) -> Self {
        Self::start_with(upstream, false)
    }

    /// A proxy that also puts its own port for the server's in what the
    /// server says: OPC UA servers name their endpoint URL, port included,
    /// and the client connects to that.
    fn start_announcing_itself(upstream: u16) -> Self {
        Self::start_with(upstream, true)
    }

    fn start_with(upstream: u16, announce: bool) -> Self {
        // A port from the tests' range: while the proxy is down, a socket the
        // system numbers itself could otherwise take its port.
        let listener = TcpListener::bind(("127.0.0.1", free_port())).expect("a proxy listener");
        let port = listener.local_addr().expect("its address").port();
        listener.set_nonblocking(true).expect("non-blocking");
        let rewrite = announce.then(|| {
            let (from, to) = (format!("127.0.0.1:{upstream}"), format!("127.0.0.1:{port}"));
            assert_eq!(from.len(), to.len(), "ports of the same length");
            (from.into_bytes(), to.into_bytes())
        });
        let shared = Arc::new(Shared {
            rewrite,
            ..Shared::default()
        });
        let proxy = Arc::clone(&shared);
        std::thread::spawn(move || {
            let mut listener = Some(listener);
            while !proxy.stop.load(Ordering::SeqCst) {
                if proxy.mode() == Mode::Down {
                    // Nobody listens: connects are refused.
                    listener = None;
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                let Some(open) = &listener else {
                    match TcpListener::bind(("127.0.0.1", port)) {
                        Ok(bound) => {
                            bound.set_nonblocking(true).expect("non-blocking");
                            listener = Some(bound);
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                    continue;
                };
                match open.accept() {
                    Ok((stream, _)) => accept(&proxy, stream, upstream),
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Self { port, shared }
    }

    fn set(&self, mode: Mode) {
        *self.shared.mode.lock().expect("the mode") = Some(mode);
        let mut links = self.shared.links.lock().expect("the links");
        match mode {
            Mode::Forward => {}
            Mode::Silent => {
                for link in links.iter() {
                    link.alive.store(false, Ordering::SeqCst);
                }
            }
            Mode::Down => {
                for link in links.drain(..) {
                    link.alive.store(false, Ordering::SeqCst);
                    for socket in link.sockets {
                        let _ = socket.shutdown(Shutdown::Both);
                    }
                }
            }
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.set(Mode::Down);
    }
}

fn accept(shared: &Shared, client: TcpStream, upstream: u16) {
    let _ = client.set_nonblocking(false);
    let _ = client.set_nodelay(true);
    let mut links = shared.links.lock().expect("the links");
    let mode = shared.mode();
    if mode == Mode::Down {
        let _ = client.shutdown(Shutdown::Both);
        return;
    }
    let alive = Arc::new(AtomicBool::new(mode == Mode::Forward));
    let server = if mode == Mode::Forward {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], upstream));
        match TcpStream::connect_timeout(&address, Duration::from_secs(5)) {
            Ok(server) => {
                let _ = server.set_nodelay(true);
                Some(server)
            }
            Err(_) => {
                let _ = client.shutdown(Shutdown::Both);
                return;
            }
        }
    } else {
        // Accepted, and never answered.
        None
    };
    let mut sockets = vec![client.try_clone().expect("a second handle")];
    match server {
        Some(server) => {
            sockets.push(server.try_clone().expect("a second handle"));
            let (to_server, to_client) = (
                server.try_clone().expect("a second handle"),
                client.try_clone().expect("a second handle"),
            );
            let up = Arc::clone(&alive);
            std::thread::spawn(move || pump(client, to_server, &up, Toward::Server));
            let down = Arc::clone(&alive);
            let rewrite = shared.rewrite.clone();
            std::thread::spawn(move || pump(server, to_client, &down, Toward::Client(rewrite)));
        }
        None => {
            let drained = Arc::clone(&alive);
            std::thread::spawn(move || drain(client, &drained));
        }
    }
    links.push(Link { sockets, alive });
}

/// Which way a pump copies.
enum Toward {
    Server,
    /// What goes to the client, with the rewrite of it, if any.
    Client(Option<Rewrite>),
}

/// Bytes replaced, and what replaces them (same length).
type Rewrite = (Vec<u8>, Vec<u8>);

/// Copy bytes while the link is alive; swallow them once it is not. A
/// client is never told the server went silent: it must find out itself.
fn pump(mut from: TcpStream, mut to: TcpStream, alive: &AtomicBool, toward: Toward) {
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match from.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let chunk = &mut buffer[..read];
                if let Toward::Client(Some((from, to))) = &toward {
                    replace(chunk, from, to);
                }
                if alive.load(Ordering::SeqCst) && to.write_all(chunk).is_err() {
                    break;
                }
            }
        }
    }
    if alive.load(Ordering::SeqCst) || matches!(toward, Toward::Server) {
        let _ = to.shutdown(Shutdown::Both);
    }
}

fn replace(chunk: &mut [u8], from: &[u8], to: &[u8]) {
    let mut at = 0;
    while at + from.len() <= chunk.len() {
        if &chunk[at..at + from.len()] == from {
            chunk[at..at + from.len()].copy_from_slice(to);
            at += from.len();
        } else {
            at += 1;
        }
    }
}

fn drain(mut from: TcpStream, _alive: &AtomicBool) {
    let mut buffer = [0u8; 4096];
    while matches!(from.read(&mut buffer), Ok(read) if read > 0) {}
}

/// What one session has reported so far.
#[derive(Default)]
struct Seen {
    state: Option<SessionState>,
    points: Vec<PointInfo>,
    errors: u64,
    log: Vec<(LogLevel, String)>,
    /// Reconnecting states reported, one per lost link or failed attempt.
    reconnecting: u32,
}

impl Seen {
    fn apply(&mut self, kind: EventKind) {
        match kind {
            EventKind::State(state) => {
                if matches!(state, SessionState::Reconnecting { .. }) {
                    self.reconnecting += 1;
                }
                self.state = Some(state);
            }
            EventKind::Points(points) => self.points = points,
            EventKind::Stats(stats) => self.errors = self.errors.max(stats.errors),
            EventKind::Log(entry) => self.log.push((entry.level, entry.message)),
            _ => {}
        }
    }

    fn connected(&self) -> bool {
        self.state == Some(SessionState::Connected)
    }

    fn last_lines(&self) -> &[(LogLevel, String)] {
        &self.log[self.log.len().saturating_sub(6)..]
    }

    /// Warnings and errors logged after the first `since` lines.
    fn problems_since(&self, since: usize) -> Vec<&str> {
        self.log
            .iter()
            .skip(since)
            .filter(|(level, _)| *level != LogLevel::Info)
            .map(|(_, line)| line.as_str())
            .collect()
    }
}

struct Engine {
    engine: vt_engine::EngineHandle,
    events: async_channel::Receiver<Event>,
    server: Seen,
    client: Seen,
}

impl Engine {
    fn start() -> Self {
        let (engine, events) = vt_engine::start().expect("the engine starts");
        Self {
            engine,
            events,
            server: Seen::default(),
            client: Seen::default(),
        }
    }

    fn send(&self, command: Command) {
        assert!(self.engine.send(command), "the engine is running");
    }

    /// Take events until `done` holds, or fail after `limit`.
    fn until_within(&mut self, limit: Duration, what: &str, mut done: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + limit;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; the client is {:?} and last logged {:?}, the server is {:?} and last logged {:?}",
                self.client.state,
                self.client.last_lines(),
                self.server.state,
                self.server.last_lines()
            );
            match self.events.recv_blocking_timeout() {
                Some(event) if event.session == SERVER => self.server.apply(event.kind),
                Some(event) if event.session == CLIENT => self.client.apply(event.kind),
                _ => {}
            }
        }
    }

    fn until(&mut self, what: &str, done: impl FnMut(&Self) -> bool) {
        self.until_within(STEP, what, done);
    }
}

trait RecvTimeout {
    fn recv_blocking_timeout(&self) -> Option<Event>;
}

impl RecvTimeout for async_channel::Receiver<Event> {
    fn recv_blocking_timeout(&self) -> Option<Event> {
        match self.try_recv() {
            Ok(event) => Some(event),
            Err(_) => {
                std::thread::sleep(Duration::from_millis(10));
                None
            }
        }
    }
}

/// Builds the client of the proxy's port from what the simulator reported.
type ClientOf = dyn Fn(u16, &Seen) -> SessionSpec;

/// One protocol's simulator and client, and how quickly its client must
/// notice a silent server (each protocol's own timeouts set that).
struct Case {
    name: &'static str,
    server: Box<dyn Fn(u16) -> SessionSpec>,
    client: Box<ClientOf>,
    silent_within: Duration,
    /// The server names its own address and port to the client.
    announces: bool,
}

/// How quickly a client must notice that its server closed the connection.
const CLOSED_WITHIN: Duration = Duration::from_secs(10);

fn lose_and_regain(case: &Case) {
    let mut engine = Engine::start();
    let port = free_port();
    engine.send(Command::Open {
        session: SERVER,
        spec: (case.server)(port),
    });
    engine.until("the simulator to listen", |engine| {
        matches!(engine.server.state, Some(SessionState::Listening { .. }))
    });
    // Simulators report their points right after they listen.
    engine.until_within(Duration::from_secs(5), "the simulator's points", |engine| {
        !engine.server.points.is_empty()
    });
    let proxy = if case.announces {
        Proxy::start_announcing_itself(port)
    } else {
        Proxy::start(port)
    };
    engine.send(Command::Open {
        session: CLIENT,
        spec: (case.client)(proxy.port, &engine.server),
    });
    engine.until("the client to connect", |engine| engine.client.connected());
    // Let it settle: subscriptions made, a few polls answered.
    let settle = Instant::now() + Duration::from_secs(1);
    engine.until("a second", |_| Instant::now() >= settle);
    assert!(engine.client.connected(), "{:?}", engine.client.state);

    // (a) The server goes silent.
    let silent = lost(
        &mut engine,
        &proxy,
        Mode::Silent,
        case.silent_within,
        case.name,
    );
    proxy.set(Mode::Forward);
    engine.until("the client to reconnect after the silence", |engine| {
        engine.client.connected()
    });

    // (b) The server goes away: connections closed, connects refused.
    let closed = lost(&mut engine, &proxy, Mode::Down, CLOSED_WITHIN, case.name);
    // At least one more attempt fails against the refusing port before the
    // server comes back.
    let failed = engine.client.reconnecting;
    engine.until("a refused attempt", |engine| {
        engine.client.reconnecting > failed
    });
    proxy.set(Mode::Forward);
    engine.until("the client to reconnect after the outage", |engine| {
        engine.client.connected()
    });
    eprintln!(
        "{}: a silent server noticed in {:.1} s, a closed one in {:.1} s",
        case.name,
        silent.as_secs_f64(),
        closed.as_secs_f64()
    );

    engine.send(Command::Close { session: CLIENT });
    engine.until("the client to stop", |engine| {
        matches!(engine.client.state, Some(SessionState::Closed { .. }))
    });
    engine.send(Command::Close { session: SERVER });
    engine.until("the simulator to stop", |engine| {
        matches!(engine.server.state, Some(SessionState::Closed { .. }))
    });
    engine.send(Command::Shutdown);
}

/// Put the proxy in `mode` and wait for the client to leave Connected, then
/// for the loss to be counted or logged. Returns how long noticing took.
fn lost(engine: &mut Engine, proxy: &Proxy, mode: Mode, within: Duration, name: &str) -> Duration {
    let errors = engine.client.errors;
    let lines = engine.client.log.len();
    let started = Instant::now();
    proxy.set(mode);
    engine.until(
        &format!("{name} to notice the server is {mode:?}"),
        |engine| !engine.client.connected(),
    );
    let noticed = started.elapsed();
    assert!(
        noticed < within,
        "{name} took {noticed:?} to notice the server is {mode:?}, more than {within:?}; it last logged {:?}",
        engine.client.last_lines()
    );
    assert!(
        matches!(
            engine.client.state,
            Some(SessionState::Reconnecting { .. } | SessionState::Connecting)
        ),
        "{name} keeps trying: {:?}",
        engine.client.state
    );
    engine.until_within(
        Duration::from_secs(15),
        &format!("{name} to count or log the loss"),
        |engine| engine.client.errors > errors || !engine.client.problems_since(lines).is_empty(),
    );
    noticed
}

#[test]
fn modbus_tcp() {
    let profile = templates::find_modbus("pm5560").expect("the PM5560 template");
    lose_and_regain(&Case {
        name: "Modbus TCP",
        server: Box::new(move |port| {
            SessionSpec::ModbusSlave(ModbusSlaveSpec {
                port,
                template: Some(profile.id.clone()),
                ..ModbusSlaveSpec::default()
            })
        }),
        client: Box::new(move |port, _| {
            let mut spec = templates::master_for(profile, "127.0.0.1", port, 1);
            spec.poll_ms = 200;
            SessionSpec::ModbusMaster(spec)
        }),
        // Three timed-out polls of the default 2 s timeout.
        silent_within: Duration::from_secs(15),
        announces: false,
    });
}

#[test]
fn mqtt() {
    lose_and_regain(&Case {
        name: "MQTT",
        server: Box::new(|port| {
            SessionSpec::MqttBroker(MqttBrokerSpec {
                port,
                template: Some("sma-inverter".into()),
                publish_ms: 200,
                ..MqttBrokerSpec::default()
            })
        }),
        client: Box::new(|port, _| {
            SessionSpec::MqttClient(MqttClientSpec {
                keep_alive_s: 2,
                ..MqttBrokerSpec {
                    port,
                    ..MqttBrokerSpec::default()
                }
                .client()
            })
        }),
        // A missing PINGRESP shows within about two keep-alives.
        silent_within: Duration::from_secs(15),
        announces: false,
    });
}

static PKI: Once = Once::new();

#[test]
fn opc_ua() {
    PKI.call_once(|| {
        let root =
            std::env::temp_dir().join(format!("vt-engine-lost-servers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        vt_engine::opcua::set_pki_root(root);
    });
    lose_and_regain(&Case {
        name: "OPC UA",
        server: Box::new(|port| {
            SessionSpec::OpcuaServer(OpcuaServerSpec {
                port,
                ..OpcuaServerSpec::default()
            })
        }),
        client: Box::new(|port, server| {
            let node = OpcuaNode::new(server.points[0].address.clone(), "");
            let mut spec = OpcuaServerSpec {
                port,
                ..OpcuaServerSpec::default()
            }
            .client(vec![node]);
            spec.publishing_ms = 100;
            spec.sampling_ms = 50;
            SessionSpec::OpcuaClient(spec)
        }),
        // Quiet for 3 s, then a direct read that may wait 10 s.
        silent_within: Duration::from_secs(20),
        announces: true,
    });
}

#[test]
fn s7() {
    let template = templates::find_s7("motor").expect("the motor template");
    lose_and_regain(&Case {
        name: "S7",
        server: Box::new(move |port| {
            SessionSpec::S7Server(S7ServerSpec {
                port,
                template: template.id.clone(),
                ..S7ServerSpec::default()
            })
        }),
        client: Box::new(move |port, _| {
            SessionSpec::S7Client(vt_protocol::S7ClientSpec {
                poll_ms: 200,
                ..templates::s7_client_for(template, "127.0.0.1", port)
            })
        }),
        silent_within: Duration::from_secs(20),
        announces: false,
    });
}

#[test]
fn ethernet_ip() {
    lose_and_regain(&Case {
        name: "EtherNet/IP",
        server: Box::new(|port| {
            SessionSpec::EnipAdapter(EnipAdapterSpec {
                port,
                template: "tank".into(),
                ..EnipAdapterSpec::default()
            })
        }),
        client: Box::new(|port, _| {
            SessionSpec::EnipClient(EnipClientSpec {
                host: "127.0.0.1".into(),
                port,
                poll_ms: 200,
                ..EnipClientSpec::default()
            })
        }),
        silent_within: Duration::from_secs(20),
        announces: false,
    });
}

#[test]
fn dnp3() {
    let plant = templates::find_dnp3("feeder").expect("the feeder plant");
    lose_and_regain(&Case {
        name: "DNP3",
        server: Box::new(|port| {
            SessionSpec::Dnp3Outstation(Dnp3OutstationSpec {
                bind: "127.0.0.1".into(),
                port,
                ..Dnp3OutstationSpec::default()
            })
        }),
        client: Box::new(move |port, _| {
            SessionSpec::Dnp3Master(Dnp3MasterSpec {
                event_ms: 200,
                ..templates::dnp3_master_for(plant, "127.0.0.1", port, 10, 1)
            })
        }),
        silent_within: Duration::from_secs(20),
        announces: false,
    });
}

#[test]
fn nats() {
    lose_and_regain(&Case {
        name: "NATS",
        server: Box::new(|port| {
            SessionSpec::NatsServer(NatsServerSpec {
                port,
                publish_ms: 200,
                ..NatsServerSpec::default()
            })
        }),
        client: Box::new(|port, _| {
            SessionSpec::NatsClient(
                NatsServerSpec {
                    port,
                    ..NatsServerSpec::default()
                }
                .client(),
            )
        }),
        silent_within: Duration::from_secs(20),
        announces: false,
    });
}

#[test]
fn mtconnect() {
    lose_and_regain(&Case {
        name: "MTConnect",
        server: Box::new(|port| {
            SessionSpec::MtconnectAgent(MtconnectAgentSpec {
                port,
                template: MtconnectTemplate::Vmc,
                ..MtconnectAgentSpec::default()
            })
        }),
        client: Box::new(|port, _| {
            SessionSpec::MtconnectClient(MtconnectClientSpec {
                interval_ms: 200,
                ..templates::mtconnect_client_for("127.0.0.1", port)
            })
        }),
        silent_within: Duration::from_secs(20),
        announces: false,
    });
}

#[test]
fn focas() {
    lose_and_regain(&Case {
        name: "FOCAS",
        server: Box::new(|port| {
            SessionSpec::FocasSimulator(FocasSimulatorSpec {
                port,
                profile: FocasProfile::Series31iB,
                ..FocasSimulatorSpec::default()
            })
        }),
        client: Box::new(|port, _| {
            SessionSpec::FocasClient(FocasClientSpec {
                poll_ms: 200,
                ..templates::focas_client_for("127.0.0.1", port)
            })
        }),
        silent_within: Duration::from_secs(20),
        announces: false,
    });
}

#[test]
fn secs_gem() {
    lose_and_regain(&Case {
        name: "SECS/GEM",
        server: Box::new(|port| {
            SessionSpec::SecsGemSimulator(SecsGemSimulatorSpec {
                port,
                run: false,
                ..SecsGemSimulatorSpec::default()
            })
        }),
        client: Box::new(|port, _| {
            SessionSpec::SecsGemClient(SecsGemClientSpec {
                poll_ms: 200,
                ..templates::secsgem_client_for("127.0.0.1", port, 0)
            })
        }),
        // T3 timeouts leave the link up; the linktest every 30 s (T6 5 s) finds it dead.
        silent_within: Duration::from_secs(50),
        announces: false,
    });
}

/// BACnet/IP is UDP: there is no connection to lose, only answers that stop
/// coming. The client must stop calling its values good and say why, whether
/// the port is held by something that never answers or by nothing at all
/// (where Windows reports the ICMP "port unreachable" as a reset on the
/// client's socket), and pick up again when the device returns.
#[test]
fn bacnet() {
    let mut engine = Engine::start();
    let port = free_port();
    let device = || {
        SessionSpec::BacnetDevice(BacnetDeviceSpec {
            port,
            device_instance: 2001,
            ..BacnetDeviceSpec::default()
        })
    };
    engine.send(Command::Open {
        session: SERVER,
        spec: device(),
    });
    engine.until("the device to listen", |engine| {
        matches!(engine.server.state, Some(SessionState::Listening { .. }))
    });
    engine.send(Command::Open {
        session: CLIENT,
        spec: SessionSpec::BacnetClient(BacnetClientSpec {
            host: "127.0.0.1".into(),
            port,
            device_instance: Some(2001),
            poll_ms: 200,
            cov: true,
            ..BacnetClientSpec::default()
        }),
    });
    engine.until("the client to connect", |engine| engine.client.connected());
    let settle = Instant::now() + Duration::from_secs(1);
    engine.until("a second", |_| Instant::now() >= settle);

    let mut times = Vec::new();
    for silent in [true, false] {
        let errors = engine.client.errors;
        let lines = engine.client.log.len();
        engine.send(Command::Close { session: SERVER });
        engine.until("the device to stop", |engine| {
            matches!(engine.server.state, Some(SessionState::Closed { .. }))
        });
        // Something holds the port and never answers, or nothing does.
        let mute = silent.then(|| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match UdpSocket::bind(("0.0.0.0", port)) {
                    Ok(socket) => break socket,
                    Err(error) => assert!(Instant::now() < deadline, "rebinding: {error}"),
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let started = Instant::now();
        engine.until("the client to notice the device is gone", |engine| {
            !engine.client.connected()
        });
        let noticed = started.elapsed();
        assert!(
            noticed < Duration::from_secs(20),
            "took {noticed:?} to notice"
        );
        assert!(
            matches!(
                engine.client.state,
                Some(SessionState::Reconnecting { .. } | SessionState::Connecting)
            ),
            "{:?}",
            engine.client.state
        );
        engine.until_within(
            Duration::from_secs(15),
            "the loss to be counted or logged",
            |engine| {
                engine.client.errors > errors || !engine.client.problems_since(lines).is_empty()
            },
        );
        let failed = engine.client.reconnecting;
        engine.until("another attempt to fail", |engine| {
            engine.client.reconnecting > failed
        });
        drop(mute);
        engine.server = Seen::default();
        engine.send(Command::Open {
            session: SERVER,
            spec: device(),
        });
        engine.until("the device to listen again", |engine| {
            matches!(engine.server.state, Some(SessionState::Listening { .. }))
        });
        engine.until("the client to come back", |engine| {
            engine.client.connected()
        });
        times.push(noticed);
    }
    eprintln!(
        "BACnet/IP: a mute device noticed in {:.1} s, a missing one in {:.1} s",
        times[0].as_secs_f64(),
        times[1].as_secs_f64()
    );

    engine.send(Command::Close { session: CLIENT });
    engine.until("the client to stop", |engine| {
        matches!(engine.client.state, Some(SessionState::Closed { .. }))
    });
    engine.send(Command::Close { session: SERVER });
    engine.send(Command::Shutdown);
}

/// The proxy itself: bytes pass, then stop, then the port refuses.
#[test]
fn the_proxy_goes_silent_and_down() {
    let upstream = TcpListener::bind("127.0.0.1:0").expect("an upstream");
    let port = upstream.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        for stream in upstream.incoming() {
            let Ok(mut stream) = stream else { return };
            std::thread::spawn(move || {
                let mut buffer = [0u8; 64];
                while let Ok(read @ 1..) = stream.read(&mut buffer) {
                    if stream.write_all(&buffer[..read]).is_err() {
                        return;
                    }
                }
            });
        }
    });
    let proxy = Proxy::start(port);
    let mut client = TcpStream::connect(("127.0.0.1", proxy.port)).expect("a connection");
    client
        .set_read_timeout(Some(Duration::from_millis(500)))
        .expect("a timeout");
    let mut echo = [0u8; 4];
    client.write_all(b"ping").expect("sent");
    client.read_exact(&mut echo).expect("echoed");
    assert_eq!(&echo, b"ping");

    proxy.set(Mode::Silent);
    client.write_all(b"ping").expect("sent");
    assert!(client.read(&mut echo).is_err(), "no answer, no close");
    let mut held = TcpStream::connect(("127.0.0.1", proxy.port)).expect("accepted");
    held.set_read_timeout(Some(Duration::from_millis(300)))
        .expect("a timeout");
    held.write_all(b"ping").expect("sent");
    assert!(held.read(&mut echo).is_err(), "accepted, never answered");

    proxy.set(Mode::Down);
    assert!(matches!(client.read(&mut echo), Ok(0) | Err(_)));
    let deadline = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(("127.0.0.1", proxy.port)).is_ok() {
        assert!(Instant::now() < deadline, "the port refuses");
        std::thread::sleep(Duration::from_millis(20));
    }

    proxy.set(Mode::Forward);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut again = loop {
        if let Ok(stream) = TcpStream::connect(("127.0.0.1", proxy.port)) {
            break stream;
        }
        assert!(Instant::now() < deadline, "the port opens again");
        std::thread::sleep(Duration::from_millis(20));
    };
    again
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("a timeout");
    again.write_all(b"pong").expect("sent");
    again.read_exact(&mut echo).expect("echoed");
    assert_eq!(&echo, b"pong");
}
