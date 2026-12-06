//! A Modbus RTU slave for a real serial line: an RS-485 bus with a PLC or HMI master on it.
//!
//! `tokio-modbus`'s RTU server finds frames by length alone and answers at once. On a shared
//! bus that is not enough: other slaves' replies pass by, a USB adapter may echo what it sends,
//! and the master expects the line to stay silent for 3.5 character times between frames
//! (Modbus over Serial Line v1.02 §2.5.1.1). This slave:
//!
//! * frames by the function code's length *and* the CRC, so a frame split across USB packets
//!   (an FTDI chip delivers 62 bytes at a time) is still one frame;
//! * treats a silence of t3.5 as a frame boundary: bytes before it that never formed a frame are
//!   dropped as soon as a valid frame follows, so line noise costs one poll at most;
//! * knows replies as well as requests, so another slave's reply is recognised and skipped rather
//!   than misread as a request;
//! * answers only its own unit, applies broadcast (unit 0) writes without answering, and stays
//!   silent for every other unit;
//! * transmits its reply no sooner than t3.5 after the last byte it heard, and ignores the echo of
//!   its own reply.

use std::borrow::Cow;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_modbus::prelude::{ExceptionCode, Request, Response};

use crate::server::SlaveService;

/// Highest unit ID on a serial line (248..=255 are reserved).
const MAX_UNIT: u8 = 247;
/// Shortest RTU frame: unit, function, CRC.
const MIN_FRAME: usize = 4;
/// Longest RTU frame (§2.5.1.1: 256 bytes).
const MAX_FRAME: usize = 256;
/// Bytes that never became a frame are dropped after this long without a new byte.
const STALE: Duration = Duration::from_millis(500);
/// How long after its reply went out an identical frame counts as the adapter's echo.
const ECHO_WINDOW: Duration = Duration::from_millis(100);

/// The Modbus CRC-16 (polynomial 0xA001 reflected, initial 0xFFFF). On the wire it goes low
/// byte first.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &byte in data {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
    }
    crc
}

/// Whether `frame` ends with the CRC of what precedes it.
fn crc_ok(frame: &[u8]) -> bool {
    frame.len() >= MIN_FRAME && {
        let (body, crc) = frame.split_at(frame.len() - 2);
        crc16(body).to_le_bytes() == [crc[0], crc[1]]
    }
}

/// `body` followed by its CRC.
pub fn with_crc(body: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(body.len() + 2);
    frame.extend_from_slice(body);
    frame.extend_from_slice(&crc16(body).to_le_bytes());
    frame
}

/// The character times of a serial line (§2.5.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtuTiming {
    /// One character: start bit, data bits, parity bit, stop bits.
    pub char_time: Duration,
    /// Longest gap allowed inside a frame: 1.5 characters, fixed at 750 µs above 19200 baud.
    pub t15: Duration,
    /// Silence between two frames: 3.5 characters, fixed at 1.75 ms above 19200 baud.
    pub t35: Duration,
}

impl RtuTiming {
    pub fn new(baud_rate: u32, data_bits: u8, parity: bool, stop_bits: u8) -> Self {
        let bits = 1 + u64::from(data_bits) + u64::from(parity) + u64::from(stop_bits);
        let baud = u64::from(baud_rate.max(1));
        // µs for `halves` half characters, rounded up.
        let micros = |halves: u64| Duration::from_micros((halves * bits * 1_000_000).div_ceil(2 * baud));
        let fast = baud_rate > 19_200;
        Self {
            char_time: micros(2),
            t15: if fast { Duration::from_micros(750) } else { micros(3) },
            t35: if fast { Duration::from_micros(1_750) } else { micros(7) },
        }
    }

    /// How long `bytes` characters take on the wire.
    pub fn transmit(&self, bytes: usize) -> Duration {
        self.char_time * u32::try_from(bytes).unwrap_or(u32::MAX)
    }
}

/// What a frame on the line was, from this slave's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RtuFrameKind {
    /// A request to this slave.
    Request,
    /// A request to unit 0: writes are applied, nobody answers.
    Broadcast,
    /// This slave's reply.
    Reply,
    /// A request to another unit, or another slave's reply: not for us.
    OtherUnit,
    /// Bytes that formed no frame with a valid CRC (noise, a wrong baud rate or parity).
    Bad,
}

/// One frame heard on or sent to the line, for a traffic view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RtuFrameLog {
    /// ms since the Unix epoch.
    pub timestamp: u64,
    pub kind: RtuFrameKind,
    pub unit: u8,
    pub function_code: u8,
    /// The whole frame with its CRC (the bytes dropped, for [`RtuFrameKind::Bad`]).
    pub bytes: Vec<u8>,
    /// What it says: `Read holding registers 0 ×10`, `20 bytes`, `Exception 02 …`.
    pub summary: String,
}

// ---- framing ----------------------------------------------------------------------------------

/// Length of a frame as far as its first bytes tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Len {
    /// The whole frame is this long, CRC included.
    Known(usize),
    /// More bytes are needed to tell.
    More,
    /// This function code's length is not known.
    Unknown,
}

/// The length of `b` read as a request (the master's side of §6 of the application protocol).
fn request_len(b: &[u8]) -> Len {
    let Some(&function) = b.get(1) else { return Len::More };
    let counted = |at: usize, fixed: usize| b.get(at).map_or(Len::More, |&n| Len::Known(fixed + usize::from(n)));
    match function {
        1..=6 | 8 => Len::Known(8),
        7 | 11 | 12 | 17 => Len::Known(4),
        15 | 16 => counted(6, 9),
        20 | 21 => counted(2, 5),
        22 => Len::Known(10),
        23 => counted(10, 13),
        24 => Len::Known(6),
        43 => Len::Known(7),
        _ => Len::Unknown,
    }
}

/// The length of `b` read as a reply.
fn reply_len(b: &[u8]) -> Len {
    let Some(&function) = b.get(1) else { return Len::More };
    let counted = |at: usize, fixed: usize| b.get(at).map_or(Len::More, |&n| Len::Known(fixed + usize::from(n)));
    if function & 0x80 != 0 {
        return Len::Known(5);
    }
    match function {
        1..=4 | 12 | 17 | 20 | 21 | 23 => counted(2, 5),
        5 | 6 | 8 | 11 | 15 | 16 => Len::Known(8),
        7 => Len::Known(5),
        22 => Len::Known(10),
        24 => b.get(2..4).map_or(Len::More, |n| Len::Known(6 + usize::from(u16::from_be_bytes([n[0], n[1]])))),
        _ => Len::Unknown,
    }
}

/// What the bytes at one offset are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scan {
    /// A frame this long with a valid CRC; `reply`: only its reply reading checks out.
    Frame { len: usize, reply: bool },
    /// Could still become a frame.
    Pending,
    /// Not the start of a frame.
    Invalid,
}

fn scan(b: &[u8], silent: bool) -> Scan {
    match b.first() {
        None => return Scan::Pending,
        Some(&unit) if unit > MAX_UNIT => return Scan::Invalid,
        Some(_) => {}
    }
    let mut lens = [(request_len(b), false), (reply_len(b), true)];
    lens.sort_by_key(|(len, _)| match len {
        Len::Known(n) => *n,
        _ => usize::MAX,
    });
    let mut pending = false;
    let mut unknown = true;
    for (len, reply) in lens {
        match len {
            Len::Known(n) if n > MAX_FRAME => unknown = false,
            Len::Known(n) if n <= b.len() => {
                unknown = false;
                if crc_ok(&b[..n]) {
                    return Scan::Frame { len: n, reply };
                }
            }
            Len::Known(_) | Len::More => {
                unknown = false;
                pending = true;
            }
            Len::Unknown => {}
        }
    }
    if pending {
        Scan::Pending
    } else if unknown {
        // A function this slave can't size: the silence after it ends it.
        if !silent {
            Scan::Pending
        } else if crc_ok(b) {
            Scan::Frame { len: b.len(), reply: false }
        } else {
            Scan::Invalid
        }
    } else {
        Scan::Invalid
    }
}

/// What [`Framer::next`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    /// A frame with a valid CRC; `reply`: it only reads as a reply.
    Frame { bytes: Vec<u8>, reply: bool },
    /// Bytes that are not part of any frame.
    Garbage(Vec<u8>),
}

/// Splits the bytes heard on the line into frames. It knows nothing of time: the caller says
/// which bytes came after a silence of t3.5 and when the line has gone silent.
#[derive(Debug, Default)]
pub(crate) struct Framer {
    buf: Vec<u8>,
    /// Offsets into `buf` where a silence of t3.5 came before the byte.
    boundaries: Vec<usize>,
    /// Bytes skipped while looking for a frame start, reported with the next frame (or silence).
    skipped: Vec<u8>,
    /// The line went silent after the last byte.
    silent: bool,
}

impl Framer {
    /// Bytes from the line; `after_silence`: a silence of t3.5 came before them.
    pub(crate) fn push(&mut self, bytes: &[u8], after_silence: bool) {
        if bytes.is_empty() {
            return;
        }
        if after_silence && !self.buf.is_empty() {
            self.boundaries.push(self.buf.len());
        }
        self.buf.extend_from_slice(bytes);
        self.silent = false;
    }

    /// The line has been silent for t3.5 since the last byte.
    pub(crate) fn silence(&mut self) {
        self.silent = true;
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.buf.is_empty() && self.skipped.is_empty()
    }

    /// Everything not yet framed, as garbage (nothing came for a long time).
    pub(crate) fn clear(&mut self) -> Option<Found> {
        let mut bytes = std::mem::take(&mut self.skipped);
        bytes.append(&mut self.buf);
        self.boundaries.clear();
        (!bytes.is_empty()).then_some(Found::Garbage(bytes))
    }

    fn drop_front(&mut self, n: usize) {
        self.buf.drain(..n);
        self.boundaries.retain_mut(|at| {
            *at = at.saturating_sub(n);
            *at > 0
        });
    }

    /// The next frame or run of garbage, if one is complete.
    pub(crate) fn next(&mut self) -> Option<Found> {
        loop {
            if self.buf.is_empty() {
                // Skipped bytes are reported once the line falls silent.
                return if self.silent && !self.skipped.is_empty() {
                    Some(Found::Garbage(std::mem::take(&mut self.skipped)))
                } else {
                    None
                };
            }
            let last = self.silent && self.boundaries.is_empty();
            match scan(&self.buf, last) {
                Scan::Frame { len, reply } => {
                    if !self.skipped.is_empty() {
                        return Some(Found::Garbage(std::mem::take(&mut self.skipped)));
                    }
                    let bytes = self.buf[..len].to_vec();
                    self.drop_front(len);
                    return Some(Found::Frame { bytes, reply });
                }
                Scan::Invalid => {
                    // Resynchronise: at the next silence if there is one, else one byte on.
                    let to = self.boundaries.first().copied().unwrap_or(1);
                    self.skipped.extend_from_slice(&self.buf[..to]);
                    self.drop_front(to);
                }
                Scan::Pending => {
                    // A frame that started after a silence wins over a stalled start before it.
                    let resync = self.boundaries.iter().copied().enumerate().find_map(|(index, at)| {
                        let last = self.silent && index + 1 == self.boundaries.len();
                        matches!(scan(&self.buf[at..], last), Scan::Frame { .. }).then_some(at)
                    });
                    if let Some(at) = resync {
                        self.skipped.extend_from_slice(&self.buf[..at]);
                        self.drop_front(at);
                        continue;
                    }
                    if self.buf.len() > 2 * MAX_FRAME {
                        let to = self.boundaries.first().copied().unwrap_or(1);
                        self.skipped.extend_from_slice(&self.buf[..to]);
                        self.drop_front(to);
                        continue;
                    }
                    return None;
                }
            }
        }
    }
}

// ---- PDUs -------------------------------------------------------------------------------------

fn word(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |w| u16::from_be_bytes([w[0], w[1]]))
}

/// A request PDU (function code first) as the slave service takes it.
fn decode_request(pdu: &[u8]) -> Result<Request<'static>, ExceptionCode> {
    let function = pdu.first().copied().unwrap_or(0);
    match function {
        3 if pdu.len() == 5 => Ok(Request::ReadHoldingRegisters(word(pdu, 1), word(pdu, 3))),
        6 if pdu.len() == 5 => Ok(Request::WriteSingleRegister(word(pdu, 1), word(pdu, 3))),
        16 => {
            let quantity = usize::from(word(pdu, 3));
            let count = pdu.get(5).copied().map_or(0, usize::from);
            if pdu.len() < 6 || count != 2 * quantity || pdu.len() != 6 + count {
                return Err(ExceptionCode::IllegalDataValue);
            }
            let words = pdu[6..].as_chunks::<2>().0.iter().map(|w| u16::from_be_bytes(*w)).collect();
            Ok(Request::WriteMultipleRegisters(word(pdu, 1), Cow::Owned(words)))
        }
        3 | 6 => Err(ExceptionCode::IllegalDataValue),
        _ => Ok(Request::Custom(function, Cow::Owned(pdu.get(1..).unwrap_or_default().to_vec()))),
    }
}

/// The reply PDU for `response`.
fn encode_reply(response: &Response) -> Option<Vec<u8>> {
    let mut pdu = Vec::new();
    match response {
        Response::ReadHoldingRegisters(words) => {
            pdu.push(3);
            pdu.push(u8::try_from(words.len() * 2).ok()?);
            words.iter().for_each(|w| pdu.extend_from_slice(&w.to_be_bytes()));
        }
        Response::WriteSingleRegister(address, value) => {
            pdu.push(6);
            pdu.extend_from_slice(&address.to_be_bytes());
            pdu.extend_from_slice(&value.to_be_bytes());
        }
        Response::WriteMultipleRegisters(address, quantity) => {
            pdu.push(16);
            pdu.extend_from_slice(&address.to_be_bytes());
            pdu.extend_from_slice(&quantity.to_be_bytes());
        }
        _ => return None,
    }
    Some(pdu)
}

pub(crate) fn exception_text(code: u8) -> &'static str {
    match code {
        1 => "illegal function",
        2 => "illegal data address",
        3 => "illegal data value",
        4 => "server device failure",
        5 => "acknowledge",
        6 => "server device busy",
        8 => "memory parity error",
        10 => "gateway path unavailable",
        11 => "gateway target device failed to respond",
        _ => "exception",
    }
}

/// What a request PDU asks, in a few words.
fn describe_request(pdu: &[u8]) -> String {
    let function = pdu.first().copied().unwrap_or(0);
    let (address, quantity) = (word(pdu, 1), word(pdu, 3));
    match function {
        1 => format!("Read coils {address} ×{quantity}"),
        2 => format!("Read discrete inputs {address} ×{quantity}"),
        3 => format!("Read holding registers {address} ×{quantity}"),
        4 => format!("Read input registers {address} ×{quantity}"),
        5 => format!("Write coil {address} = {}", if quantity == 0xFF00 { "on" } else { "off" }),
        6 => format!("Write register {address} = {quantity}"),
        8 => format!("Diagnostics {address}"),
        15 => format!("Write coils {address} ×{quantity}"),
        16 => format!("Write registers {address} ×{quantity}"),
        17 => "Report server ID".into(),
        23 => format!("Read/write registers {address} ×{quantity}"),
        43 => "Read device identification".into(),
        _ => format!("Function {function}"),
    }
}

/// What a reply PDU says, in a few words.
fn describe_reply(pdu: &[u8]) -> String {
    let function = pdu.first().copied().unwrap_or(0);
    if function & 0x80 != 0 {
        let code = pdu.get(1).copied().unwrap_or(0);
        return format!("Exception {code:02X} {} (function {})", exception_text(code), function & 0x7F);
    }
    match function {
        1..=4 | 23 => {
            let count = pdu.get(1).copied().unwrap_or(0);
            if function >= 3 {
                format!("{} registers", count / 2)
            } else {
                format!("{count} bytes of bits")
            }
        }
        5 | 6 | 15 | 16 => format!("Written at {}", word(pdu, 1)),
        _ => format!("Function {function} reply"),
    }
}

// ---- the slave --------------------------------------------------------------------------------

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Serves `service` on `stream` until `shutdown` turns true or the stream fails.
pub(crate) async fn serve<S>(
    mut stream: S,
    timing: RtuTiming,
    service: SlaveService,
    frames: mpsc::UnboundedSender<RtuFrameLog>,
    mut shutdown: watch::Receiver<bool>,
) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let unit = service.unit_id();
    let log = |kind, bytes: Vec<u8>, summary: String| {
        let (unit, function_code) = (bytes.first().copied().unwrap_or(0), bytes.get(1).copied().unwrap_or(0));
        let _ = frames.send(RtuFrameLog { timestamp: now_ms(), kind, unit, function_code, bytes, summary });
    };
    let mut framer = Framer::default();
    let mut chunk = [0u8; 512];
    // When the last byte was heard; `None` before the first.
    let mut heard: Option<Instant> = None;
    let mut echo: Option<(Vec<u8>, Instant)> = None;
    loop {
        let quiet_at = heard.filter(|_| !framer.is_empty()).map(|at| at + timing.t35);
        let stale_at = heard.filter(|_| !framer.is_empty()).map(|at| at + STALE);
        tokio::select! {
            biased;
            changed = shutdown.wait_for(|stop| *stop) => {
                let _ = changed;
                return Ok(());
            }
            read = stream.read(&mut chunk) => {
                let n = read?;
                if n == 0 {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                let now = Instant::now();
                framer.push(&chunk[..n], heard.is_none_or(|at| now.duration_since(at) >= timing.t35));
                heard = Some(now);
            }
            () = tokio::time::sleep_until(quiet_at.unwrap_or_else(Instant::now)), if quiet_at.is_some() && !framer.silent => {
                framer.silence();
            }
            () = tokio::time::sleep_until(stale_at.unwrap_or_else(Instant::now)), if stale_at.is_some() => {
                if let Some(Found::Garbage(bytes)) = framer.clear() {
                    let summary = format!("{} bytes that are no frame (noise, or another baud rate or parity?)", bytes.len());
                    log(RtuFrameKind::Bad, bytes, summary);
                }
                heard = None;
                continue;
            }
        }
        while let Some(found) = framer.next() {
            let (bytes, reply) = match found {
                Found::Garbage(bytes) => {
                    let summary =
                        format!("{} bytes that are no frame (noise, or another baud rate or parity?)", bytes.len());
                    log(RtuFrameKind::Bad, bytes, summary);
                    continue;
                }
                Found::Frame { bytes, reply } => (bytes, reply),
            };
            if echo.as_ref().is_some_and(|(sent, until)| *sent == bytes && Instant::now() <= *until) {
                // The adapter heard itself.
                echo = None;
                continue;
            }
            let to = bytes[0];
            let pdu = &bytes[1..bytes.len() - 2];
            if reply || (to != unit && to != 0) {
                let summary = if reply {
                    format!("Unit {to} replied: {}", describe_reply(pdu))
                } else {
                    format!("Unit {to}: {}", describe_request(pdu))
                };
                log(RtuFrameKind::OtherUnit, bytes, summary);
                continue;
            }
            let summary = describe_request(pdu);
            let request = decode_request(pdu);
            if to == 0 {
                log(RtuFrameKind::Broadcast, bytes, summary);
                if let Ok(request) = request {
                    let _ = service.dispatch(0, &request);
                }
                continue;
            }
            let function = pdu[0];
            log(RtuFrameKind::Request, bytes, summary);
            let reply_pdu = match request.and_then(|request| service.dispatch(unit, &request)) {
                Ok(Some(response)) => {
                    encode_reply(&response).unwrap_or_else(|| vec![function | 0x80, ExceptionCode::ServerDeviceFailure.into()])
                }
                Ok(None) => continue,
                Err(code) => vec![function | 0x80, code.into()],
            };
            let mut body = vec![unit];
            body.extend_from_slice(&reply_pdu);
            let frame = with_crc(&body);
            // The line must stay silent for t3.5 after the request before the reply starts.
            if let Some(at) = heard {
                tokio::time::sleep_until(at + timing.t35).await;
            }
            stream.write_all(&frame).await?;
            stream.flush().await?;
            echo = Some((frame.clone(), Instant::now() + timing.transmit(frame.len()) + ECHO_WINDOW));
            log(RtuFrameKind::Reply, frame, describe_reply(&reply_pdu));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::server::{SlaveState, Transport};

    #[test]
    fn crc_matches_the_specification_examples() {
        // Read holding registers 0..10 from unit 1: the frame every Modbus tutorial shows.
        assert_eq!(with_crc(&[0x01, 0x03, 0x00, 0x00, 0x00, 0x0A]), [0x01, 0x03, 0x00, 0x00, 0x00, 0x0A, 0xC5, 0xCD]);
        // Modbus over Serial Line v1.02 §6.2.2's example: 0x02 0x07 has CRC 0x1241, sent 0x41 0x12.
        assert_eq!(crc16(&[0x02, 0x07]), 0x1241);
        assert!(crc_ok(&[0x02, 0x07, 0x41, 0x12]));
        assert!(!crc_ok(&[0x02, 0x07, 0x12, 0x41]));
        assert!(!crc_ok(&[0x02, 0x07, 0x41]));
    }

    #[test]
    fn character_times_follow_the_line_settings() {
        // 9600 8N1: 10 bits a character, 1.042 ms; t3.5 = 3.646 ms, t1.5 = 1.563 ms.
        let t = RtuTiming::new(9600, 8, false, 1);
        assert_eq!(t.char_time, Duration::from_micros(1042));
        assert_eq!(t.t35, Duration::from_micros(3646));
        assert_eq!(t.t15, Duration::from_micros(1563));
        // 9600 8E1 (the specification's default): 11 bits a character.
        assert_eq!(RtuTiming::new(9600, 8, true, 1).t35, Duration::from_micros(4011));
        // 8N2 is 11 bits too.
        assert_eq!(RtuTiming::new(9600, 8, false, 2).t35, Duration::from_micros(4011));
        assert_eq!(RtuTiming::new(19_200, 8, true, 1).t35, Duration::from_micros(2006));
        // Above 19200 the specification fixes the timers.
        let fast = RtuTiming::new(115_200, 8, false, 1);
        assert_eq!((fast.t15, fast.t35), (Duration::from_micros(750), Duration::from_micros(1750)));
        assert_eq!(RtuTiming::new(1200, 8, true, 1).t35, Duration::from_micros(32_084));
        assert_eq!(t.transmit(8), Duration::from_micros(8336));
    }

    fn read_request(unit: u8, address: u16, quantity: u16) -> Vec<u8> {
        let mut body = vec![unit, 3];
        body.extend_from_slice(&address.to_be_bytes());
        body.extend_from_slice(&quantity.to_be_bytes());
        with_crc(&body)
    }

    fn read_reply(unit: u8, words: &[u16]) -> Vec<u8> {
        let mut body = vec![unit, 3, (words.len() * 2) as u8];
        words.iter().for_each(|w| body.extend_from_slice(&w.to_be_bytes()));
        with_crc(&body)
    }

    fn frame(bytes: Vec<u8>) -> Option<Found> {
        Some(Found::Frame { bytes, reply: false })
    }

    #[test]
    fn frames_split_across_reads_and_packed_into_one() {
        let mut framer = Framer::default();
        let a = read_request(1, 0, 10);
        framer.push(&a[..3], true);
        assert_eq!(framer.next(), None);
        // A USB adapter's packet boundary is not a frame boundary, even after a long gap.
        framer.push(&a[3..], true);
        assert_eq!(framer.next(), frame(a.clone()));
        assert_eq!(framer.next(), None);

        let b = read_request(2, 100, 4);
        let mut both = a.clone();
        both.extend_from_slice(&b);
        framer.push(&both, true);
        assert_eq!(framer.next(), frame(a));
        assert_eq!(framer.next(), frame(b));
        assert!(framer.is_empty());
    }

    #[test]
    fn another_slaves_reply_is_recognised_as_a_reply() {
        let mut framer = Framer::default();
        let request = read_request(7, 0, 3);
        let reply = read_reply(7, &[1, 2, 3]);
        // The other slave answers t3.5 after the request; the host may read both at once.
        let mut line = request.clone();
        line.extend_from_slice(&reply);
        framer.push(&line, true);
        assert_eq!(framer.next(), frame(request));
        assert_eq!(framer.next(), Some(Found::Frame { bytes: reply, reply: true }));
    }

    #[test]
    fn noise_before_a_frame_is_dropped_at_the_silence() {
        let mut framer = Framer::default();
        // Noise that looks like the start of a long write (0x10 with a byte count of 0x40).
        framer.push(&[0x01, 0x10, 0x00, 0x00, 0x00, 0x20, 0x40, 0x99], true);
        assert_eq!(framer.next(), None);
        framer.silence();
        assert_eq!(framer.next(), None, "it could still be a frame split by a USB adapter");
        let request = read_request(1, 0, 2);
        framer.push(&request, true);
        assert_eq!(framer.next(), Some(Found::Garbage(vec![0x01, 0x10, 0x00, 0x00, 0x00, 0x20, 0x40, 0x99])));
        assert_eq!(framer.next(), frame(request));
    }

    #[test]
    fn a_bad_crc_is_skipped_and_reported() {
        let mut framer = Framer::default();
        let mut broken = read_request(1, 0, 2);
        broken[7] ^= 0xFF;
        framer.push(&broken, true);
        // Without a silence the bytes might yet be the start of a reply.
        while framer.next().is_some() {}
        framer.silence();
        let mut garbage = Vec::new();
        while let Some(found) = framer.next() {
            match found {
                Found::Garbage(bytes) => garbage.extend(bytes),
                Found::Frame { .. } => panic!("a frame with a bad CRC"),
            }
        }
        if let Some(Found::Garbage(bytes)) = framer.clear() {
            garbage.extend(bytes);
        }
        assert_eq!(garbage, broken);
    }

    #[test]
    fn an_unknown_function_ends_at_the_silence() {
        let mut framer = Framer::default();
        let odd = with_crc(&[1, 0x41, 9, 9, 9]);
        framer.push(&odd, true);
        assert_eq!(framer.next(), None);
        framer.silence();
        assert_eq!(framer.next(), frame(odd));
    }

    #[test]
    fn reserved_units_are_never_a_frame_start() {
        let mut framer = Framer::default();
        let request = read_request(1, 0, 1);
        let mut line = vec![0xFF];
        line.extend_from_slice(&request);
        framer.push(&line, true);
        assert_eq!(framer.next(), Some(Found::Garbage(vec![0xFF])));
        assert_eq!(framer.next(), frame(request));
    }

    fn service(unit: u8, registers: usize) -> (Arc<Mutex<SlaveState>>, SlaveService, mpsc::UnboundedReceiver<crate::types::SlaveLogEntry>) {
        let state = Arc::new(Mutex::new(SlaveState { registers: (0..registers as u16).collect() }));
        let (log_tx, log_rx) = mpsc::unbounded_channel();
        (state.clone(), SlaveService::new(state, log_tx, unit, Transport::Rtu), log_rx)
    }

    struct Line {
        master: tokio::io::DuplexStream,
        frames: mpsc::UnboundedReceiver<RtuFrameLog>,
        state: Arc<Mutex<SlaveState>>,
        _stop: watch::Sender<bool>,
        _log: mpsc::UnboundedReceiver<crate::types::SlaveLogEntry>,
    }

    fn line(unit: u8, timing: RtuTiming) -> Line {
        let (master, slave) = tokio::io::duplex(1024);
        let (state, service, log) = service(unit, 20);
        let (frames_tx, frames) = mpsc::unbounded_channel();
        let (stop, stop_rx) = watch::channel(false);
        tokio::spawn(serve(slave, timing, service, frames_tx, stop_rx));
        Line { master, frames, state, _stop: stop, _log: log }
    }

    async fn reply_within(master: &mut tokio::io::DuplexStream, len: usize, wait: Duration) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; len];
        tokio::time::timeout(wait, master.read_exact(&mut buf)).await.ok()?.ok()?;
        Some(buf)
    }

    #[tokio::test(start_paused = true)]
    async fn answers_its_unit_after_the_inter_frame_silence() {
        let timing = RtuTiming::new(9600, 8, true, 1);
        let mut line = line(5, timing);
        let request = read_request(5, 2, 3);
        line.master.write_all(&request).await.unwrap();
        let sent = Instant::now();
        let reply = reply_within(&mut line.master, 11, Duration::from_secs(1)).await.expect("a reply");
        assert!(sent.elapsed() >= timing.t35, "replied after {:?}, before t3.5", sent.elapsed());
        assert_eq!(reply, read_reply(5, &[2, 3, 4]));
        let logged: Vec<RtuFrameKind> = std::iter::from_fn(|| line.frames.try_recv().ok()).map(|f| f.kind).collect();
        assert_eq!(logged, [RtuFrameKind::Request, RtuFrameKind::Reply]);
    }

    #[tokio::test(start_paused = true)]
    async fn stays_silent_for_other_units_and_broadcasts() {
        let timing = RtuTiming::new(19_200, 8, false, 1);
        let mut line = line(1, timing);
        line.master.write_all(&read_request(2, 0, 1)).await.unwrap();
        assert_eq!(reply_within(&mut line.master, 1, Duration::from_millis(200)).await, None);
        // A broadcast write is applied, and not answered.
        line.master.write_all(&with_crc(&[0, 6, 0, 4, 0x12, 0x34])).await.unwrap();
        assert_eq!(reply_within(&mut line.master, 1, Duration::from_millis(200)).await, None);
        assert_eq!(line.state.lock().unwrap().registers[4], 0x1234);
        let kinds: Vec<RtuFrameKind> = std::iter::from_fn(|| line.frames.try_recv().ok()).map(|f| f.kind).collect();
        assert_eq!(kinds, [RtuFrameKind::OtherUnit, RtuFrameKind::Broadcast]);
    }

    #[tokio::test(start_paused = true)]
    async fn writes_and_exceptions_go_back_to_the_master() {
        let timing = RtuTiming::new(9600, 8, false, 1);
        let mut line = line(1, timing);
        // Write multiple registers 10..12.
        let write = with_crc(&[1, 16, 0, 10, 0, 2, 4, 0xAB, 0xCD, 0x00, 0x01]);
        line.master.write_all(&write).await.unwrap();
        let reply = reply_within(&mut line.master, 8, Duration::from_secs(1)).await.expect("a reply");
        assert_eq!(reply, with_crc(&[1, 16, 0, 10, 0, 2]));
        assert_eq!(line.state.lock().unwrap().registers[10..12], [0xABCD, 1]);
        // Past the image: illegal data address.
        line.master.write_all(&read_request(1, 19, 5)).await.unwrap();
        let reply = reply_within(&mut line.master, 5, Duration::from_secs(1)).await.expect("an exception");
        assert_eq!(reply, with_crc(&[1, 0x83, 2]));
        // Read coils: this slave serves holding registers only.
        line.master.write_all(&with_crc(&[1, 1, 0, 0, 0, 8])).await.unwrap();
        let reply = reply_within(&mut line.master, 5, Duration::from_secs(1)).await.expect("an exception");
        assert_eq!(reply, with_crc(&[1, 0x81, 1]));
    }

    #[tokio::test(start_paused = true)]
    async fn its_own_echo_is_not_a_request() {
        let timing = RtuTiming::new(9600, 8, false, 1);
        let mut line = line(1, timing);
        // An adapter that hears itself sends a write reply back; for function 6 the reply
        // equals the request, so treating it as one would write twice.
        let write = with_crc(&[1, 6, 0, 3, 0, 7]);
        line.master.write_all(&write).await.unwrap();
        let reply = reply_within(&mut line.master, 8, Duration::from_secs(1)).await.expect("a reply");
        assert_eq!(reply, write);
        line.master.write_all(&reply).await.unwrap();
        assert_eq!(reply_within(&mut line.master, 1, Duration::from_millis(50)).await, None);
        // A real repeat after the echo window is a request again.
        tokio::time::sleep(Duration::from_millis(200)).await;
        line.master.write_all(&write).await.unwrap();
        assert!(reply_within(&mut line.master, 8, Duration::from_secs(1)).await.is_some());
    }
}
