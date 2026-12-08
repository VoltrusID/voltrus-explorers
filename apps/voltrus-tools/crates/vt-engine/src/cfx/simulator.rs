//! Plays an SMT line as IPC-CFX endpoints: `mt-cfx`'s simulated placer, reflow oven and AOI served on its AMQP
//! endpoint. A client that attaches a receiver gets every message the line publishes; requests to a station's
//! handle are answered as the SDK's endpoint answers them.
//!
//! Points are the line's controls (run, a fault on each station, the AOI's fail rate, the placer's drift, random
//! faults, one broken message on demand) and then each station as a client sees it.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::time::Duration;

use mt_cfx::amqp::{Endpoint, EndpointOptions, MessageInfo, PeerEvent};
use mt_cfx::sim::{Line, LineOptions, Machine, broken_message};
use mt_cfx::station::Stations;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use vt_protocol::{
    CfxEvent, CfxMessage, CfxSimulatorSpec, Direction, LogLevel, PointInfo, Quality, Reading,
    SessionState, Stats, ValueFrame,
};

use super::{STATION_POINTS, message, sent, snapshot, station_points};
use crate::Control;
use crate::cnc::{fail, until_closed};
use crate::emit::{Emitter, now_ms};

/// How often the line advances and the app hears of it.
pub(crate) const TICK: Duration = Duration::from_millis(250);
const BIND_RETRY: Duration = Duration::from_secs(2);
/// How long the line waits for a first client before it starts anyway.
const START_ANYWAY: Duration = Duration::from_secs(10);
const BIND_RETRY_STEP: Duration = Duration::from_millis(100);

/// The control and status points, in order, before the stations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineControl {
    Running,
    PlacerFault,
    ReflowFault,
    AoiFault,
    AoiFailRate,
    PlacerDrift,
    RandomFaults,
    BrokenMessage,
    Boards,
    Subscribers,
}

const CONTROLS: [LineControl; 10] = [
    LineControl::Running,
    LineControl::PlacerFault,
    LineControl::ReflowFault,
    LineControl::AoiFault,
    LineControl::AoiFailRate,
    LineControl::PlacerDrift,
    LineControl::RandomFaults,
    LineControl::BrokenMessage,
    LineControl::Boards,
    LineControl::Subscribers,
];

impl LineControl {
    fn info(self, id: u32) -> PointInfo {
        let (name, data_type, unit, writable, boolean) = match self {
            Self::Running => ("Line running", "Control", "", true, true),
            Self::PlacerFault => ("Placer fault", "Control", "", true, true),
            Self::ReflowFault => ("Reflow oven fault", "Control", "", true, true),
            Self::AoiFault => ("AOI fault", "Control", "", true, true),
            Self::AoiFailRate => ("AOI fail rate", "Percent", "%", true, false),
            Self::PlacerDrift => ("Placer drift per board", "Milliseconds", "ms", true, false),
            Self::RandomFaults => ("Random faults", "Control", "", true, true),
            Self::BrokenMessage => ("Send a broken message", "Control", "", true, true),
            Self::Boards => ("Boards in", "Count", "", false, false),
            Self::Subscribers => ("Subscribers", "Count", "", false, false),
        };
        PointInfo {
            id,
            name: name.into(),
            address: "line".into(),
            data_type: data_type.into(),
            unit: unit.into(),
            writable,
            boolean,
            states: Vec::new(),
        }
    }

    fn machine(self) -> Option<Machine> {
        match self {
            Self::PlacerFault => Some(Machine::Placer),
            Self::ReflowFault => Some(Machine::Reflow),
            Self::AoiFault => Some(Machine::Aoi),
            _ => None,
        }
    }
}

fn good(value: f64) -> Reading {
    Reading {
        value,
        raw: [0; 4],
        raw_len: 0,
        quality: Quality::Good,
    }
}

fn now() -> i64 {
    i64::try_from(now_ms()).unwrap_or(i64::MAX)
}

struct Sim {
    line: Line,
    endpoint: Endpoint,
    stations: Stations,
    order: Vec<String>,
    pending: Vec<CfxMessage>,
    random_faults: bool,
    broken: u64,
    stats: Stats,
}

impl Sim {
    fn publish(&mut self, envelopes: Vec<mt_cfx::Envelope>) {
        for envelope in envelopes {
            self.endpoint.publish(&envelope);
            self.stations.apply(&envelope);
            self.stats.frames += 1;
            self.pending
                .push(sent(&envelope, CfxSimulatorSpec::EVENTS_ADDRESS));
        }
    }

    fn readings(&self) -> Vec<Reading> {
        let options = self.line.options();
        let mut readings: Vec<Reading> = CONTROLS
            .iter()
            .map(|control| match control {
                LineControl::Running => good(f64::from(u8::from(self.line.is_running()))),
                LineControl::AoiFailRate => good(options.aoi_fail_rate * 100.0),
                LineControl::PlacerDrift => good(options.placer_drift_ms as f64),
                LineControl::RandomFaults => good(f64::from(u8::from(self.random_faults))),
                LineControl::BrokenMessage => good(0.0),
                LineControl::Boards => good(self.line.boards() as f64),
                LineControl::Subscribers => good(self.endpoint.subscribers() as f64),
                other => good(f64::from(u8::from(
                    other
                        .machine()
                        .is_some_and(|machine| self.line.has_manual_fault(machine)),
                ))),
            })
            .collect();
        let (_, stations) = snapshot(&self.stations, &self.order, now());
        readings.extend(stations);
        readings
    }

    fn write(&mut self, point: u32, value: f64, out: &Emitter) -> Result<(), String> {
        let Some(control) = usize::try_from(point)
            .ok()
            .and_then(|i| CONTROLS.get(i).copied())
        else {
            return Err(
                "The stations' points are what a client sees; write the line's controls".into(),
            );
        };
        let on = value != 0.0;
        let at = now();
        match control {
            LineControl::Running => {
                self.line.set_running(on);
                out.log(
                    LogLevel::Info,
                    if on {
                        "Line running"
                    } else {
                        "Line stopped feeding boards"
                    },
                );
            }
            LineControl::PlacerFault | LineControl::ReflowFault | LineControl::AoiFault => {
                let machine = control.machine().unwrap_or(Machine::Reflow);
                let envelopes = if on {
                    self.line.raise_manual_fault(machine, at)
                } else {
                    self.line.clear_manual_fault(machine, at)
                };
                out.log(
                    LogLevel::Info,
                    format!(
                        "{} {}",
                        if on {
                            "Fault raised on"
                        } else {
                            "Fault cleared on"
                        },
                        self.line.handle(machine)
                    ),
                );
                self.publish(envelopes);
            }
            LineControl::AoiFailRate => {
                if !(0.0..=100.0).contains(&value) {
                    return Err("The fail rate is a share from 0 to 100 %".into());
                }
                self.line.set_aoi_fail_rate(value / 100.0);
            }
            LineControl::PlacerDrift => {
                if !(0.0..=2000.0).contains(&value) {
                    return Err("The drift is 0 to 2000 ms per board".into());
                }
                self.line.set_placer_drift_ms(value.round() as u64);
            }
            LineControl::RandomFaults => {
                self.random_faults = on;
                self.line.set_random_faults(on);
            }
            LineControl::BrokenMessage => {
                if on {
                    let handle = self.line.handle(Machine::Reflow);
                    let (json, name, what) = broken_message(self.broken, &handle, at);
                    self.broken += 1;
                    self.endpoint.publish_text(&json, &handle, name);
                    let decoded = mt_cfx::decode(&json).remove(0);
                    let info = MessageInfo {
                        subject: Some(format!("{handle}.{name}")),
                        size: json.len(),
                        ..MessageInfo::default()
                    };
                    self.pending.push(message(
                        &decoded,
                        &info,
                        Direction::Tx,
                        CfxSimulatorSpec::EVENTS_ADDRESS,
                    ));
                    out.log(LogLevel::Warn, format!("Sent a broken {name}: {what}"));
                }
            }
            LineControl::Boards | LineControl::Subscribers => {
                return Err("This point is read-only".into());
            }
        }
        Ok(())
    }
}

/// Bind the endpoint, retrying while a closing session still holds the port. `Ok(None)`: the app closed it.
async fn bind(
    options: &EndpointOptions,
    control: &mut mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) -> Result<Option<(Endpoint, mpsc::UnboundedReceiver<PeerEvent>)>, std::io::Error> {
    let deadline = Instant::now() + BIND_RETRY;
    loop {
        match Endpoint::bind(options.clone()).await {
            Ok(bound) => return Ok(Some(bound)),
            Err(error) if error.kind() == ErrorKind::AddrInUse && Instant::now() < deadline => {}
            Err(error) => return Err(error),
        }
        tokio::select! {
            () = tokio::time::sleep(BIND_RETRY_STEP) => {}
            () = until_closed(control, out, "The simulator is not running yet") => return Ok(None),
        }
    }
}

fn bind_error(spec: &CfxSimulatorSpec, error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::AddrInUse => format!(
            "TCP port {} is in use by another program (a local broker?). Stop it, or give the simulator another port",
            spec.port
        ),
        ErrorKind::PermissionDenied => format!(
            "{} does not let the app listen on TCP port {}. Use a port above 1023, e.g. 5673",
            vt_protocol::THIS_COMPUTER_TITLE,
            spec.port
        ),
        ErrorKind::AddrNotAvailable => format!("{} is not an address of this computer", spec.bind),
        _ => format!("Cannot listen on {}:{}: {error}", spec.bind, spec.port),
    }
}

pub(crate) async fn run(
    spec: CfxSimulatorSpec,
    mut control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    let host = if spec.bind.contains(':') && !spec.bind.starts_with('[') {
        format!("[{}]", spec.bind)
    } else {
        spec.bind.clone()
    };
    let address: SocketAddr = match format!("{host}:{}", spec.port).parse() {
        Ok(address) => address,
        Err(_) => {
            fail(
                out,
                format!("{} is not an IP address to listen on", spec.bind),
            );
            return;
        }
    };
    let shown = spec.client();
    let line = Line::new(LineOptions {
        prefix: spec.prefix.trim().to_owned(),
        request_uri: shown.url.clone(),
        takt_ms: spec.takt_ms.max(CfxSimulatorSpec::MIN_TAKT_MS),
        seed: u64::try_from(now()).unwrap_or(1),
        ..LineOptions::default()
    });
    let tls = if spec.tls {
        match super::tls::server_tls(&spec) {
            Ok(tls) => Some(tls),
            Err(error) => {
                fail(out, error);
                return;
            }
        }
    } else {
        None
    };
    let tls_summary = tls.as_ref().map(|tls| {
        format!(
            "; TLS with {}'s certificate{}{}",
            tls.subject,
            if spec.own_certificate() {
                String::new()
            } else {
                format!(
                    " from the simulator's CA (SHA-256 {})",
                    super::tls::fingerprint(&spec.ca_pem)
                )
            },
            match tls.client_certificates {
                mt_cfx::amqp::ClientCertificates::Required => ", client certificates required",
                mt_cfx::amqp::ClientCertificates::Optional => ", client certificates taken",
                mt_cfx::amqp::ClientCertificates::NotAsked => "",
            }
        )
    });
    let options = EndpointOptions {
        bind: address,
        handles: line.handles(),
        credentials: (!spec.username.trim().is_empty())
            .then(|| (spec.username.trim().to_owned(), spec.password.clone())),
        container_id: format!("voltrus-cfx-sim-{}", spec.port),
        tls,
    };
    let (endpoint, mut events) = match bind(&options, &mut control, out).await {
        Ok(Some(bound)) => bound,
        Ok(None) => {
            out.state(SessionState::Closed { error: None });
            return;
        }
        Err(error) => {
            fail(out, bind_error(&spec, &error));
            return;
        }
    };
    let local = endpoint.local_addr();
    out.state(SessionState::Listening {
        address: local.to_string(),
    });
    out.log(
        LogLevel::Info,
        format!(
            "Simulating an SMT line ({}) as CFX endpoints on {}://{local}{}{}; receive from any address but a handle, send requests to a handle",
            line.handles().join(", "),
            if spec.tls { "amqps" } else { "amqp" },
            if options.credentials.is_some() { ", user and password required" } else { ", anonymous" },
            tls_summary.unwrap_or_default()
        ),
    );
    let handles = line.handles();
    let mut points: Vec<PointInfo> = CONTROLS
        .iter()
        .zip(0u32..)
        .map(|(control, id)| control.info(id))
        .collect();
    for (index, handle) in handles.iter().enumerate() {
        let first =
            u32::try_from(CONTROLS.len() + index * STATION_POINTS.len()).unwrap_or(u32::MAX);
        points.extend(station_points(handle, first));
    }
    out.points(points);

    let mut sim = Sim {
        line,
        endpoint,
        stations: Stations::default(),
        order: handles,
        pending: Vec::new(),
        random_faults: true,
        broken: 0,
        stats: Stats::default(),
    };
    let mut reported = Stats::default();
    // The line starts when the first client receives (or after a while): CFX keeps nothing for a client that
    // attaches later, which would otherwise miss the stations' first states.
    let waiting_since = Instant::now();
    let mut started = false;
    out.log(
        LogLevel::Info,
        "The line starts when the first client receives its messages",
    );
    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if !started && (sim.endpoint.subscribers() > 0 || waiting_since.elapsed() > START_ANYWAY) {
                    started = true;
                    let envelopes = sim.line.start(now());
                    sim.publish(envelopes);
                }
                if started {
                    let envelopes = sim.line.tick(now());
                    sim.publish(envelopes);
                }
                if !sim.pending.is_empty() {
                    out.traffic(sim.pending.iter().map(super::traffic).collect());
                    out.cfx(CfxEvent::Messages(std::mem::take(&mut sim.pending)));
                    let (stations, _) = snapshot(&sim.stations, &sim.order, now());
                    out.cfx(CfxEvent::Stations(stations));
                }
                out.values(ValueFrame { at_ms: now_ms(), latency_us: 0, readings: sim.readings() });
                if sim.stats != reported {
                    out.stats(sim.stats);
                    reported = sim.stats;
                }
            }
            Some(event) = events.recv() => match event {
                PeerEvent::Request(request) => {
                    sim.stats.polls += 1;
                    let incoming = message(&request.decoded, &request.info, Direction::Rx, &request.decoded.target.clone().unwrap_or_default());
                    sim.pending.push(incoming);
                    match &request.decoded.envelope {
                        Some(envelope) => {
                            let response = sim.line.respond(envelope, now());
                            out.log(
                                LogLevel::Info,
                                format!(
                                    "{} from {} to {}: answered {}",
                                    envelope.short_name(),
                                    envelope.source.as_deref().unwrap_or("?"),
                                    response.source.as_deref().unwrap_or("?"),
                                    response.short_name()
                                ),
                            );
                            sim.pending.push(sent(&response, &request.info.reply_to.clone().unwrap_or_default()));
                            let _ = request.reply.send(response);
                        }
                        None => {
                            sim.stats.errors += 1;
                            out.log(LogLevel::Warn, "A request with errors arrived; the SDK would not answer it either");
                        }
                    }
                }
                PeerEvent::Connected { peer, certificate } => out.log(
                    LogLevel::Info,
                    match certificate {
                        Some(subject) => format!("{peer} connected with the client certificate “{subject}”"),
                        None => format!("{peer} connected"),
                    },
                ),
                PeerEvent::Refused { peer, reason } => {
                    sim.stats.errors += 1;
                    out.log(LogLevel::Warn, format!("{peer} was refused: {reason}"));
                }
                PeerEvent::Attached { peer, source, reply_link } => {
                    if !reply_link {
                        out.log(LogLevel::Info, format!("{peer} receives the line's messages (address {source})"));
                    }
                }
                PeerEvent::Message { peer, address, decoded, .. } => {
                    out.log(LogLevel::Info, format!("{peer} sent {} message(s) to {address}", decoded.len()));
                }
                PeerEvent::Disconnected { peer } => out.log(LogLevel::Info, format!("{peer} disconnected")),
            },
            command = control.recv() => match command {
                None | Some(Control::Close) => {
                    let goodbye = sim.line.shutdown(now());
                    sim.publish(goodbye);
                    // Let the subscribers have the goodbye before the listener goes.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    break;
                }
                Some(Control::Write { point, value }) => {
                    let result = sim.write(point, value, out);
                    out.written(point, result);
                    out.values(ValueFrame { at_ms: now_ms(), latency_us: 0, readings: sim.readings() });
                }
                Some(_) => {}
            },
        }
    }
    out.stats(sim.stats);
    out.state(SessionState::Closed { error: None });
}
