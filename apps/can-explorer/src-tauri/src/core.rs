//! Everything the Tauri commands do, without Tauri: the open bus, the DBC, periodic transmit, recording,
//! opened trace files, trace replay and the simulator. Frames go out to the UI in batches (`can-frames`,
//! every 50 ms) with their DBC decoding and protocol label already attached; `can-stats` comes once a
//! second. Recording happens here, from every frame the bus delivers, not from what reaches the UI.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use mt_can::analysis::{self, Activity, Comparison, FieldSpec, IdDetails, SmoothSearch, SmoothSignal, ToggleBit};
use mt_can::bus::rate_text;
use mt_can::dbc::{Dbc, DbcWarning, Message, PhysValue, SignalValue, encode_message_values};
use mt_can::dbcedit::{self, MessageEdit};
use mt_can::flash;
use mt_can::frame::{TimedFrame, now_us};
use mt_can::fuzz::{FuzzPlan, Fuzzer};
use mt_can::log::{LogRecord, Marker, ParsedLog, candump_line, marker_line, parse_log, parse_log_bytes};
use mt_can::logsave::{self, SaveFormat};
use mt_can::obd::{self, Addressing, Car, Pid, Route, TroubleCodes};
use mt_can::protocols::{Decoder, Layer, nrc_name};
use mt_can::uds::{self, Custom, DataValue, Fault};
use mt_can::rules::{Engine, Rule, parse_changes, parse_triggers};
use mt_can::sim::{SIM_DBC, SimAction, SimState, Simulator};
use mt_can::{BusEvent, CanFrame, CanHandle, CanSender, Direction, InterfaceConfig, PortInfo, VirtualBus};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinHandle;

/// Event sink: `(event name, JSON payload)`.
pub type Emit = Arc<dyn Fn(&str, Json) + Send + Sync>;

const BATCH_MS: u64 = 50;
/// Frames per batch at most; above that the oldest frames of the batch make way and the UI gets the number it
/// did not see (`dropped`). Recording and the counters still see every frame.
const MAX_BATCH: usize = 2000;

fn es(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// A frame as the UI sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameView {
    pub ts: u64,
    pub dir: Direction,
    pub id: u32,
    pub ext: bool,
    pub rtr: bool,
    pub fd: bool,
    pub brs: bool,
    /// CAN FD error state indicator (the sender was error passive).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub esi: bool,
    pub dlc: u8,
    pub data: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flexray: Option<mt_can::frame::FlexRay>,
    /// DBC message name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub msg: Option<String>,
    /// DBC signals: `[name, value, unit, label]`. The label is the value table text, or the exact
    /// value when a JSON number can not carry it (`NaN`, `Inf`, integers wider than 53 bits).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sigs: Vec<(String, f64, String, Option<String>)>,
    /// J1939, CANopen or OBD-II label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// `protocol` keeps ISO-TP / J1939 transport state between the frames of one stream.
fn view(f: &TimedFrame, dbc: Option<&DbcSet>, layer: Layer, protocol: &mut Decoder) -> FrameView {
    let (msg, sigs) = match dbc.and_then(|d| d.decode(&f.frame)) {
        Some((m, v)) => (Some(m.name.clone()), v.into_iter().map(|s| (s.name, s.value, s.unit, s.label.or(s.text))).collect()),
        None => (None, Vec::new()),
    };
    FrameView {
        ts: f.ts_us,
        dir: f.dir,
        id: f.frame.id,
        ext: f.frame.extended,
        rtr: f.frame.rtr,
        fd: f.frame.fd,
        brs: f.frame.brs,
        esi: f.frame.esi,
        dlc: f.frame.dlc(),
        data: f.frame.data.clone(),
        flexray: f.frame.flexray,
        msg,
        sigs,
        label: protocol.describe(&f.frame, layer),
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub rx: u64,
    pub tx: u64,
    pub errors: u64,
    /// Frames the UI did not get because the bus was faster than the batches.
    pub dropped: u64,
    pub rx_per_sec: f64,
    pub tx_per_sec: f64,
    /// Estimated bus load in percent (needs a known bit rate).
    pub load: Option<f64>,
    /// The controller's error state and counters, once the adapter has reported them.
    pub bus_state: Option<mt_can::frame::BusStatus>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnInfo {
    pub description: String,
    pub log_name: String,
    pub can_send: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbcSignalView {
    pub name: String,
    pub start_bit: u16,
    pub length: u16,
    pub byte_order: String,
    pub value_type: String,
    pub factor: f64,
    pub offset: f64,
    pub min: f64,
    pub max: f64,
    pub unit: String,
    pub multiplex: Option<String>,
    /// Multiplexing as the SG_ line has it, for editing.
    pub mux: Option<String>,
    pub comment: String,
    pub values: Vec<(i64, String)>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbcMessageView {
    pub id: u32,
    pub ext: bool,
    pub name: String,
    pub size: u16,
    pub transmitter: String,
    pub cycle_ms: Option<u32>,
    pub fd: bool,
    pub brs: bool,
    pub comment: String,
    pub signals: Vec<DbcSignalView>,
    /// Number of the file it is in.
    pub file: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbcFileView {
    pub name: String,
    pub messages: usize,
    /// Messages another file, loaded before, already describes.
    pub hidden: usize,
    pub dirty: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbcView {
    pub name: String,
    pub version: String,
    pub nodes: Vec<String>,
    pub messages: Vec<DbcMessageView>,
    pub skipped: usize,
    /// Statements that could not be read (skipped) and other problems, with their line.
    pub warnings: Vec<DbcWarning>,
    /// J1939 database: frames match messages by PGN.
    pub j1939: bool,
    pub files: Vec<DbcFileView>,
}

fn dbc_view(name: &str, d: &Dbc) -> DbcView {
    DbcView {
        name: name.to_string(),
        version: d.version.clone(),
        nodes: d.nodes.clone(),
        skipped: d.skipped,
        warnings: d.warnings.clone(),
        j1939: d.j1939,
        files: Vec::new(),
        messages: d
            .messages
            .iter()
            .map(|m| DbcMessageView {
                id: m.id,
                ext: m.extended,
                name: m.name.clone(),
                size: m.size,
                transmitter: m.transmitter.clone(),
                cycle_ms: m.cycle_ms,
                fd: m.fd,
                brs: m.brs,
                comment: m.comment.clone(),
                file: 0,
                signals: m
                    .signals
                    .iter()
                    .map(|s| DbcSignalView {
                        name: s.name.clone(),
                        start_bit: s.start_bit,
                        length: s.length,
                        byte_order: format!("{:?}", s.byte_order).to_lowercase(),
                        value_type: format!("{:?}", s.value_type).to_lowercase(),
                        factor: s.factor,
                        offset: s.offset,
                        min: s.min,
                        max: s.max,
                        unit: s.unit.clone(),
                        multiplex: s.mux_label(),
                        mux: s.mux_label_plain(),
                        comment: s.comment.clone(),
                        values: s.values.clone(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// A frame to send, as the UI writes it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameIn {
    pub id: u32,
    pub ext: bool,
    #[serde(default)]
    pub rtr: bool,
    #[serde(default)]
    pub fd: bool,
    #[serde(default)]
    pub brs: bool,
    /// Hex bytes.
    #[serde(default)]
    pub data: String,
    #[serde(default)]
    pub rtr_len: u8,
}

impl FrameIn {
    fn id_text(&self) -> String {
        if self.ext { format!("{:08X}", self.id) } else { format!("{:03X}", self.id) }
    }

    pub fn frame(&self) -> Result<CanFrame, String> {
        let data = mt_can::frame::parse_hex_bytes(&self.data).map_err(es)?;
        let f = CanFrame { id: self.id, extended: self.ext, rtr: self.rtr, fd: self.fd, brs: self.brs, esi: false, data, rtr_len: self.rtr_len, flexray: None };
        f.validate().map_err(es)?;
        Ok(f)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayRequest {
    /// The log's text; not used when there is a path.
    #[serde(default)]
    pub text: String,
    /// The log file, in any format the app reads.
    #[serde(default)]
    pub path: Option<String>,
    /// 1.0 is the recorded timing.
    pub speed: f64,
    pub repeat: bool,
    /// Only frames whose identifiers are listed (empty: all).
    #[serde(default)]
    pub ids: Vec<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayInfo {
    pub frames: usize,
    pub duration_s: f64,
    /// What was skipped or made up while reading the log.
    pub notes: Vec<String>,
}

/// An opened trace file, kept in the backend; the UI reads it a page at a time with [`Core::trace_page`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceInfo {
    pub name: String,
    /// Frames in the file.
    pub frames: usize,
    pub format: &'static str,
    pub first_ts: u64,
    pub last_ts: u64,
    /// What was skipped or made up while reading the file.
    pub notes: Vec<String>,
    /// Moments marked while it was recorded.
    pub markers: Vec<Marker>,
}

/// One identifier of an opened trace, for the Monitor: its last frame, how many there were, and when each byte last changed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceIdView {
    pub last: FrameView,
    pub count: u64,
    pub first_ts: u64,
    /// Mean period, ms; `None` for a single frame.
    pub period_ms: Option<f64>,
    pub changed_at: Vec<u64>,
}

/// A recording that ended.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordInfo {
    pub path: String,
    pub frames: u64,
}

/// Where an analysis takes its frames from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The opened trace file.
    Trace,
    /// The last [`LIVE_MAX`] frames of the open bus.
    Live,
    A,
    B,
}

/// One of the two recordings to compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    A,
    B,
}

#[derive(Default)]
struct SideData {
    names: Vec<String>,
    frames: Arc<Vec<LogRecord>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SideInfo {
    /// Files and captures in it.
    pub names: Vec<String>,
    pub frames: usize,
    pub capturing: bool,
}

/// What the reader of the bus keeps for the analyses.
#[derive(Default)]
struct Kept {
    live: VecDeque<LogRecord>,
    a: SideData,
    b: SideData,
    /// The side that takes the frames of the bus at the moment.
    capture: Option<Side>,
    /// Where the answers to diagnostic requests go.
    obd: Option<obd::Tap>,
    /// Received frames for the rules that are running.
    rules: Option<tokio::sync::mpsc::Sender<CanFrame>>,
    /// Received frames for the bridge.
    bridge: Option<tokio::sync::mpsc::Sender<CanFrame>>,
    /// Moments marked on the open bus, and in the opened trace.
    live_markers: Vec<Marker>,
    trace_markers: Vec<Marker>,
}

impl Kept {
    fn side(&mut self, s: Side) -> &mut SideData {
        match s {
            Side::A => &mut self.a,
            Side::B => &mut self.b,
        }
    }

    fn push(&mut self, f: &TimedFrame) {
        if f.dir == Direction::Rx
            && let Some(tap) = &self.obd
        {
            tap.offer(&f.frame);
        }
        if f.dir == Direction::Rx
            && let Some(tx) = &self.rules
        {
            let _ = tx.try_send(f.frame.clone());
        }
        let r = LogRecord { ts_us: f.ts_us, iface: String::new(), dir: f.dir, frame: f.frame.clone() };
        if let Some(s) = self.capture {
            let d = self.side(s);
            if d.frames.len() < CAPTURE_MAX {
                Arc::make_mut(&mut d.frames).push(r.clone());
            } else {
                self.capture = None;
            }
        }
        if f.dir == Direction::Rx
            && let Some(tx) = &self.bridge
        {
            let _ = tx.try_send(f.frame.clone());
        }
        if self.live.len() >= LIVE_MAX {
            self.live.pop_front();
        }
        self.live.push_back(r);
    }
}

type KeptSlot = Arc<StdMutex<Kept>>;

/// Live frames kept for the Analyze tab: about a minute of a full 500 kbit/s bus.
pub const LIVE_MAX: usize = 200_000;
/// Frames one captured side holds at most.
const CAPTURE_MAX: usize = 1_000_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRequest {
    pub source: Source,
    pub path: String,
    pub format: SaveFormat,
    /// Only frames from this time to that, in seconds from the first frame.
    #[serde(default)]
    pub from_s: Option<f64>,
    #[serde(default)]
    pub to_s: Option<f64>,
    /// Only these identifiers (keys, bit 31 set for 29-bit); all when empty.
    #[serde(default)]
    pub keys: Vec<u32>,
}

/// Reads a log file from disk, off the async threads.
async fn read_log(path: &str) -> Result<ParsedLog, String> {
    let p = path.to_string();
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&p).map_err(|e| format!("Cannot read {p}: {e}"))?;
        parse_log_bytes(&bytes).map_err(es)
    })
    .await
    .map_err(es)?
}

/// Most frames [`Core::trace_page`] returns at once.
pub const TRACE_PAGE_MAX: usize = 20_000;

/// Values asked for over and over.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObdPoll {
    pub addressing: Addressing,
    /// Control unit and PID of each.
    pub items: Vec<(u8, u8)>,
    /// Requests per second, at most.
    pub rate: f64,
}

/// The answer to a raw request; both empty when there was none.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UdsReply {
    pub data: Option<Vec<u8>>,
    pub refused: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObdScan {
    #[serde(flatten)]
    pub car: Car,
    /// Frames were received on this connection (before or during the scan).
    pub heard: bool,
}

/// A stretch of a recording between two markers.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    /// The marker it starts with; empty for the time before the first one.
    pub text: String,
    pub from_ts: u64,
    /// Not included.
    pub to_ts: u64,
    pub frames: usize,
}

/// A frame sent by triggers, as typed.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleIn {
    pub key: String,
    pub frame: FrameIn,
    pub triggers: String,
    #[serde(default)]
    pub changes: String,
}

impl RuleIn {
    pub fn rule(&self) -> Result<Rule, String> {
        let r = Rule { key: self.key.clone(), frame: self.frame.frame()?, triggers: parse_triggers(&self.triggers)?, changes: parse_changes(&self.changes)? };
        r.check()?;
        Ok(r)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FuzzRequest {
    pub plan: FuzzPlan,
    /// Time between two bursts, and frames in each.
    pub delay_ms: f64,
    pub burst: u32,
    /// Stop after this many frames.
    pub count: Option<u64>,
    /// The user accepted that anything can happen.
    pub confirmed: bool,
}

/// A second bus, and which frames go across.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeRequest {
    pub config: InterfaceConfig,
    /// From the open bus to the second one, and back.
    pub there: bool,
    pub back: bool,
    /// Identifiers (keys, bit 31 for 29-bit) that go across, or that do not when `block` is set. Empty: all go.
    pub keys: Vec<u32>,
    pub block: bool,
}

impl BridgeRequest {
    fn passes(&self, f: &CanFrame) -> bool {
        self.keys.is_empty() || self.keys.contains(&f.key()) != self.block
    }
}

struct BridgeRun {
    task: JoinHandle<()>,
    second: CanHandle,
}

/// How long the bus is listened to before control units are searched for: longer than the usual heartbeat of a second.
const LISTEN_FIRST: Duration = Duration::from_millis(1300);

/// Fuzzed frames kept to look back at.
const FUZZ_KEEP: usize = 200;

struct Bus {
    handle: CanHandle,
    /// Asks OBD-II requests; none on a listen-only connection.
    obd: Option<Arc<Mutex<obd::Client>>>,
    sender: CanSender,
    reader: JoinHandle<()>,
    bitrate: Option<u32>,
    data_bitrate: Option<u32>,
    log_name: String,
}

/// One loaded DBC file, with its text so that it can be changed and saved.
struct DbcFile {
    name: String,
    text: String,
    dbc: Dbc,
    /// Changed since it was opened or saved.
    dirty: bool,
}

/// The loaded DBC files. A frame is decoded by the first one that describes it.
struct DbcSet(Vec<DbcFile>);

impl DbcSet {
    fn decode(&self, f: &CanFrame) -> Option<(&Message, Vec<SignalValue>)> {
        // An exact identifier in any file goes before a J1939 match by parameter group.
        let exact = self.0.iter().find(|d| d.dbc.message(f.id, f.extended).is_some());
        exact.and_then(|d| d.dbc.decode(f)).or_else(|| self.0.iter().find_map(|d| d.dbc.decode(f)))
    }

    fn message_by_name(&self, name: &str) -> Option<&Message> {
        self.0.iter().find_map(|d| d.dbc.message_by_name(name))
    }

    /// All files as one, for the screen: of messages with the same identifier or name only the one that is used.
    fn view(&self) -> DbcView {
        let mut out = DbcView { name: String::new(), version: String::new(), nodes: Vec::new(), messages: Vec::new(), skipped: 0, warnings: Vec::new(), j1939: false, files: Vec::new() };
        let (mut ids, mut names) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        for (i, f) in self.0.iter().enumerate() {
            let v = dbc_view(&f.name, &f.dbc);
            let mut hidden = 0;
            for mut m in v.messages {
                m.file = i;
                if ids.insert((m.id, m.ext)) && names.insert(m.name.clone()) { out.messages.push(m) } else { hidden += 1 }
            }
            out.name = if i == 0 { v.name } else { format!("{} + {}", out.name, v.name) };
            if i == 0 {
                out.version = v.version;
            }
            out.nodes.extend(v.nodes.into_iter().filter(|n| !out.nodes.contains(n)).collect::<Vec<_>>());
            out.skipped += v.skipped;
            out.warnings.extend(v.warnings);
            out.j1939 |= v.j1939;
            out.files.push(DbcFileView { name: f.name.clone(), messages: f.dbc.messages.len(), hidden, dirty: f.dirty });
        }
        out
    }
}

#[derive(Default)]
struct Shared {
    dbc: Option<DbcSet>,
    layer: Layer,
}

/// Every frame the reader sees goes to the recording file, whatever reaches the UI.
struct Recorder {
    path: String,
    iface: String,
    out: BufWriter<File>,
    frames: u64,
    last_flush: Instant,
}

type RecorderSlot = Arc<StdMutex<Option<Recorder>>>;

/// How often the recording file is flushed while frames come in.
const RECORD_FLUSH: Duration = Duration::from_millis(500);

impl Recorder {
    fn write(&mut self, f: &TimedFrame) -> std::io::Result<()> {
        self.out.write_all(candump_line(f, &self.iface).as_bytes())?;
        self.out.write_all(b"\n")?;
        self.frames += 1;
        Ok(())
    }
}

/// Ends the recording (if any): flushes the file and tells the UI with `can-record`.
fn finish_recording(slot: &RecorderSlot, emit: &Emit, reason: Option<&str>, error: Option<String>) -> Option<RecordInfo> {
    let mut rec = slot.lock().unwrap_or_else(|p| p.into_inner()).take()?;
    let error = error.or_else(|| rec.out.flush().err().map(|e| e.to_string()));
    let info = RecordInfo { path: rec.path.clone(), frames: rec.frames };
    emit(
        "can-record",
        json!({ "state": "stopped", "path": info.path, "frames": info.frames, "reason": reason, "error": error }),
    );
    Some(info)
}

/// The running replay, and what tells the UI when it ends.
struct Replay {
    task: JoinHandle<()>,
    /// Frames sent in the current pass, and the frame count of a pass, for the stop event.
    pos: Arc<std::sync::atomic::AtomicUsize>,
    total: usize,
}

/// What a firmware file holds.
#[derive(Debug, Clone, Serialize)]
pub struct FlashFile {
    pub kind: &'static str,
    pub parts: Vec<FlashPart>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FlashPart {
    pub address: u32,
    pub size: usize,
    pub crc: u32,
}

async fn read_firmware(path: &str, address: &str) -> Result<(&'static str, Vec<flash::Segment>), String> {
    let a = address.trim();
    let a = a.strip_prefix("0x").or_else(|| a.strip_prefix("0X")).unwrap_or(a);
    let address = if a.is_empty() { 0 } else { u32::from_str_radix(a, 16).map_err(|_| "The address is a hex number of up to 8 digits.")? };
    let bytes = tokio::fs::read(path).await.map_err(|e| format!("{path}: {e}"))?;
    flash::read_file(&bytes, address)
}

pub struct Core {
    emit: Emit,
    vbus: VirtualBus,
    bus: Mutex<Option<Bus>>,
    shared: Arc<RwLock<Shared>>,
    recorder: RecorderSlot,
    periodic: Mutex<HashMap<String, JoinHandle<()>>>,
    replay: Mutex<Option<Replay>>,
    trace: Mutex<Option<(String, Arc<Vec<LogRecord>>)>>,
    kept: KeptSlot,
    obd_poll: Mutex<Option<JoinHandle<()>>>,
    uds_poll: Mutex<Option<JoinHandle<()>>>,
    rules_task: Mutex<Option<JoinHandle<()>>>,
    fuzz_task: Mutex<Option<JoinHandle<()>>>,
    bridge: Mutex<Option<BridgeRun>>,
    /// What the open bus was opened with.
    config: StdMutex<Option<InterfaceConfig>>,
    /// Where the key goes that a running upload waits for.
    flash_key: StdMutex<Option<tokio::sync::oneshot::Sender<Vec<u8>>>>,
    flash_stop: Arc<std::sync::atomic::AtomicBool>,
    /// Counts up to stop the search that is running.
    uds_search: Arc<std::sync::atomic::AtomicU32>,
    sim: Mutex<Option<Simulator>>,
}

impl Core {
    pub fn new(emit: Emit) -> Self {
        Core {
            emit,
            vbus: VirtualBus::new(),
            bus: Mutex::new(None),
            shared: Arc::new(RwLock::new(Shared::default())),
            recorder: Arc::new(StdMutex::new(None)),
            periodic: Mutex::new(HashMap::new()),
            replay: Mutex::new(None),
            trace: Mutex::new(None),
            kept: Arc::default(),
            obd_poll: Mutex::new(None),
            uds_poll: Mutex::new(None),
            rules_task: Mutex::new(None),
            fuzz_task: Mutex::new(None),
            bridge: Mutex::new(None),
            config: StdMutex::new(None),
            flash_key: StdMutex::new(None),
            flash_stop: Arc::default(),
            uds_search: Arc::default(),
            sim: Mutex::new(None),
        }
    }

    fn log(&self, direction: &str, message: impl Into<String>) {
        (self.emit)("can-log", json!({ "direction": direction, "message": message.into() }));
    }

    pub fn list_ports(&self) -> Result<Vec<PortInfo>, String> {
        mt_can::list_ports().map_err(es)
    }

    /// gs_usb (candleLight) adapters that are plugged in.
    pub async fn list_gsusb(&self) -> Result<Vec<mt_can::gsusb::GsUsbDevice>, String> {
        mt_can::gsusb::list_devices().await.map_err(es)
    }

    /// SocketCAN interfaces (Linux): names of `/sys/class/net` entries of type 280 (ARPHRD_CAN).
    pub fn list_socketcan(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
            for e in rd.flatten() {
                let t = std::fs::read_to_string(e.path().join("type")).unwrap_or_default();
                if t.trim() == "280" {
                    out.push(e.file_name().to_string_lossy().into_owned());
                }
            }
        }
        out.sort();
        out
    }

    pub async fn connect(&self, cfg: InterfaceConfig) -> Result<ConnInfo, String> {
        self.disconnect().await;
        let mut handle = mt_can::open(&cfg, &self.vbus).await.map_err(es)?;
        let events = handle.take_events().ok_or("bus has no event stream")?;
        let (bitrate, data_bitrate) = match &cfg {
            InterfaceConfig::Slcan { bitrate, data_bitrate, .. } | InterfaceConfig::GsUsb { bitrate, data_bitrate, .. } => {
                (Some(*bitrate), data_bitrate.filter(|d| *d > 0))
            }
            // The simulator's nominal rate; its FD frames are counted at a 2 Mbit/s data phase.
            InterfaceConfig::Pcan { bitrate, .. } => (Some(*bitrate), None),
            InterfaceConfig::Virtual => (Some(500_000), Some(2_000_000)),
            InterfaceConfig::Socketcan { ifname } => socketcan_bitrates(ifname),
            InterfaceConfig::Gvret { bitrate, .. } => (Some(*bitrate).filter(|b| *b > 0), None),
            InterfaceConfig::Socketcand { .. } | InterfaceConfig::Mqtt { .. } | InterfaceConfig::Flexray { .. } => (None, None),
        };
        let can_send = !matches!(
            cfg,
            InterfaceConfig::Slcan { listen_only: true, .. }
                | InterfaceConfig::GsUsb { listen_only: true, .. }
                | InterfaceConfig::Pcan { listen_only: true, .. }
                | InterfaceConfig::Gvret { listen_only: true, .. }
                | InterfaceConfig::Flexray { .. }
        );
        let rates = Rates { nominal: bitrate, data: data_bitrate };
        let (obd, tap) = can_send.then(|| obd::Client::new(handle.sender())).unzip();
        let obd = obd.map(|c| Arc::new(Mutex::new(c)));
        {
            let mut k = self.kept();
            k.live.clear();
            k.live_markers.clear();
            k.obd = tap;
        }
        let reader = tokio::spawn(reader(events, self.emit.clone(), self.shared.clone(), self.recorder.clone(), self.kept.clone(), rates));
        let sender = handle.sender();
        let description = handle.description.clone();
        let log_name = cfg.log_name();
        *self.bus.lock().await = Some(Bus { handle, obd, sender, reader, bitrate, data_bitrate, log_name: log_name.clone() });
        let rate = match (bitrate, data_bitrate) {
            (Some(b), Some(d)) => format!(" ({} / {} data)", rate_text(b), rate_text(d)),
            (Some(b), None) => format!(" ({})", rate_text(b)),
            _ => String::new(),
        };
        self.log("info", format!("Opened {description}{rate}"));
        *self.config.lock().unwrap_or_else(|p| p.into_inner()) = Some(cfg);
        Ok(ConnInfo { description, log_name, can_send })
    }

    /// Listens at each of `rates` until frames arrive (never sending or acknowledging); see [`mt_can::bus::find_bitrate`].
    pub async fn find_bitrate(&self, cfg: InterfaceConfig, rates: Vec<u32>) -> Result<mt_can::bus::BitrateSearch, String> {
        self.disconnect().await;
        let emit = self.emit.clone();
        mt_can::bus::find_bitrate(&cfg, &rates, |rate| emit("can-find", json!({ "bitrate": rate }))).await.map_err(es)
    }

    pub async fn disconnect(&self) {
        self.stop_all_periodic().await;
        self.stop_replay(Some("disconnected")).await;
        self.obd_stop().await;
        self.uds_stop().await;
        self.rules_stop().await;
        self.fuzz_stop().await;
        self.bridge_stop().await;
        if let Some(b) = self.bus.lock().await.take() {
            b.handle.close().await;
            // The reader ends on `Closed`; give it a moment to flush its last batch.
            let _ = tokio::time::timeout(Duration::from_millis(200), b.reader).await;
        }
        finish_recording(&self.recorder, &self.emit, Some("disconnected"), None);
        let mut k = self.kept();
        k.capture = None;
        k.obd = None;
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|p| p.into_inner())
    }

    async fn sender(&self) -> Result<CanSender, String> {
        self.bus.lock().await.as_ref().map(|b| b.sender.clone()).ok_or_else(|| "Not connected to a bus.".to_string())
    }

    pub async fn send(&self, frame: FrameIn) -> Result<(), String> {
        let f = frame.frame()?;
        self.sender().await?.send(f).await.map_err(es)
    }

    /// cansend syntax: `123#DEADBEEF`.
    pub async fn send_text(&self, text: String) -> Result<(), String> {
        let mut f = mt_can::log::parse_frame(&text).map_err(es)?;
        if f.esi {
            // The error state indicator is the controller's own state; no controller sends it on request.
            f.esi = false;
            self.log("info", "ESI (flag 2) is set by a controller that is error passive and cannot be sent; the frame went out without it.");
        }
        self.sender().await?.send(f).await.map_err(es)
    }

    /// Sends `frame` every `period_ms` (at least 1 ms; fractions allowed) on a fixed schedule: each frame is due one
    /// period after the previous one was due, not after it was sent, so the average rate holds. After a stall of
    /// more than [`MAX_BEHIND`] the schedule restarts from now instead of sending the backlog in one burst.
    pub async fn periodic_start(&self, key: String, frame: FrameIn, period_ms: Option<f64>, count: Option<u64>) -> Result<(), String> {
        let f = frame.frame()?;
        let period_ms = period_ms.filter(|p| p.is_finite() && *p >= 1.0 && *p <= 86_400_000.0).ok_or(
            "The period must be a number of milliseconds, at least 1.",
        )?;
        if count == Some(0) {
            return Err("The count must be at least 1.".into());
        }
        let tx = self.sender().await?;
        let emit = self.emit.clone();
        let k = key.clone();
        let period = Duration::from_secs_f64(period_ms / 1000.0);
        let task = tokio::spawn(async move {
            let mut next = tokio::time::Instant::now();
            let mut n = 0u64;
            loop {
                if next > tokio::time::Instant::now() {
                    tokio::time::sleep_until(next).await;
                }
                if let Err(e) = tx.send(f.clone()).await {
                    emit("can-periodic", json!({ "key": k, "stopped": true, "error": e.to_string() }));
                    return;
                }
                n += 1;
                if count.is_some_and(|c| n >= c) {
                    emit("can-periodic", json!({ "key": k, "stopped": true, "sent": n }));
                    return;
                }
                next += period;
                let now = tokio::time::Instant::now();
                if now > next + MAX_BEHIND.max(period * 2) {
                    next = now;
                }
            }
        });
        if let Some(old) = self.periodic.lock().await.insert(key, task) {
            old.abort();
        }
        Ok(())
    }

    pub async fn periodic_stop(&self, key: &str) {
        if let Some(t) = self.periodic.lock().await.remove(key) {
            t.abort();
        }
    }

    async fn stop_all_periodic(&self) {
        for (_, t) in self.periodic.lock().await.drain() {
            t.abort();
        }
    }

    // ── Recording ──

    /// Records every frame of the open bus to `path` (candump log), from now until [`Core::record_stop`] or the
    /// bus closes. The file is replaced.
    pub async fn record_start(&self, path: String) -> Result<(), String> {
        let iface = self.bus.lock().await.as_ref().map(|b| b.log_name.clone()).ok_or("Connect to a bus first.")?;
        let file = File::create(&path).map_err(|e| format!("Cannot record to {path}: {e}"))?;
        finish_recording(&self.recorder, &self.emit, Some("restarted"), None);
        *self.recorder.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(Recorder { path, iface, out: BufWriter::with_capacity(256 * 1024, file), frames: 0, last_flush: Instant::now() });
        Ok(())
    }

    /// Ends the recording; `None` when there was none.
    pub async fn record_stop(&self) -> Option<RecordInfo> {
        finish_recording(&self.recorder, &self.emit, Some("stopped"), None)
    }

    // ── DBC ──

    /// Loads a file in place of the ones that are loaded.
    pub async fn dbc_load(&self, name: String, text: String) -> Result<DbcView, String> {
        self.dbc_open(name, text, false).await
    }

    /// Loads a file, next to the loaded ones with `add`.
    pub async fn dbc_open(&self, name: String, text: String, add: bool) -> Result<DbcView, String> {
        let d = mt_can::Dbc::parse(&text).map_err(es)?;
        self.log("info", format!("Loaded {name}: {} messages, {} signals", d.messages.len(), d.signal_count()));
        for w in &d.warnings {
            let at = if w.line > 0 { format!(" line {}", w.line) } else { String::new() };
            let src = if w.source.is_empty() { String::new() } else { format!(": {}", w.source) };
            self.log("error", format!("DBC{at}: {}{src}", w.message));
        }
        let mut s = self.shared.write().await;
        let set = s.dbc.get_or_insert_with(|| DbcSet(Vec::new()));
        let file = DbcFile { name, text, dbc: d, dirty: false };
        if add {
            set.0.push(file);
        } else {
            // Files with changes that were not saved stay, after the new one.
            set.0.retain(|f| f.dirty);
            set.0.insert(0, file);
        }
        Ok(set.view())
    }

    /// Starts an empty file next to the loaded ones.
    pub async fn dbc_new(&self) -> Result<DbcView, String> {
        let n = self.shared.read().await.dbc.as_ref().map_or(0, |d| d.0.len()) + 1;
        let mut s = self.shared.write().await;
        let mut dbc = Dbc::parse(dbcedit::NEW_FILE).map_err(es)?;
        // It has no messages because it is new.
        dbc.warnings.clear();
        let set = s.dbc.get_or_insert_with(|| DbcSet(Vec::new()));
        set.0.push(DbcFile { name: format!("new-{n}.dbc"), text: dbcedit::NEW_FILE.into(), dbc, dirty: false });
        Ok(set.view())
    }

    /// Unloads one file; `None` when no other is left.
    pub async fn dbc_unload(&self, file: usize) -> Option<DbcView> {
        let mut s = self.shared.write().await;
        let set = s.dbc.as_mut()?;
        if file < set.0.len() {
            set.0.remove(file);
        }
        if set.0.is_empty() {
            s.dbc = None;
        }
        s.dbc.as_ref().map(DbcSet::view)
    }

    /// Writes a message into a file: a new one, one in place of the message with key `old`, or none, which removes it.
    pub async fn dbc_change(&self, file: usize, old: Option<u32>, message: Option<MessageEdit>) -> Result<DbcView, String> {
        let mut s = self.shared.write().await;
        let set = s.dbc.as_mut().ok_or("No DBC file is loaded.")?;
        let f = set.0.get_mut(file).ok_or("The DBC file is not loaded any more.")?;
        let text = dbcedit::change(&f.text, old, message.as_ref())?;
        f.dbc = Dbc::parse(&text).map_err(es)?;
        f.text = text;
        f.dirty = true;
        Ok(set.view())
    }

    /// One file on its own, with the messages another file hides.
    pub async fn dbc_file(&self, file: usize) -> Result<DbcView, String> {
        let s = self.shared.read().await;
        let f = s.dbc.as_ref().and_then(|d| d.0.get(file)).ok_or("The DBC file is not loaded any more.")?;
        Ok(dbc_view(&f.name, &f.dbc))
    }

    /// Writes a file to disk as it is now.
    pub async fn dbc_save(&self, file: usize, path: String) -> Result<DbcView, String> {
        let mut s = self.shared.write().await;
        let set = s.dbc.as_mut().ok_or("No DBC file is loaded.")?;
        let f = set.0.get_mut(file).ok_or("The DBC file is not loaded any more.")?;
        std::fs::write(&path, dbc_bytes(&f.text)).map_err(|e| format!("Cannot write {path}: {e}"))?;
        f.name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_string();
        f.dirty = false;
        Ok(set.view())
    }

    pub async fn dbc_load_sim(&self) -> Result<DbcView, String> {
        self.dbc_load("simulator.dbc".into(), SIM_DBC.into()).await
    }

    pub async fn dbc_clear(&self) {
        self.shared.write().await.dbc = None;
    }

    pub fn sim_dbc_text(&self) -> &'static str {
        SIM_DBC
    }

    /// Builds the data of a DBC message from signal values (hex).
    /// Values are numbers, or text for exact integers of signals wider than 53 bits.
    pub async fn dbc_encode(&self, message: String, values: HashMap<String, PhysValue>) -> Result<FrameView, String> {
        let s = self.shared.read().await;
        let d = s.dbc.as_ref().ok_or("No DBC file is loaded.")?;
        let m = d.message_by_name(&message).ok_or_else(|| format!("{message} is not in the DBC file."))?;
        let data = encode_message_values(m, &values, None).map_err(es)?;
        // The DBC's frame format (VFrameFormat, CANFD_BRS); anything over 8 bytes is FD regardless.
        let fd = m.fd || data.len() > 8;
        let frame = CanFrame { id: m.id, extended: m.extended, rtr: false, fd, brs: fd && m.brs, esi: false, data, rtr_len: 0, flexray: None };
        frame.validate().map_err(es)?;
        Ok(view(&TimedFrame { ts_us: now_us(), dir: Direction::Tx, frame }, Some(d), s.layer, &mut Decoder::new()))
    }

    pub async fn set_layer(&self, layer: Layer) {
        self.shared.write().await.layer = layer;
    }

    /// Decodes a whole trace file with the current DBC and layer. Prefer [`Core::trace_open`] and
    /// [`Core::trace_page`] for files of any size.
    pub async fn decode_frames(&self, text: String) -> Result<Vec<FrameView>, String> {
        let log = parse_log(&text).map_err(es)?;
        let s = self.shared.read().await;
        let dbc = s.dbc.as_ref();
        let mut protocol = Decoder::new();
        Ok(log.records.iter().map(|r| view(&timed(r), dbc, s.layer, &mut protocol)).collect())
    }

    // ── Opened trace files ──

    /// Reads a trace file (candump, Vector ASC, PCAN TRC or CSV) and keeps it here; nothing is decoded until the UI
    /// asks for a page.
    pub async fn trace_open(&self, name: String, text: String) -> Result<TraceInfo, String> {
        let log = parse_log(&text).map_err(es)?;
        drop(text);
        self.trace_keep(name, log).await
    }

    /// Opens a trace file of any format the app reads, text or binary.
    pub async fn trace_open_path(&self, path: String) -> Result<TraceInfo, String> {
        let log = read_log(&path).await?;
        self.trace_keep(path, log).await
    }

    async fn trace_keep(&self, name: String, log: ParsedLog) -> Result<TraceInfo, String> {
        let notes = log.notes();
        let info = TraceInfo {
            name: name.clone(),
            frames: log.records.len(),
            format: log.format.name(),
            first_ts: log.records.first().map(|r| r.ts_us).unwrap_or(0),
            last_ts: log.records.last().map(|r| r.ts_us).unwrap_or(0),
            notes,
            markers: log.markers.clone(),
        };
        self.kept().trace_markers = log.markers;
        *self.trace.lock().await = Some((name, Arc::new(log.records)));
        Ok(info)
    }

    /// Frames `start..start + count` of the opened trace, decoded with the current DBC and layer.
    pub async fn trace_page(&self, start: usize, count: usize) -> Result<Vec<FrameView>, String> {
        let t = self.trace.lock().await;
        let (_, recs) = t.as_ref().ok_or("No trace file is open.")?;
        let s = self.shared.read().await;
        let dbc = s.dbc.as_ref();
        let end = start.saturating_add(count.min(TRACE_PAGE_MAX)).min(recs.len());
        let mut protocol = Decoder::new();
        Ok(recs[start.min(end)..end].iter().map(|r| view(&timed(r), dbc, s.layer, &mut protocol)).collect())
    }

    /// One row per identifier (and direction) of the opened trace, for the Monitor.
    pub async fn trace_ids(&self) -> Result<Vec<TraceIdView>, String> {
        let t = self.trace.lock().await;
        let (_, recs) = t.as_ref().ok_or("No trace file is open.")?;
        struct Acc {
            last: usize,
            count: u64,
            first_ts: u64,
            changed_at: Vec<u64>,
        }
        let mut by_key: HashMap<(u32, bool), Acc> = HashMap::new();
        let mut order = Vec::new();
        for (i, r) in recs.iter().enumerate() {
            let key = (r.frame.key(), r.dir == Direction::Tx);
            match by_key.get_mut(&key) {
                None => {
                    order.push(key);
                    by_key.insert(key, Acc { last: i, count: 1, first_ts: r.ts_us, changed_at: vec![r.ts_us; r.frame.data.len()] });
                }
                Some(a) => {
                    let prev = &recs[a.last].frame.data;
                    a.changed_at.resize(r.frame.data.len(), r.ts_us);
                    for (k, b) in r.frame.data.iter().enumerate() {
                        if prev.get(k) != Some(b) {
                            a.changed_at[k] = r.ts_us;
                        }
                    }
                    a.last = i;
                    a.count += 1;
                }
            }
        }
        let s = self.shared.read().await;
        let dbc = s.dbc.as_ref();
        Ok(order
            .into_iter()
            .filter_map(|k| by_key.remove(&k))
            .map(|a| {
                let last = &recs[a.last];
                let span = last.ts_us.saturating_sub(a.first_ts) as f64 / 1000.0;
                TraceIdView {
                    last: view(&timed(last), dbc, s.layer, &mut Decoder::new()),
                    count: a.count,
                    first_ts: a.first_ts,
                    period_ms: (a.count > 1).then(|| span / (a.count - 1) as f64),
                    changed_at: a.changed_at,
                }
            })
            .collect())
    }

    pub async fn trace_close(&self) {
        *self.trace.lock().await = None;
    }

    // ── OBD-II ──

    async fn obd(&self) -> Result<Arc<Mutex<obd::Client>>, String> {
        let bus = self.bus.lock().await;
        let b = bus.as_ref().ok_or("Connect to a bus first.")?;
        b.obd.clone().ok_or_else(|| "This connection only listens. OBD-II has to ask: connect again with Listen only off.".into())
    }

    pub async fn obd_scan(&self) -> Result<ObdScan, String> {
        self.obd_stop().await;
        let c = self.obd().await?;
        let car = obd::scan(&mut *c.lock().await).await.map_err(es)?;
        let heard = !car.ecus.is_empty() || self.kept().live.iter().any(|r| r.dir == Direction::Rx);
        Ok(ObdScan { car, heard })
    }

    pub async fn obd_codes(&self, how: Addressing) -> Result<TroubleCodes, String> {
        let c = self.obd().await?;
        let mut c = c.lock().await;
        obd::trouble_codes(&mut c, how).await.map_err(es)
    }

    /// Asks for the listed values in turn until [`Core::obd_stop`]. Each answer goes out as `can-obd`.
    pub async fn obd_start(&self, poll: ObdPoll) -> Result<(), String> {
        let known: HashMap<u8, Pid> = obd::pids().into_iter().map(|p| (p.pid, p)).collect();
        let mut items: Vec<(u8, u8, u32)> = poll.items.iter().filter(|i| known.contains_key(&i.1)).map(|i| (i.0, i.1, 0)).collect();
        if items.is_empty() {
            return Err("Tick at least one value.".into());
        }
        let c = self.obd().await?;
        self.obd_stop().await;
        let emit = self.emit.clone();
        let gap = Duration::from_secs_f64(1.0 / if poll.rate.is_finite() { poll.rate.clamp(1.0, 100.0) } else { 20.0 });
        let task = tokio::spawn(async move {
            let mut round = 0u32;
            while !items.is_empty() {
                let mut asked = false;
                let mut refused = Vec::new();
                for (ecu, pid, misses) in &mut items {
                    // A value that stopped answering is still tried now and then, without holding up the others.
                    if *misses >= 3 && !round.is_multiple_of(10) {
                        continue;
                    }
                    asked = true;
                    let start = tokio::time::Instant::now();
                    let answer = c.lock().await.ask(poll.addressing, Some(*ecu), &[1, *pid]).await;
                    let mut event = json!({ "ecu": ecu, "pid": pid, "ts": now_us() });
                    match answer {
                        Err(e) => {
                            emit("can-obd", json!({ "stopped": true, "error": e.to_string() }));
                            return;
                        }
                        Ok(a) => match a.into_iter().next().map(|a| a.data) {
                            Some(Ok(p)) if let Some(v) = known[pid].decode(&p[2..]) => {
                                *misses = 0;
                                event["values"] = json!(v);
                            }
                            // Busy: ask again next round.
                            Some(Err(0x21)) => continue,
                            Some(Err(code)) => {
                                event["refused"] = json!(nrc_name(code));
                                refused.push((*ecu, *pid));
                            }
                            _ => {
                                *misses += 1;
                                event["misses"] = json!(misses);
                            }
                        },
                    }
                    emit("can-obd", event);
                    tokio::time::sleep_until(start + gap).await;
                }
                items.retain(|i| !refused.contains(&(i.0, i.1)));
                round = round.wrapping_add(1);
                if !asked {
                    tokio::time::sleep(gap).await;
                }
            }
            emit("can-obd", json!({ "stopped": true, "error": "Every value was refused." }));
        });
        *self.obd_poll.lock().await = Some(task);
        Ok(())
    }

    pub async fn obd_stop(&self) {
        if let Some(t) = self.obd_poll.lock().await.take() {
            t.abort();
        }
    }

    // ── Rules and fuzzing ──

    /// Runs the rules until [`Core::rules_stop`] or until all of them have used up their times. The counts go out as
    /// `can-rules`.
    pub async fn rules_start(&self, rules: Vec<RuleIn>) -> Result<(), String> {
        let rules = rules.iter().map(|r| r.rule().map_err(|e| format!("{}: {e}", r.frame.id_text()))).collect::<Result<Vec<_>, _>>()?;
        if rules.is_empty() {
            return Err("Switch on at least one rule.".into());
        }
        let tx = self.sender().await?;
        self.rules_stop().await;
        let (send, mut frames) = tokio::sync::mpsc::channel(4096);
        self.kept().rules = Some(send);
        let emit = self.emit.clone();
        *self.rules_task.lock().await = Some(tokio::spawn(async move {
            let start = tokio::time::Instant::now();
            let now = || start.elapsed().as_secs_f64() * 1000.0;
            let mut engine = Engine::new(rules, 0.0);
            let mut told = tokio::time::Instant::now();
            let end = loop {
                // Wakes at least four times a second to report.
                let wait = engine.next_due().map_or(250.0, |d| (d - now()).clamp(0.0, 250.0));
                tokio::select! {
                    f = frames.recv() => match f {
                        Some(f) => engine.received(&f, now()),
                        None => break json!({ "stopped": true }),
                    },
                    _ = tokio::time::sleep(Duration::from_secs_f64(wait / 1000.0)) => {}
                }
                let mut failed = None;
                for f in engine.poll(now()) {
                    if let Err(e) = tx.send(f).await {
                        failed = Some(e.to_string());
                        break;
                    }
                }
                if let Some(e) = failed {
                    break json!({ "stopped": true, "error": e, "counts": engine.counts() });
                }
                if engine.finished() {
                    break json!({ "stopped": true, "counts": engine.counts() });
                }
                if told.elapsed() >= Duration::from_millis(250) {
                    told = tokio::time::Instant::now();
                    emit("can-rules", json!({ "counts": engine.counts() }));
                }
            };
            emit("can-rules", end);
        }));
        Ok(())
    }

    pub async fn rules_stop(&self) {
        self.kept().rules = None;
        if let Some(t) = self.rules_task.lock().await.take() {
            t.abort();
        }
    }

    /// Sends frames with changing identifiers and bits until [`Core::fuzz_stop`], the count, or everything was tried.
    /// Returns how many that is, when it ends by itself. `can-fuzz` tells the latest frames.
    pub async fn fuzz_start(&self, req: FuzzRequest) -> Result<Option<u64>, String> {
        if !req.confirmed {
            return Err("Confirm first that nothing can be hurt or damaged.".into());
        }
        let mut fuzz = Fuzzer::new(req.plan).map_err(es)?;
        if !(req.delay_ms.is_finite() && (1.0..=60_000.0).contains(&req.delay_ms)) || !(1..=50).contains(&req.burst) {
            return Err("The delay is 1 to 60000 ms, and a burst 1 to 50 frames.".into());
        }
        let tx = self.sender().await?;
        self.fuzz_stop().await;
        let total = match (fuzz.total(), req.count) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let emit = self.emit.clone();
        *self.fuzz_task.lock().await = Some(tokio::spawn(async move {
            let mut last: VecDeque<Json> = VecDeque::new();
            let mut timer = tokio::time::interval(Duration::from_secs_f64(req.delay_ms / 1000.0));
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut told = tokio::time::Instant::now();
            let (mut error, mut done) = (None, false);
            while !done && error.is_none() {
                timer.tick().await;
                for _ in 0..req.burst {
                    if total.is_some_and(|t| fuzz.made >= t) {
                        done = true;
                        break;
                    }
                    let sent = match fuzz.next_frame() {
                        Ok(f) => tx.send(f.clone()).await.map(|_| f),
                        Err(e) => Err(e),
                    };
                    match sent {
                        Ok(f) => {
                            if last.len() >= FUZZ_KEEP {
                                last.pop_front();
                            }
                            last.push_back(json!({ "n": fuzz.made, "id": f.id, "ext": f.extended, "data": f.data }));
                        }
                        Err(e) => {
                            error = Some(e.to_string());
                            break;
                        }
                    }
                }
                if told.elapsed() >= Duration::from_millis(250) || done || error.is_some() {
                    told = tokio::time::Instant::now();
                    emit("can-fuzz", json!({ "sent": fuzz.made, "last": last, "stopped": done || error.is_some(), "error": error }));
                }
            }
        }));
        Ok(total)
    }

    pub async fn fuzz_stop(&self) {
        if let Some(t) = self.fuzz_task.lock().await.take() {
            t.abort();
        }
    }

    // ── Bridge ──

    /// Opens a second bus and passes frames between it and the open one until [`Core::bridge_stop`]. A frame that was
    /// passed on is not passed back: only received frames go across. `can-bridge` tells the counts.
    pub async fn bridge_start(&self, req: BridgeRequest) -> Result<String, String> {
        if !req.there && !req.back {
            return Err("Pick at least one direction.".into());
        }
        let here = self.config.lock().unwrap_or_else(|p| p.into_inner()).clone();
        // The same adapter or bus on both sides would pass each frame to itself for ever.
        if here.is_some_and(|h| same_bus(&h, &req.config)) {
            return Err("The second bus is the one that is already open. Pick another adapter.".into());
        }
        let first = self.sender().await?;
        self.bridge_stop().await;
        let mut second = mt_can::open(&req.config, &self.vbus).await.map_err(es)?;
        let mut events = second.take_events().ok_or("bus has no event stream")?;
        let to_second = second.sender();
        let description = second.description.clone();
        let (send, mut frames) = tokio::sync::mpsc::channel(8192);
        self.kept().bridge = Some(send);
        let emit = self.emit.clone();
        let task = tokio::spawn(async move {
            let (mut there, mut back, mut failed) = (0u64, 0u64, 0u64);
            let mut problem: Option<String> = None;
            let mut tell = tokio::time::interval(Duration::from_millis(500));
            let end = loop {
                let (sent, count) = tokio::select! {
                    f = frames.recv() => match f {
                        Some(f) if req.there && req.passes(&f) => (to_second.send(f).await, &mut there),
                        Some(_) => continue,
                        None => break None,
                    },
                    e = events.recv() => match e {
                        Some(BusEvent::Frame(f)) if f.dir == Direction::Rx && req.back && req.passes(&f.frame) => (first.send(f.frame).await, &mut back),
                        Some(BusEvent::Closed(reason)) => break Some(reason.unwrap_or_else(|| "The second bus was closed.".into())),
                        Some(BusEvent::Error(e) | BusEvent::Errors { latest: e, .. }) => { problem = Some(e); continue }
                        Some(_) => continue,
                        None => break Some("The second bus was closed.".into()),
                    },
                    _ = tell.tick() => {
                        emit("can-bridge", json!({ "there": there, "back": back, "failed": failed, "problem": problem }));
                        continue;
                    }
                };
                match sent {
                    Ok(()) => *count += 1,
                    Err(e) => { failed += 1; problem = Some(e.to_string()); }
                }
            };
            emit("can-bridge", json!({ "there": there, "back": back, "failed": failed, "problem": end, "stopped": true }));
        });
        self.log("info", format!("Bridge to {description} started"));
        *self.bridge.lock().await = Some(BridgeRun { task, second });
        Ok(description)
    }

    pub async fn bridge_stop(&self) {
        self.kept().bridge = None;
        if let Some(b) = self.bridge.lock().await.take() {
            b.task.abort();
            b.second.close().await;
        }
    }

    // ── UDS ──

    /// A flag that stays true until the next search or [`Core::uds_stop`].
    fn uds_go_on(&self) -> impl Fn() -> bool + Send + 'static {
        use std::sync::atomic::Ordering::SeqCst;
        let slot = self.uds_search.clone();
        let mine = slot.fetch_add(1, SeqCst) + 1;
        move || slot.load(SeqCst) == mine
    }

    pub async fn uds_find(&self, ext: bool) -> Result<Vec<Route>, String> {
        let c = self.obd().await?;
        self.obd_stop().await;
        let (go_on, emit) = (self.uds_go_on(), self.emit.clone());
        let mut c = c.lock().await;
        // Identifiers in use on this bus for something else are those heard while nothing is asked. What came before
        // does not count: a unit that answered an earlier question is one to find.
        let from = now_us();
        tokio::time::sleep(LISTEN_FIRST).await;
        let busy = self.kept().live.iter().filter(|r| r.ts_us >= from && r.dir == Direction::Rx && r.frame.extended == ext).map(|r| r.frame.id).collect();
        uds::find_units(&mut c, ext, &busy, |p| {
            emit("can-uds-progress", json!({ "done": p }));
            go_on()
        })
        .await
        .map_err(es)
    }

    /// Reads what a unit says about itself or, with a range, every data identifier in it. Values found in a range go out
    /// as they come (`can-uds-progress`).
    pub async fn uds_read(&self, route: Route, range: Option<(u16, u16)>) -> Result<Vec<DataValue>, String> {
        let c = self.obd().await?;
        let (go_on, emit) = (self.uds_go_on(), self.emit.clone());
        let dids: Vec<u16> = match range {
            Some((a, b)) if a > b => return Err("The range ends before it starts.".into()),
            Some((a, b)) => (a..=b).collect(),
            None => uds::IDENTIFICATION.iter().map(|i| i.0).collect(),
        };
        let mut c = c.lock().await;
        uds::read_data(&mut c, route, dids.into_iter(), |p, found| {
            emit("can-uds-progress", json!({ "done": p, "found": found }));
            go_on()
        })
        .await
        .map_err(es)
    }

    pub async fn uds_faults(&self, route: Route) -> Result<Option<Vec<Fault>>, String> {
        let c = self.obd().await?;
        let mut c = c.lock().await;
        uds::faults(&mut c, route).await.map_err(es)
    }

    /// Sends a request as typed. One that can change the unit needs `confirmed`.
    pub async fn uds_raw(&self, route: Route, request: String, confirmed: bool) -> Result<UdsReply, String> {
        let request = mt_can::frame::parse_hex_bytes(&request).map_err(es)?;
        if uds::changes_the_unit(&request) && !confirmed {
            return Err("This request can change the control unit. Confirm it first.".into());
        }
        let c = self.obd().await?;
        let mut c = c.lock().await;
        Ok(match c.request(route, &request).await.map_err(es)? {
            None => UdsReply::default(),
            Some(Ok(data)) => UdsReply { data: Some(data), refused: None },
            Some(Err(code)) => UdsReply { data: None, refused: Some(format!("{} ({code:02X})", nrc_name(code))) },
        })
    }

    /// Asks for the user's values in turn until [`Core::uds_stop`]; each goes out as `can-uds`. Values out of the same
    /// answer are asked for once.
    pub async fn uds_start(&self, values: Vec<Custom>, rate: f64) -> Result<(), String> {
        for v in &values {
            v.check()?;
        }
        let mut groups: Vec<(Route, Vec<u8>, Vec<Custom>)> = Vec::new();
        for v in values {
            match groups.iter_mut().find(|g| g.0 == v.route && g.1 == v.request) {
                Some(g) => g.2.push(v),
                None => groups.push((v.route, v.request.clone(), vec![v])),
            }
        }
        if groups.is_empty() {
            return Err("Add a value first.".into());
        }
        let c = self.obd().await?;
        self.uds_stop().await;
        let emit = self.emit.clone();
        let gap = Duration::from_secs_f64(1.0 / if rate.is_finite() { rate.clamp(1.0, 50.0) } else { 10.0 });
        *self.uds_poll.lock().await = Some(tokio::spawn(async move {
            loop {
                for (route, request, values) in &groups {
                    let start = tokio::time::Instant::now();
                    let answer = c.lock().await.request(*route, request).await;
                    let answer = match answer {
                        Ok(a) => a,
                        Err(e) => {
                            emit("can-uds", json!({ "stopped": true, "error": e.to_string() }));
                            return;
                        }
                    };
                    let ts = now_us();
                    for v in values {
                        let problem = match &answer {
                            None => "no answer".to_string(),
                            Some(Err(code)) => nrc_name(*code).to_string(),
                            Some(Ok(p)) => match v.decode(p) {
                                Some(n) => {
                                    emit("can-uds", json!({ "key": v.key, "ts": ts, "value": n }));
                                    continue;
                                }
                                None => format!("the answer has only {} bytes", p.len()),
                            },
                        };
                        emit("can-uds", json!({ "key": v.key, "ts": ts, "problem": problem }));
                    }
                    tokio::time::sleep_until(start + gap).await;
                }
            }
        }));
        Ok(())
    }

    pub async fn flash_file(&self, path: &str, address: &str) -> Result<FlashFile, String> {
        let (kind, parts) = read_firmware(path, address).await?;
        Ok(FlashFile { kind, parts: parts.iter().map(|p| FlashPart { address: p.address, size: p.data.len(), crc: flash::crc32(&p.data) }).collect() })
    }

    /// Writes a firmware file into the unit at `plan.route`.
    pub async fn flash_start(&self, path: &str, address: &str, plan: flash::Plan, confirmed: bool) -> Result<(), String> {
        use std::sync::atomic::Ordering::SeqCst;
        if !confirmed {
            return Err("Writing software changes the control unit. Confirm it first.".into());
        }
        let (_, parts) = read_firmware(path, address).await?;
        let c = self.obd().await?;
        // Nothing else may talk to the unit meanwhile.
        self.obd_stop().await;
        self.uds_stop().await;
        let mut c = c.try_lock().map_err(|_| "Another request is still running. Try again in a moment.")?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        *self.flash_key.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        self.flash_stop.store(false, SeqCst);
        let r = flash::upload(&mut c, &plan, &parts, rx, |e| {
            (self.emit)("can-flash", serde_json::to_value(&e).unwrap_or(Json::Null));
            !self.flash_stop.load(SeqCst)
        })
        .await;
        self.flash_key.lock().unwrap_or_else(|p| p.into_inner()).take();
        r.map_err(es)
    }

    pub fn flash_key(&self, key: &str) -> Result<(), String> {
        let key = mt_can::frame::parse_hex_bytes(key).map_err(es)?;
        if key.is_empty() {
            return Err("Enter the key in hex.".into());
        }
        let tx = self.flash_key.lock().unwrap_or_else(|p| p.into_inner()).take().ok_or("The unit is not waiting for a key.")?;
        tx.send(key).map_err(|_| "The unit is not waiting for a key.".to_string())
    }

    /// Ends the upload after the block that is on its way.
    pub fn flash_stop(&self) {
        self.flash_stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // Also when it waits for a key.
        self.flash_key.lock().unwrap_or_else(|p| p.into_inner()).take();
    }

    /// Stops the values and any search.
    pub async fn uds_stop(&self) {
        self.uds_search.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(t) = self.uds_poll.lock().await.take() {
            t.abort();
        }
    }

    // ── Analysis ──

    async fn source(&self, s: Source) -> Result<Arc<Vec<LogRecord>>, String> {
        let frames = match s {
            Source::Trace => self.trace.lock().await.as_ref().map(|t| t.1.clone()).ok_or("No trace file is open.")?,
            Source::Live => Arc::new(self.kept().live.iter().cloned().collect()),
            Source::A => self.kept().a.frames.clone(),
            Source::B => self.kept().b.frames.clone(),
        };
        if frames.is_empty() {
            return Err("There are no frames to analyze yet.".into());
        }
        Ok(frames)
    }

    /// Runs `f` over the frames of a source, off the async threads.
    async fn analyze<T: Send + 'static>(&self, s: Source, f: impl FnOnce(&[LogRecord]) -> T + Send + 'static) -> Result<T, String> {
        let frames = self.source(s).await?;
        tokio::task::spawn_blocking(move || f(&frames)).await.map_err(es)
    }

    pub async fn details(&self, s: Source, key: u32) -> Result<Option<IdDetails>, String> {
        self.analyze(s, move |r| analysis::details(r, key)).await
    }

    pub async fn series(&self, s: Source, key: u32, field: FieldSpec) -> Result<Vec<(u64, f64)>, String> {
        self.analyze(s, move |r| analysis::series(r, key, field)).await
    }

    pub async fn find_smooth(&self, s: Source, search: SmoothSearch) -> Result<Vec<SmoothSignal>, String> {
        self.analyze(s, move |r| analysis::find_smooth(r, &search)).await
    }

    pub async fn find_toggles(&self, s: Source, times: usize) -> Result<Vec<ToggleBit>, String> {
        self.analyze(s, move |r| analysis::find_toggles(r, times)).await
    }

    pub async fn activity(&self, s: Source, bins: usize) -> Result<Activity, String> {
        self.analyze(s, move |r| analysis::activity(r, bins)).await
    }

    pub async fn compare(&self) -> Result<Comparison, String> {
        let (a, b) = {
            let k = self.kept();
            (k.a.frames.clone(), k.b.frames.clone())
        };
        if a.is_empty() || b.is_empty() {
            return Err("Both sides need frames: open a file or capture from the bus.".into());
        }
        tokio::task::spawn_blocking(move || analysis::compare(&a, &b)).await.map_err(es)
    }

    /// The two sides to compare, A first.
    pub fn sides(&self) -> [SideInfo; 2] {
        let k = self.kept();
        let info = |d: &SideData, s| SideInfo { names: d.names.clone(), frames: d.frames.len(), capturing: k.capture == Some(s) };
        [info(&k.a, Side::A), info(&k.b, Side::B)]
    }

    /// Adds the frames of a file to a side; several files make one bigger side. Returns what was left out.
    pub async fn side_add_file(&self, side: Side, path: String) -> Result<Vec<String>, String> {
        let log = read_log(&path).await?;
        let notes = log.notes();
        let mut k = self.kept();
        let d = k.side(side);
        d.names.push(path);
        Arc::make_mut(&mut d.frames).extend(log.records);
        Ok(notes)
    }

    /// Starts taking the frames of the open bus into a side (adding to what it has), or stops.
    pub async fn side_capture(&self, side: Side, on: bool) -> Result<(), String> {
        if !on {
            self.kept().capture = None;
            return Ok(());
        }
        if self.bus.lock().await.is_none() {
            return Err("Connect to a bus first.".into());
        }
        let mut k = self.kept();
        k.capture = Some(side);
        let d = k.side(side);
        if d.names.last().map(String::as_str) != Some("Live capture") {
            d.names.push("Live capture".into());
        }
        Ok(())
    }

    /// Forgets the live frames kept so far, so that an analysis starts from now.
    pub fn live_clear(&self) {
        let mut k = self.kept();
        k.live.clear();
        k.live_markers.clear();
    }

    /// Marks this moment on the open bus, also in the recording when one runs.
    pub async fn marker_add(&self, text: String) -> Result<Marker, String> {
        if self.bus.lock().await.is_none() {
            return Err("Connect to a bus first.".into());
        }
        let m = Marker { ts: now_us(), text: text.trim().replace(['\n', '\r'], " ") };
        self.kept().live_markers.push(m.clone());
        if let Some(r) = self.recorder.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            writeln!(r.out, "{}", marker_line(&m)).map_err(|e| format!("The marker could not be written to the recording: {e}"))?;
        }
        Ok(m)
    }

    pub fn markers(&self, s: Source) -> Vec<Marker> {
        match s {
            Source::Trace => self.kept().trace_markers.clone(),
            Source::Live => self.kept().live_markers.clone(),
            Source::A | Source::B => Vec::new(),
        }
    }

    /// The recording cut at its markers; empty when it has none.
    pub async fn parts(&self, s: Source) -> Result<Vec<Part>, String> {
        let marks = self.markers(s);
        if marks.is_empty() {
            return Ok(Vec::new());
        }
        let frames = self.source(s).await?;
        let (first, last) = (frames[0].ts_us, frames[frames.len() - 1].ts_us + 1);
        let mut parts = vec![Part { text: String::new(), from_ts: first.min(marks[0].ts), to_ts: marks[0].ts, frames: 0 }];
        for (i, m) in marks.iter().enumerate() {
            parts.push(Part { text: m.text.clone(), from_ts: m.ts, to_ts: marks.get(i + 1).map_or(last.max(m.ts), |n| n.ts), frames: 0 });
        }
        for r in frames.iter() {
            // The last part that starts at or before the frame.
            let i = parts.partition_point(|p| p.from_ts <= r.ts_us);
            parts[i.saturating_sub(1)].frames += 1;
        }
        parts.retain(|p| p.frames > 0);
        Ok(parts)
    }

    /// Adds a stretch of a recording to a side to compare. Returns how many frames.
    pub async fn side_add_part(&self, side: Side, source: Source, name: String, from_ts: u64, to_ts: u64) -> Result<usize, String> {
        let frames = self.source(source).await?;
        let new: Vec<LogRecord> = frames.iter().filter(|r| (from_ts..to_ts).contains(&r.ts_us)).cloned().collect();
        if new.is_empty() {
            return Err(format!("There are no frames in \"{name}\"."));
        }
        let n = new.len();
        let mut k = self.kept();
        let d = k.side(side);
        d.names.push(name);
        Arc::make_mut(&mut d.frames).extend(new);
        Ok(n)
    }

    /// How many live frames are kept.
    pub fn live_len(&self) -> usize {
        self.kept().live.len()
    }

    pub fn side_clear(&self, side: Side) {
        let mut k = self.kept();
        if k.capture == Some(side) {
            k.capture = None;
        }
        *k.side(side) = SideData::default();
    }

    /// Writes frames of a source to a file: all of them, a stretch of time, or some identifiers. Returns how many.
    pub async fn save_frames(&self, req: SaveRequest) -> Result<u64, String> {
        let frames = self.source(req.source).await?;
        let markers = self.markers(req.source);
        tokio::task::spawn_blocking(move || {
            let t0 = frames[0].ts_us;
            let keep = |r: &&LogRecord| {
                let t = (r.ts_us as f64 - t0 as f64) / 1e6;
                req.from_s.is_none_or(|from| t >= from) && req.to_s.is_none_or(|to| t <= to) && (req.keys.is_empty() || req.keys.contains(&r.frame.key()))
            };
            if !frames.iter().any(|r| keep(&r)) {
                return Err("No frame is in that selection.".to_string());
            }
            let at = |e: std::io::Error| format!("Cannot write {}: {e}", req.path);
            let mut out = BufWriter::new(File::create(&req.path).map_err(at)?);
            let n = logsave::save(&mut out, req.format, frames.iter().filter(keep)).map_err(at)?;
            let (from, to) = (t0 as f64 + req.from_s.unwrap_or(0.0) * 1e6, req.to_s.map_or(f64::MAX, |s| t0 as f64 + s * 1e6));
            let mut marks = markers.iter().filter(|m| (from..=to).contains(&(m.ts as f64))).peekable();
            match req.format {
                SaveFormat::Candump => marks.try_for_each(|m| writeln!(out, "{}", marker_line(m))).map_err(at)?,
                // As SavvyCAN writes its log notes.
                SaveFormat::Gvret if marks.peek().is_some() => {
                    writeln!(out, "# ## Markers").map_err(at)?;
                    marks.try_for_each(|m| writeln!(out, "# - {:.6} s: {}", m.ts as f64 / 1e6, m.text)).map_err(at)?;
                }
                _ => {}
            }
            out.flush().map_err(at)?;
            Ok(n)
        })
        .await
        .map_err(es)?
    }

    // ── Replay ──

    pub async fn replay_start(&self, req: ReplayRequest) -> Result<ReplayInfo, String> {
        let log = match &req.path {
            Some(p) => read_log(p).await?,
            None => parse_log(&req.text).map_err(es)?,
        };
        let notes = log.notes();
        let mut recs = log.records;
        if !req.ids.is_empty() {
            recs.retain(|r| req.ids.contains(&r.frame.id));
        }
        if recs.is_empty() {
            return Err("The log has no frames to replay.".into());
        }
        let tx = self.sender().await?;
        self.stop_replay(None).await;
        let speed = if req.speed.is_finite() && req.speed > 0.0 { req.speed } else { 1.0 };
        let plan = ReplayPlan::new(recs, speed);
        let n = plan.frames.len();
        let duration_s = plan.duration.as_secs_f64() * speed;
        let emit = self.emit.clone();
        let repeat = req.repeat;
        let pos = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let sent = pos.clone();
        let task = tokio::spawn(async move {
            let mut pass = 0u64;
            let mut last_progress = tokio::time::Instant::now();
            let progress_every = Duration::from_millis(250);
            loop {
                let start = tokio::time::Instant::now();
                for (i, (at, frame)) in plan.frames.iter().enumerate() {
                    let due = start + *at;
                    if due > tokio::time::Instant::now() {
                        tokio::time::sleep_until(due).await;
                    }
                    if let Err(e) = tx.send(frame.clone()).await {
                        emit("can-replay", json!({ "done": true, "error": e.to_string(), "pos": i, "total": n, "pass": pass }));
                        return;
                    }
                    sent.store(i + 1, std::sync::atomic::Ordering::Relaxed);
                    if last_progress.elapsed() >= progress_every {
                        last_progress = tokio::time::Instant::now();
                        emit("can-replay", json!({ "done": false, "pos": i + 1, "total": n, "pass": pass }));
                    }
                }
                if !repeat {
                    break;
                }
                pass += 1;
                tokio::time::sleep_until(start + plan.pass_len).await;
            }
            emit("can-replay", json!({ "done": true, "pos": n, "total": n, "pass": pass }));
        });
        *self.replay.lock().await = Some(Replay { task, pos, total: n });
        Ok(ReplayInfo { frames: n, duration_s, notes })
    }

    pub async fn replay_stop(&self) {
        self.stop_replay(Some("stopped")).await;
    }

    /// Stops a running replay; with a reason, the UI hears about it (`can-replay` with `done` and `stopped`).
    async fn stop_replay(&self, reason: Option<&str>) {
        if let Some(r) = self.replay.lock().await.take() {
            let running = !r.task.is_finished();
            r.task.abort();
            if running && let Some(reason) = reason {
                let pos = r.pos.load(std::sync::atomic::Ordering::Relaxed);
                (self.emit)("can-replay", json!({ "done": true, "stopped": reason, "pos": pos, "total": r.total }));
                if reason == "disconnected" {
                    self.log("info", "Replay stopped: the bus was disconnected");
                }
            }
        }
    }

    // ── Simulator ──

    /// Starts the simulator on the virtual bus, or on a SocketCAN interface (Linux) when `ifname` is given.
    pub async fn sim_start(&self, ifname: Option<String>) -> Result<(), String> {
        let mut s = self.sim.lock().await;
        if s.is_none() {
            match ifname.filter(|n| !n.trim().is_empty()) {
                None => {
                    *s = Some(Simulator::start(&self.vbus));
                    self.log("info", "Simulator started on the virtual bus");
                }
                Some(ifname) => {
                    let cfg = InterfaceConfig::Socketcan { ifname: ifname.trim().to_string() };
                    let handle = mt_can::open(&cfg, &self.vbus).await.map_err(es)?;
                    *s = Some(Simulator::start_on(handle));
                    self.log("info", format!("Simulator started on SocketCAN {}", ifname.trim()));
                }
            }
        }
        Ok(())
    }

    pub async fn sim_stop(&self) {
        if let Some(s) = self.sim.lock().await.take() {
            s.stop().await;
            self.log("info", "Simulator stopped");
        }
    }

    pub async fn sim_state(&self) -> Result<Option<SimState>, String> {
        Ok(match self.sim.lock().await.as_ref() {
            Some(s) => Some(s.state().await),
            None => None,
        })
    }

    pub async fn sim_action(&self, action: SimAction) -> Result<(), String> {
        let g = self.sim.lock().await;
        let s = g.as_ref().ok_or("The simulator is not running.")?;
        s.apply(action).await;
        Ok(())
    }

    pub async fn bitrate(&self) -> Option<u32> {
        self.bus.lock().await.as_ref().and_then(|b| b.bitrate)
    }

    pub async fn data_bitrate(&self) -> Option<u32> {
        self.bus.lock().await.as_ref().and_then(|b| b.data_bitrate)
    }
}

/// A cyclic frame further behind its schedule than this (the process stalled) starts again from now.
const MAX_BEHIND: Duration = Duration::from_millis(100);

/// A loop pass of a replay lasts at least this long, so a one-frame or zero-length log does not flood the bus.
const MIN_PASS: Duration = Duration::from_millis(10);

/// When each frame of a replay goes out, relative to the start of the pass.
struct ReplayPlan {
    frames: Vec<(Duration, CanFrame)>,
    /// From the first to the last frame, at the replay speed.
    duration: Duration,
    /// From the start of one loop pass to the start of the next: the duration plus the log's mean frame spacing (so
    /// the last and first frames are not sent back to back), at least [`MIN_PASS`].
    pass_len: Duration,
}

impl ReplayPlan {
    fn new(recs: Vec<LogRecord>, speed: f64) -> ReplayPlan {
        // Times that go backwards (an unsorted or merged log) count as no wait.
        let mut at_us = 0u64;
        let mut prev = recs[0].ts_us;
        let n = recs.len();
        let frames: Vec<(Duration, CanFrame)> = recs
            .into_iter()
            .map(|r| {
                at_us += r.ts_us.saturating_sub(prev);
                prev = r.ts_us;
                let mut f = r.frame;
                // No controller sends the error state indicator on request.
                f.esi = false;
                (Duration::from_secs_f64(at_us as f64 / 1e6 / speed), f)
            })
            .collect();
        let duration = frames.last().map(|f| f.0).unwrap_or_default();
        let gap = if n > 1 { duration / (n as u32 - 1).max(1) } else { Duration::ZERO };
        ReplayPlan { frames, duration, pass_len: (duration + gap).max(MIN_PASS) }
    }
}

fn timed(r: &LogRecord) -> TimedFrame {
    TimedFrame { ts_us: r.ts_us, dir: r.dir, frame: r.frame.clone() }
}

/// The bytes of a DBC file: Windows-1252 as other DBC tools read it, or UTF-8 when it has characters that has not.
fn dbc_bytes(text: &str) -> Vec<u8> {
    let latin = |c: char| (c.is_ascii() || ('\u{A0}'..='\u{FF}').contains(&c)).then_some(c as u32 as u8);
    text.chars().map(latin).collect::<Option<Vec<u8>>>().unwrap_or_else(|| text.as_bytes().to_vec())
}

/// Whether two configurations open the same bus (whatever the rate).
fn same_bus(a: &InterfaceConfig, b: &InterfaceConfig) -> bool {
    use InterfaceConfig::*;
    match (a, b) {
        (Slcan { port: a, .. }, Slcan { port: b, .. }) => a == b,
        // "The first adapter found" can be any of them.
        (GsUsb { device: a, channel: x, .. }, GsUsb { device: b, channel: y, .. }) => x == y && (a == b || a.is_none() || b.is_none()),
        (Pcan { channel: a, .. }, Pcan { channel: b, .. }) => a == b,
        (Gvret { port: a, bus: x, .. }, Gvret { port: b, bus: y, .. }) => a.trim() == b.trim() && x == y,
        (Socketcand { address: a, bus: x }, Socketcand { address: b, bus: y }) => a.trim() == b.trim() && x == y,
        (Mqtt { address: a, topic: x, .. }, Mqtt { address: b, topic: y, .. }) => a.trim() == b.trim() && x.trim() == y.trim(),
        (Flexray { .. }, Flexray { .. }) => true,
        (Socketcan { ifname: a }, Socketcan { ifname: b }) => a == b,
        (Virtual, Virtual) => true,
        _ => false,
    }
}

/// Nominal and data bit rates of a SocketCAN interface, from `ip -details -json link show`.
fn socketcan_bitrates(ifname: &str) -> (Option<u32>, Option<u32>) {
    let Ok(out) = std::process::Command::new("ip").args(["-details", "-json", "link", "show", ifname]).output() else {
        return (None, None);
    };
    let v: Json = serde_json::from_slice(&out.stdout).unwrap_or(Json::Null);
    socketcan_rates_of(&v)
}

fn socketcan_rates_of(v: &Json) -> (Option<u32>, Option<u32>) {
    let info = &v[0]["linkinfo"]["info_data"];
    let rate = |k: &str| info[k]["bitrate"].as_u64().filter(|b| *b > 0).map(|b| b as u32);
    (rate("bittiming"), rate("data_bittiming"))
}

/// The bit rates the bus load is computed with.
#[derive(Debug, Clone, Copy)]
struct Rates {
    nominal: Option<u32>,
    data: Option<u32>,
}

impl Rates {
    /// Seconds the frame occupies the bus, with the stuff bits it really has (classic CAN: exact; CAN FD: exact for the
    /// dynamic part, fixed stuff bits for the CRC field) and the data phase at the data bit rate when BRS is set.
    fn bus_time(&self, f: &CanFrame) -> Option<f64> {
        let nominal = self.nominal.filter(|b| *b > 0)? as f64;
        let (arb_bits, data_bits) = frame_bits(f);
        let data_rate = if f.fd && f.brs { self.data.filter(|d| *d > 0).map(|d| d as f64).unwrap_or(nominal) } else { nominal };
        Some(arb_bits / nominal + data_bits / data_rate)
    }
}

/// Bits of a frame on the wire including stuff bits and the inter-frame space: `(at the nominal rate, at the data
/// rate)`. The data-rate part is zero for classic frames.
fn frame_bits(f: &CanFrame) -> (f64, f64) {
    let mut bits: Vec<bool> = Vec::with_capacity(32 + f.data.len() * 8);
    let push = |bits: &mut Vec<bool>, v: u32, n: u32| {
        for i in (0..n).rev() {
            bits.push(v >> i & 1 == 1);
        }
    };
    bits.push(false); // SOF
    if f.extended {
        push(&mut bits, f.id >> 18, 11);
        bits.push(true); // SRR
        bits.push(true); // IDE
        push(&mut bits, f.id & 0x3FFFF, 18);
    } else {
        push(&mut bits, f.id, 11);
    }
    let dlc = f.dlc() as u32;
    if !f.fd {
        bits.push(f.rtr); // RTR
        if f.extended {
            bits.extend([false, false]); // r1 r0
        } else {
            bits.extend([false, false]); // IDE r0
        }
        push(&mut bits, dlc, 4);
        if !f.rtr {
            for b in &f.data {
                push(&mut bits, *b as u32, 8);
            }
        }
        let crc = crc15(&bits);
        push(&mut bits, crc as u32, 15);
        let stuff = stuff_count(&bits);
        // CRC delimiter, ACK slot and delimiter, EOF, intermission.
        return ((bits.len() + stuff + 1 + 2 + 7 + 3) as f64, 0.0);
    }
    // CAN FD: RRS (or r1), IDE for base frames, FDF, res; then BRS, ESI, DLC, data in the data phase.
    if f.extended {
        bits.push(false); // r1
    } else {
        bits.push(false); // RRS
        bits.push(false); // IDE
    }
    bits.extend([true, false]); // FDF, res
    bits.push(f.brs);
    let arb_len = bits.len();
    bits.push(f.esi);
    push(&mut bits, dlc, 4);
    for b in &f.data {
        push(&mut bits, *b as u32, 8);
    }
    let (stuff_arb, stuff_data) = stuff_split(&bits, arb_len);
    // Stuff count (4) and CRC (17 or 21) with a fixed stuff bit before and after every 4 bits.
    let crc_field = 4 + if f.data.len() > 16 { 21 } else { 17 };
    let fixed = 1 + crc_field / 4;
    let data_bits = (bits.len() - arb_len + stuff_data + crc_field + fixed) as f64;
    // CRC delimiter, ACK slot and delimiter, EOF, intermission at the nominal rate.
    let arb_bits = (arb_len + stuff_arb + 1 + 2 + 7 + 3) as f64;
    (arb_bits, data_bits)
}

/// Stuff bits a transmitter inserts in `bits` (after five equal bits, one of the other value, which counts itself).
fn stuff_count(bits: &[bool]) -> usize {
    stuff_split(bits, bits.len()).0
}

/// Stuff bits inserted before and after position `at`.
fn stuff_split(bits: &[bool], at: usize) -> (usize, usize) {
    let (mut before, mut after) = (0, 0);
    let mut run = 0;
    let mut last = None;
    for (i, &b) in bits.iter().enumerate() {
        if Some(b) == last {
            run += 1;
        } else {
            run = 1;
            last = Some(b);
        }
        if run == 5 {
            if i < at {
                before += 1;
            } else {
                after += 1;
            }
            last = Some(!b);
            run = 1;
        }
    }
    (before, after)
}

/// CAN's CRC-15 (polynomial 0x4599) over the unstuffed bits from SOF to the end of the data.
fn crc15(bits: &[bool]) -> u16 {
    let mut crc: u16 = 0;
    for &b in bits {
        let next = b ^ (crc >> 14 & 1 == 1);
        crc = (crc << 1) & 0x7FFF;
        if next {
            crc ^= 0x4599;
        }
    }
    crc
}

/// Error-like events (error frames, overflows, refused frames) go to the log at most this often per second; the
/// rest are summed up.
const MAX_ERROR_LOGS_PER_SEC: u32 = 10;

/// The frames for the next UI batch: the newest [`MAX_BATCH`]; older ones make way when the bus is faster than the
/// screen, and are counted.
#[derive(Default)]
struct Batch {
    frames: VecDeque<TimedFrame>,
    dropped: u64,
}

impl Batch {
    /// Adds a frame; true when an older one had to make way.
    fn push(&mut self, f: TimedFrame) -> bool {
        let full = self.frames.len() >= MAX_BATCH;
        if full {
            self.frames.pop_front();
            self.dropped += 1;
        }
        self.frames.push_back(f);
        full
    }

    /// The frames and how many were dropped since the last batch; `None` when there is nothing to say.
    fn take(&mut self) -> Option<(VecDeque<TimedFrame>, u64)> {
        if self.frames.is_empty() && self.dropped == 0 {
            return None;
        }
        Some((std::mem::take(&mut self.frames), std::mem::take(&mut self.dropped)))
    }
}

async fn reader(
    mut events: tokio::sync::mpsc::UnboundedReceiver<BusEvent>,
    emit: Emit,
    shared: Arc<RwLock<Shared>>,
    recorder: RecorderSlot,
    kept: KeptSlot,
    rates: Rates,
) {
    let mut batch = Batch::default();
    let mut protocol = Decoder::new();
    let mut stats = Stats::default();
    let mut busy_s = 0.0f64;
    let (mut rx_sec, mut tx_sec) = (0u64, 0u64);
    let (mut errors_logged, mut errors_held, mut last_held): (u32, u64, Option<String>) = (0, 0, None);
    let mut flush = tokio::time::interval(Duration::from_millis(BATCH_MS));
    flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    flush.tick().await;
    let mut second = tokio::time::interval(Duration::from_secs(1));
    second.tick().await;
    let record = |f: &TimedFrame| {
        let mut slot = recorder.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(r) = slot.as_mut()
            && let Err(e) = r.write(f)
        {
            drop(slot);
            finish_recording(&recorder, &emit, Some("error"), Some(e.to_string()));
        }
    };
    let closed_reason: Option<String> = loop {
        tokio::select! {
            ev = events.recv() => match ev {
                Some(BusEvent::Frame(f)) => {
                    match f.dir {
                        Direction::Rx => { stats.rx += 1; rx_sec += 1; }
                        Direction::Tx => { stats.tx += 1; tx_sec += 1; }
                    }
                    busy_s += rates.bus_time(&f.frame).unwrap_or(0.0);
                    record(&f);
                    kept.lock().unwrap_or_else(|p| p.into_inner()).push(&f);
                    if batch.push(f) {
                        stats.dropped += 1;
                    }
                }
                Some(BusEvent::Error(e)) => {
                    stats.errors += 1;
                    if errors_logged < MAX_ERROR_LOGS_PER_SEC {
                        errors_logged += 1;
                        emit("can-log", json!({ "direction": "error", "message": e }));
                    } else {
                        errors_held += 1;
                        last_held = Some(e);
                    }
                }
                // A burst the driver collapsed: count all of them, log the latest once.
                Some(BusEvent::Errors { count, latest }) => {
                    stats.errors += count as u64;
                    emit("can-log", json!({ "direction": "error", "message": format!("{latest} ({count} errors like this since the last one shown)") }));
                }
                Some(BusEvent::Status(s)) => stats.bus_state = Some(s),
                Some(BusEvent::Info(i)) => emit("can-log", json!({ "direction": "info", "message": i })),
                Some(BusEvent::Closed(reason)) => break reason,
                None => break None,
            },
            _ = flush.tick() => {
                if let Some((frames, dropped)) = batch.take() {
                    let frames = {
                        let s = shared.read().await;
                        let dbc = s.dbc.as_ref();
                        frames.iter().map(|f| view(f, dbc, s.layer, &mut protocol)).collect::<Vec<_>>()
                    };
                    emit("can-frames", json!({ "frames": frames, "dropped": dropped }));
                }
                let mut slot = recorder.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(r) = slot.as_mut()
                    && r.last_flush.elapsed() >= RECORD_FLUSH
                {
                    r.last_flush = Instant::now();
                    if let Err(e) = r.out.flush() {
                        drop(slot);
                        finish_recording(&recorder, &emit, Some("error"), Some(e.to_string()));
                    }
                }
            }
            _ = second.tick() => {
                if errors_held > 0 {
                    let last = last_held.take().unwrap_or_default();
                    emit("can-log", json!({ "direction": "error", "message": format!("{errors_held} more errors in the last second (latest: {last})") }));
                    errors_held = 0;
                }
                errors_logged = 0;
                stats.rx_per_sec = rx_sec as f64;
                stats.tx_per_sec = tx_sec as f64;
                stats.load = rates.nominal.filter(|b| *b > 0).map(|_| (busy_s * 100.0).min(100.0));
                rx_sec = 0; tx_sec = 0; busy_s = 0.0;
                emit("can-stats", serde_json::to_value(&stats).unwrap_or(Json::Null));
            }
        }
    };
    if let Some((frames, dropped)) = batch.take() {
        let frames = {
            let s = shared.read().await;
            let dbc = s.dbc.as_ref();
            frames.iter().map(|f| view(f, dbc, s.layer, &mut protocol)).collect::<Vec<_>>()
        };
        emit("can-frames", json!({ "frames": frames, "dropped": dropped }));
    }
    if errors_held > 0 {
        emit("can-log", json!({ "direction": "error", "message": format!("{errors_held} more errors (latest: {})", last_held.unwrap_or_default()) }));
    }
    let reason = if closed_reason.is_some() { "closed" } else { "disconnected" };
    finish_recording(&recorder, &emit, Some(reason), None);
    emit("can-conn", json!({ "state": "closed", "reason": closed_reason }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    type Seen = Arc<StdMutex<Vec<(String, Json)>>>;

    fn sink() -> (Emit, Seen) {
        let got = Arc::new(StdMutex::new(Vec::new()));
        let g = got.clone();
        (Arc::new(move |e: &str, p: Json| g.lock().unwrap().push((e.to_string(), p))), got)
    }

    #[tokio::test]
    async fn virtual_bus_with_simulator_and_dbc() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        core.sim_start(None).await.unwrap();
        let info = core.connect(InterfaceConfig::Virtual).await.unwrap();
        assert!(info.can_send);
        core.dbc_load_sim().await.unwrap();
        core.set_layer(Layer::J1939).await;
        core.send_text("7DF#02010C0000000000".into()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        core.disconnect().await;
        core.sim_stop().await;

        let events = got.lock().unwrap();
        let frames: Vec<&Json> = events
            .iter()
            .filter(|(e, _)| e == "can-frames")
            .flat_map(|(_, p)| p["frames"].as_array().unwrap().iter())
            .collect();
        let eec1 = frames.iter().find(|f| f["msg"] == "EEC1").expect("EEC1 decoded");
        assert!(eec1["label"].as_str().unwrap().starts_with("PGN 61444"));
        assert!(eec1["sigs"].as_array().unwrap().iter().any(|s| s[0] == "EngineSpeed"));
        assert!(frames.iter().any(|f| f["id"] == 0x7E8));
        // The CAN FD battery pack: 64 bytes with bit rate switch, decoded by the simulator DBC.
        let fd = frames.iter().find(|f| f["msg"] == "BatteryPackFD").expect("BatteryPackFD decoded");
        assert_eq!((fd["id"].as_u64(), fd["fd"].as_bool(), fd["brs"].as_bool()), (Some(0x4A0), Some(true), Some(true)));
        assert_eq!(fd["data"].as_array().unwrap().len(), 64);
        assert!(fd["sigs"].as_array().unwrap().iter().any(|s| s[0] == "SOC"));
        assert!(frames.iter().any(|f| f["dir"] == "tx" && f["id"] == 0x7DF));
        assert!(events.iter().any(|(e, p)| e == "can-conn" && p["state"] == "closed"));
    }

    #[tokio::test]
    async fn periodic_replay_and_encode() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        // Two nodes on the virtual bus: the core, and a listener standing in for another device.
        let mut other = core.vbus.attach();
        let mut ev = other.take_events().unwrap();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        let f = FrameIn { id: 0x321, ext: false, rtr: false, fd: false, brs: false, data: "01 02".into(), rtr_len: 0 };
        core.periodic_start("a".into(), f, Some(10.0), Some(3)).await.unwrap();
        let mut n = 0;
        while n < 3 {
            if let Some(BusEvent::Frame(fr)) = ev.recv().await {
                assert_eq!(fr.frame.id, 0x321);
                n += 1;
            }
        }
        let info = core
            .replay_start(ReplayRequest {
                path: None,
                text: "(1.000000) can0 100#01\n(1.010000) can0 200#02\n(1.020000) can0 100#03\n".into(),
                speed: 2.0,
                repeat: false,
                ids: vec![0x100],
            })
            .await
            .unwrap();
        assert_eq!(info.frames, 2);
        let mut ids = Vec::new();
        while ids.len() < 2 {
            if let Some(BusEvent::Frame(fr)) = ev.recv().await {
                ids.push((fr.frame.id, fr.frame.data[0]));
            }
        }
        assert_eq!(ids, vec![(0x100, 1), (0x100, 3)]);

        assert!(core.dbc_encode("EEC1".into(), HashMap::new()).await.is_err());
        core.dbc_load_sim().await.unwrap();
        let v = core.dbc_encode("ThrottleCommand".into(), [("Throttle".to_string(), 50.0.into())].into_iter().collect()).await.unwrap();
        assert_eq!(v.id, 0x511);
        assert_eq!(v.data[0], 100);
        assert!(!v.fd && !v.brs, "classic DBC messages stay classic");
        let bad = FrameIn { id: 0x900, ext: false, rtr: false, fd: false, brs: false, data: "".into(), rtr_len: 0 };
        assert!(core.send(bad).await.is_err());
        core.disconnect().await;
        assert!(core.send_text("1#00".into()).await.is_err());
        drop(got);
    }

    /// CAN FD end to end on the virtual bus: the yocto image's can-demo telemetry (64 bytes, BRS) in,
    /// decoded with its DBC; an FD message encoded from the DBC goes out as FD with BRS.
    #[tokio::test]
    async fn fd_frames_decode_and_encode() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        let other = core.vbus.attach();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        let dbc = core.dbc_load("can-demo.dbc".into(), include_str!("../../../../crates/mt-can/tests/fixtures/can-demo.dbc").into()).await.unwrap();
        let ping = dbc.messages.iter().find(|m| m.name == "HostFdPing").unwrap();
        assert!(ping.fd && ping.brs && ping.size == 64);

        let mut data = vec![0u8; 64];
        data[0] = 0x2A;
        data[4..8].copy_from_slice(b"FDT1");
        for (i, b) in data[32..].iter_mut().enumerate() {
            *b = 0x2A + i as u8;
        }
        let mut f = CanFrame::fd(0x201, false, true, &data).unwrap();
        f.esi = true;
        other.send(f).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        {
            let events = got.lock().unwrap();
            let fr = events
                .iter()
                .filter(|(e, _)| e == "can-frames")
                .flat_map(|(_, p)| p["frames"].as_array().unwrap().iter())
                .find(|f| f["id"] == 0x201)
                .expect("the FD frame reached the UI");
            assert_eq!((fr["fd"].as_bool(), fr["brs"].as_bool(), fr["esi"].as_bool()), (Some(true), Some(true), Some(true)));
            assert_eq!(fr["dlc"], 15);
            assert_eq!(fr["data"].as_array().unwrap().len(), 64);
            assert_eq!(fr["msg"], "EdgeTelemetryFd");
            let sig = |n: &str| fr["sigs"].as_array().unwrap().iter().find(|s| s[0] == n).map(|s| s[1].as_f64().unwrap());
            assert_eq!((sig("Seq"), sig("PatternFirst"), sig("PatternLast")), (Some(42.0), Some(42.0), Some(73.0)));
        }

        let v = core.dbc_encode("HostFdPing".into(), [("Count".to_string(), 5.0.into())].into_iter().collect()).await.unwrap();
        assert!(v.fd && v.brs && v.data.len() == 64 && v.dlc == 15);
        let hb = core.dbc_encode("HostPing".into(), HashMap::new()).await.unwrap();
        assert!(!hb.fd && !hb.brs);
        core.disconnect().await;
    }

    fn frames_of(got: &Seen) -> Vec<Json> {
        got.lock()
            .unwrap()
            .iter()
            .filter(|(e, _)| e == "can-frames")
            .flat_map(|(_, p)| p["frames"].as_array().unwrap().clone())
            .collect()
    }

    fn events_named(got: &Seen, name: &str) -> Vec<Json> {
        got.lock().unwrap().iter().filter(|(e, _)| e == name).map(|(_, p)| p.clone()).collect()
    }

    fn temp_path(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("canx-core-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name).to_string_lossy().into_owned()
    }

    #[tokio::test]
    async fn obd_scan_poll_and_codes() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        assert!(core.obd_scan().await.is_err(), "not connected");
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        let empty = core.obd_scan().await.unwrap();
        assert!(empty.car.ecus.is_empty() && !empty.heard);
        core.sim_start(None).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let s = core.obd_scan().await.unwrap();
        assert!(s.heard && s.car.ecus.len() == 1 && s.car.vin.is_some());
        assert_eq!(serde_json::to_value(&s).unwrap()["addressing"], "std");
        assert!(core.obd_codes(Addressing::Std).await.unwrap().codes.is_empty());
        let poll = |items: Vec<(u8, u8)>| ObdPoll { addressing: Addressing::Std, items, rate: 100.0 };
        assert!(core.obd_start(poll(vec![])).await.is_err());
        // 0F is not answered by the simulator.
        core.obd_start(poll(vec![(0, 0x05), (0, 0x0F)])).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        core.disconnect().await;
        let seen = events_named(&got, "can-obd");
        let answers = seen.iter().filter(|e| e["pid"] == 5 && e["values"][0].as_f64().is_some_and(|v| (0.0..120.0).contains(&v))).count();
        let misses = seen.iter().filter(|e| e["pid"] == 0x0F && e["misses"].is_number()).count();
        assert!(answers >= 10 && (3..=6).contains(&misses), "{answers} answers, {misses} misses");
        let n = events_named(&got, "can-obd").len();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(events_named(&got, "can-obd").len(), n, "disconnecting stops it");
        core.sim_stop().await;
    }

    /// On a simulated clock: the search waits 50 ms at each of 255 identifiers.
    #[tokio::test(start_paused = true)]
    async fn uds_finds_units_that_answered_before() {
        let (emit, _got) = sink();
        let core = Core::new(emit);
        core.sim_start(None).await.unwrap();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        assert_eq!(core.obd_scan().await.unwrap().car.ecus.len(), 1);
        let units = core.uds_find(false).await.unwrap();
        // The heartbeat of the CANopen node on 711 is not taken for a unit.
        assert_eq!(units.iter().map(|u| u.rx).collect::<Vec<_>>(), vec![0x7E8, 0x7EC]);
        core.sim_stop().await;
    }

    #[tokio::test]
    async fn uds_reads_and_custom_values() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        core.sim_start(None).await.unwrap();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        let bms = Route { tx: 0x7E4, rx: 0x7EC, ext: false };
        assert_eq!(core.uds_read(bms, None).await.unwrap().len(), 2);
        assert!(core.uds_read(bms, Some((5, 4))).await.is_err());
        assert_eq!(core.uds_read(bms, Some((0x100, 0x102))).await.unwrap()[0].did, 0x101);
        assert!(events_named(&got, "can-uds-progress").iter().any(|e| e["found"]["did"] == 0x101));
        assert!(core.uds_faults(bms).await.unwrap().unwrap().is_empty());
        // Clearing codes is refused without a confirmation, before anything is sent.
        assert!(core.uds_raw(bms, "14 FF FF FF".into(), false).await.unwrap_err().contains("Confirm"));
        assert!(core.uds_raw(bms, "14 FF FF FF".into(), true).await.unwrap().refused.unwrap().contains("(11)"));
        assert_eq!(core.uds_raw(bms, "3E00".into(), false).await.unwrap().data, Some(vec![0x7E, 0]));
        let v = |key: &str, byte, request: Vec<u8>| Custom { key: key.into(), route: bms, request, byte, length: 1, little_endian: false, signed: false, scale: 0.5, offset: 0.0 };
        assert!(core.uds_start(vec![v("bad", 0, vec![0x14])], 50.0).await.is_err());
        core.uds_start(vec![v("soc", 0, vec![0x22, 1, 1]), v("far", 90, vec![0x22, 1, 1]), v("none", 0, vec![0x22, 9, 9])], 50.0).await.unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        core.disconnect().await;
        let seen = events_named(&got, "can-uds");
        assert!(seen.iter().any(|e| e["key"] == "soc" && e["value"].as_f64().is_some_and(|v| (40.0..80.0).contains(&v))));
        assert!(seen.iter().any(|e| e["key"] == "far" && e["problem"].as_str().unwrap().contains("bytes")));
        assert!(seen.iter().any(|e| e["key"] == "none" && e["problem"] == "request out of range"));
        core.sim_stop().await;
    }

    #[tokio::test]
    async fn software_goes_into_the_simulated_unit() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        core.sim_start(None).await.unwrap();
        let path = temp_path("firmware.bin");
        std::fs::write(&path, vec![0x5A; 1500]).unwrap();
        let file = core.flash_file(&path, "0x8000").await.unwrap();
        assert_eq!((file.kind, file.parts[0].address, file.parts[0].size), ("Binary", 0x8000, 1500));
        let plan: flash::Plan = serde_json::from_value(json!({
            "route": { "tx": 0x7E4, "rx": 0x7EC, "ext": false }, "session": 2, "security": 1, "before": ["31 01 FF 00"], "addressBytes": 4, "sizeBytes": 4, "firstBlock": 1, "reset": true
        }))
        .unwrap();
        assert!(core.flash_start(&path, "8000", plan.clone(), false).await.unwrap_err().contains("Confirm"));
        assert!(core.flash_key("01").is_err(), "nobody asked");
        let enter_key = async {
            loop {
                if let Some(e) = events_named(&got, "can-flash").iter().find(|e| e["seed"].is_array()) {
                    assert_eq!(e["seed"], json!([0x1A, 0x2B, 0x3C, 0x4D]));
                    return core.flash_key("1A 2B 3C 4E").unwrap();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let (r, ()) = tokio::join!(core.flash_start(&path, "8000", plan.clone(), true), enter_key);
        r.unwrap();
        assert_eq!(events_named(&got, "can-flash").iter().filter_map(|e| e["progress"]["done"].as_u64()).next_back(), Some(1500));
        // Stopping while the key is awaited.
        let stop = async {
            while events_named(&got, "can-flash").iter().filter(|e| e["seed"].is_array()).count() < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            core.flash_stop();
        };
        let (r, ()) = tokio::join!(core.flash_start(&path, "8000", plan, true), stop);
        assert!(r.unwrap_err().contains("stopped"));
        core.disconnect().await;
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn rules_answer_and_fuzzing_ends() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        let mut other = core.vbus.attach();
        let mut ev = other.take_events().unwrap();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        let rule = |triggers: &str, changes: &str| RuleIn {
            key: triggers.into(),
            frame: FrameIn { id: 0x321, ext: false, rtr: false, fd: false, brs: false, data: "00 00".into(), rtr_len: 0 },
            triggers: triggers.into(),
            changes: changes.into(),
        };
        assert!(core.rules_start(vec![rule("nonsense", "")]).await.unwrap_err().starts_with("321: "));
        core.rules_start(vec![rule("id0x100 3x", "D0=D0+1,D1=ID:0x100:D0")]).await.unwrap();
        for i in 0..3u8 {
            other.send(CanFrame::new(0x100, &[0xA0 + i]).unwrap()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let mut answers = Vec::new();
        while let Ok(Some(e)) = tokio::time::timeout(Duration::from_millis(200), ev.recv()).await {
            if let BusEvent::Frame(f) = e
                && f.frame.id == 0x321
            {
                answers.push(f.frame.data);
            }
        }
        assert_eq!(answers, vec![vec![1, 0xA0], vec![2, 0xA1], vec![3, 0xA2]]);
        let end = events_named(&got, "can-rules").pop().unwrap();
        assert_eq!((end["stopped"].as_bool(), end["counts"]["id0x100 3x"].as_u64()), (Some(true), Some(3)));

        let plan = FuzzPlan { from: 0x400, to: 0x403, ext: false, ids: vec![], random_ids: false, data: vec![0], mask: vec![3], bits: mt_can::fuzz::Bits::Count, seed: 1 };
        let req = FuzzRequest { plan, delay_ms: 1.0, burst: 4, count: None, confirmed: false };
        assert!(core.fuzz_start(req.clone()).await.is_err(), "needs a confirmation");
        assert_eq!(core.fuzz_start(FuzzRequest { confirmed: true, ..req }).await.unwrap(), Some(16));
        tokio::time::sleep(Duration::from_millis(200)).await;
        let end = events_named(&got, "can-fuzz").pop().unwrap();
        assert_eq!((end["sent"].as_u64(), end["stopped"].as_bool(), end["last"].as_array().unwrap().len()), (Some(16), Some(true), 16));
        core.disconnect().await;
    }

    /// The virtual bus bridged to a socketcand server on this computer.
    #[tokio::test]
    async fn bridge_passes_frames_both_ways() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            s.write_all(b"< hi >").await.unwrap();
            for _ in 0..2 {
                let _ = s.read(&mut buf).await.unwrap();
                s.write_all(b"< ok >").await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            s.write_all(b"< frame 300 1.0 01 >< frame 301 1.0 02 >").await.unwrap();
            let mut all = String::new();
            while let Ok(n) = s.read(&mut buf).await
                && n > 0
            {
                all.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            all
        });
        let (emit, got) = sink();
        let core = Core::new(emit);
        let mut other = core.vbus.attach();
        let mut ev = other.take_events().unwrap();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        let req = BridgeRequest { config: InterfaceConfig::Socketcand { address, bus: "can0".into() }, there: true, back: true, keys: vec![0x301], block: true };
        assert!(core.bridge_start(BridgeRequest { config: InterfaceConfig::Virtual, ..req.clone() }).await.unwrap_err().contains("already open"));
        assert!(core.bridge_start(BridgeRequest { there: false, back: false, ..req.clone() }).await.is_err());
        core.bridge_start(req).await.unwrap();
        other.send(CanFrame::new(0x100, &[0xAA]).unwrap()).await.unwrap();
        other.send(CanFrame::new(0x301, &[0xBB]).unwrap()).await.unwrap();
        let mut ids = Vec::new();
        while let Ok(Some(e)) = tokio::time::timeout(Duration::from_millis(600), ev.recv()).await {
            if let BusEvent::Frame(f) = e
                && f.dir == Direction::Rx
            {
                ids.push(f.frame.id);
            }
        }
        assert_eq!(ids, vec![0x300], "301 is blocked, and nothing comes back as an echo");
        let last = events_named(&got, "can-bridge").pop().unwrap();
        assert_eq!((last["there"].as_u64(), last["back"].as_u64(), last["failed"].as_u64()), (Some(1), Some(1), Some(0)));
        core.disconnect().await;
        assert_eq!(server.await.unwrap(), "< send 100 1 AA >");
    }

    #[tokio::test]
    async fn several_dbc_files_and_editing() {
        let (emit, _got) = sink();
        let core = Core::new(emit);
        let file = |id: u32, name: &str, sig: &str| format!("BO_ {id} {name}: 8 X\n SG_ {sig} : 0|8@1+ (1,0) [0|0] \"\" X\n");
        core.dbc_load("a.dbc".into(), file(256, "Engine", "Rpm")).await.unwrap();
        let v = core.dbc_open("b.dbc".into(), file(256, "Other", "Hidden") + &file(512, "Brake", "Pressed"), true).await.unwrap();
        assert_eq!((v.name.as_str(), v.messages.len(), v.files[1].hidden, v.messages[1].file), ("a.dbc + b.dbc", 2, 1, 1));
        let names = |f: Vec<FrameView>| f.into_iter().map(|f| f.msg.unwrap_or_default()).collect::<Vec<_>>();
        let log = "(1.0) can0 100#01\n(1.1) can0 200#02\n(1.2) can0 300#03\n";
        assert_eq!(names(core.decode_frames(log.into()).await.unwrap()), ["Engine", "Brake", ""]);
        let v = core.dbc_new().await.unwrap();
        assert_eq!((v.files.len(), v.warnings.len()), (3, 0));
        let sig = dbcedit::SignalEdit { was: None, name: "Door".into(), start_bit: 0, length: 1, motorola: false, value_type: "unsigned".into(), factor: 1.0, offset: 0.0, min: 0.0, max: 1.0, unit: "".into(), multiplex: None, comment: "".into(), values: vec![] };
        let m = MessageEdit { id: 0x300, ext: false, name: "Doors".into(), size: 8, transmitter: "".into(), comment: "".into(), signals: vec![sig] };
        let v = core.dbc_change(2, None, Some(m)).await.unwrap();
        assert!(v.files[2].dirty && !v.files[0].dirty);
        assert_eq!(names(core.decode_frames(log.into()).await.unwrap())[2], "Doors");
        // Opening another file never throws unsaved changes away.
        let v = core.dbc_load("c.dbc".into(), file(1, "C", "X")).await.unwrap();
        assert_eq!(v.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["c.dbc", "new-3.dbc"]);
        core.dbc_unload(0).await;
        core.dbc_open("a.dbc".into(), file(256, "Engine", "Rpm"), true).await.unwrap();
        core.dbc_open("b.dbc".into(), file(256, "Other", "Hidden"), true).await.unwrap();
        let path = temp_path("doors.dbc");
        let v = core.dbc_save(0, path.clone()).await.unwrap();
        assert_eq!((v.files[0].name.as_str(), v.files[0].dirty), ("doors.dbc", false));
        core.dbc_unload(0).await;
        assert_eq!(core.dbc_file(1).await.unwrap().messages[0].name, "Other", "also what the first file hides");
        assert!(Dbc::parse(&std::fs::read_to_string(path).unwrap()).unwrap().message(0x300, false).is_some());
        assert_eq!((dbc_bytes("°C"), dbc_bytes("Ω")), (vec![0xB0, b'C'], "Ω".as_bytes().to_vec()));
        assert_eq!(core.dbc_unload(0).await.unwrap().messages[0].name, "Other");
        core.dbc_unload(0).await;
        assert!(core.dbc_unload(0).await.is_none());
    }

    #[tokio::test]
    async fn markers_split_a_recording() {
        let (emit, _got) = sink();
        let core = Core::new(emit);
        assert!(core.marker_add("x".into()).await.is_err());
        let other = core.vbus.attach();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        let path = temp_path("marked.log");
        core.record_start(path.clone()).await.unwrap();
        for (mark, brake) in [("", 0u8), ("on", 1), ("off", 0), ("on", 1)] {
            if !mark.is_empty() {
                core.marker_add(mark.into()).await.unwrap();
            }
            for _ in 0..10 {
                other.send(CanFrame::new(0x165, &[brake]).unwrap()).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        core.record_stop().await;
        let info = core.trace_open_path(path).await.unwrap();
        assert_eq!((info.frames, info.markers.len()), (40, 3));
        assert_eq!(core.parts(Source::Live).await.unwrap().len(), 4);
        let parts = core.parts(Source::Trace).await.unwrap();
        assert_eq!(parts.iter().map(|p| (p.text.as_str(), p.frames)).collect::<Vec<_>>(), vec![("", 10), ("on", 10), ("off", 10), ("on", 10)]);
        for p in &parts {
            let side = if p.text == "on" { Side::A } else { Side::B };
            core.side_add_part(side, Source::Trace, p.text.clone(), p.from_ts, p.to_ts).await.unwrap();
        }
        let c = core.compare().await.unwrap();
        assert_eq!((c.frames_a, c.frames_b, c.changed[0].bits[0].change), (20, 20, analysis::BitChange::Flips));
        // Markers go along into saved files, also in SavvyCAN's way.
        for format in [SaveFormat::Candump, SaveFormat::Gvret] {
            let path = temp_path("again.log");
            core.save_frames(SaveRequest { source: Source::Trace, path: path.clone(), format, from_s: None, to_s: None, keys: vec![] }).await.unwrap();
            let text = std::fs::read(&path).unwrap();
            let p = parse_log_bytes(&text).unwrap();
            assert_eq!((p.markers.clone(), p.bad_lines), (info.markers.clone(), 0));
        }
        core.disconnect().await;
    }

    /// Capture both states of a machine from the bus, compare them, and save a part of it.
    #[tokio::test]
    async fn capture_compare_and_save() {
        let (emit, _got) = sink();
        let core = Core::new(emit);
        assert!(core.compare().await.is_err());
        assert!(core.side_capture(Side::A, true).await.is_err(), "no bus yet");
        assert!(core.details(Source::Trace, 1).await.is_err());
        let other = core.vbus.attach();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        for (side, pressed) in [(Side::A, 0x20u8), (Side::B, 0)] {
            core.side_capture(side, true).await.unwrap();
            for i in 0..20u8 {
                other.send(CanFrame::new(0x165, &[i % 4, pressed]).unwrap()).await.unwrap();
                other.send(CanFrame::new(0x200, &[7]).unwrap()).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            core.side_capture(side, false).await.unwrap();
            other.send(CanFrame::new(0x300, &[1]).unwrap()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let [a, b] = core.sides();
        assert_eq!((a.frames, b.frames, a.capturing, a.names), (40, 40, false, vec!["Live capture".to_string()]));
        let c = core.compare().await.unwrap();
        assert_eq!((c.changed.len(), c.changed[0].id, c.changed[0].bits[0].bit, c.same), (1, 0x165, 13, 1));
        assert_eq!(core.details(Source::Live, 0x165).await.unwrap().unwrap().count, 40);
        assert_eq!(core.find_toggles(Source::Live, 1).await.unwrap()[0].bit, 13);

        let path = temp_path("part.asc");
        let mut req = SaveRequest { source: Source::Live, path: path.clone(), format: SaveFormat::Asc, from_s: Some(0.0), to_s: None, keys: vec![0x165] };
        assert_eq!(core.save_frames(req.clone()).await.unwrap(), 40);
        let info = core.trace_open_path(path.clone()).await.unwrap();
        assert_eq!((info.frames, info.format), (40, "Vector ASC"));
        assert_eq!(core.side_add_file(Side::A, path).await.unwrap(), Vec::<String>::new());
        assert_eq!(core.sides()[0].frames, 80);
        req.to_s = Some(0.02);
        let n = core.save_frames(req.clone()).await.unwrap();
        assert!((1..40).contains(&n), "a stretch of time: {n}");
        req.keys = vec![0x7FF];
        req.path = temp_path("never.asc");
        assert!(core.save_frames(req.clone()).await.is_err());
        assert!(!std::path::Path::new(&req.path).exists(), "nothing to write leaves no file");
        core.side_clear(Side::A);
        assert_eq!(core.sides()[0].frames, 0);
        core.disconnect().await;
    }

    /// Recording writes every frame the bus delivers, even when the UI batches drop frames, and replaces the file.
    #[tokio::test]
    async fn recording_keeps_every_frame() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        let other = core.vbus.attach();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        let path = temp_path("flood.log");
        std::fs::write(&path, "old contents that must go\n".repeat(100)).unwrap();
        core.record_start(path.clone()).await.unwrap();
        const N: u32 = 12_000;
        for i in 0..N {
            other.send(CanFrame::new(0x100 + (i % 16), &i.to_le_bytes()).unwrap()).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let info = core.record_stop().await.unwrap();
        assert_eq!(info.frames, N as u64);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("old contents"));
        let recs = mt_can::log::parse_candump(&text).unwrap();
        assert_eq!(recs.len(), N as usize);
        assert!(recs.iter().enumerate().all(|(i, r)| r.frame.data == (i as u32).to_le_bytes()), "in order, none missing");
        assert!(recs.windows(2).all(|w| w[0].ts_us <= w[1].ts_us));
        // The UI got every frame or a count of those it did not; the newest are the ones kept.
        let shown = frames_of(&got);
        let dropped: u64 = events_named(&got, "can-frames").iter().map(|p| p["dropped"].as_u64().unwrap()).sum();
        assert_eq!(shown.len() as u64 + dropped, N as u64);
        let last = shown.last().unwrap();
        assert_eq!(last["data"].as_array().unwrap()[0].as_u64(), Some(((N - 1) & 0xFF) as u64), "the last frame sent is shown");
        assert!(core.record_stop().await.is_none());
        // Disconnecting ends a recording and tells the UI; recording needs a bus.
        core.record_start(path.clone()).await.unwrap();
        other.send(CanFrame::new(0x1, &[1]).unwrap()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        core.disconnect().await;
        let stopped = events_named(&got, "can-record");
        assert_eq!(stopped.last().unwrap()["frames"], 1);
        assert_eq!(stopped.last().unwrap()["reason"], "disconnected");
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
        assert!(core.record_start(path.clone()).await.is_err());
        let _ = std::fs::remove_file(&path);
    }

    /// The UI batch keeps the newest frames when it overflows.
    #[test]
    fn batch_overflow_drops_oldest() {
        let mut b = Batch::default();
        assert!(b.take().is_none());
        let n = MAX_BATCH as u64 + 500;
        let dropped = (0..n).filter(|i| b.push(TimedFrame { ts_us: *i, dir: Direction::Rx, frame: CanFrame::new(0x10, &[]).unwrap() })).count();
        assert_eq!(dropped, 500);
        let (frames, d) = b.take().unwrap();
        assert_eq!((frames.len(), d), (MAX_BATCH, 500));
        assert_eq!((frames[0].ts_us, frames.back().unwrap().ts_us), (500, n - 1));
        assert!(b.take().is_none());
    }

    /// A storm of error frames gives a handful of log lines and a summary, not one event each.
    #[tokio::test]
    async fn error_storm_is_coalesced() {
        let (emit, got) = sink();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let rates = Rates { nominal: None, data: None };
        let task = tokio::spawn(reader(rx, emit, Arc::new(RwLock::new(Shared::default())), Arc::new(StdMutex::new(None)), Arc::default(), rates));
        for i in 0..5000 {
            tx.send(BusEvent::Error(format!("error frame {i}"))).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(1200)).await;
        tx.send(BusEvent::Closed(None)).unwrap();
        task.await.unwrap();
        let logs = events_named(&got, "can-log");
        assert!(logs.len() <= 12, "{} log events", logs.len());
        assert!(logs.iter().any(|l| l["message"].as_str().unwrap().starts_with("4990 more errors")), "{logs:?}");
        let stats = events_named(&got, "can-stats");
        assert_eq!(stats.last().unwrap()["errors"], 5000);
    }

    #[test]
    fn bus_load_bits() {
        // Classic 8-byte frames: 111 bits plus the stuff bits they really have (0x00 data stuffs often, 0x55 never).
        let zeros = frame_bits(&CanFrame::new(0x123, &[0; 8]).unwrap()).0;
        let alt = frame_bits(&CanFrame::new(0x123, &[0x55; 8]).unwrap()).0;
        assert!((111.0..=135.0).contains(&zeros) && (111.0..=135.0).contains(&alt), "{zeros} {alt}");
        assert!(zeros > alt + 8.0, "{zeros} {alt}");
        assert!(frame_bits(&CanFrame::new(0x1234_5678, &[0x55; 8]).unwrap()).0 > alt + 18.0);
        assert_eq!(frame_bits(&CanFrame::remote(0x7DF, false, 8).unwrap()).1, 0.0);
        // Stuffing: five equal bits get one of the other value, which starts the next run.
        assert_eq!(stuff_count(&[false; 5]), 1);
        assert_eq!(stuff_count(&[false; 9]), 1);
        assert_eq!(stuff_count(&[false; 10]), 2);
        assert_eq!(stuff_count(&[true, false, true, false]), 0);
        assert_eq!(crc15(&[false; 19]), 0);
        assert_eq!(crc15(&[true]), 0x4599);
        // FD with BRS: the data phase at the data rate.
        let fd = CanFrame::fd(0x4A0, false, true, &[0xA5; 64]).unwrap();
        let (arb, data) = frame_bits(&fd);
        assert!((25.0..40.0).contains(&arb) && (545.0..660.0).contains(&data), "{arb} {data}");
        let with = Rates { nominal: Some(500_000), data: Some(2_000_000) }.bus_time(&fd).unwrap();
        let without = Rates { nominal: Some(500_000), data: None }.bus_time(&fd).unwrap();
        assert!(with < without / 3.0, "{with} {without}");
        assert!(Rates { nominal: None, data: Some(2_000_000) }.bus_time(&fd).is_none());
        // SocketCAN details as `ip -details -json` prints them.
        let v: Json = serde_json::from_str(
            r#"[{"linkinfo":{"info_data":{"bittiming":{"bitrate":500000},"data_bittiming":{"bitrate":4000000}}}}]"#,
        )
        .unwrap();
        assert_eq!(socketcan_rates_of(&v), (Some(500_000), Some(4_000_000)));
        assert_eq!(socketcan_rates_of(&json!([{"linkinfo":{"info_kind":"vcan"}}])), (None, None));
    }

    #[tokio::test]
    async fn load_is_measured_with_the_data_rate() {
        let (emit, got) = sink();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let rates = Rates { nominal: Some(500_000), data: Some(2_000_000) };
        let task = tokio::spawn(reader(rx, emit, Arc::new(RwLock::new(Shared::default())), Arc::new(StdMutex::new(None)), Arc::default(), rates));
        let fd = CanFrame::fd(0x4A0, false, true, &[0xA5; 64]).unwrap();
        let per = rates.bus_time(&fd).unwrap();
        for _ in 0..1000 {
            tx.send(BusEvent::Frame(TimedFrame { ts_us: 0, dir: Direction::Rx, frame: fd.clone() })).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(1100)).await;
        tx.send(BusEvent::Closed(None)).unwrap();
        task.await.unwrap();
        let stats = events_named(&got, "can-stats");
        let load = stats.iter().filter_map(|s| s["load"].as_f64()).fold(0.0, f64::max);
        assert!((load - per * 1000.0 * 100.0).abs() < 0.01, "load {load}, {per}");
    }

    #[tokio::test]
    async fn replay_handles_backwards_times_and_tight_loops() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        let mut other = core.vbus.attach();
        let mut ev = other.take_events().unwrap();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        // Unsorted: 0.5 s, then 0.1 s (backwards: no wait), then 0.9 s (0.8 s after the 0.1 s frame); at 4x.
        let t0 = std::time::Instant::now();
        core.replay_start(ReplayRequest {
            path: None,
            text: "(1700000000.500000) can0 123#01\n(1700000000.100000) can0 123#02\n(1700000000.900000) can0 123#03\n".into(),
            speed: 4.0,
            repeat: false,
            ids: vec![],
        })
        .await
        .unwrap();
        let mut seen = 0;
        while seen < 3 {
            match tokio::time::timeout(Duration::from_secs(3), ev.recv()).await {
                Ok(Some(BusEvent::Frame(_))) => seen += 1,
                Ok(Some(_)) => {}
                _ => panic!("replay stalled after {seen} frames"),
            }
        }
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(190) && took < Duration::from_secs(2), "{took:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(events_named(&got, "can-replay").iter().any(|p| p["done"] == true && p["error"].is_null()));

        // One frame on a loop: at most one pass per 10 ms, progress at most four times a second.
        got.lock().unwrap().clear();
        while ev.try_recv().is_ok() {}
        core.replay_start(ReplayRequest { path: None, text: "(5.0) can0 7DF#02010C\n".into(), speed: 1.0, repeat: true, ids: vec![] }).await.unwrap();
        tokio::time::sleep(Duration::from_millis(600)).await;
        core.replay_stop().await;
        let mut sent = 0;
        while let Ok(e) = ev.try_recv() {
            if matches!(e, BusEvent::Frame(_)) {
                sent += 1;
            }
        }
        assert!((5..=62).contains(&sent), "{sent} frames in 600 ms");
        let progress = events_named(&got, "can-replay");
        assert!(progress.len() <= 5, "{} replay events", progress.len());
        assert_eq!(progress.last().unwrap()["stopped"], "stopped");

        // Disconnecting stops a replay and says so.
        got.lock().unwrap().clear();
        core.replay_start(ReplayRequest { path: None, text: "(1.0) can0 1#01\n(100.0) can0 1#02\n".into(), speed: 1.0, repeat: false, ids: vec![] })
            .await
            .unwrap();
        core.disconnect().await;
        let r = events_named(&got, "can-replay");
        assert_eq!(r.last().unwrap()["stopped"], "disconnected", "{r:?}");
        assert_eq!(r.last().unwrap()["done"], true);
    }

    #[tokio::test]
    async fn periodic_checks_period_and_keeps_rate() {
        let (emit, _got) = sink();
        let core = Core::new(emit);
        let mut other = core.vbus.attach();
        let mut ev = other.take_events().unwrap();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        let f = || FrameIn { id: 0x321, ext: false, rtr: false, fd: false, brs: false, data: "01".into(), rtr_len: 0 };
        for bad in [None, Some(0.0), Some(0.5), Some(f64::NAN), Some(-3.0)] {
            assert!(core.periodic_start("x".into(), f(), bad, None).await.is_err(), "{bad:?}");
        }
        assert!(core.periodic_start("x".into(), f(), Some(5.0), Some(0)).await.is_err());
        // 100 frames at 2 ms: a fixed schedule takes 198 ms, never less.
        let t0 = std::time::Instant::now();
        core.periodic_start("x".into(), f(), Some(2.0), Some(100)).await.unwrap();
        let mut n = 0;
        while n < 100 {
            if let Some(BusEvent::Frame(_)) = ev.recv().await {
                n += 1;
            }
        }
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(195) && took < Duration::from_secs(3), "{took:?}");
        core.disconnect().await;
    }

    #[tokio::test]
    async fn remote_and_esi_frames_from_the_ui() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        let mut other = core.vbus.attach();
        let mut ev = other.take_events().unwrap();
        core.connect(InterfaceConfig::Virtual).await.unwrap();
        // The remote length the UI sends reaches the wire.
        let rtr = FrameIn { id: 0x7DF, ext: false, rtr: true, fd: false, brs: false, data: "".into(), rtr_len: 8 };
        core.send(rtr).await.unwrap();
        // ESI cannot be sent: it goes out without it, with a note.
        core.send_text("123##3AA".into()).await.unwrap();
        let mut wire = Vec::new();
        while wire.len() < 2 {
            if let Some(BusEvent::Frame(f)) = ev.recv().await {
                wire.push(f.frame);
            }
        }
        assert!(wire[0].rtr && wire[0].rtr_len == 8 && wire[0].dlc() == 8);
        assert!(wire[1].fd && wire[1].brs && !wire[1].esi);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(events_named(&got, "can-log").iter().any(|l| l["message"].as_str().unwrap().contains("ESI")));
        assert!(frames_of(&got).iter().all(|f| f["esi"].is_null()), "the sent frame does not show ESI");
        core.disconnect().await;
    }

    #[tokio::test]
    async fn opened_traces_are_paged() {
        let (emit, _got) = sink();
        let core = Core::new(emit);
        assert!(core.trace_page(0, 10).await.is_err());
        let mut text = String::from("; a comment\n");
        for i in 0..50_000u64 {
            text.push_str(&format!("({}.{:06}) can0 {:03X}#{:02X}\n", 1_700_000_000 + i / 1000, (i % 1000) * 1000, 0x100 + i % 3, i % 256));
        }
        text.push_str("garbage\n(1.0) can0 1#0");
        core.dbc_load_sim().await.unwrap();
        let info = core.trace_open("big.log".into(), text).await.unwrap();
        assert_eq!(info.frames, 50_000);
        assert_eq!(info.format, "candump");
        assert!(info.notes.iter().any(|n| n.contains("1 line could not be read")), "{:?}", info.notes);
        assert!(info.notes.iter().any(|n| n.contains("cut off")), "{:?}", info.notes);
        let page = core.trace_page(49_990, 2000).await.unwrap();
        assert_eq!(page.len(), 10);
        assert_eq!(page[9].id, 0x100 + 49_999 % 3);
        assert_eq!(core.trace_page(0, 1_000_000).await.unwrap().len(), TRACE_PAGE_MAX);
        assert!(core.trace_page(60_000, 10).await.unwrap().is_empty());
        let ids = core.trace_ids().await.unwrap();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids.iter().map(|r| r.count).sum::<u64>(), 50_000);
        let p = ids[0].period_ms.unwrap();
        assert!((p - 3.0).abs() < 0.01, "{p}");
        core.trace_close().await;
        assert!(core.trace_page(0, 1).await.is_err());
        // Other formats, and why a file is refused.
        let asc = "date Wed Nov 15 05:13:20.0 2023\nbase hex  timestamps absolute\n0.001 1 123 Tx d 1 05\n";
        let asc = core.trace_open("a.asc".into(), asc.into()).await.unwrap();
        assert_eq!((asc.format, asc.frames), ("Vector ASC", 1));
        assert_eq!(core.trace_page(0, 1).await.unwrap()[0].dir, Direction::Tx);
        assert!(core.trace_open("x".into(), "nothing here\n".into()).await.unwrap_err().contains("No frames"));
    }

    #[tokio::test]
    async fn dbc_warnings_wide_values_and_reassembled_labels() {
        let (emit, got) = sink();
        let core = Core::new(emit);
        let text = "BO_ 100 Wide: 8 A\n SG_ Counter : 0|64@1+ (1,0) [0|0] \"\" B\n SG_ Bad : 0|8@1+ (1,0 [0|1] \"\" B\n";
        let v = core.dbc_load("wide.dbc".into(), text.into()).await.unwrap();
        assert_eq!(v.messages[0].signals.len(), 1);
        assert_eq!(v.warnings.len(), 1);
        assert_eq!(v.warnings[0].line, 3);
        // The warning reaches the communication log with its line.
        assert!(got.lock().unwrap().iter().any(|(e, p)| e == "can-log" && p["message"].as_str().unwrap().starts_with("DBC line 3: ")));
        // A 64-bit value goes out exactly as text and comes back the same.
        let values = [("Counter".to_string(), PhysValue::Text("18446744073709551557".into()))].into_iter().collect();
        let f = core.dbc_encode("Wide".into(), values).await.unwrap();
        assert_eq!(f.data, 18446744073709551557u64.to_le_bytes());
        assert_eq!(f.sigs[0].3.as_deref(), Some("18446744073709551557"));
        assert!(core.dbc_load("notes.txt".into(), "just some text\n".into()).await.is_err());

        // An imported trace is labelled as one stream: the VIN is reassembled.
        core.set_layer(Layer::Obd2).await;
        let trace = "(1.0) can0 7DF#0209020000000000\n(1.1) can0 7E8#1014490201314847\n(1.2) can0 7E0#3000000000000000\n\
(1.3) can0 7E8#21434D3832363333\n(1.4) can0 7E8#2241303034333532\n";
        let frames = core.decode_frames(trace.into()).await.unwrap();
        assert_eq!(frames[1].label.as_deref(), Some("OBD-II response from ECU 0: ISO-TP first frame, 20 bytes: mode 09 PID 02 (VIN)"));
        assert_eq!(
            frames[4].label.as_deref(),
            Some("OBD-II response from ECU 0: ISO-TP consecutive frame 2, complete (20 bytes): VIN 1HGCM82633A004352")
        );
    }
}
