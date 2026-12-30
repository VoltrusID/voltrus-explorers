//! Controlled station simulator: a point database per common address served to any number of
//! controlling stations, with interrogation, counter interrogation, read, clock sync, test
//! command, spontaneous and cyclic data, commands with select and execute, and fault injection.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, watch};

use crate::apci::{Apdu, FrameReader, MAX_ASDU};
use crate::asdu::{Asdu, InfoObject, ObjectData, Sizes, element_size};
use crate::elements::{CounterReading, Cp56Time2a, Dpi, f64_to_normalized, normalized_to_f64};
use crate::session::{Action, Role, Session, SessionConfig};
use crate::types::{Cot, TypeId, cause};
use crate::{FrameTap, now_unix_ms, record};

/// The value of a monitored point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PointValue {
    Single(bool),
    Double(Dpi),
    Step(i8),
    Bitstring(u32),
    /// Normalised measured value (-1 to 1).
    Normalized(f64),
    Scaled(i16),
    Float(f32),
    /// Integrated total.
    Counter(i32),
}

impl PointValue {
    /// The monitor type without and with time tag.
    pub fn type_ids(&self) -> (TypeId, TypeId) {
        let (a, b) = match self {
            Self::Single(_) => (1, 30),
            Self::Double(_) => (3, 31),
            Self::Step(_) => (5, 32),
            Self::Bitstring(_) => (7, 33),
            Self::Normalized(_) => (9, 34),
            Self::Scaled(_) => (11, 35),
            Self::Float(_) => (13, 36),
            Self::Counter(_) => (15, 37),
        };
        (TypeId(a), TypeId(b))
    }

    pub fn as_f64(&self) -> f64 {
        match *self {
            Self::Single(v) => f64::from(u8::from(v)),
            Self::Double(v) => f64::from(v.bits()),
            Self::Step(v) => f64::from(v),
            Self::Bitstring(v) => f64::from(v),
            Self::Normalized(v) => v,
            Self::Scaled(v) => f64::from(v),
            Self::Float(v) => f64::from(v),
            Self::Counter(v) => f64::from(v),
        }
    }

    /// The same kind of value set to `v` (rounded or clamped as the kind needs).
    pub fn with_f64(&self, v: f64) -> Self {
        match self {
            Self::Single(_) => Self::Single(v >= 0.5),
            Self::Double(_) => Self::Double(Dpi::from_bits(v.round().clamp(0.0, 3.0) as u8)),
            Self::Step(_) => Self::Step(v.round().clamp(-64.0, 63.0) as i8),
            Self::Bitstring(_) => Self::Bitstring(v.round().clamp(0.0, f64::from(u32::MAX)) as u32),
            Self::Normalized(_) => Self::Normalized(normalized_to_f64(f64_to_normalized(v))),
            Self::Scaled(_) => {
                Self::Scaled(v.round().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16)
            }
            Self::Float(_) => Self::Float(v as f32),
            Self::Counter(_) => {
                Self::Counter(v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32)
            }
        }
    }

    fn data(&self, quality: u8) -> ObjectData {
        match *self {
            Self::Single(value) => ObjectData::Single { value, quality },
            Self::Double(value) => ObjectData::Double { value, quality },
            Self::Step(value) => ObjectData::Step {
                value,
                transient: false,
                quality,
            },
            Self::Bitstring(value) => ObjectData::Bitstring { value, quality },
            Self::Normalized(v) => ObjectData::Normalized {
                value: f64_to_normalized(v),
                quality: Some(quality),
            },
            Self::Scaled(value) => ObjectData::Scaled { value, quality },
            Self::Float(value) => ObjectData::Float { value, quality },
            Self::Counter(value) => ObjectData::Counter {
                reading: CounterReading {
                    value,
                    sequence: 0,
                    carry: false,
                    adjusted: false,
                    invalid: quality & crate::elements::quality::IV != 0,
                },
            },
        }
    }
}

/// A monitored point of the simulated station.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    pub ca: u16,
    pub ioa: u32,
    #[serde(default)]
    pub name: String,
    pub value: PointValue,
    /// Quality octet (IV, NT, SB, BL, OV bits).
    #[serde(default)]
    pub quality: u8,
    /// Report changes with the CP56Time2a type (30-37).
    #[serde(default = "default_true")]
    pub time_tagged: bool,
    /// Smallest change of a measured value that is reported spontaneously (0 = every change).
    #[serde(default)]
    pub deadband: f64,
    /// Interrogation group 1-16 (counters: counter group 1-4), 0 for station interrogation only.
    #[serde(default)]
    pub group: u8,
    /// Sent with COT 1 at the cyclic period.
    #[serde(default)]
    pub cyclic: bool,
}

fn default_true() -> bool {
    true
}

/// A controllable object of the simulated station.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlPoint {
    pub ca: u16,
    pub ioa: u32,
    #[serde(default)]
    pub name: String,
    /// The command type without time tag (45-51); the time-tagged type (58-64) is accepted too.
    pub type_id: TypeId,
    /// Execute only after a matching select.
    #[serde(default)]
    pub select_required: bool,
    /// The monitored point that shows the result (a breaker's double point).
    #[serde(default)]
    pub feedback_ioa: Option<u32>,
    /// Refuse every command (an interlock or local mode): negative confirmation.
    #[serde(default)]
    pub refuse: bool,
    /// How long the equipment takes to operate before the termination (breaker travel), in ms.
    #[serde(default = "default_operate_ms")]
    pub operate_ms: u64,
}

fn default_operate_ms() -> u64 {
    500
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutstationConfig {
    #[serde(default = "default_bind")]
    pub bind_addr: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub session: SessionConfig,
    #[serde(default)]
    pub sizes: Sizes,
    #[serde(default)]
    pub points: Vec<Point>,
    #[serde(default)]
    pub controls: Vec<ControlPoint>,
    /// How long a select stays valid for its execute, in ms.
    #[serde(default = "default_select_ms")]
    pub select_timeout_ms: u64,
    /// Time-tagged commands older than this are refused, in ms.
    #[serde(default = "default_age_ms")]
    pub command_max_age_ms: u64,
    /// Send end of initialisation (M_EI_NA_1) when a connection is started the first time.
    #[serde(default = "default_true")]
    pub end_of_init: bool,
    /// Period of cyclic data (COT 1) for points marked cyclic, in ms; 0 for none.
    #[serde(default)]
    pub cyclic_ms: u64,
    /// Spontaneous events kept while no connection is started.
    #[serde(default = "default_capacity")]
    pub event_capacity: usize,
    /// Apply clock synchronisation commands (C_CS_NA_1) to the station clock. Off for a station
    /// shared by many controlling stations: the command is confirmed but the clock stays on
    /// system time, so one client cannot shift the time tags everyone else sees.
    #[serde(default = "default_true")]
    pub accept_clock_sync: bool,
}

fn default_bind() -> String {
    "0.0.0.0".into()
}

fn default_port() -> u16 {
    2404
}

fn default_select_ms() -> u64 {
    10_000
}

fn default_age_ms() -> u64 {
    10_000
}

fn default_capacity() -> usize {
    1000
}

impl Default for OutstationConfig {
    fn default() -> Self {
        Self {
            bind_addr: default_bind(),
            port: default_port(),
            session: SessionConfig::default(),
            sizes: Sizes::IEC104,
            points: Vec::new(),
            controls: Vec::new(),
            select_timeout_ms: default_select_ms(),
            command_max_age_ms: default_age_ms(),
            end_of_init: true,
            cyclic_ms: 0,
            event_capacity: default_capacity(),
            accept_clock_sync: true,
        }
    }
}

/// What the simulator reports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum OutstationEvent {
    Connected {
        peer: String,
    },
    Started {
        peer: String,
    },
    Stopped {
        peer: String,
    },
    Disconnected {
        peer: String,
        reason: String,
    },
    /// A request and what the station answered.
    Request {
        peer: String,
        request: String,
        answer: String,
    },
    /// Something the station did on its own (a point changed after a command, a buffer overflow).
    Log {
        message: String,
    },
}

#[derive(Debug)]
struct Db {
    points: BTreeMap<(u16, u32), Point>,
    controls: HashMap<(u16, u32), ControlPoint>,
    /// Frozen counter values by (CA, IOA).
    frozen: HashMap<(u16, u32), i32>,
    /// Events produced while no connection was started.
    buffer: VecDeque<Asdu>,
    buffer_overflowed: bool,
    /// Station clock = system clock + offset (set by clock synchronisation).
    clock_offset_ms: i64,
}

impl Db {
    fn now_ms(&self) -> i64 {
        now_unix_ms() + self.clock_offset_ms
    }

    fn cas(&self) -> Vec<u16> {
        let mut cas: Vec<u16> = self
            .points
            .keys()
            .map(|k| k.0)
            .chain(self.controls.keys().map(|k| k.0))
            .collect();
        cas.sort_unstable();
        cas.dedup();
        cas
    }
}

struct Shared {
    db: Mutex<Db>,
    config: OutstationConfig,
    spontaneous: broadcast::Sender<Asdu>,
    started: AtomicUsize,
    events: mpsc::UnboundedSender<OutstationEvent>,
    withhold_acks: AtomicBool,
    ignore_testfr: AtomicBool,
}

impl Shared {
    fn log(&self, message: impl Into<String>) {
        let _ = self.events.send(OutstationEvent::Log {
            message: message.into(),
        });
    }

    /// Report an event: to every started connection, or into the buffer when none is.
    fn publish(&self, asdu: Asdu) {
        if self.started.load(Ordering::SeqCst) > 0 {
            let _ = self.spontaneous.send(asdu);
            return;
        }
        let mut db = lock(&self.db);
        db.buffer.push_back(asdu);
        while db.buffer.len() > self.config.event_capacity.max(1) {
            db.buffer.pop_front();
            if !db.buffer_overflowed {
                db.buffer_overflowed = true;
                drop(db);
                self.log("event buffer full: the oldest events are lost");
                db = lock(&self.db);
            }
        }
    }

    /// Set a point and report the change when it passes the deadband. `cot` is spontaneous for
    /// process changes and return information (11) after a remote command.
    fn set_point(
        &self,
        ca: u16,
        ioa: u32,
        value: PointValue,
        quality: Option<u8>,
        cot: u8,
    ) -> bool {
        let asdu = {
            let mut db = lock(&self.db);
            let now = db.now_ms();
            let Some(p) = db.points.get_mut(&(ca, ioa)) else {
                return false;
            };
            let old = p.value;
            let old_q = p.quality;
            p.value = value;
            if let Some(q) = quality {
                p.quality = q;
            }
            let changed_q = p.quality != old_q;
            let delta = (value.as_f64() - old.as_f64()).abs();
            let report = changed_q
                || (if matches!(
                    value,
                    PointValue::Normalized(_) | PointValue::Scaled(_) | PointValue::Float(_)
                ) {
                    delta > p.deadband || (p.deadband == 0.0 && delta > 0.0)
                } else {
                    delta > 0.0
                });
            // Integrated totals are reported by counter interrogation, not spontaneously.
            if !report || matches!(value, PointValue::Counter(_)) {
                return true;
            }
            let (plain, timed) = value.type_ids();
            let (type_id, time) = if p.time_tagged {
                (timed, Some(Cp56Time2a::from_unix_ms(now, 0)))
            } else {
                (plain, None)
            };
            Asdu::single(type_id, Cot::new(cot), ca, ioa, value.data(p.quality), time)
        };
        self.publish(asdu);
        true
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Control of a running simulator.
#[derive(Clone)]
pub struct OutstationHandle {
    shared: Arc<Shared>,
    shutdown: watch::Sender<bool>,
    local: SocketAddr,
}

/// The simulator itself.
pub struct Outstation;

impl Outstation {
    /// Listen and serve. Returns the handle and the event stream.
    pub async fn start(
        config: OutstationConfig,
        tap: Option<FrameTap>,
    ) -> std::io::Result<(OutstationHandle, mpsc::UnboundedReceiver<OutstationEvent>)> {
        let listener = TcpListener::bind((config.bind_addr.as_str(), config.port)).await?;
        let local = listener.local_addr()?;
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (spont, _) = broadcast::channel(4096);
        let db = Db {
            points: config
                .points
                .iter()
                .map(|p| ((p.ca, p.ioa), p.clone()))
                .collect(),
            controls: config
                .controls
                .iter()
                .map(|c| ((c.ca, c.ioa), c.clone()))
                .collect(),
            frozen: HashMap::new(),
            buffer: VecDeque::new(),
            buffer_overflowed: false,
            clock_offset_ms: 0,
        };
        let shared = Arc::new(Shared {
            db: Mutex::new(db),
            config,
            spontaneous: spont,
            started: AtomicUsize::new(0),
            events: events_tx,
            withhold_acks: AtomicBool::new(false),
            ignore_testfr: AtomicBool::new(false),
        });
        let (shutdown, mut stop) = watch::channel(false);
        let connections_stop = shutdown.subscribe();
        let s = shared.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    accepted = listener.accept() => match accepted {
                        Ok((stream, peer)) => {
                            stream.set_nodelay(true).ok();
                            let _ = s.events.send(OutstationEvent::Connected { peer: peer.to_string() });
                            let conn = serve(stream, peer, s.clone(), tap.clone());
                            let mut stop = connections_stop.clone();
                            tokio::spawn(async move {
                                tokio::select! {
                                    () = conn => {}
                                    _ = stop.wait_for(|v| *v) => {}
                                }
                            });
                        }
                        Err(e) => tracing::warn!("IEC 104 accept failed: {e}"),
                    },
                    _ = stop.wait_for(|v| *v) => break,
                }
            }
        });
        if shared.config.cyclic_ms > 0 {
            let s = shared.clone();
            let mut stop = shutdown.subscribe();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_millis(s.config.cyclic_ms));
                tick.tick().await;
                loop {
                    tokio::select! {
                        _ = tick.tick() => {
                            for asdu in cyclic_asdus(&s) {
                                s.publish(asdu);
                            }
                        }
                        _ = stop.wait_for(|v| *v) => break,
                    }
                }
            });
        }
        Ok((
            OutstationHandle {
                shared,
                shutdown,
                local,
            },
            events_rx,
        ))
    }
}

impl OutstationHandle {
    /// The address the simulator listens on (useful with port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    pub fn stop(&self) {
        let _ = self.shutdown.send(true);
    }

    /// Set a point's value (spontaneous report when it passes the deadband). False for an
    /// unknown point.
    pub fn set_value(&self, ca: u16, ioa: u32, value: f64) -> bool {
        let current = lock(&self.shared.db)
            .points
            .get(&(ca, ioa))
            .map(|p| p.value);
        match current {
            Some(v) => self
                .shared
                .set_point(ca, ioa, v.with_f64(value), None, cause::SPONTANEOUS),
            None => false,
        }
    }

    /// Set a point's quality octet (reported spontaneously).
    pub fn set_quality(&self, ca: u16, ioa: u32, quality: u8) -> bool {
        let current = lock(&self.shared.db)
            .points
            .get(&(ca, ioa))
            .map(|p| p.value);
        match current {
            Some(v) => self
                .shared
                .set_point(ca, ioa, v, Some(quality), cause::SPONTANEOUS),
            None => false,
        }
    }

    /// Mark a command refused (an interlock) or accepted again.
    pub fn set_refuse(&self, ca: u16, ioa: u32, refuse: bool) -> bool {
        match lock(&self.shared.db).controls.get_mut(&(ca, ioa)) {
            Some(c) => {
                c.refuse = refuse;
                true
            }
            None => false,
        }
    }

    pub fn points(&self) -> Vec<Point> {
        lock(&self.shared.db).points.values().cloned().collect()
    }

    pub fn controls(&self) -> Vec<ControlPoint> {
        let mut c: Vec<ControlPoint> = lock(&self.shared.db).controls.values().cloned().collect();
        c.sort_by_key(|c| (c.ca, c.ioa));
        c
    }

    /// Connections in the started state.
    pub fn started_connections(&self) -> usize {
        self.shared.started.load(Ordering::SeqCst)
    }

    /// Events waiting for a started connection.
    pub fn buffered_events(&self) -> usize {
        lock(&self.shared.db).buffer.len()
    }

    /// Fault injection: stop acknowledging received I frames (the master's t1 expires).
    pub fn set_withhold_acks(&self, on: bool) {
        self.shared.withhold_acks.store(on, Ordering::SeqCst);
    }

    /// Fault injection: stop answering TESTFR (the master's t1 expires after its t3).
    pub fn set_ignore_testfr(&self, on: bool) {
        self.shared.ignore_testfr.store(on, Ordering::SeqCst);
    }

    /// Fault injection: `count` spontaneous changes at once on the measured and single points,
    /// as in an alarm storm.
    pub fn event_burst(&self, count: usize) -> usize {
        let keys: Vec<(u16, u32)> = self
            .points()
            .iter()
            .filter(|p| !matches!(p.value, PointValue::Counter(_)))
            .map(|p| (p.ca, p.ioa))
            .collect();
        if keys.is_empty() {
            return 0;
        }
        for i in 0..count {
            let (ca, ioa) = keys[i % keys.len()];
            let Some(p) = lock(&self.shared.db).points.get(&(ca, ioa)).cloned() else {
                continue;
            };
            // Always a real change, past any deadband.
            let next = match p.value {
                PointValue::Single(v) => PointValue::Single(!v),
                PointValue::Double(v) => {
                    PointValue::Double(if v == Dpi::On { Dpi::Off } else { Dpi::On })
                }
                other => other.with_f64(other.as_f64() + p.deadband + 1.0),
            };
            self.shared
                .set_point(ca, ioa, next, None, cause::SPONTANEOUS);
        }
        self.shared.log(format!("event burst: {count} changes"));
        count
    }
}

/// One per-connection command selection.
struct Selection {
    ca: u16,
    ioa: u32,
    data: ObjectData,
    at: Instant,
}

/// Work due later: the result of a command after the operating time.
struct Pending {
    due: Instant,
    ca: u16,
    ioa: u32,
    type_id: TypeId,
    data: ObjectData,
    feedback: Option<(u32, PointValue)>,
}

async fn serve(stream: TcpStream, peer: SocketAddr, shared: Arc<Shared>, tap: Option<FrameTap>) {
    let peer_text = peer.to_string();
    let sizes = shared.config.sizes;
    let (mut reader, mut writer) = stream.into_split();
    let mut session = Session::new(shared.config.session, Role::Controlled, Instant::now());
    let mut frames = FrameReader::new();
    let mut spont = shared.spontaneous.subscribe();
    let mut selections: Vec<Selection> = Vec::new();
    let mut pending: Vec<Pending> = Vec::new();
    let mut announced = false;
    let mut counted_started = false;
    let mut buf = vec![0u8; 4096];
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let reason = 'conn: loop {
        let mut outgoing: Vec<Asdu> = Vec::new();
        let actions = tokio::select! {
            read = reader.read(&mut buf) => {
                let n = match read {
                    Ok(0) => break 'conn "connection closed by the master".to_string(),
                    Ok(n) => n,
                    Err(e) => break 'conn format!("read failed: {e}"),
                };
                frames.push(&buf[..n]);
                let mut actions = Vec::new();
                loop {
                    match frames.next_frame() {
                        Ok(None) => break,
                        Err(e) => break 'conn format!("framing error: {e}"),
                        Ok(Some(frame)) => {
                            record(&tap, false, &frame, sizes);
                            match Apdu::decode(&frame) {
                                Ok(apdu) => actions.extend(session.on_frame(apdu, Instant::now())),
                                Err(e) => break 'conn format!("invalid frame: {e}"),
                            }
                        }
                    }
                }
                actions
            }
            event = spont.recv(), if session.is_started() => {
                match event {
                    Ok(asdu) => outgoing.push(asdu),
                    Err(broadcast::error::RecvError::Lagged(n)) => shared.log(format!("{peer_text}: {n} events lost (connection too slow)")),
                    Err(broadcast::error::RecvError::Closed) => {}
                }
                Vec::new()
            }
            _ = tick.tick() => {
                session.withhold_acks = shared.withhold_acks.load(Ordering::SeqCst);
                session.ignore_testfr = shared.ignore_testfr.load(Ordering::SeqCst);
                let now = Instant::now();
                let (due, later): (Vec<Pending>, Vec<Pending>) = pending.drain(..).partition(|p| p.due <= now);
                pending = later;
                for p in due {
                    if let Some((fb_ioa, value)) = p.feedback {
                        shared.set_point(p.ca, fb_ioa, value, None, cause::RETURN_REMOTE);
                    }
                    let time = p.type_id.has_time_tag().then(|| Cp56Time2a::from_unix_ms(lock(&shared.db).now_ms(), 0));
                    outgoing.push(Asdu::single(p.type_id, Cot::new(cause::ACTIVATION_TERM), p.ca, p.ioa, p.data, time));
                }
                session.poll(now)
            }
        };
        let mut actions: VecDeque<Action> = actions.into();
        loop {
            let Some(action) = actions.pop_front() else {
                if outgoing.is_empty() {
                    break;
                }
                let now = Instant::now();
                for asdu in outgoing.drain(..) {
                    match asdu.encode(sizes) {
                        Ok(bytes) => actions.extend(session.send_asdu(bytes, now)),
                        Err(e) => shared.log(format!("cannot encode {}: {e}", asdu.type_id)),
                    }
                }
                continue;
            };
            match action {
                Action::Send(apdu) => {
                    let frame = match apdu.encode() {
                        Ok(f) => f,
                        Err(e) => break 'conn format!("cannot encode frame: {e}"),
                    };
                    if let Err(e) = writer.write_all(&frame).await {
                        break 'conn format!("write failed: {e}");
                    }
                    record(&tap, true, &frame, sizes);
                }
                Action::Deliver(octets) => match Asdu::decode(&octets, sizes) {
                    Ok(request) => {
                        let summary = request.summary();
                        let replies =
                            handle_request(&shared, &request, &mut selections, &mut pending);
                        let answer = replies
                            .first()
                            .map(|a| a.cot.to_string())
                            .unwrap_or_else(|| "no answer".into());
                        let _ = shared.events.send(OutstationEvent::Request {
                            peer: peer_text.clone(),
                            request: summary,
                            answer,
                        });
                        outgoing.extend(replies);
                    }
                    Err(e) => shared.log(format!("{peer_text}: undecodable ASDU: {e}")),
                },
                Action::Started => {
                    if !counted_started {
                        shared.started.fetch_add(1, Ordering::SeqCst);
                        counted_started = true;
                    }
                    let _ = shared.events.send(OutstationEvent::Started {
                        peer: peer_text.clone(),
                    });
                    if shared.config.end_of_init && !announced {
                        announced = true;
                        let cas = lock(&shared.db).cas();
                        for ca in cas {
                            outgoing.push(Asdu::single(
                                TypeId::M_EI_NA_1,
                                Cot::new(cause::INITIALIZED),
                                ca,
                                0,
                                ObjectData::EndOfInit { coi: 0 },
                                None,
                            ));
                        }
                    }
                    let buffered: Vec<Asdu> = lock(&shared.db).buffer.drain(..).collect();
                    outgoing.extend(buffered);
                }
                Action::Stopped => {
                    if counted_started {
                        shared.started.fetch_sub(1, Ordering::SeqCst);
                        counted_started = false;
                    }
                    let _ = shared.events.send(OutstationEvent::Stopped {
                        peer: peer_text.clone(),
                    });
                }
                Action::Warning(message) => shared.log(format!("{peer_text}: {message}")),
                Action::Close(reason) => break 'conn reason,
            }
        }
    };
    if counted_started {
        shared.started.fetch_sub(1, Ordering::SeqCst);
    }
    let _ = writer.shutdown().await;
    let _ = shared.events.send(OutstationEvent::Disconnected {
        peer: peer_text,
        reason,
    });
}

/// Monitored points of `ca` as ASDUs of the plain type with cause `cot`, as many objects per
/// ASDU as fit.
fn point_asdus<'a>(
    points: impl Iterator<Item = &'a Point>,
    cot: u8,
    frozen: Option<&HashMap<(u16, u32), i32>>,
) -> Vec<Asdu> {
    let mut by_type: BTreeMap<(u16, u8), Vec<InfoObject>> = BTreeMap::new();
    for p in points {
        let value = match (frozen, p.value) {
            (Some(f), PointValue::Counter(_)) => {
                PointValue::Counter(f.get(&(p.ca, p.ioa)).copied().unwrap_or(match p.value {
                    PointValue::Counter(v) => v,
                    _ => 0,
                }))
            }
            (_, v) => v,
        };
        let type_id = value.type_ids().0;
        by_type
            .entry((p.ca, type_id.0))
            .or_default()
            .push(InfoObject {
                ioa: p.ioa,
                data: value.data(p.quality),
                time: None,
            });
    }
    let mut out = Vec::new();
    for ((ca, t), objects) in by_type {
        let size = element_size(TypeId(t)).unwrap_or(5) + 3;
        let per = ((MAX_ASDU - 6) / size).clamp(1, 127);
        for chunk in objects.chunks(per) {
            out.push(Asdu {
                type_id: TypeId(t),
                sequence: false,
                cot: Cot::new(cot),
                ca,
                objects: chunk.to_vec(),
            });
        }
    }
    out
}

fn cyclic_asdus(shared: &Shared) -> Vec<Asdu> {
    let db = lock(&shared.db);
    point_asdus(
        db.points
            .values()
            .filter(|p| p.cyclic && !matches!(p.value, PointValue::Counter(_))),
        cause::PERIODIC,
        None,
    )
}

fn mirror(request: &Asdu, cause: u8, negative: bool) -> Asdu {
    let mut a = request.clone();
    a.cot = Cot {
        cause,
        negative,
        test: request.cot.test,
        originator: request.cot.originator,
    };
    a
}

/// The answers to one request ASDU, in order.
fn handle_request(
    shared: &Shared,
    req: &Asdu,
    selections: &mut Vec<Selection>,
    pending: &mut Vec<Pending>,
) -> Vec<Asdu> {
    let config = &shared.config;
    let ca = req.ca;
    let known_ca = ca == 0xFFFF || lock(&shared.db).cas().contains(&ca);
    let Some(obj) = req.objects.first() else {
        return vec![mirror(req, cause::UNKNOWN_CAUSE, true)];
    };
    if !req.type_id.is_command() {
        return vec![mirror(req, cause::UNKNOWN_TYPE, true)];
    }
    if !known_ca {
        return vec![mirror(req, cause::UNKNOWN_CA, true)];
    }
    let t = req.type_id;
    let c = req.cot.cause;
    match t.0 {
        100 => {
            if c != cause::ACTIVATION {
                return vec![mirror(req, cause::UNKNOWN_CAUSE, true)];
            }
            let ObjectData::Interrogation { qoi } = obj.data else {
                return vec![mirror(req, cause::UNKNOWN_TYPE, true)];
            };
            if !(20..=36).contains(&qoi) {
                return vec![mirror(req, cause::ACTIVATION_CON, true)];
            }
            let db = lock(&shared.db);
            let group = qoi - 20;
            let points = db.points.values().filter(|p| {
                (ca == 0xFFFF || p.ca == ca)
                    && !matches!(p.value, PointValue::Counter(_))
                    && (group == 0 || p.group == group)
            });
            let mut out = vec![mirror(req, cause::ACTIVATION_CON, false)];
            out.extend(point_asdus(points, qoi, None));
            out.push(mirror(req, cause::ACTIVATION_TERM, false));
            out
        }
        101 => {
            if c != cause::ACTIVATION {
                return vec![mirror(req, cause::UNKNOWN_CAUSE, true)];
            }
            let ObjectData::CounterInterrogation { qcc } = obj.data else {
                return vec![mirror(req, cause::UNKNOWN_TYPE, true)];
            };
            let q = crate::elements::CounterQualifier::from_byte(qcc);
            if !(1..=5).contains(&q.rqt) {
                return vec![mirror(req, cause::ACTIVATION_CON, true)];
            }
            let mut db = lock(&shared.db);
            let selected: Vec<(u16, u32, i32)> = db
                .points
                .values()
                .filter(|p| (ca == 0xFFFF || p.ca == ca) && (q.rqt == 5 || p.group == q.rqt))
                .filter_map(|p| {
                    if let PointValue::Counter(v) = p.value {
                        Some((p.ca, p.ioa, v))
                    } else {
                        None
                    }
                })
                .collect();
            let mut out = vec![mirror(req, cause::ACTIVATION_CON, false)];
            match q.frz {
                0 => {
                    let cot = if q.rqt == 5 {
                        cause::COUNTER_GENERAL
                    } else {
                        cause::COUNTER_GENERAL + q.rqt
                    };
                    let frozen = db.frozen.clone();
                    let points = db
                        .points
                        .values()
                        .filter(|p| selected.iter().any(|s| s.0 == p.ca && s.1 == p.ioa));
                    out.extend(point_asdus(points, cot, Some(&frozen)));
                }
                frz => {
                    for (pca, ioa, v) in &selected {
                        db.frozen.insert((*pca, *ioa), *v);
                        if frz >= 2
                            && let Some(p) = db.points.get_mut(&(*pca, *ioa))
                        {
                            p.value = PointValue::Counter(0);
                        }
                    }
                }
            }
            out.push(mirror(req, cause::ACTIVATION_TERM, false));
            out
        }
        102 => {
            let db = lock(&shared.db);
            match db.points.get(&(ca, obj.ioa)) {
                None => vec![mirror(req, cause::UNKNOWN_IOA, true)],
                Some(p) => vec![Asdu::single(
                    p.value.type_ids().0,
                    Cot::new(cause::REQUEST),
                    ca,
                    p.ioa,
                    p.value.data(p.quality),
                    None,
                )],
            }
        }
        103 => {
            if c != cause::ACTIVATION {
                return vec![mirror(req, cause::UNKNOWN_CAUSE, true)];
            }
            let Some(time) = obj.time.and_then(|t| t.to_unix_ms(0)) else {
                return vec![mirror(req, cause::ACTIVATION_CON, true)];
            };
            if !config.accept_clock_sync {
                shared.log("clock synchronisation confirmed, station clock left on system time");
                return vec![mirror(req, cause::ACTIVATION_CON, false)];
            }
            lock(&shared.db).clock_offset_ms = time - now_unix_ms();
            shared.log(format!(
                "clock set to {}",
                obj.time.map(|t| t.to_string()).unwrap_or_default()
            ));
            vec![mirror(req, cause::ACTIVATION_CON, false)]
        }
        105 | 107 => {
            if c != cause::ACTIVATION {
                return vec![mirror(req, cause::UNKNOWN_CAUSE, true)];
            }
            vec![mirror(req, cause::ACTIVATION_CON, false)]
        }
        45..=51 | 58..=64 => handle_command(shared, req, obj, selections, pending, config),
        _ => vec![mirror(req, cause::UNKNOWN_TYPE, true)],
    }
}

fn base_command_type(t: TypeId) -> TypeId {
    if (58..=64).contains(&t.0) {
        TypeId(t.0 - 13)
    } else {
        t
    }
}

fn is_select(data: &ObjectData) -> bool {
    match data {
        ObjectData::SingleCommand { qualifier }
        | ObjectData::DoubleCommand { qualifier }
        | ObjectData::StepCommand { qualifier } => qualifier.select,
        ObjectData::SetpointNormalized { qualifier, .. }
        | ObjectData::SetpointScaled { qualifier, .. }
        | ObjectData::SetpointFloat { qualifier, .. } => qualifier.select,
        _ => false,
    }
}

/// The command without its S/E bit, to compare a select with its execute.
fn without_se(data: &ObjectData) -> ObjectData {
    let mut d = data.clone();
    match &mut d {
        ObjectData::SingleCommand { qualifier }
        | ObjectData::DoubleCommand { qualifier }
        | ObjectData::StepCommand { qualifier } => qualifier.select = false,
        ObjectData::SetpointNormalized { qualifier, .. }
        | ObjectData::SetpointScaled { qualifier, .. }
        | ObjectData::SetpointFloat { qualifier, .. } => qualifier.select = false,
        _ => {}
    }
    d
}

fn handle_command(
    shared: &Shared,
    req: &Asdu,
    obj: &InfoObject,
    selections: &mut Vec<Selection>,
    pending: &mut Vec<Pending>,
    config: &OutstationConfig,
) -> Vec<Asdu> {
    let ca = req.ca;
    let c = req.cot.cause;
    if c != cause::ACTIVATION && c != cause::DEACTIVATION {
        return vec![mirror(req, cause::UNKNOWN_CAUSE, true)];
    }
    let control = lock(&shared.db).controls.get(&(ca, obj.ioa)).cloned();
    let Some(control) = control else {
        return vec![mirror(req, cause::UNKNOWN_IOA, true)];
    };
    if base_command_type(req.type_id) != control.type_id {
        return vec![mirror(req, cause::UNKNOWN_TYPE, true)];
    }
    if c == cause::DEACTIVATION {
        selections.retain(|s| !(s.ca == ca && s.ioa == obj.ioa));
        return vec![mirror(req, cause::DEACTIVATION_CON, false)];
    }
    if req.type_id.has_time_tag() {
        let now = lock(&shared.db).now_ms();
        let age = obj.time.and_then(|t| t.to_unix_ms(0)).map(|t| now - t);
        if age.is_none_or(|a| {
            a > config.command_max_age_ms as i64 || a < -(config.command_max_age_ms as i64)
        }) {
            shared.log(format!(
                "command to IOA {} refused: time tag too old or invalid",
                obj.ioa
            ));
            return vec![mirror(req, cause::ACTIVATION_CON, true)];
        }
    }
    if control.refuse {
        return vec![mirror(req, cause::ACTIVATION_CON, true)];
    }
    let now = Instant::now();
    if is_select(&obj.data) {
        selections.retain(|s| !(s.ca == ca && s.ioa == obj.ioa));
        selections.push(Selection {
            ca,
            ioa: obj.ioa,
            data: without_se(&obj.data),
            at: now,
        });
        return vec![mirror(req, cause::ACTIVATION_CON, false)];
    }
    // Execute.
    let selected = selections
        .iter()
        .position(|s| s.ca == ca && s.ioa == obj.ioa);
    let selection_ok = selected.is_some_and(|i| {
        let s = &selections[i];
        s.data == without_se(&obj.data)
            && now.duration_since(s.at) <= Duration::from_millis(config.select_timeout_ms)
    });
    if let Some(i) = selected {
        selections.swap_remove(i);
    }
    if control.select_required && !selection_ok {
        shared.log(format!(
            "execute to IOA {} refused: no valid select",
            obj.ioa
        ));
        return vec![mirror(req, cause::ACTIVATION_CON, true)];
    }
    // Accepted: the equipment moves, the feedback follows after the operating time.
    let feedback = control.feedback_ioa.and_then(|fb| {
        let db = lock(&shared.db);
        let current = db.points.get(&(ca, fb))?.value;
        let target = match (&obj.data, current) {
            (ObjectData::DoubleCommand { qualifier }, PointValue::Double(_)) => {
                PointValue::Double(if qualifier.state == 2 {
                    Dpi::On
                } else {
                    Dpi::Off
                })
            }
            (ObjectData::SingleCommand { qualifier }, v) => v.with_f64(f64::from(qualifier.state)),
            (ObjectData::DoubleCommand { qualifier }, v) => {
                v.with_f64(if qualifier.state == 2 { 1.0 } else { 0.0 })
            }
            (ObjectData::StepCommand { qualifier }, v) => {
                v.with_f64(v.as_f64() + if qualifier.state == 2 { 1.0 } else { -1.0 })
            }
            (ObjectData::SetpointNormalized { value, .. }, v) => {
                v.with_f64(normalized_to_f64(*value))
            }
            (ObjectData::SetpointScaled { value, .. }, v) => v.with_f64(f64::from(*value)),
            (ObjectData::SetpointFloat { value, .. }, v) => v.with_f64(f64::from(*value)),
            (ObjectData::BitstringCommand { value }, v) => v.with_f64(f64::from(*value)),
            _ => return None,
        };
        Some((fb, current, target))
    });
    if let Some((fb, PointValue::Double(_), _)) = feedback {
        // A breaker travels through the intermediate state.
        shared.set_point(
            ca,
            fb,
            PointValue::Double(Dpi::Intermediate),
            None,
            cause::RETURN_REMOTE,
        );
    }
    pending.push(Pending {
        due: now + Duration::from_millis(control.operate_ms),
        ca,
        ioa: obj.ioa,
        type_id: req.type_id,
        data: obj.data.clone(),
        feedback: feedback.map(|(fb, _, target)| (fb, target)),
    });
    vec![mirror(req, cause::ACTIVATION_CON, false)]
}
