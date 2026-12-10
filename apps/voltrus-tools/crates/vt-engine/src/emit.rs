use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use vt_protocol::{
    CipResponse, Dnp3Action, Dnp3Iin, Event, EventKind, LogEntry, LogLevel, MqttQos, PointInfo,
    PointText, SerialChunk, SessionId, SessionState, Stats, TrafficFrame, ValueFrame,
};

/// Reports one session's events to the app.
#[derive(Clone, Debug)]
pub(crate) struct Emitter {
    session: SessionId,
    events: async_channel::Sender<Event>,
}

impl Emitter {
    pub(crate) fn new(session: SessionId, events: async_channel::Sender<Event>) -> Self {
        Self { session, events }
    }

    fn emit(&self, kind: EventKind) {
        // The channel is unbounded; it only fails once the app is gone.
        let _ = self.events.try_send(Event {
            session: self.session,
            kind,
        });
    }

    pub(crate) fn state(&self, state: SessionState) {
        self.emit(EventKind::State(state));
    }

    pub(crate) fn points(&self, points: Vec<PointInfo>) {
        self.emit(EventKind::Points(points));
    }

    pub(crate) fn values(&self, frame: ValueFrame) {
        self.emit(EventKind::Values(frame));
    }

    pub(crate) fn traffic(&self, frames: Vec<TrafficFrame>) {
        if !frames.is_empty() {
            self.emit(EventKind::Traffic(frames));
        }
    }

    pub(crate) fn stats(&self, stats: Stats) {
        self.emit(EventKind::Stats(stats));
    }

    pub(crate) fn written(&self, point: u32, result: Result<(), String>) {
        self.emit(EventKind::Written { point, result });
    }

    pub(crate) fn locked(&self, point: u32, locked: bool) {
        self.emit(EventKind::Locked { point, locked });
    }

    pub(crate) fn log(&self, level: LogLevel, message: impl Into<String>) {
        self.emit(EventKind::Log(LogEntry {
            at_ms: now_ms(),
            level,
            message: message.into(),
        }));
    }

    pub(crate) fn points_added(&self, points: Vec<PointInfo>) {
        self.emit(EventKind::PointsAdded(points));
    }

    pub(crate) fn payloads(&self, texts: Vec<PointText>) {
        self.emit(EventKind::Payloads(texts));
    }

    pub(crate) fn published(&self, topic: String, result: Result<(), String>) {
        self.emit(EventKind::Published { topic, result });
    }

    /// Answers of the OPC UA client.
    pub(crate) fn opcua(&self, event: vt_protocol::OpcuaEvent) {
        self.emit(EventKind::Opcua(event));
    }

    pub(crate) fn dnp3_iin(&self, iin: Dnp3Iin) {
        self.emit(EventKind::Dnp3Iin(iin));
    }

    pub(crate) fn dnp3_done(&self, action: Dnp3Action, result: Result<String, String>) {
        self.emit(EventKind::Dnp3Done { action, result });
    }

    pub(crate) fn cip_reply(&self, result: Result<CipResponse, String>) {
        self.emit(EventKind::CipReply(result));
    }

    pub(crate) fn enip_addresses(&self, addresses: Vec<String>) {
        self.emit(EventKind::EnipAddresses(addresses));
    }

    pub(crate) fn mqtt_qos(&self, qos: Vec<MqttQos>) {
        self.emit(EventKind::MqttQos(qos));
    }

    pub(crate) fn serial_data(&self, chunks: Vec<SerialChunk>) {
        if !chunks.is_empty() {
            self.emit(EventKind::SerialData(chunks));
        }
    }

    pub(crate) fn serial_sent(&self, result: Result<u32, String>) {
        self.emit(EventKind::SerialSent(result));
    }

    pub(crate) fn serial_logging(&self, result: Result<Option<String>, String>) {
        self.emit(EventKind::SerialLogging(result));
    }
    pub(crate) fn emit_s7_plc(&self, report: Result<vt_protocol::S7PlcReport, String>) {
        self.emit(EventKind::S7Plc(report));
    }
    pub(crate) fn nats(&self, event: vt_protocol::NatsEvent) {
        self.emit(EventKind::Nats(event));
    }

    #[cfg(feature = "historian")]
    pub(crate) fn historian(&self, event: vt_protocol::HistorianEvent) {
        self.emit(EventKind::Historian(event));
    }

    pub(crate) fn cfx(&self, event: vt_protocol::CfxEvent) {
        self.emit(EventKind::Cfx(event));
    }

    pub(crate) fn can(&self, event: vt_protocol::CanEvent) {
        self.emit(EventKind::Can(event));
    }

    pub(crate) fn scan(&self, event: vt_protocol::ScanEvent) {
        self.emit(EventKind::Scan(event));
    }

    pub(crate) fn opcua_inventory(&self, event: vt_protocol::OpcuaInventoryEvent) {
        self.emit(EventKind::OpcuaInventory(event));
    }

    pub(crate) fn ble_gatt(&self, characteristics: Vec<vt_protocol::BleCharacteristicInfo>) {
        self.emit(EventKind::BleGatt(characteristics));
    }
}

/// Added to the system clock: zero, unless a demo run set its own clock ([`set_demo_clock`]).
static CLOCK_OFFSET_MS: AtomicI64 = AtomicI64::new(0);

fn system_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Runs this process's clock from `start_ms` on, as if the system clock read that now: every
/// sample's time and the demo historian follow it. For `--demo` scenarios whose screenshots must
/// not depend on the time of day; the app adds [`clock_offset_ms`] to its own clock too.
pub fn set_demo_clock(start_ms: i64) {
    let system = i64::try_from(system_ms()).unwrap_or(i64::MAX);
    CLOCK_OFFSET_MS.store(start_ms.saturating_sub(system), Ordering::Relaxed);
}

/// How far [`set_demo_clock`] moved the clock, in ms (0 normally).
pub fn clock_offset_ms() -> i64 {
    CLOCK_OFFSET_MS.load(Ordering::Relaxed)
}

pub(crate) fn now_ms() -> u64 {
    system_ms().saturating_add_signed(clock_offset_ms())
}
