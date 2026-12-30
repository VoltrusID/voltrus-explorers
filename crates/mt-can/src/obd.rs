//! OBD-II over CAN (ISO 15765-4): asking a vehicle for values, trouble codes and its VIN. Read-only: the requests here
//! are services 01, 03, 07, 09 and 0A; nothing clears codes or changes the vehicle.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout_at};

use crate::bus::CanSender;
use crate::error::CanError;
use crate::frame::CanFrame;
use crate::protocols::{nrc_name, obd_dtc};

// ── What the PIDs mean ──

/// One value in the answer to a service 01 request: `raw * scale + offset`, big-endian.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PidValue {
    pub name: &'static str,
    pub unit: &'static str,
    #[serde(skip)]
    at: usize,
    #[serde(skip)]
    len: usize,
    #[serde(skip)]
    scale: f64,
    #[serde(skip)]
    offset: f64,
    #[serde(skip)]
    signed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pid {
    pub pid: u8,
    /// Data bytes of the answer.
    pub bytes: usize,
    pub values: Vec<PidValue>,
}

const PCT: f64 = 100.0 / 255.0;
const TRIM: f64 = 100.0 / 128.0;

/// Service 01 PIDs with a number to show (SAE J1979).
pub fn pids() -> Vec<Pid> {
    let v = |name, unit, at, len, scale, offset| PidValue { name, unit, at, len, scale, offset, signed: false };
    let mut out = Vec::new();
    // PID, data bytes, name, unit, scale, offset.
    for (pid, bytes, name, unit, scale, offset) in [
        (0x04, 1, "Engine load", "%", PCT, 0.0),
        (0x05, 1, "Coolant temperature", "°C", 1.0, -40.0),
        (0x06, 1, "Short term fuel trim, bank 1", "%", TRIM, -100.0),
        (0x07, 1, "Long term fuel trim, bank 1", "%", TRIM, -100.0),
        (0x08, 1, "Short term fuel trim, bank 2", "%", TRIM, -100.0),
        (0x09, 1, "Long term fuel trim, bank 2", "%", TRIM, -100.0),
        (0x0A, 1, "Fuel pressure", "kPa", 3.0, 0.0),
        (0x0B, 1, "Intake manifold pressure", "kPa", 1.0, 0.0),
        (0x0C, 2, "Engine speed", "rpm", 0.25, 0.0),
        (0x0D, 1, "Vehicle speed", "km/h", 1.0, 0.0),
        (0x0E, 1, "Timing advance", "°", 0.5, -64.0),
        (0x0F, 1, "Intake air temperature", "°C", 1.0, -40.0),
        (0x10, 2, "Mass air flow", "g/s", 0.01, 0.0),
        (0x11, 1, "Throttle position", "%", PCT, 0.0),
        (0x1F, 2, "Run time since engine start", "s", 1.0, 0.0),
        (0x21, 2, "Distance with the warning lamp on", "km", 1.0, 0.0),
        (0x22, 2, "Fuel rail pressure, relative", "kPa", 0.079, 0.0),
        (0x23, 2, "Fuel rail gauge pressure", "kPa", 10.0, 0.0),
        (0x2C, 1, "Commanded EGR", "%", PCT, 0.0),
        (0x2D, 1, "EGR error", "%", TRIM, -100.0),
        (0x2E, 1, "Commanded evaporative purge", "%", PCT, 0.0),
        (0x2F, 1, "Fuel level", "%", PCT, 0.0),
        (0x30, 1, "Warm-ups since codes cleared", "", 1.0, 0.0),
        (0x31, 2, "Distance since codes cleared", "km", 1.0, 0.0),
        (0x33, 1, "Barometric pressure", "kPa", 1.0, 0.0),
        (0x3C, 2, "Catalyst temperature, bank 1 sensor 1", "°C", 0.1, -40.0),
        (0x3D, 2, "Catalyst temperature, bank 2 sensor 1", "°C", 0.1, -40.0),
        (0x3E, 2, "Catalyst temperature, bank 1 sensor 2", "°C", 0.1, -40.0),
        (0x3F, 2, "Catalyst temperature, bank 2 sensor 2", "°C", 0.1, -40.0),
        (0x42, 2, "Control module voltage", "V", 0.001, 0.0),
        (0x43, 2, "Absolute load", "%", PCT, 0.0),
        (0x44, 2, "Commanded air-fuel ratio (lambda)", "", 2.0 / 65536.0, 0.0),
        (0x45, 1, "Relative throttle position", "%", PCT, 0.0),
        (0x46, 1, "Ambient air temperature", "°C", 1.0, -40.0),
        (0x47, 1, "Throttle position B", "%", PCT, 0.0),
        (0x48, 1, "Throttle position C", "%", PCT, 0.0),
        (0x49, 1, "Accelerator pedal D", "%", PCT, 0.0),
        (0x4A, 1, "Accelerator pedal E", "%", PCT, 0.0),
        (0x4B, 1, "Accelerator pedal F", "%", PCT, 0.0),
        (0x4C, 1, "Commanded throttle", "%", PCT, 0.0),
        (0x4D, 2, "Time with the warning lamp on", "min", 1.0, 0.0),
        (0x4E, 2, "Time since codes cleared", "min", 1.0, 0.0),
        (0x52, 1, "Ethanol in fuel", "%", PCT, 0.0),
        (0x59, 2, "Fuel rail pressure, absolute", "kPa", 10.0, 0.0),
        (0x5A, 1, "Relative accelerator pedal", "%", PCT, 0.0),
        (0x5B, 1, "Hybrid battery remaining life", "%", PCT, 0.0),
        (0x5C, 1, "Engine oil temperature", "°C", 1.0, -40.0),
        (0x5D, 2, "Fuel injection timing", "°", 1.0 / 128.0, -210.0),
        (0x5E, 2, "Engine fuel rate", "L/h", 0.05, 0.0),
        (0x61, 1, "Torque demanded by the driver", "%", 1.0, -125.0),
        (0x62, 1, "Actual engine torque", "%", 1.0, -125.0),
        (0x63, 2, "Engine reference torque", "Nm", 1.0, 0.0),
        (0xA6, 4, "Odometer", "km", 0.1, 0.0),
    ] {
        out.push(Pid { pid, bytes, values: vec![v(name, unit, 0, bytes, scale, offset)] });
    }
    out.push(Pid { pid: 0x32, bytes: 2, values: vec![PidValue { signed: true, ..v("Evaporative system pressure", "Pa", 0, 2, 0.25, 0.0) }] });
    const O2: [[&str; 2]; 8] = [
        ["Oxygen sensor 1 voltage", "Oxygen sensor 1 lambda"],
        ["Oxygen sensor 2 voltage", "Oxygen sensor 2 lambda"],
        ["Oxygen sensor 3 voltage", "Oxygen sensor 3 lambda"],
        ["Oxygen sensor 4 voltage", "Oxygen sensor 4 lambda"],
        ["Oxygen sensor 5 voltage", "Oxygen sensor 5 lambda"],
        ["Oxygen sensor 6 voltage", "Oxygen sensor 6 lambda"],
        ["Oxygen sensor 7 voltage", "Oxygen sensor 7 lambda"],
        ["Oxygen sensor 8 voltage", "Oxygen sensor 8 lambda"],
    ];
    for (i, [volts, lambda]) in O2.into_iter().enumerate() {
        let i = i as u8;
        out.push(Pid { pid: 0x14 + i, bytes: 2, values: vec![v(volts, "V", 0, 1, 0.005, 0.0)] });
        out.push(Pid { pid: 0x24 + i, bytes: 4, values: vec![v(lambda, "", 0, 2, 2.0 / 65536.0, 0.0), v(volts, "V", 2, 2, 8.0 / 65536.0, 0.0)] });
        out.push(Pid { pid: 0x34 + i, bytes: 4, values: vec![v(lambda, "", 0, 2, 2.0 / 65536.0, 0.0), v("Sensor current", "mA", 2, 2, 1.0 / 256.0, -128.0)] });
    }
    out.sort_by_key(|p| p.pid);
    out
}

impl Pid {
    /// The values in the data bytes of an answer; `None` when it is too short.
    pub fn decode(&self, data: &[u8]) -> Option<Vec<f64>> {
        self.values
            .iter()
            .map(|v| {
                let raw = data.get(v.at..v.at + v.len)?.iter().fold(0u64, |a, b| a << 8 | *b as u64);
                let raw = if v.signed && raw >> (v.len * 8 - 1) & 1 == 1 { raw as f64 - (1u64 << (v.len * 8)) as f64 } else { raw as f64 };
                Some(raw * v.scale + v.offset)
            })
            .collect()
    }
}

/// The PIDs a "supported PIDs" answer (to PID `base`: 00, 20, 40, ...) marks as supported.
pub fn supported(base: u8, data: &[u8]) -> Vec<u8> {
    (0..32u8)
        .filter(|i| data.get(*i as usize / 8).is_some_and(|b| b & (0x80 >> (i % 8)) != 0))
        .filter_map(|i| base.checked_add(i + 1))
        .collect()
}

// ── Asking ──

/// How the control units are addressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Addressing {
    /// 11-bit: 7DF, 7E0-7E7, answers on 7E8-7EF. Most cars.
    Std,
    /// 29-bit: 18DB33F1, 18DAxxF1, answers on 18DAF1xx.
    Ext,
}

impl Addressing {
    fn all(self) -> u32 {
        match self {
            Addressing::Std => 0x7DF,
            Addressing::Ext => 0x18DB_33F1,
        }
    }

    /// The identifier a unit listens on, from its number (0-7, or its 29-bit address).
    fn to(self, ecu: u8) -> u32 {
        match self {
            Addressing::Std => 0x7E0 + ecu as u32,
            Addressing::Ext => 0x18DA_00F1 | (ecu as u32) << 8,
        }
    }

    fn from(self, f: &CanFrame) -> Option<u8> {
        match self {
            Addressing::Std if !f.extended && (0x7E8..=0x7EF).contains(&f.id) => Some((f.id - 0x7E8) as u8),
            Addressing::Ext if f.extended && f.id & 0xFFFF_FF00 == 0x18DA_F100 => Some(f.id as u8),
            _ => None,
        }
    }
}

/// The answer of one unit: the payload, or the code it refused with.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub ecu: u8,
    pub data: Result<Vec<u8>, u8>,
}

/// Time a unit has to start answering. ISO 15765-4 says 50 ms; adapters and gateways add to that.
const P2: Duration = Duration::from_millis(200);
/// After "response pending" (P2* is 5 s).
const P2_STAR: Duration = Duration::from_millis(5000);
/// Time between two frames of a long answer, and for a unit to let a long request go on.
const N_CR: Duration = Duration::from_millis(1000);
/// The longest message ISO-TP carries with its short header.
const MAX_MESSAGE: usize = 4095;
/// "Wait" answers to a long request before it is given up.
const MAX_WAITS: u32 = 10;

/// Which received frames a request is interested in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Obd(Addressing),
    /// One identifier, and whether it is 29-bit.
    Id(u32, bool),
    Any,
}

impl Wanted {
    fn takes(self, f: &CanFrame) -> bool {
        !f.rtr
            && match self {
                Wanted::Obd(how) => how.from(f).is_some(),
                Wanted::Id(id, extended) => f.id == id && f.extended == extended,
                Wanted::Any => true,
            }
    }
}

/// Hands the frames a bus receives to a [`Client`], while it waits for some.
pub struct Tap {
    wanted: Arc<StdMutex<Option<Wanted>>>,
    tx: mpsc::Sender<CanFrame>,
}

impl Tap {
    pub fn offer(&self, f: &CanFrame) {
        let wanted = *self.wanted.lock().unwrap_or_else(|p| p.into_inner());
        if wanted.is_some_and(|w| w.takes(f)) {
            let _ = self.tx.try_send(f.clone());
        }
    }
}

/// Where a request goes and where its answer comes from: a pair of identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub tx: u32,
    pub rx: u32,
    pub ext: bool,
}

/// Sends requests on an open bus and collects the answers, over ISO-TP (ISO 15765-2) with 11-bit or 29-bit identifiers.
pub struct Client {
    tx: CanSender,
    frames: mpsc::Receiver<CanFrame>,
    wanted: Arc<StdMutex<Option<Wanted>>>,
    /// How long a unit has to start answering.
    pub(crate) patience: Duration,
}

/// Stops the tap when a request ends, also when it is aborted half-way.
struct Listening(Arc<StdMutex<Option<Wanted>>>);

impl Drop for Listening {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

struct Partial {
    total: usize,
    data: Vec<u8>,
    next: u8,
}

fn padded(id: u32, extended: bool, mut d: Vec<u8>) -> Result<CanFrame, CanError> {
    d.resize(8, 0);
    CanFrame::with_ext(id, extended, &d)
}

impl Client {
    /// A client, and the tap to feed it every received frame through.
    pub fn new(tx: CanSender) -> (Client, Tap) {
        let (send, frames) = mpsc::channel(4096);
        let wanted = Arc::new(StdMutex::new(None));
        (Client { tx, frames, wanted: wanted.clone(), patience: P2 }, Tap { wanted, tx: send })
    }

    fn listen(&mut self, w: Wanted) -> Listening {
        *self.wanted.lock().unwrap_or_else(|p| p.into_inner()) = Some(w);
        // Leftovers of an earlier request that timed out.
        while self.frames.try_recv().is_ok() {}
        Listening(self.wanted.clone())
    }

    /// Asks one OBD-II unit, or all of them with `None` (then waits the whole time, since any number may answer).
    pub async fn ask(&mut self, how: Addressing, ecu: Option<u8>, request: &[u8]) -> Result<Vec<Answer>, CanError> {
        if request.is_empty() || request.len() > 7 {
            return Err(CanError::Frame("an OBD-II request has 1 to 7 bytes".into()));
        }
        let _on = self.listen(Wanted::Obd(how));
        let ext = how == Addressing::Ext;
        self.tx.send(padded(ecu.map_or(how.all(), |e| how.to(e)), ext, [&[request.len() as u8][..], request].concat())?).await?;
        let all = self.answers(request, ecu.is_some(), |f| how.from(f).filter(|e| ecu.is_none_or(|x| x == *e)).map(|e| (e, how.to(e)))).await?;
        Ok(all.into_iter().map(|(ecu, data)| Answer { ecu, data }).collect())
    }

    /// Asks the unit at `route`; `None` when it does not answer. The request can be up to 4095 bytes long.
    pub async fn request(&mut self, route: Route, request: &[u8]) -> Result<Option<Result<Vec<u8>, u8>>, CanError> {
        if request.is_empty() || request.len() > MAX_MESSAGE {
            return Err(CanError::Frame(format!("a request has 1 to {MAX_MESSAGE} bytes")));
        }
        let _on = self.listen(Wanted::Id(route.rx, route.ext));
        if request.len() <= 7 {
            self.tx.send(padded(route.tx, route.ext, [&[request.len() as u8][..], request].concat())?).await?;
        } else if !self.send_long(route, request).await? {
            return Ok(None);
        }
        Ok(self.answers(request, true, |_| Some((0, route.tx))).await?.pop().map(|a| a.1))
    }

    /// Sends a short request that gets no answer.
    pub async fn tell(&mut self, route: Route, request: &[u8]) -> Result<(), CanError> {
        self.tx.send(padded(route.tx, route.ext, [&[request.len() as u8][..], request].concat())?).await
    }

    /// Sends a request that takes several frames, at the pace the unit asks for; false when it does not react.
    async fn send_long(&mut self, r: Route, request: &[u8]) -> Result<bool, CanError> {
        let n = request.len();
        self.tx.send(padded(r.tx, r.ext, [&[0x10 | (n >> 8) as u8, n as u8][..], &request[..6]].concat())?).await?;
        let mut rest = request[6..].chunks(7).zip((1..=15u8).chain(std::iter::once(0)).cycle()).peekable();
        let mut waits = 0;
        while rest.peek().is_some() {
            let until = Instant::now() + N_CR;
            let (block, gap) = loop {
                let f = match timeout_at(until, self.frames.recv()).await {
                    Err(_) => return Ok(false),
                    Ok(None) => return Err(CanError::Closed),
                    Ok(Some(f)) => f,
                };
                match f.data[..] {
                    [0x30, block, gap, ..] => break (block, gap),
                    [0x31, ..] if waits < MAX_WAITS => {
                        waits += 1;
                        break (0xFF, 0xFF);
                    }
                    [0x31 | 0x32, ..] => return Err(CanError::Unsupported("the control unit cannot take a request this long".into())),
                    // Refused before it was complete.
                    [_, 0x7F, sid, code, ..] if sid == request[0] => {
                        return Err(CanError::Unsupported(format!("the control unit refused the request: {}", nrc_name(code))));
                    }
                    _ => {}
                }
            };
            if (block, gap) == (0xFF, 0xFF) {
                continue; // it said wait: the next flow control tells when to go on
            }
            let gap = match gap {
                0..=0x7F => Duration::from_millis(gap as u64),
                0xF1..=0xF9 => Duration::from_micros((gap - 0xF0) as u64 * 100),
                _ => Duration::from_millis(127),
            };
            let block = if block == 0 { usize::MAX } else { block as usize };
            for (part, seq) in rest.by_ref().take(block) {
                self.tx.send(padded(r.tx, r.ext, [&[0x20 | seq][..], part].concat())?).await?;
                if !gap.is_zero() {
                    tokio::time::sleep(gap).await;
                }
            }
        }
        Ok(true)
    }

    /// Collects answers to a request that was just sent. `from` gives the number of the unit a frame comes from and the
    /// identifier it listens on. With `one`, returns after the first answer.
    async fn answers(&mut self, request: &[u8], one: bool, from: impl Fn(&CanFrame) -> Option<(u8, u32)>) -> Result<Vec<(u8, Result<Vec<u8>, u8>)>, CanError> {
        let mut out: Vec<(u8, Result<Vec<u8>, u8>)> = Vec::new();
        let mut parts: BTreeMap<u8, Partial> = BTreeMap::new();
        // Units that asked for more time.
        let mut pending: Vec<u8> = Vec::new();
        let mut until = Instant::now() + self.patience;
        loop {
            let f = match timeout_at(until, self.frames.recv()).await {
                Err(_) => return Ok(out),
                Ok(None) => return Err(CanError::Closed),
                Ok(Some(f)) => f,
            };
            let Some((unit, listens)) = from(&f) else { continue };
            let Some(&pci) = f.data.first() else { continue };
            let whole = match pci >> 4 {
                0 => {
                    let n = (pci & 15) as usize;
                    match f.data.get(1..1 + n) {
                        Some(p) if n > 0 => p.to_vec(),
                        _ => continue,
                    }
                }
                1 if f.data.len() == 8 => {
                    let total = ((pci & 15) as usize) << 8 | f.data[1] as usize;
                    if total < 8 || !answers(request, &f.data[2..]) {
                        continue;
                    }
                    parts.insert(unit, Partial { total, data: f.data[2..].to_vec(), next: 1 });
                    // Flow control: send the rest, all at once.
                    self.tx.send(padded(listens, f.extended, vec![0x30])?).await?;
                    until = until.max(Instant::now() + N_CR);
                    continue;
                }
                2 => {
                    let Some(p) = parts.get_mut(&unit) else { continue };
                    if pci & 15 != p.next {
                        parts.remove(&unit); // a frame got lost
                        continue;
                    }
                    p.next = (p.next + 1) & 15;
                    p.data.extend_from_slice(&f.data[1..]);
                    if p.data.len() < p.total {
                        until = until.max(Instant::now() + N_CR);
                        continue;
                    }
                    let Some(mut p) = parts.remove(&unit) else { continue };
                    p.data.truncate(p.total);
                    p.data
                }
                _ => continue,
            };
            let data = match whole[..] {
                [0x7F, sid, 0x78, ..] if sid == request[0] => {
                    if !pending.contains(&unit) {
                        pending.push(unit);
                    }
                    until = Instant::now() + P2_STAR;
                    continue;
                }
                [0x7F, sid, code, ..] if sid == request[0] => Err(code),
                _ if answers(request, &whole) => Ok(whole),
                _ => continue, // an answer to another tester
            };
            pending.retain(|e| *e != unit);
            out.retain(|a| a.0 != unit);
            out.push((unit, data));
            if one {
                return Ok(out);
            }
            if pending.is_empty() && parts.is_empty() {
                until = until.min(Instant::now() + P2);
            }
        }
    }

    /// Sends "tester present" to one identifier and returns the identifiers that react to it, waiting `wait`.
    pub(crate) async fn knock(&mut self, tx: u32, ext: bool, wait: Duration) -> Result<Vec<u32>, CanError> {
        let _on = self.listen(Wanted::Any);
        self.tx.send(padded(tx, ext, vec![2, 0x3E, 0])?).await?;
        let until = Instant::now() + wait;
        let mut out = Vec::new();
        loop {
            match timeout_at(until, self.frames.recv()).await {
                Err(_) => return Ok(out),
                Ok(None) => return Err(CanError::Closed),
                Ok(Some(f)) => {
                    if f.extended == ext && matches!(f.data[..], [2, 0x7E, 0, ..] | [3, 0x7F, 0x3E, ..]) && !out.contains(&f.id) {
                        out.push(f.id);
                    }
                }
            }
        }
    }
}

/// Whether a payload answers the request: its service plus 0x40, and the same PID, sub-function or data identifier
/// where the service repeats it.
fn answers(request: &[u8], p: &[u8]) -> bool {
    let same = |n: usize| (1..=n).all(|i| request.get(i).is_none_or(|r| p.get(i) == Some(r)));
    p.first() == Some(&request[0].wrapping_add(0x40))
        && match request[0] {
            1 | 9 | 0x21 => same(1),
            0x22 | 0x2E | 0x2F => same(2),
            // The number of the block.
            0x36 => same(1),
            0x10 | 0x11 | 0x19 | 0x27 | 0x28 | 0x31 | 0x3E | 0x85 => p.get(1).map(|b| b & 0x7F) == request.get(1).map(|b| b & 0x7F),
            _ => true,
        }
}

// ── What a car says about itself ──

/// A control unit that answered.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ecu {
    pub ecu: u8,
    /// The identifier it answers on.
    pub id: u32,
    pub name: Option<String>,
    /// Supported service 01 PIDs, without the lists of PIDs themselves.
    pub pids: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Car {
    pub addressing: Option<Addressing>,
    pub vin: Option<String>,
    pub ecus: Vec<Ecu>,
}

/// Text of a service 09 answer: byte 2 counts the items, the text is padded with NULs.
fn info_text(p: &[u8]) -> Option<String> {
    let s: String = p.get(3..)?.iter().filter(|b| (0x20..0x7F).contains(*b)).map(|b| *b as char).collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Finds the control units that answer OBD-II, on 11-bit addresses and, if none does, on 29-bit ones.
/// With no unit found, `ecus` is empty.
pub async fn scan(c: &mut Client) -> Result<Car, CanError> {
    let mut car = Car { addressing: None, vin: None, ecus: Vec::new() };
    let mut first = Vec::new();
    for how in [Addressing::Std, Addressing::Ext] {
        // Twice: a sleeping gateway may only wake up for the first request.
        for _ in 0..2 {
            first = c.ask(how, None, &[1, 0]).await?;
            if !first.is_empty() {
                break;
            }
        }
        if !first.is_empty() {
            car.addressing = Some(how);
            break;
        }
    }
    let Some(how) = car.addressing else { return Ok(car) };
    first.sort_by_key(|a| a.ecu);
    for a in first {
        let mut pids = Vec::new();
        let mut base = 0u8;
        let mut answer = a.data.ok();
        while let Some(p) = answer {
            let more = supported(base, p.get(2..).unwrap_or(&[]));
            let next = base.checked_add(0x20).filter(|n| more.contains(n));
            pids.extend(more.into_iter().filter(|p| p % 0x20 != 0));
            let Some(n) = next else { break };
            base = n;
            answer = c.ask(how, Some(a.ecu), &[1, base]).await?.pop().and_then(|a| a.data.ok());
        }
        let name = c.ask(how, Some(a.ecu), &[9, 0x0A]).await?.pop().and_then(|a| info_text(&a.data.ok()?));
        let id = match how {
            Addressing::Std => 0x7E8 + a.ecu as u32,
            Addressing::Ext => 0x18DA_F100 | a.ecu as u32,
        };
        car.ecus.push(Ecu { ecu: a.ecu, id, name, pids });
    }
    car.vin = c.ask(how, None, &[9, 2]).await?.into_iter().find_map(|a| info_text(&a.data.ok()?));
    Ok(car)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeKind {
    /// Confirmed; the warning lamp may be on.
    Stored,
    /// Seen in this or the last drive, not confirmed yet.
    Pending,
    /// Stays until the car itself has seen the fault gone.
    Permanent,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TroubleCode {
    pub ecu: u8,
    pub kind: CodeKind,
    pub code: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TroubleCodes {
    pub codes: Vec<TroubleCode>,
    /// Kinds at least one unit answered for; the others are unknown, not zero.
    pub read: Vec<CodeKind>,
    /// Refusals, in words.
    pub notes: Vec<String>,
}

/// Reads stored, pending and permanent trouble codes of every unit.
pub async fn trouble_codes(c: &mut Client, how: Addressing) -> Result<TroubleCodes, CanError> {
    let mut out = TroubleCodes { codes: Vec::new(), read: Vec::new(), notes: Vec::new() };
    for (sid, kind) in [(3u8, CodeKind::Stored), (7, CodeKind::Pending), (0x0A, CodeKind::Permanent)] {
        for a in c.ask(how, None, &[sid]).await? {
            match a.data {
                Ok(p) => {
                    if !out.read.contains(&kind) {
                        out.read.push(kind);
                    }
                    let n = p.get(1).copied().unwrap_or(0) as usize;
                    let pairs = p.get(2..).unwrap_or(&[]).chunks(2).take(n).filter(|c| c.len() == 2 && *c != [0, 0]);
                    out.codes.extend(pairs.map(|d| TroubleCode { ecu: a.ecu, kind, code: obd_dtc(d[0], d[1]) }));
                }
                Err(code) => out.notes.push(format!("Control unit {:X} refused service {sid:02X}: {}", a.ecu, nrc_name(code))),
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::bus::{BusEvent, CanHandle, VirtualBus};
    use crate::frame::Direction;
    use crate::sim::{SimAction, Simulator};

    pub(crate) fn client(bus: &VirtualBus) -> (Client, CanHandle) {
        let mut h = bus.attach();
        let mut ev = h.take_events().unwrap();
        let (c, tap) = Client::new(h.sender());
        tokio::spawn(async move {
            while let Some(e) = ev.recv().await {
                if let BusEvent::Frame(f) = e
                    && f.dir == Direction::Rx
                {
                    tap.offer(&f.frame);
                }
            }
        });
        (c, h)
    }

    #[test]
    fn pid_formulas() {
        let all = pids();
        let v = |pid: u8, d: &[u8]| all.iter().find(|p| p.pid == pid).unwrap().decode(d);
        assert_eq!(v(0x0C, &[0x1A, 0xF8]), Some(vec![1726.0]));
        assert_eq!(v(0x05, &[0x7B]), Some(vec![83.0]));
        assert_eq!(v(0x04, &[0xFF]), Some(vec![100.0]));
        assert_eq!(v(0x06, &[0x80]), Some(vec![0.0]));
        assert_eq!(v(0x32, &[0xFF, 0xFC]), Some(vec![-1.0]));
        assert!((v(0xA6, &[0, 0x12, 0xD6, 0x87]).unwrap()[0] - 123_456.7).abs() < 1e-6);
        assert_eq!(v(0x24, &[0x80, 0, 0x40, 0]), Some(vec![1.0, 2.0]));
        assert_eq!(v(0x0C, &[1]), None);
        assert!(all.windows(2).all(|w| w[0].pid < w[1].pid), "sorted, none twice");
        assert!(all.iter().all(|p| p.values.iter().all(|v| v.at + v.len <= p.bytes)));
        assert_eq!(supported(0, &[0x18, 0x18, 0x80, 0x01]), vec![4, 5, 0x0C, 0x0D, 0x11, 0x20]);
        assert_eq!(supported(0xE0, &[0, 0, 0, 1]), Vec::<u8>::new());
    }

    #[tokio::test]
    async fn the_simulated_car() {
        let bus = VirtualBus::new();
        let sim = Simulator::start(&bus);
        let (mut c, _h) = client(&bus);
        let car = scan(&mut c).await.unwrap();
        assert_eq!((car.addressing, car.vin.as_deref(), car.ecus.len()), (Some(Addressing::Std), Some("VLTRSGENSET000001"), 1));
        assert_eq!((car.ecus[0].id, car.ecus[0].pids.as_slice()), (0x7E8, &[4, 5, 0x0C, 0x0D, 0x11, 0x2F][..]));
        let t = trouble_codes(&mut c, Addressing::Std).await.unwrap();
        assert!(t.codes.is_empty() && t.read.len() == 3);
        sim.apply(SimAction::SetFault { active: true }).await;
        let t = trouble_codes(&mut c, Addressing::Std).await.unwrap();
        assert_eq!(t.codes.iter().map(|c| (c.kind, c.code.as_str())).collect::<Vec<_>>(), vec![(CodeKind::Stored, "P0217")]);
        sim.stop().await;
    }

    /// Two units on 29-bit addresses: one slow ("response pending") and one with a long answer, and another tester's traffic.
    #[tokio::test]
    async fn long_pending_and_foreign_answers() {
        let bus = VirtualBus::new();
        let mut ecu = bus.attach();
        let mut ev = ecu.take_events().unwrap();
        let tx = ecu.sender();
        tokio::spawn(async move {
            let say = |id: u32, d: Vec<u8>| tx.send(CanFrame::with_ext(id, true, &d).unwrap());
            while let Some(e) = ev.recv().await {
                let BusEvent::Frame(f) = e else { continue };
                if f.dir == Direction::Tx {
                    continue;
                }
                match (f.frame.id, &f.frame.data[..3]) {
                    (0x18DB_33F1, [1, 3, _]) => {
                        say(0x18DA_F120, vec![2, 0x41, 0]).await.unwrap(); // to another tester
                        say(0x18DA_F110, vec![3, 0x7F, 3, 0x78]).await.unwrap();
                        say(0x18DA_F120, vec![0x10, 10, 0x43, 4, 1, 1, 2, 2]).await.unwrap();
                    }
                    (0x18DA_20F1, [0x30, ..]) => {
                        say(0x18DA_F120, vec![0x21, 3, 3, 0xC1, 0x23, 0, 0, 0]).await.unwrap();
                        tokio::time::sleep(Duration::from_millis(400)).await; // longer than P2
                        say(0x18DA_F110, vec![2, 0x43, 0]).await.unwrap();
                    }
                    (0x18DA_10F1, [2, 1, 0x0C]) => say(0x18DA_F110, vec![3, 0x7F, 1, 0x12]).await.unwrap(),
                    _ => {}
                }
            }
        });
        let (mut c, _h) = client(&bus);
        let mut a = c.ask(Addressing::Ext, None, &[3]).await.unwrap();
        a.sort_by_key(|a| a.ecu);
        assert_eq!(a[0], Answer { ecu: 0x10, data: Ok(vec![0x43, 0]) });
        assert_eq!(a[1], Answer { ecu: 0x20, data: Ok(vec![0x43, 4, 1, 1, 2, 2, 3, 3, 0xC1, 0x23]) });
        let t = trouble_codes(&mut c, Addressing::Ext).await.unwrap();
        assert_eq!(t.codes.iter().map(|c| c.code.as_str()).collect::<Vec<_>>(), vec!["P0101", "P0202", "P0303", "U0123"]);
        assert_eq!(t.read, vec![CodeKind::Stored]);
        assert_eq!(c.ask(Addressing::Ext, Some(0x10), &[1, 0x0C]).await.unwrap(), vec![Answer { ecu: 0x10, data: Err(0x12) }]);
        assert!(c.ask(Addressing::Std, None, &[3]).await.unwrap().is_empty());
        assert!(c.ask(Addressing::Std, None, &[0; 8]).await.is_err());
        assert!(scan(&mut c).await.unwrap().ecus.is_empty(), "nothing answers service 01");
    }
}
