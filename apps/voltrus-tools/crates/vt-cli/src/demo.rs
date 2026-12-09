//! `voltrus demo`: the app's "Try demo" from the command line. Starts the
//! demo's simulators on 127.0.0.1 (Modbus TCP from a register page's point
//! list, OPC UA, MQTT, S7), reads them, and prints their watch list until
//! Ctrl-C (or `--seconds`), then stops everything it started.
//!
//! Free in every licence, as in the app: it only talks to simulators on
//! this computer.

use std::io::{self, IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;
use tokio::time::{Instant, MissedTickBehavior};
use vt_app_core::demo::{self, Ports, Tour};
use vt_app_core::report::{self, Report, Sample, Series};
use vt_app_core::watch::WatchTrack;
use vt_protocol::{
    Event, EventKind, PointInfo, Protocol, Quality, Role, SessionId, SessionSpec, SessionState,
};

use crate::args::DemoArgs;
use crate::commands::{Context, Failure};
use crate::driver::Driver;
use crate::output::{Format, csv_field, table};
use crate::time::{now_ms, rfc3339};

/// One of the demo's sessions.
struct Session {
    id: SessionId,
    name: String,
    spec: SessionSpec,
    points: Vec<PointInfo>,
    state: SessionState,
    /// Whether it read anything yet.
    read: bool,
}

/// One watch list row: a picked point of a client session.
struct Watched {
    session: usize,
    pick: String,
    point: Option<u32>,
    track: WatchTrack,
}

/// The demo's sessions and watch list, fed by the engine's events.
pub struct Demo {
    sessions: Vec<Session>,
    rows: Vec<Watched>,
    stale_ms: u64,
    /// What the scripted fault says now, if the demo runs one.
    fault: Option<String>,
}

impl Demo {
    fn new(tour: &Tour, ids: &[SessionId], started_ms: u64, stale_ms: u64) -> Self {
        let sessions: Vec<Session> = tour
            .devices
            .iter()
            .zip(ids)
            .map(|(device, id)| Session {
                id: *id,
                name: device.name.clone(),
                spec: device.spec.clone(),
                points: Vec::new(),
                state: SessionState::Connecting,
                read: false,
            })
            .collect();
        let rows = tour
            .devices
            .iter()
            .enumerate()
            .flat_map(|(session, device)| {
                device.watch.iter().map(move |pick| Watched {
                    session,
                    pick: pick.clone(),
                    point: None,
                    track: WatchTrack::new(started_ms),
                })
            })
            .collect();
        Self {
            sessions,
            rows,
            stale_ms,
            fault: None,
        }
    }

    /// The gateway broker's session and the point the scripted fault
    /// silences, once the broker lists its topics.
    fn fault_target(&self) -> Option<(SessionId, u32)> {
        let session = self
            .sessions
            .iter()
            .find(|session| demo::is_gateway(&session.spec))?;
        let point = session
            .points
            .iter()
            .find(|point| demo::picks(demo::FAULT_TOPIC, &point.name))?;
        Some((session.id, point.id))
    }

    fn take(&mut self, event: Event) {
        let Some(index) = self
            .sessions
            .iter()
            .position(|session| session.id == event.session)
        else {
            return;
        };
        let message = matches!(
            self.sessions[index].spec.protocol(),
            Protocol::Mqtt | Protocol::Nats | Protocol::Can | Protocol::Ble | Protocol::Cfx
        );
        match event.kind {
            EventKind::Points(points) => {
                self.sessions[index].points = points;
                self.resolve(index);
            }
            EventKind::PointsAdded(points) => {
                self.sessions[index].points.extend(points);
                self.resolve(index);
            }
            EventKind::State(state) => self.sessions[index].state = state,
            EventKind::Values(frame) => {
                self.sessions[index].read = true;
                for row in self.rows.iter_mut().filter(|row| row.session == index) {
                    let Some(reading) = row
                        .point
                        .and_then(|point| usize::try_from(point).ok())
                        .and_then(|slot| frame.readings.get(slot))
                    else {
                        continue;
                    };
                    let good = reading.quality == Quality::Good;
                    let changed = !row.track.seen()
                        || good != row.track.good
                        || reading.value.to_bits() != row.track.value.to_bits();
                    row.track
                        .observe(frame.at_ms, reading.value, good, !message || changed);
                }
            }
            EventKind::Payloads(texts) => {
                self.sessions[index].read = true;
                let at = now_ms();
                for row in self.rows.iter_mut().filter(|row| row.session == index) {
                    if let Some(text) = texts.iter().find(|text| Some(text.point) == row.point) {
                        row.track.message(at, text.text.clone());
                    }
                }
            }
            _ => {}
        }
    }

    fn resolve(&mut self, index: usize) {
        let points = &self.sessions[index].points;
        for row in self.rows.iter_mut().filter(|row| row.session == index) {
            row.point = points
                .iter()
                .find(|point| demo::picks(&row.pick, &point.name))
                .map(|point| point.id);
        }
    }

    fn info(&self, row: &Watched) -> Option<&PointInfo> {
        let point = usize::try_from(row.point?).ok()?;
        self.sessions[row.session].points.get(point)
    }

    /// The watch list as text cells: device, point, address, value,
    /// quality, last change (UTC), min, max.
    pub fn table(&self, now: u64) -> Vec<[String; 8]> {
        self.rows
            .iter()
            .map(|row| {
                let info = self.info(row);
                let unit = info.map(|info| info.unit.as_str()).unwrap_or_default();
                let value = if row.track.seen() && row.track.good {
                    if row.track.value.is_finite() {
                        let number = report::number(row.track.value);
                        if unit.is_empty() {
                            number
                        } else {
                            format!("{number} {unit}")
                        }
                    } else {
                        row.track.text.clone().unwrap_or_default()
                    }
                } else {
                    "—".into()
                };
                let range = |value: Option<f64>| value.map_or_else(|| "—".into(), report::number);
                [
                    self.sessions[row.session].name.clone(),
                    info.map_or_else(|| demo::pick_name(&row.pick), |info| info.name.clone()),
                    info.map(|info| info.address.clone()).unwrap_or_default(),
                    value,
                    self.status(row, now),
                    row.track
                        .changed_ms
                        .map_or_else(|| "—".into(), |at| rfc3339(at)[11..19].to_owned()),
                    range(row.track.min),
                    range(row.track.max),
                ]
            })
            .collect()
    }

    fn status(&self, row: &Watched, now: u64) -> String {
        if !row.track.seen() && self.starting(row) {
            return "Connecting…".into();
        }
        if let Some(since) = row.track.stale_since(now, self.stale_ms) {
            return format!("Stale since {} UTC", &rfc3339(since)[11..16]);
        }
        match (row.track.seen(), row.track.good) {
            (false, _) => "Waiting".into(),
            (true, true) => "Good".into(),
            (true, false) => "Bad".into(),
        }
    }

    /// Whether a row nothing arrived for yet waits on its session starting:
    /// the session connects (or reconnects; every client does until its
    /// simulator listens), hasn't read anything yet, or hasn't listed the
    /// row's point yet. As in the app, such a row says "Connecting…".
    fn starting(&self, row: &Watched) -> bool {
        let session = &self.sessions[row.session];
        match session.state {
            SessionState::Connecting | SessionState::Reconnecting { .. } => true,
            SessionState::Closed { .. } => false,
            _ => !session.read || row.point.is_none(),
        }
    }

    /// The watch list as a report (`--report`).
    pub fn report(&self, now: u64) -> Report {
        let series = self
            .rows
            .iter()
            .map(|row| {
                let session = &self.sessions[row.session];
                let info = self.info(row);
                Series {
                    device: session.name.clone(),
                    endpoint: session.spec.endpoint(),
                    protocol: session.spec.protocol().name().to_owned(),
                    point: info
                        .map_or_else(|| demo::pick_name(&row.pick), |info| info.name.clone()),
                    address: info.map(|info| info.address.clone()).unwrap_or_default(),
                    unit: info.map(|info| info.unit.clone()).unwrap_or_default(),
                    status: self.status(row, now),
                    samples: row
                        .track
                        .samples
                        .iter()
                        .map(|sample| Sample {
                            at_ms: sample.at_ms,
                            value: sample.value,
                            good: sample.good,
                            text: sample.text.clone(),
                        })
                        .collect(),
                }
            })
            .collect();
        Report {
            title: "Voltrus Tools demo: watch list".into(),
            subtitle: match &self.fault {
                Some(fault) => format!("Simulators on 127.0.0.1 started by voltrus demo. {fault}."),
                None => "Simulators on 127.0.0.1 started by voltrus demo".into(),
            },
            generated_ms: now,
            utc_offset_s: 0,
            generator: concat!("voltrus ", env!("CARGO_PKG_VERSION")).into(),
            series,
        }
    }

    /// Simulators that failed to start, with why.
    fn failures(&self) -> Vec<String> {
        self.sessions
            .iter()
            .filter_map(|session| match &session.state {
                SessionState::Closed { error: Some(error) } => {
                    Some(format!("{}: {error}", session.name))
                }
                _ => None,
            })
            .collect()
    }

    /// Whether every picked point has a good value.
    pub fn live(&self) -> bool {
        self.rows
            .iter()
            .all(|row| row.track.seen() && row.track.good)
    }
}

/// The demo's sessions for `args`: the tour on free ports (none of
/// `taken`, each range searched from `offset`: see [`Ports::free_from`]),
/// with the S7 pair from the engine's template.
pub fn plan(args: &DemoArgs, taken: &[u16], offset: u16) -> Result<Tour, Failure> {
    let csv = match &args.points {
        Some(path) => Some(std::fs::read_to_string(path).map_err(|error| {
            Failure::usage(format!("Could not read {}: {error}", path.display()))
        })?),
        None => None,
    };
    let ports = Ports::free_from(taken, offset).map_err(Failure::device)?;
    let s7 = if args.no_s7 {
        None
    } else {
        vt_engine::templates::find_s7(demo::S7_TEMPLATE).map(|template| {
            (
                vt_protocol::S7ServerSpec {
                    template: template.id.clone(),
                    ..vt_protocol::S7ServerSpec::default()
                },
                vt_engine::templates::s7_client_for(template, demo::HOST, ports.s7),
            )
        })
    };
    demo::tour(ports, csv.as_deref(), s7).map_err(Failure::usage)
}

/// How many times the demo picks new ports when another program took one of
/// its simulators' ports between the pick and the simulator's bind.
const PLAN_TRIES: usize = 5;
/// Longest the clients wait for their simulators to listen (a new OPC UA
/// server makes its keys first, seconds in a debug build).
const LISTEN_WAIT: Duration = Duration::from_secs(120);

/// The started demo: its tour, a session id per device, and what the
/// simulators said while the clients waited for them.
struct Started {
    tour: Tour,
    ids: Vec<SessionId>,
    said: Vec<Event>,
}

/// Start the demo's simulators, then its clients once every simulator
/// listens (or `until`): a client that reaches its server before the server
/// answers waits out its connect timeout before it tries again. A port
/// another program took between the pick and the bind (another `voltrus
/// demo` picking at the same moment) gets the demo new ports.
async fn start(args: &DemoArgs, driver: &mut Driver, until: Instant) -> Result<Started, Failure> {
    let mut taken: Vec<u16> = Vec::new();
    for attempt in 0..PLAN_TRIES {
        let tour = plan(args, &taken, repick_offset(attempt))?;
        let ids: Vec<SessionId> = tour.devices.iter().map(|_| driver.next_id()).collect();
        let simulators: Vec<usize> = (0..tour.devices.len())
            .filter(|index| tour.devices[*index].spec.role() == Role::Simulator)
            .collect();
        for index in &simulators {
            driver.send(vt_protocol::Command::Open {
                session: ids[*index],
                spec: tour.devices[*index].spec.clone(),
            });
        }
        let mut waiting = simulators.clone();
        let mut open = simulators.clone();
        let mut in_use = false;
        let mut said = Vec::new();
        let deadline = until.min(Instant::now() + LISTEN_WAIT);
        while !waiting.is_empty() {
            let Ok(Some(event)) = tokio::time::timeout_at(deadline, driver.next_any()).await else {
                break;
            };
            let Some(index) = ids.iter().position(|id| *id == event.session) else {
                continue;
            };
            match &event.kind {
                EventKind::State(SessionState::Listening { .. }) => {
                    waiting.retain(|waiting| *waiting != index);
                }
                EventKind::State(SessionState::Closed { error }) => {
                    waiting.retain(|waiting| *waiting != index);
                    open.retain(|open| *open != index);
                    in_use |= error
                        .as_deref()
                        .is_some_and(|error| error.contains(" in use "));
                }
                _ => {}
            }
            said.push(event);
        }
        if in_use {
            // Only the ones still open: closing a closed session waits out
            // `Driver::close`'s timeout for a Closed it already said.
            for index in &open {
                driver.close(ids[*index]).await;
            }
            taken.extend(tour.devices.iter().filter_map(|device| port(&device.spec)));
            continue;
        }
        for (index, device) in tour.devices.iter().enumerate() {
            if device.spec.role() == Role::Client {
                driver.send(vt_protocol::Command::Open {
                    session: ids[index],
                    spec: device.spec.clone(),
                });
            }
        }
        return Ok(Started { tour, ids, said });
    }
    Err(Failure::device(
        "Other programs kept taking the demo's ports; try again".to_owned(),
    ))
}

/// Where the port search of `attempt` starts in each range: the usual ports
/// first, then an offset of this process's own, so demos that lost the same
/// race for the usual ports do not pick the same next ones too.
fn repick_offset(attempt: usize) -> u16 {
    if attempt == 0 {
        return 0;
    }
    let seed = (u64::from(std::process::id()) << 8 | u64::try_from(attempt).unwrap_or(0))
        .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    // The ranges are under 128 ports; a multiplicative hash's top bits mix best.
    u16::try_from(seed >> 57).unwrap_or(0)
}

/// The port a demo simulator listens on.
fn port(spec: &SessionSpec) -> Option<u16> {
    match spec {
        SessionSpec::ModbusSlave(spec) => spec.tcp_port(),
        SessionSpec::OpcuaServer(spec) => Some(spec.port),
        SessionSpec::MqttBroker(spec) => Some(spec.port),
        SessionSpec::S7Server(spec) => Some(spec.port),
        _ => None,
    }
}

pub async fn run(args: DemoArgs, cx: &Context) -> Result<(), Failure> {
    let mut driver = Driver::start().map_err(Failure::device)?;
    let end = args
        .seconds
        .map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let Started { tour, ids, said } = start(
        &args,
        &mut driver,
        end.unwrap_or_else(|| Instant::now() + LISTEN_WAIT),
    )
    .await?;
    // The watch list, and the scripted fault's clock, start with the clients.
    let started = now_ms();
    let stale_ms = args.stale.clamp(1, 86_400) * 1000;
    let mut demo = Demo::new(&tour, &ids, started, stale_ms);
    for event in said {
        demo.take(event);
    }
    // The scripted fault: when the gateway stops publishing one topic.
    let mut fault_at = (!args.no_fault)
        .then(|| Instant::now() + Duration::from_secs(args.fault_after.min(86_400)));
    if !args.no_fault {
        let at = started + args.fault_after.min(86_400) * 1000;
        demo.fault = Some(demo::fault_label(&utc_minute(at)));
    }
    let format = cx.format;
    let tty = io::stdout().is_terminal();
    {
        let mut out = io::stdout().lock();
        if format == Format::Table {
            writeln!(
                out,
                "Voltrus Tools demo: {} sessions on 127.0.0.1.",
                ids.len()
            )?;
            for device in &tour.devices {
                writeln!(
                    out,
                    "  {:<9} {}  {}",
                    match device.spec.role() {
                        Role::Simulator => "simulator",
                        Role::Client => "client",
                    },
                    device.name,
                    device.spec.endpoint()
                )?;
            }
            for warning in &tour.warnings {
                writeln!(out, "  note: {warning}")?;
            }
            match &demo.fault {
                Some(fault) => writeln!(
                    out,
                    "{fault} ({}{} goes quiet; --no-fault runs without it).",
                    demo::MQTT_PREFIX,
                    demo::FAULT_TOPIC
                )?,
                None => writeln!(
                    out,
                    "No scripted fault: every watched point keeps updating."
                )?,
            }
            writeln!(out, "Ctrl-C to stop.")?;
        }
        out.flush()?;
    }

    let mut refresh = tokio::time::interval(Duration::from_millis(args.refresh.clamp(200, 60_000)));
    refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    let mut printed_header = false;
    loop {
        let until_end = async {
            match end {
                Some(end) => tokio::time::sleep_until(end).await,
                None => std::future::pending().await,
            }
        };
        let until_fault = async {
            match fault_at {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = until_fault => {
                match demo.fault_target() {
                    Some((session, point)) => {
                        driver.send(vt_protocol::Command::Mute { session, point, muted: true });
                        fault_at = None;
                        let label = demo::fault_fired_label(&utc_minute(now_ms()));
                        if format == Format::Table && !tty {
                            let mut out = io::stdout().lock();
                            writeln!(out, "{label}")?;
                            out.flush()?;
                        } else if format != Format::Table {
                            eprintln!("voltrus: {label}");
                        }
                        demo.fault = Some(label);
                    }
                    // The broker hasn't listed its topics yet.
                    None => fault_at = Some(Instant::now() + Duration::from_millis(250)),
                }
            }
            event = driver.next_any() => match event {
                Some(event) => {
                    demo.take(event);
                    if args.until_live && demo.live() {
                        break;
                    }
                }
                None => break,
            },
            _ = refresh.tick() => {
                print(&demo, format, tty, &mut printed_header)?;
            }
            _ = until_end => break,
            _ = &mut ctrl_c => break,
        }
    }
    print(&demo, format, false, &mut printed_header)?;
    // Clients first, then the simulators they read.
    for id in ids.iter().rev() {
        driver.close(*id).await;
    }
    let failures = demo.failures();
    if let Some(path) = &args.report {
        write_report(&demo, path)?;
    }
    if format == Format::Table {
        let mut out = io::stdout().lock();
        writeln!(out, "Stopped every simulator the demo started.")?;
        if let Some(path) = &args.report {
            writeln!(out, "Report saved to {}", path.display())?;
        }
    }
    for failure in &failures {
        eprintln!("voltrus: {failure}");
    }
    Ok(())
}

/// `HH:MM UTC` of a Unix-epoch millisecond time, as the watch list's
/// "Stale since" says it.
fn utc_minute(at_ms: u64) -> String {
    format!("{} UTC", &rfc3339(at_ms)[11..16])
}

fn write_report(demo: &Demo, path: &PathBuf) -> Result<(), Failure> {
    let report = demo.report(now_ms());
    let csv = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"));
    let text = if csv {
        report::to_csv(&report)
    } else {
        report::to_html(&report)
    };
    std::fs::write(path, text)
        .map_err(|error| Failure::device(format!("Could not save {}: {error}", path.display())))
}

const HEADER: [&str; 8] = [
    "DEVICE",
    "POINT",
    "ADDRESS",
    "VALUE",
    "QUALITY",
    "CHANGED (UTC)",
    "MIN",
    "MAX",
];

fn print(demo: &Demo, format: Format, redraw: bool, printed_header: &mut bool) -> io::Result<()> {
    let now = now_ms();
    let rows = demo.table(now);
    let mut out = io::stdout().lock();
    match format {
        Format::Table => {
            if redraw {
                // Home and clear: a live table on a terminal.
                write!(out, "\x1b[H\x1b[2J")?;
            } else {
                writeln!(out)?;
            }
            writeln!(out, "Watch list at {} UTC", &rfc3339(now)[11..19])?;
            if let Some(fault) = &demo.fault {
                writeln!(out, "{fault}")?;
            }
            table(&mut out, &HEADER, &rows)?;
        }
        Format::Json | Format::Ndjson => {
            let rows: Vec<_> = rows
                .iter()
                .map(|row| {
                    json!({
                        "device": row[0], "point": row[1], "address": row[2], "value": row[3],
                        "quality": row[4], "changed_utc": row[5], "min": row[6], "max": row[7],
                    })
                })
                .collect();
            writeln!(
                out,
                "{}",
                json!({"at": rfc3339(now), "fault": demo.fault, "rows": rows})
            )?;
        }
        Format::Csv => {
            if !*printed_header {
                writeln!(
                    out,
                    "at,device,point,address,value,quality,changed_utc,min,max"
                )?;
                *printed_header = true;
            }
            for row in &rows {
                let cells: Vec<String> = row.iter().map(|cell| csv_field(cell)).collect();
                writeln!(out, "{},{}", rfc3339(now), cells.join(","))?;
            }
        }
    }
    out.flush()
}
