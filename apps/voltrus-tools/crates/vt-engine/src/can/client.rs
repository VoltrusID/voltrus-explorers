//! A CAN client: opens the adapter (waiting for it while it is missing or
//! busy), reports every frame to the traffic view and turns frames into
//! points as they arrive.
//!
//! With a DBC each decoded signal is a point (named by the signal, its
//! message in the address). Frames the DBC does not describe, and every
//! frame without a DBC, make one point per identifier whose value is how
//! often it arrives (frames per second): the one number every identifier
//! has, and the first thing to check on a bus (a missing or slow message).
//! The frame itself (identifier, DLC, data bytes, period) goes in the
//! point's payload for the inspector.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use mt_can::dbc::Multiplex;
use mt_can::{BusEvent, CanError, CanFrame, CanHandle, CanSender, Dbc};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use vt_protocol::{
    CanAdapter, CanClientSpec, CanEvent, CanRequest, Direction, LogLevel, PointInfo, PointText,
    Quality, Reading, SessionState, Stats, TrafficFrame, ValueFrame,
};

use super::{dbc_info, id_label, interface, load_dbc, status_text, traffic_frame, virtual_bus};
use crate::Control;
use crate::emit::{Emitter, now_ms};

/// How often values, payloads, traffic and counters go to the app.
pub(crate) const TICK: Duration = Duration::from_millis(200);
/// Wait between attempts to open a missing or busy adapter.
const RETRY: Duration = Duration::from_secs(2);
/// Longest a send may wait for the adapter.
const SEND_WAIT: Duration = Duration::from_secs(2);
/// Weight of the newest gap in an identifier's average period.
const PERIOD_WEIGHT: f64 = 0.2;

/// Why a client cannot send.
const LISTEN_ONLY: &str = "This connection listens only; edit it to send frames";
const NOT_OPEN: &str = "The adapter is not open";

/// What a point stands for.
#[derive(Debug)]
enum Slot {
    /// Every frame of one identifier (its key: bit 31 set for 29-bit ids).
    Frame(u32),
    /// One signal of a DBC message: the message's index and the signal's.
    Signal { message: usize, signal: usize },
}

/// The last frame of one identifier and how often it comes.
#[derive(Debug)]
struct Seen {
    frame: CanFrame,
    at_us: u64,
    count: u64,
    /// Average gap between frames, microseconds; 0 until a second frame.
    period_us: f64,
}

/// What the client keeps across reconnects.
struct Monitor<'a> {
    spec: CanClientSpec,
    dbc: Option<Dbc>,
    out: &'a Emitter,
    points: Vec<PointInfo>,
    slots: Vec<Slot>,
    readings: Vec<Reading>,
    /// Raw value and value-table label of each signal point's last reading.
    labels: Vec<Option<String>>,
    /// The frame key that last carried each signal point.
    carried_by: Vec<u32>,
    frame_points: HashMap<u32, u32>,
    signal_points: HashMap<(usize, usize), u32>,
    names: HashSet<String>,
    seen: HashMap<u32, Seen>,
    /// The last data of each DBC message, the base a write encodes into.
    message_data: HashMap<usize, Vec<u8>>,
    added: Vec<PointInfo>,
    changed: BTreeSet<u32>,
    traffic: Vec<TrafficFrame>,
    stats: Stats,
}

enum Ended {
    Closed,
    Lost(String),
}

pub(crate) async fn run(
    spec: CanClientSpec,
    mut control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    let dbc = match load_dbc(&spec.dbc) {
        Ok(dbc) => dbc,
        Err(error) => {
            out.log(LogLevel::Error, error.clone());
            out.state(SessionState::Closed { error: Some(error) });
            return;
        }
    };
    out.state(SessionState::Connecting);
    out.points(Vec::new());
    if let Some(dbc) = &dbc {
        out.log(
            LogLevel::Info,
            format!(
                "Decoding with {}: {} messages, {} signals",
                spec.dbc.name(),
                dbc.messages.len(),
                dbc.signal_count()
            ),
        );
        out.can(CanEvent::Dbc(dbc_info(spec.dbc.name(), dbc)));
    }
    let config = interface(&spec);
    let bus = match &spec.adapter {
        CanAdapter::Virtual { bus } => virtual_bus(bus),
        _ => mt_can::VirtualBus::new(),
    };
    let mut monitor = Monitor {
        spec,
        dbc,
        out,
        points: Vec::new(),
        slots: Vec::new(),
        readings: Vec::new(),
        labels: Vec::new(),
        carried_by: Vec::new(),
        frame_points: HashMap::new(),
        signal_points: HashMap::new(),
        names: HashSet::new(),
        seen: HashMap::new(),
        message_data: HashMap::new(),
        added: Vec::new(),
        changed: BTreeSet::new(),
        traffic: Vec::new(),
        stats: Stats::default(),
    };
    let mut attempt: u32 = 0;
    let mut last_reason = String::new();
    loop {
        let reason = match mt_can::open(&config, &bus).await {
            Ok(handle) => {
                attempt = 0;
                last_reason.clear();
                out.state(SessionState::Connected);
                out.log(LogLevel::Info, format!("Opened {}", handle.description));
                match monitor.connected(handle, &mut control).await {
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
        monitor.stats.errors += 1;
        out.stats(monitor.stats);
        out.state(SessionState::Reconnecting {
            attempt,
            retry_in_ms: u64::try_from(RETRY.as_millis()).unwrap_or(u64::MAX),
            reason,
        });
        if !monitor.wait(&mut control).await {
            break;
        }
    }
    monitor.flush();
    out.state(SessionState::Closed { error: None });
}

impl Monitor<'_> {
    /// Between attempts: answer the app until it is time to try again.
    /// `false` once the app closed the session.
    async fn wait(&mut self, control: &mut mpsc::UnboundedReceiver<Control>) -> bool {
        let retry = tokio::time::sleep(RETRY);
        tokio::pin!(retry);
        loop {
            tokio::select! {
                () = &mut retry => return true,
                command = control.recv() => match command {
                    None | Some(Control::Close) => return false,
                    Some(Control::Write { point, .. }) => self.out.written(point, Err(NOT_OPEN.into())),
                    Some(Control::Can(_)) => self.out.can(CanEvent::Sent(Err(NOT_OPEN.into()))),
                    Some(_) => {}
                },
            }
        }
    }

    async fn connected(
        &mut self,
        mut handle: CanHandle,
        control: &mut mpsc::UnboundedReceiver<Control>,
    ) -> Ended {
        let Some(mut events) = handle.take_events() else {
            return Ended::Lost("the adapter gave no frames".into());
        };
        let sender = handle.sender();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let ended = loop {
            tokio::select! {
                event = events.recv() => match event {
                    Some(BusEvent::Frame(timed)) => {
                        let direction = match timed.dir {
                            mt_can::Direction::Rx => Direction::Rx,
                            mt_can::Direction::Tx => Direction::Tx,
                        };
                        self.frame(timed.ts_us, direction, timed.frame);
                    }
                    Some(BusEvent::Error(text)) => {
                        self.stats.errors += 1;
                        self.out.log(LogLevel::Warn, text);
                    }
                    Some(BusEvent::Errors { count, latest }) => {
                        self.stats.errors += u64::from(count);
                        self.out.log(LogLevel::Warn, format!("{count} errors, the last: {latest}"));
                    }
                    Some(BusEvent::Status(status)) => {
                        let text = status_text(&status);
                        self.out.log(LogLevel::Info, format!("Controller: {text}"));
                        self.out.can(CanEvent::Bus(text));
                    }
                    Some(BusEvent::Info(text)) => self.out.log(LogLevel::Info, text),
                    Some(BusEvent::Closed(Some(reason))) => break Ended::Lost(reason),
                    Some(BusEvent::Closed(None)) | None => break Ended::Lost("the adapter closed".into()),
                },
                _ = tick.tick() => self.flush(),
                command = control.recv() => match command {
                    None | Some(Control::Close) => break Ended::Closed,
                    Some(Control::Write { point, value }) => {
                        let result = self.write(&sender, point, value).await;
                        self.out.written(point, result);
                    }
                    Some(Control::Can(request)) => {
                        let result = self.request(&sender, request).await;
                        self.out.can(CanEvent::Sent(result));
                    }
                    Some(_) => {}
                },
            }
        };
        self.flush();
        handle.close().await;
        ended
    }

    /// A frame crossed the bus: traffic, and the points it moves.
    fn frame(&mut self, at_us: u64, direction: Direction, frame: CanFrame) {
        match direction {
            Direction::Rx => self.stats.polls += 1,
            Direction::Tx => self.stats.frames += 1,
        }
        let key = frame.key();
        let decoded = self.dbc.as_ref().and_then(|dbc| decode(dbc, &frame));
        self.traffic.push(traffic_frame(
            at_us,
            direction,
            &frame,
            decoded.as_ref().map(|(_, name, _)| name.as_str()),
        ));
        match decoded {
            Some((index, _, values)) => {
                for (signal, value, label) in values {
                    let point = self.signal_point(index, signal);
                    let slot = usize::try_from(point).unwrap_or(usize::MAX);
                    if let Some(reading) = self.readings.get_mut(slot) {
                        *reading = good(value);
                    }
                    if let Some(text) = self.labels.get_mut(slot) {
                        *text = label;
                    }
                    if let Some(carrier) = self.carried_by.get_mut(slot) {
                        *carrier = key;
                    }
                    self.changed.insert(point);
                }
                self.message_data.insert(index, frame.data.clone());
            }
            None => {
                let point = self.frame_point(&frame);
                self.changed.insert(point);
            }
        }
        let entry = self.seen.entry(key).or_insert_with(|| Seen {
            frame: frame.clone(),
            at_us,
            count: 0,
            period_us: 0.0,
        });
        if entry.count > 0 && at_us > entry.at_us {
            #[allow(clippy::cast_precision_loss)]
            let gap = (at_us - entry.at_us) as f64;
            entry.period_us = if entry.period_us == 0.0 {
                gap
            } else {
                entry.period_us + (gap - entry.period_us) * PERIOD_WEIGHT
            };
        }
        entry.count += 1;
        entry.at_us = at_us;
        entry.frame = frame;
    }

    /// The point of a DBC signal, added the first time it is seen.
    fn signal_point(&mut self, message: usize, signal: usize) -> u32 {
        if let Some(point) = self.signal_points.get(&(message, signal)) {
            return *point;
        }
        let Some(dbc) = &self.dbc else {
            return 0;
        };
        let msg = &dbc.messages[message];
        let sig = &msg.signals[signal];
        // A signal name another message already uses is qualified by its
        // message, so the trend's legend tells them apart.
        let name = if self.names.contains(&sig.name) {
            format!("{}.{}", msg.name, sig.name)
        } else {
            sig.name.clone()
        };
        let info = PointInfo {
            id: 0,
            name,
            address: format!(
                "{} {}",
                msg.name,
                if msg.extended {
                    format!("{:08X}", msg.id)
                } else {
                    format!("{:03X}", msg.id)
                }
            ),
            data_type: if sig.length == 1 {
                "Bit".to_owned()
            } else {
                format!("{}-bit", sig.length)
            },
            unit: sig.unit.clone(),
            writable: !self.spec.listen_only,
            boolean: sig.length == 1,
            states: Vec::new(),
        };
        let point = self.add_point(info, Slot::Signal { message, signal });
        self.signal_points.insert((message, signal), point);
        point
    }

    /// The point of an identifier the DBC does not describe (or every
    /// identifier, without a DBC).
    fn frame_point(&mut self, frame: &CanFrame) -> u32 {
        let key = frame.key();
        if let Some(point) = self.frame_points.get(&key) {
            return *point;
        }
        let info = PointInfo {
            id: 0,
            name: format!("0x{}", frame.id_text()),
            address: id_label(frame),
            data_type: "Frame".to_owned(),
            unit: "frames/s".to_owned(),
            writable: false,
            boolean: false,
            states: Vec::new(),
        };
        let point = self.add_point(info, Slot::Frame(key));
        self.frame_points.insert(key, point);
        point
    }

    fn add_point(&mut self, mut info: PointInfo, slot: Slot) -> u32 {
        let point = u32::try_from(self.points.len()).unwrap_or(u32::MAX);
        info.id = point;
        self.names.insert(info.name.clone());
        self.points.push(info.clone());
        self.added.push(info);
        self.slots.push(slot);
        self.readings.push(Reading::bad());
        self.labels.push(None);
        self.carried_by.push(0);
        point
    }

    /// Send what queued up: new points, values, payloads, traffic, counters.
    fn flush(&mut self) {
        if !self.added.is_empty() {
            self.out.points_added(std::mem::take(&mut self.added));
        }
        let now_us = now_ms().saturating_mul(1000);
        // Identifier points show their rate, which falls while one is late.
        let mut rates_moved = false;
        for (index, slot) in self.slots.iter().enumerate() {
            if let Slot::Frame(key) = slot
                && let Some(seen) = self.seen.get(key)
            {
                let rate = rate(seen, now_us);
                if let Some(reading) = self.readings.get_mut(index)
                    && (reading.quality != Quality::Good || reading.value != rate)
                {
                    *reading = good(rate);
                    rates_moved = true;
                }
            }
        }
        let values_moved = !self.changed.is_empty() || rates_moved;
        let texts: Vec<PointText> = std::mem::take(&mut self.changed)
            .into_iter()
            .filter_map(|point| {
                Some(PointText {
                    point,
                    text: self.payload(point)?,
                })
            })
            .collect();
        if !texts.is_empty() {
            self.out.payloads(texts);
        }
        self.out.traffic(std::mem::take(&mut self.traffic));
        self.out.stats(self.stats);
        // Values last, so the payloads and traffic behind them are there.
        if values_moved {
            self.out.values(ValueFrame {
                at_ms: now_ms(),
                latency_us: 0,
                readings: self.readings.clone(),
            });
        }
    }

    /// The frame behind a point, for the inspector.
    fn payload(&self, point: u32) -> Option<String> {
        let index = usize::try_from(point).ok()?;
        let (key, label) = match self.slots.get(index)? {
            Slot::Frame(key) => (*key, None),
            Slot::Signal { .. } => (
                *self.carried_by.get(index)?,
                self.labels.get(index).cloned().flatten(),
            ),
        };
        let seen = self.seen.get(&key)?;
        let frame = &seen.frame;
        let mut text = String::new();
        if let Some(label) = label {
            text.push_str(&label);
            text.push_str("\n\n");
        }
        for row in frame.data.chunks(8) {
            text.push_str(&mt_can::frame::hex_bytes(row));
            text.push('\n');
        }
        text.push_str(&format!(
            "ID {} ({}) · DLC {}{}\n",
            frame.id_text(),
            if frame.extended { "29-bit" } else { "11-bit" },
            frame.dlc(),
            if frame.fd { " · CAN FD" } else { "" }
        ));
        if seen.period_us > 0.0 {
            text.push_str(&format!(
                "Every {:.1} ms · {} frames",
                seen.period_us / 1000.0,
                seen.count
            ));
        } else {
            text.push_str(&format!("{} frame{}", seen.count, plural(seen.count)));
        }
        Some(text)
    }

    /// A point write: encode the signal into its message (the other signals
    /// keep their last values on the bus) and send it.
    async fn write(&mut self, sender: &CanSender, point: u32, value: f64) -> Result<(), String> {
        if self.spec.listen_only {
            return Err(LISTEN_ONLY.into());
        }
        let index = usize::try_from(point).map_err(|_| "No such point".to_owned())?;
        let Some(Slot::Signal { message, signal }) = self.slots.get(index) else {
            return Err("Frames per second are measured, not written: send a frame instead".into());
        };
        let (message, signal) = (*message, *signal);
        let dbc = self.dbc.as_ref().ok_or("No DBC")?;
        let msg = &dbc.messages[message];
        let sig = &msg.signals[signal];
        let mut values = HashMap::new();
        values.insert(sig.name.clone(), value);
        // A multiplexed signal goes out on its own page.
        if let (Some(Multiplex::Value(page) | Multiplex::ValueSwitch(page)), Some(switch)) =
            (&sig.multiplex, &sig.mux_switch)
        {
            #[allow(clippy::cast_precision_loss)]
            values.insert(switch.clone(), *page as f64);
        }
        let base = self.message_data.get(&message).map(Vec::as_slice);
        let data = mt_can::dbc::encode_message(msg, &values, base).map_err(|e| e.to_string())?;
        let frame = message_frame(msg, &data)?;
        send(sender, frame).await.map(|_| ())
    }

    async fn request(&mut self, sender: &CanSender, request: CanRequest) -> Result<String, String> {
        if self.spec.listen_only {
            return Err(LISTEN_ONLY.into());
        }
        let frame = match request {
            CanRequest::Send {
                id,
                extended,
                fd,
                data,
            } => if fd {
                CanFrame::fd(id, extended, true, &data)
            } else {
                CanFrame::with_ext(id, extended, &data)
            }
            .map_err(|error| error.to_string())?,
            CanRequest::SendMessage { message, signals } => {
                let dbc = self
                    .dbc
                    .as_ref()
                    .ok_or("This connection has no DBC to encode a message with")?;
                let index = dbc
                    .messages
                    .iter()
                    .position(|candidate| candidate.name == message)
                    .ok_or_else(|| format!("The DBC has no message {message}"))?;
                let msg = &dbc.messages[index];
                let values: HashMap<String, f64> = signals.into_iter().collect();
                let base = self.message_data.get(&index).map(Vec::as_slice);
                let data =
                    mt_can::dbc::encode_message(msg, &values, base).map_err(|e| e.to_string())?;
                message_frame(msg, &data)?
            }
        };
        send(sender, frame).await
    }
}

/// The DBC message a frame carries: its index and name, and each signal
/// present with its value and value-table label.
type Decoded = (usize, String, Vec<(usize, f64, Option<String>)>);

fn decode(dbc: &Dbc, frame: &CanFrame) -> Option<Decoded> {
    let (message, values) = dbc.decode(frame)?;
    let index = dbc
        .messages
        .iter()
        .position(|candidate| std::ptr::eq(candidate, message))?;
    let values = values
        .into_iter()
        .filter_map(|value| {
            let signal = message
                .signals
                .iter()
                .position(|signal| signal.name == value.name)?;
            Some((signal, value.value, value.label))
        })
        .collect();
    Some((index, message.name.clone(), values))
}

/// A DBC message's frame with `data`: CAN FD when the DBC says so.
fn message_frame(msg: &mt_can::Message, data: &[u8]) -> Result<CanFrame, String> {
    if msg.fd {
        CanFrame::fd(msg.id, msg.extended, msg.brs, data)
    } else {
        CanFrame::with_ext(msg.id, msg.extended, data)
    }
    .map_err(|error| error.to_string())
}

/// Send `frame`, describing it on success.
async fn send(sender: &CanSender, frame: CanFrame) -> Result<String, String> {
    let text = format!(
        "{} [{}] {}",
        id_label(&frame),
        frame.dlc(),
        mt_can::frame::hex_bytes(&frame.data)
    );
    match tokio::time::timeout(SEND_WAIT, sender.send(frame)).await {
        Ok(Ok(())) => Ok(text),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(format!(
            "The adapter did not take the frame within {} s: is anything else on the bus to acknowledge it?",
            SEND_WAIT.as_secs()
        )),
    }
}

/// Frames per second of an identifier: from its average period, falling
/// off once a frame is overdue.
fn rate(seen: &Seen, now_us: u64) -> f64 {
    if seen.period_us <= 0.0 {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss)]
    let since = now_us.saturating_sub(seen.at_us) as f64;
    let period = if since > 2.0 * seen.period_us && since > 500_000.0 {
        since
    } else {
        seen.period_us
    };
    (1_000_000.0 / period * 10.0).round() / 10.0
}

fn good(value: f64) -> Reading {
    Reading {
        value,
        raw: [0; 4],
        raw_len: 0,
        quality: Quality::Good,
    }
}

fn plural(count: u64) -> &'static str {
    if count == 1 { "" } else { "s" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_follows_the_period_and_falls_when_frames_stop() {
        let seen = Seen {
            frame: CanFrame::new(0x100, &[]).expect("valid"),
            at_us: 10_000_000,
            count: 20,
            period_us: 100_000.0,
        };
        assert!((rate(&seen, 10_050_000) - 10.0).abs() < 1e-9);
        // Two seconds late: one frame in two seconds.
        assert!((rate(&seen, 12_000_000) - 0.5).abs() < 1e-9);
        let once = Seen {
            period_us: 0.0,
            count: 1,
            ..seen
        };
        assert!(rate(&once, 10_000_000).abs() < f64::EPSILON);
    }
}
