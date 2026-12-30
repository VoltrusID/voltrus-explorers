//! HART-IP (HCF_SPEC-085, version 1) over TCP and UDP: a HART-IP gateway with four field devices
//! on its loop, made from the demo plant's values (read-only).
//!
//! | Polling address | Tag | Device | PV | SV | TV |
//! |---|---|---|---|---|---|
//! | 0 | VT-GW01 | HART-IP gateway (I/O system) | | | |
//! | 1 | PT-501 | pressure transmitter, distribution | pressure, bar | sensor temperature, °C | |
//! | 2 | TT-110 | temperature transmitter, TX-1 | oil temperature, °C | winding temperature, °C | terminal temperature, °C |
//! | 3 | FT-101 | flow transmitter, raw water intake | flow, m³/h | totalizer, m³ | |
//! | 4 | FV-320 | valve positioner, filter effluent | position, % | set point, % | supply pressure, bar |
//!
//! A request reaches a device by its short-frame polling address or its long (unique) address,
//! directly in a token-passing PDU or through the gateway (command 77). Universal and common
//! practice commands 0-3, 6-9, 11-22, 38, 48, 50, 54 and the gateway's 74, 75, 77, 84 answer.
//! Writes (6, 17, 18, 22, 35, 38, 44, ...) are refused with "in write protect mode" except the
//! message, tag/descriptor/date and long tag (17, 18, 22), which go to a sandbox copy that resets
//! every sandbox period. Burst mode and anything that would change the loop is refused.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

use crate::guard::{Bucket, Guard, UdpLimiter, UdpLimits};
use crate::{plant, utility};

/// Manufacturer code in identity answers. Not registered with FieldComm Group; the demo devices
/// are made up.
pub const MANUFACTURER: u16 = 0x00FA;

const HEADER: usize = 8;
const MAX_MESSAGE: usize = 1024;

// Unit codes (HCF_SPEC-183 Common Table 2).
const UNIT_BAR: u8 = 7;
const UNIT_DEGC: u8 = 32;
const UNIT_M3H: u8 = 19;
const UNIT_M3: u8 = 43;
const UNIT_PCT: u8 = 57;
const UNIT_MA: u8 = 39;
const UNIT_NONE: u8 = 250;

// Device variable classifications (Common Table 21).
const CLASS_NONE: u8 = 0;
const CLASS_TEMP: u8 = 64;
const CLASS_PRESSURE: u8 = 65;
const CLASS_VOLFLOW: u8 = 66;
const CLASS_VOLUME: u8 = 68;

// Response codes.
const RC_OK: u8 = 0;
const RC_INVALID_SELECTION: u8 = 2;
const RC_TOO_FEW_BYTES: u8 = 5;
const RC_WRITE_PROTECT: u8 = 7;
const RC_NOT_IMPLEMENTED: u8 = 64;

/// One dynamic (device) variable: name, unit, classification, range for loop current.
#[derive(Clone, Copy)]
struct Var {
    unit: u8,
    class: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Gateway,
    Pressure,
    Temperature,
    Flow,
    Valve,
}

/// A device's fixed identity.
pub struct Ident {
    pub kind: Kind,
    pub tag: &'static str,
    pub long_tag: &'static str,
    pub descriptor: &'static str,
    pub message: &'static str,
    pub device_type: u16,
    pub device_id: u32,
    /// PV lower and upper range values, PV unit.
    pub range: (f32, f32),
    vars: &'static [Var],
}

const GW_VARS: &[Var] = &[];
const PT_VARS: &[Var] = &[
    Var {
        unit: UNIT_BAR,
        class: CLASS_PRESSURE,
    },
    Var {
        unit: UNIT_DEGC,
        class: CLASS_TEMP,
    },
];
const TT_VARS: &[Var] = &[
    Var {
        unit: UNIT_DEGC,
        class: CLASS_TEMP,
    },
    Var {
        unit: UNIT_DEGC,
        class: CLASS_TEMP,
    },
    Var {
        unit: UNIT_DEGC,
        class: CLASS_TEMP,
    },
];
const FT_VARS: &[Var] = &[
    Var {
        unit: UNIT_M3H,
        class: CLASS_VOLFLOW,
    },
    Var {
        unit: UNIT_M3,
        class: CLASS_VOLUME,
    },
];
const FV_VARS: &[Var] = &[
    Var {
        unit: UNIT_PCT,
        class: CLASS_NONE,
    },
    Var {
        unit: UNIT_PCT,
        class: CLASS_NONE,
    },
    Var {
        unit: UNIT_BAR,
        class: CLASS_PRESSURE,
    },
];

pub const DEVICES: [Ident; 5] = [
    Ident {
        kind: Kind::Gateway,
        tag: "VT-GW01",
        long_tag: "Voltrus demo HART-IP gateway",
        descriptor: "HART-IP GATEWAY",
        message: "VOLTRUS.ID PUBLIC TEST SERVER",
        device_type: 0xF1A0,
        device_id: 0x0A0001,
        range: (0.0, 0.0),
        vars: GW_VARS,
    },
    Ident {
        kind: Kind::Pressure,
        tag: "PT-501",
        long_tag: "PT-501 distribution pressure",
        descriptor: "DIST PRESSURE",
        message: "DISTRIBUTION HEADER PRESSURE",
        device_type: 0xF1A1,
        device_id: 0x0A0501,
        range: (0.0, 10.0),
        vars: PT_VARS,
    },
    Ident {
        kind: Kind::Temperature,
        tag: "TT-110",
        long_tag: "TT-110 TX-1 oil temperature",
        descriptor: "TX-1 OIL TEMP",
        message: "TX-1 TOP OIL TEMPERATURE",
        device_type: 0xF1A2,
        device_id: 0x0A0110,
        range: (0.0, 150.0),
        vars: TT_VARS,
    },
    Ident {
        kind: Kind::Flow,
        tag: "FT-101",
        long_tag: "FT-101 raw water intake flow",
        descriptor: "INTAKE FLOW",
        message: "RAW WATER INTAKE MAG FLOWMETER",
        device_type: 0xF1A3,
        device_id: 0x0A0101,
        range: (0.0, 3000.0),
        vars: FT_VARS,
    },
    Ident {
        kind: Kind::Valve,
        tag: "FV-320",
        long_tag: "FV-320 filter effluent valve",
        descriptor: "FILTER EFF VALVE",
        message: "FILTER EFFLUENT VALVE POSITIONER",
        device_type: 0xF1A4,
        device_id: 0x0A0320,
        range: (0.0, 100.0),
        vars: FV_VARS,
    },
];

/// What a visitor may change on a device: message, tag, descriptor, date, long tag. Reset with the
/// sandbox.
#[derive(Clone)]
struct Writable {
    message: String,
    tag: String,
    descriptor: String,
    date: [u8; 3],
    long_tag: String,
    changed: bool,
    counter: u16,
}

impl Writable {
    fn defaults(d: &Ident) -> Self {
        Self {
            message: d.message.to_owned(),
            tag: d.tag.to_owned(),
            descriptor: d.descriptor.to_owned(),
            date: [30, 12, 126],
            long_tag: d.long_tag.to_owned(),
            changed: false,
            counter: 1,
        }
    }
}

pub struct Hart {
    plant: plant::Shared,
    substation: utility::Shared,
    writable: Mutex<Vec<Writable>>,
    started: Instant,
}

impl Hart {
    pub fn new(plant: plant::Shared, substation: utility::Shared) -> Arc<Self> {
        Arc::new(Self {
            plant,
            substation,
            writable: Mutex::new(DEVICES.iter().map(Writable::defaults).collect()),
            started: Instant::now(),
        })
    }

    pub fn reset_sandbox(&self) {
        let mut w = self.writable.lock().unwrap();
        for (slot, d) in w.iter_mut().zip(DEVICES.iter()) {
            let counter = slot.counter;
            *slot = Writable::defaults(d);
            // The configuration changed again (back to the defaults).
            slot.counter = counter.wrapping_add(1);
        }
    }

    /// The dynamic variables of a device now (PV first).
    fn values(&self, kind: Kind) -> Vec<f32> {
        let p = self.plant.read().unwrap();
        let v = |key: &str| plant::index_of(key).map(|i| p.values[i]).unwrap_or(0.0);
        let secs = self.started.elapsed().as_secs_f32();
        match kind {
            Kind::Gateway => vec![],
            Kind::Pressure => vec![
                v("distribution_pressure"),
                27.5 + 1.5 * (secs / 900.0).sin(),
            ],
            Kind::Temperature => {
                let s = self.substation.read().unwrap();
                let oil = s.snap.analogs[7] as f32;
                let winding = s.snap.analogs[8] as f32;
                vec![oil, winding, 31.0 + 2.0 * (secs / 1200.0).sin()]
            }
            Kind::Flow => {
                let s = self.substation.read().unwrap();
                vec![v("intake_flow"), s.snap.counters[1] as f32]
            }
            Kind::Valve => {
                let pos = v("fcv201_pos");
                // The set point leads the position a little (the positioner is still moving).
                let sp = (pos + 0.6 * (secs / 37.0).sin()).clamp(0.0, 100.0);
                vec![pos, sp, 4.6 + 0.05 * (secs / 300.0).sin()]
            }
        }
    }
}

fn loop_current(d: &Ident, pv: f32) -> (f32, f32) {
    let (lo, hi) = d.range;
    if hi <= lo {
        return (4.0, 0.0);
    }
    let pct = (pv - lo) / (hi - lo) * 100.0;
    let ma = (4.0 + 16.0 * pct / 100.0).clamp(3.8, 20.5);
    (ma, pct)
}

/// HART packed ASCII: four 6-bit characters in three bytes.
pub fn pack_ascii(text: &str, len: usize) -> Vec<u8> {
    let chars: Vec<u8> = text
        .bytes()
        .map(|b| b.to_ascii_uppercase())
        .map(|b| if (0x20..0x60).contains(&b) { b } else { b'?' })
        .chain(std::iter::repeat(b' '))
        .take(len / 3 * 4)
        .collect();
    let mut out = Vec::with_capacity(len);
    for c in chars.chunks(4) {
        let v = c
            .iter()
            .fold(0u32, |acc, &ch| (acc << 6) | (ch & 0x3F) as u32);
        out.extend_from_slice(&v.to_be_bytes()[1..]);
    }
    out
}

pub fn unpack_ascii(data: &[u8]) -> String {
    let mut s = String::new();
    for c in data.chunks(3) {
        if c.len() < 3 {
            break;
        }
        let v = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32;
        for i in (0..4).rev() {
            let ch = ((v >> (i * 6)) & 0x3F) as u8;
            s.push(if ch < 0x20 { ch + 0x40 } else { ch } as char);
        }
    }
    s.trim_end().to_owned()
}

fn latin1(text: &str, len: usize) -> Vec<u8> {
    let mut out: Vec<u8> = text
        .chars()
        .map(|c| if (c as u32) < 256 { c as u8 } else { b'?' })
        .take(len)
        .collect();
    out.resize(len, 0);
    out
}

fn from_latin1(data: &[u8]) -> String {
    data.iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as char)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// A parsed HART frame from a master.
#[derive(Debug, Clone)]
pub struct Frame {
    pub long: bool,
    /// Long: 5 address bytes; short: 1.
    pub address: Vec<u8>,
    pub command: u8,
    pub data: Vec<u8>,
}

/// Parse a HART PDU (no preambles): delimiter, address, [expansion], command, count, data,
/// checksum.
pub fn parse_frame(pdu: &[u8]) -> Option<Frame> {
    let delim = *pdu.first()?;
    if delim & 0x07 != 0x02 {
        return None; // only STX (master to device)
    }
    let long = delim & 0x80 != 0;
    let expansion = ((delim >> 5) & 0x03) as usize;
    let alen = if long { 5 } else { 1 };
    let head = 1 + alen + expansion;
    if pdu.len() < head + 3 {
        return None;
    }
    let command = pdu[head];
    let count = pdu[head + 1] as usize;
    if pdu.len() < head + 2 + count + 1 {
        return None;
    }
    let body = &pdu[..head + 2 + count];
    let checksum = pdu[head + 2 + count];
    if body.iter().fold(0u8, |a, b| a ^ b) != checksum {
        return None;
    }
    Some(Frame {
        long,
        address: pdu[1..1 + alen].to_vec(),
        command,
        data: pdu[head + 2..head + 2 + count].to_vec(),
    })
}

/// Build a device's answer frame (ACK) to `req`.
fn ack(req: &Frame, rc: u8, status: u8, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + data.len());
    out.push(if req.long { 0x86 } else { 0x06 });
    out.extend_from_slice(&req.address);
    out.push(req.command);
    out.push((data.len() + 2) as u8);
    out.push(rc);
    out.push(status);
    out.extend_from_slice(data);
    let ck = out.iter().fold(0u8, |a, b| a ^ b);
    out.push(ck);
    out
}

fn long_address(d: &Ident) -> [u8; 5] {
    let id = d.device_id.to_be_bytes();
    [
        ((d.device_type >> 8) as u8) & 0x3F,
        d.device_type as u8,
        id[1],
        id[2],
        id[3],
    ]
}

/// Which device a frame addresses.
fn addressed(frame: &Frame) -> Option<usize> {
    if frame.long {
        let mut a = [0u8; 5];
        a.copy_from_slice(&frame.address);
        a[0] &= 0x3F;
        if a == [0; 5] {
            // The broadcast address answers command 0 / 11 / 21 from every device; take the gateway.
            return Some(0);
        }
        DEVICES.iter().position(|d| long_address(d) == a)
    } else {
        let polling = (frame.address[0] & 0x3F) as usize;
        (polling < DEVICES.len()).then_some(polling)
    }
}

fn f32b(v: f32) -> [u8; 4] {
    v.to_be_bytes()
}

/// HART time of day: 1/32 ms since midnight (UTC).
fn time_of_day() -> [u8; 4] {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let ms = (now.as_millis() % 86_400_000) as u64;
    ((ms * 32) as u32).to_be_bytes()
}

impl Hart {
    fn identity(&self, idx: usize, w: &Writable) -> Vec<u8> {
        let d = &DEVICES[idx];
        let id = d.device_id.to_be_bytes();
        let gateway = d.kind == Kind::Gateway;
        vec![
            254,
            (d.device_type >> 8) as u8,
            d.device_type as u8,
            5,                                 // request preambles
            7,                                 // HART 7
            1,                                 // device revision
            5,                                 // software revision
            (1 << 3),                          // hardware rev 1, Bell 202
            if gateway { 0x04 } else { 0x00 }, // protocol bridge device
            id[1],
            id[2],
            id[3],
            5, // response preambles
            d.vars.len().saturating_sub(1) as u8,
            (w.counter >> 8) as u8,
            w.counter as u8,
            0, // extended device status
            (MANUFACTURER >> 8) as u8,
            MANUFACTURER as u8,
            (MANUFACTURER >> 8) as u8,
            MANUFACTURER as u8,
            if gateway { 4 } else { 1 }, // I/O system / process automation device
        ]
    }

    fn status_byte(&self, idx: usize, pv: Option<f32>, w: &Writable) -> u8 {
        let d = &DEVICES[idx];
        let mut s = 0u8;
        if w.changed {
            s |= 0x40;
        }
        if let Some(pv) = pv
            && d.range.1 > d.range.0
            && (pv < d.range.0 || pv > d.range.1)
        {
            s |= 0x01;
        }
        s
    }

    /// Answer one command addressed to device `idx`. `None` = no answer.
    pub fn answer(&self, frame: &Frame) -> Option<Vec<u8>> {
        let idx = addressed(frame)?;
        let d = &DEVICES[idx];
        // Commands 11 and 21 answer only when the tag matches (and are the ones a broadcast or a
        // polling scan uses); for the broadcast address look the tag up across all devices.
        if frame.command == 11 || frame.command == 21 {
            let w = self.writable.lock().unwrap();
            let hit = (0..DEVICES.len()).find(|&i| {
                if frame.command == 11 {
                    frame.data.len() >= 6 && pack_ascii(&w[i].tag, 6) == frame.data[..6]
                } else {
                    frame.data.len() >= 32
                        && from_latin1(&frame.data[..32]) == w[i].long_tag.trim_end()
                }
            })?;
            let data = self.identity(hit, &w[hit]);
            let status = self.status_byte(hit, None, &w[hit]);
            return Some(ack(frame, RC_OK, status, &data));
        }
        let values = self.values(d.kind);
        let pv = values.first().copied();
        let mut w = self.writable.lock().unwrap();
        let status = self.status_byte(idx, pv, &w[idx]);
        let need = |n: usize| frame.data.len() >= n;
        let (rc, data): (u8, Vec<u8>) = match frame.command {
            0 => (RC_OK, self.identity(idx, &w[idx])),
            1 if !d.vars.is_empty() => {
                let mut out = vec![d.vars[0].unit];
                out.extend(f32b(values[0]));
                (RC_OK, out)
            }
            2 if !d.vars.is_empty() => {
                let (ma, pct) = loop_current(d, values[0]);
                let mut out = f32b(ma).to_vec();
                out.extend(f32b(pct));
                (RC_OK, out)
            }
            3 if !d.vars.is_empty() => {
                let (ma, _) = loop_current(d, values[0]);
                let mut out = f32b(ma).to_vec();
                for (var, v) in d.vars.iter().zip(&values).take(4) {
                    out.push(var.unit);
                    out.extend(f32b(*v));
                }
                (RC_OK, out)
            }
            6 => (RC_WRITE_PROTECT, vec![]),
            7 => (
                RC_OK,
                vec![idx as u8, if d.vars.is_empty() { 0 } else { 1 }],
            ),
            8 => {
                let mut out: Vec<u8> = d.vars.iter().take(4).map(|v| v.class).collect();
                out.resize(4, 250);
                (RC_OK, out)
            }
            9 => {
                if !need(1) {
                    (RC_TOO_FEW_BYTES, vec![])
                } else {
                    let mut out = vec![0u8]; // extended field device status
                    for &code in frame.data.iter().take(8) {
                        let slot = self.device_variable(d, &values, code);
                        out.push(code);
                        out.extend_from_slice(&slot);
                    }
                    out.extend(time_of_day());
                    (RC_OK, out)
                }
            }
            12 => (RC_OK, pack_ascii(&w[idx].message, 24)),
            13 => {
                let mut out = pack_ascii(&w[idx].tag, 6);
                out.extend(pack_ascii(&w[idx].descriptor, 12));
                out.extend(w[idx].date);
                (RC_OK, out)
            }
            14 if !d.vars.is_empty() => {
                let id = d.device_id.to_be_bytes();
                let mut out = vec![id[1], id[2], id[3], d.vars[0].unit];
                let span = d.range.1 - d.range.0;
                out.extend(f32b(d.range.1 + span * 0.1));
                out.extend(f32b(d.range.0));
                out.extend(f32b(span / 100.0));
                (RC_OK, out)
            }
            15 if !d.vars.is_empty() => {
                let mut out = vec![0, 0, d.vars[0].unit];
                out.extend(f32b(d.range.1));
                out.extend(f32b(d.range.0));
                out.extend(f32b(0.5));
                out.extend([1, 250, 0]); // write protected, reserved, analog output channel
                (RC_OK, out)
            }
            16 => {
                let id = d.device_id.to_be_bytes();
                (RC_OK, vec![id[1], id[2], id[3]])
            }
            17 => {
                if !need(24) {
                    (RC_TOO_FEW_BYTES, vec![])
                } else {
                    w[idx].message = unpack_ascii(&frame.data[..24]);
                    w[idx].changed = true;
                    w[idx].counter = w[idx].counter.wrapping_add(1);
                    (RC_OK, frame.data[..24].to_vec())
                }
            }
            18 => {
                if !need(21) {
                    (RC_TOO_FEW_BYTES, vec![])
                } else {
                    w[idx].tag = unpack_ascii(&frame.data[..6]);
                    w[idx].descriptor = unpack_ascii(&frame.data[6..18]);
                    w[idx].date = [frame.data[18], frame.data[19], frame.data[20]];
                    w[idx].changed = true;
                    w[idx].counter = w[idx].counter.wrapping_add(1);
                    (RC_OK, frame.data[..21].to_vec())
                }
            }
            20 => (RC_OK, latin1(&w[idx].long_tag, 32)),
            22 => {
                if !need(32) {
                    (RC_TOO_FEW_BYTES, vec![])
                } else {
                    w[idx].long_tag = from_latin1(&frame.data[..32]);
                    w[idx].changed = true;
                    w[idx].counter = w[idx].counter.wrapping_add(1);
                    (RC_OK, latin1(&w[idx].long_tag, 32))
                }
            }
            38 => {
                // HART 7 sends the configuration change counter; accept with or without it.
                w[idx].changed = false;
                let c = w[idx].counter;
                (RC_OK, vec![(c >> 8) as u8, c as u8])
            }
            48 => {
                let mut out = vec![0u8; 14];
                if d.kind == Kind::Valve && values.len() > 1 && (values[0] - values[1]).abs() > 0.5
                {
                    out[0] = 0x01; // device specific: position deviation
                }
                (RC_OK, out)
            }
            50 if !d.vars.is_empty() => {
                let mut out: Vec<u8> = (0..d.vars.len().min(4) as u8).collect();
                out.resize(4, 250);
                (RC_OK, out)
            }
            54 if !d.vars.is_empty() => {
                if !need(1) {
                    (RC_TOO_FEW_BYTES, vec![])
                } else {
                    let code = frame.data[0];
                    match d.vars.get(code as usize) {
                        None => (RC_INVALID_SELECTION, vec![]),
                        Some(var) => {
                            let id = d.device_id.to_be_bytes();
                            let (lo, hi) = if code == 0 {
                                d.range
                            } else {
                                (-50.0, 10_000_000.0)
                            };
                            let mut out = vec![code, id[1], id[2], id[3], var.unit];
                            out.extend(f32b(hi));
                            out.extend(f32b(lo));
                            out.extend(f32b(0.5)); // damping
                            out.extend(f32b((hi - lo) / 100.0)); // minimum span
                            out.extend([var.class, 0]); // classification, family
                            out.extend(0u32.to_be_bytes()); // update period, 1/32 ms
                            out.push(0); // properties
                            (RC_OK, out)
                        }
                    }
                }
            }
            74 if d.kind == Kind::Gateway => {
                let n = DEVICES.len() as u16; // the gateway and its devices
                (RC_OK, vec![1, 4, 1, (n >> 8) as u8, n as u8, 0, 1, 3])
            }
            75 if d.kind == Kind::Gateway => {
                // Poll sub-device: card, channel, polling address -> its command 0.
                if !need(3) {
                    (RC_TOO_FEW_BYTES, vec![])
                } else {
                    let sub = frame.data[1] as usize + 1;
                    if frame.data[0] != 0 || sub >= DEVICES.len() || frame.data[2] != sub as u8 {
                        (RC_INVALID_SELECTION, vec![])
                    } else {
                        let mut out = frame.data[..3].to_vec();
                        out.extend(self.identity(sub, &w[sub]));
                        (RC_OK, out)
                    }
                }
            }
            84 if d.kind == Kind::Gateway => {
                if !need(2) {
                    (RC_TOO_FEW_BYTES, vec![])
                } else {
                    let i = u16::from_be_bytes([frame.data[0], frame.data[1]]) as usize;
                    // Index 0 is the gateway itself, 1..4 the devices on its channels.
                    if i >= DEVICES.len() {
                        (RC_INVALID_SELECTION, vec![])
                    } else {
                        let s = &DEVICES[i];
                        let id = s.device_id.to_be_bytes();
                        let mut out = vec![
                            frame.data[0],
                            frame.data[1],
                            0,
                            i.saturating_sub(1) as u8,
                            (MANUFACTURER >> 8) as u8,
                            MANUFACTURER as u8,
                            (s.device_type >> 8) as u8,
                            s.device_type as u8,
                            id[1],
                            id[2],
                            id[3],
                            7,
                        ];
                        out.extend(latin1(&w[i].long_tag, 32));
                        (RC_OK, out)
                    }
                }
            }
            77 if d.kind == Kind::Gateway => {
                drop(w);
                return self.forward(frame, status);
            }
            // Writes and commands that would change the loop or start burst mode.
            19 | 34..=37 | 40..=47 | 49 | 51..=53 | 55..=73 | 79 | 103..=109 => {
                (RC_WRITE_PROTECT, vec![])
            }
            _ => (RC_NOT_IMPLEMENTED, vec![]),
        };
        Some(ack(frame, rc, status, &data))
    }

    /// One command-9 slot (without the code): classification, unit, value, status.
    fn device_variable(&self, d: &Ident, values: &[f32], code: u8) -> [u8; 7] {
        let (class, unit, value, ok) = match code {
            0..=7 => match d.vars.get(code as usize) {
                Some(v) => (v.class, v.unit, values[code as usize], true),
                None => (CLASS_NONE, UNIT_NONE, f32::NAN, false),
            },
            244 if !d.vars.is_empty() => (CLASS_NONE, UNIT_PCT, loop_current(d, values[0]).1, true),
            245 if !d.vars.is_empty() => (CLASS_NONE, UNIT_MA, loop_current(d, values[0]).0, true),
            246..=249 => match d.vars.get((code - 246) as usize) {
                Some(v) => (v.class, v.unit, values[(code - 246) as usize], true),
                None => (CLASS_NONE, UNIT_NONE, f32::NAN, false),
            },
            _ => (CLASS_NONE, UNIT_NONE, f32::NAN, false),
        };
        let v = value.to_be_bytes();
        // Status: process data good, limit not limited (0xC0); bad (0x00) when not there.
        [
            class,
            unit,
            v[0],
            v[1],
            v[2],
            v[3],
            if ok { 0xC0 } else { 0x00 },
        ]
    }

    /// Command 77: send a command to a sub-device (card 0, channel 0-3).
    fn forward(&self, outer: &Frame, gw_status: u8) -> Option<Vec<u8>> {
        let data = &outer.data;
        if data.len() < 4 {
            return Some(ack(outer, RC_TOO_FEW_BYTES, gw_status, &[]));
        }
        let (card, channel) = (data[0], data[1]);
        // data[2] = preamble count; then a complete frame without checksum.
        let inner = &data[3..];
        let delim = inner[0];
        let alen = if delim & 0x80 != 0 { 5 } else { 1 };
        if inner.len() < 1 + alen + 2 {
            return Some(ack(outer, RC_TOO_FEW_BYTES, gw_status, &[]));
        }
        let count = inner[1 + alen + 1] as usize;
        if inner.len() < 1 + alen + 2 + count {
            return Some(ack(outer, RC_TOO_FEW_BYTES, gw_status, &[]));
        }
        let sub = channel as usize + 1;
        if card != 0 || sub >= DEVICES.len() {
            return Some(ack(outer, RC_INVALID_SELECTION, gw_status, &[]));
        }
        let mut pdu = inner[..1 + alen + 2 + count].to_vec();
        let ck = pdu.iter().fold(0u8, |a, b| a ^ b);
        pdu.push(ck);
        let frame = parse_frame(&pdu)?;
        // It must address the device on that channel.
        if addressed(&frame) != Some(sub) {
            return Some(ack(outer, RC_INVALID_SELECTION, gw_status, &[]));
        }
        let reply = self.answer(&frame)?;
        // Answer data: card, channel, then the device's frame without its checksum.
        let mut out = vec![card, channel];
        out.extend_from_slice(&reply[..reply.len() - 1]);
        Some(ack(outer, RC_OK, gw_status, &out))
    }
}

/// HART-IP message types and IDs.
const MT_REQUEST: u8 = 0;
const MT_RESPONSE: u8 = 1;
const MT_NAK: u8 = 15;
const ID_SESSION_INITIATE: u8 = 0;
const ID_SESSION_CLOSE: u8 = 1;
const ID_KEEP_ALIVE: u8 = 2;
const ID_TOKEN_PASSING: u8 = 3;

fn header(msg_id: u8, msg_type: u8, status: u8, seq: u16, body: &[u8]) -> Vec<u8> {
    let len = (HEADER + body.len()) as u16;
    let mut out = vec![1, msg_type, msg_id, status];
    out.extend(seq.to_be_bytes());
    out.extend(len.to_be_bytes());
    out.extend_from_slice(body);
    out
}

/// What to do after answering a message.
pub enum After {
    Continue,
    /// Session initiated with this inactivity timer.
    Timer(Duration),
    Close,
}

/// Answer one HART-IP message (header + body). `None` = no answer.
pub fn handle_message(hart: &Hart, msg: &[u8]) -> (Option<Vec<u8>>, After) {
    if msg.len() < HEADER {
        return (None, After::Continue);
    }
    let (msg_type, msg_id) = (msg[1], msg[2]);
    let seq = u16::from_be_bytes([msg[4], msg[5]]);
    let body = &msg[HEADER..];
    if msg_type != MT_REQUEST {
        return (None, After::Continue);
    }
    match msg_id {
        ID_SESSION_INITIATE => {
            if body.len() < 5 {
                return (
                    Some(header(msg_id, MT_RESPONSE, RC_TOO_FEW_BYTES, seq, &[])),
                    After::Continue,
                );
            }
            let master = body[0];
            if master > 1 {
                return (
                    Some(header(msg_id, MT_RESPONSE, RC_INVALID_SELECTION, seq, body)),
                    After::Continue,
                );
            }
            let asked = u32::from_be_bytes([body[1], body[2], body[3], body[4]]);
            let granted = asked.clamp(1_000, 600_000);
            let status = if granted == asked { 0 } else { 8 }; // 8: set to nearest possible value
            let mut out = vec![master];
            out.extend(granted.to_be_bytes());
            (
                Some(header(msg_id, MT_RESPONSE, status, seq, &out)),
                After::Timer(Duration::from_millis(granted as u64)),
            )
        }
        ID_SESSION_CLOSE => (Some(header(msg_id, MT_RESPONSE, 0, seq, &[])), After::Close),
        ID_KEEP_ALIVE => (
            Some(header(msg_id, MT_RESPONSE, 0, seq, &[])),
            After::Continue,
        ),
        ID_TOKEN_PASSING => {
            let Some(frame) = parse_frame(body) else {
                return (
                    Some(header(msg_id, MT_RESPONSE, RC_TOO_FEW_BYTES, seq, &[])),
                    After::Continue,
                );
            };
            match hart.answer(&frame) {
                Some(reply) => (
                    Some(header(msg_id, MT_RESPONSE, 0, seq, &reply)),
                    After::Continue,
                ),
                // Nothing at that address: the gateway says so rather than leaving the client
                // to time out.
                None => (Some(header(msg_id, MT_NAK, 0, seq, &[])), After::Continue),
            }
        }
        _ => (Some(header(msg_id, MT_NAK, 0, seq, &[])), After::Continue),
    }
}

pub async fn serve_tcp(listener: TcpListener, guard: Arc<Guard>, hart: Arc<Hart>) {
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!("HART-IP accept: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Some(permit) = guard.admit(peer.ip()) else {
            continue;
        };
        let hart = hart.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = tokio::time::timeout(Duration::from_secs(30 * 60), session(stream, hart)).await;
        });
    }
}

async fn session(mut stream: TcpStream, hart: Arc<Hart>) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    let mut bucket = Bucket::new(20.0, 40.0);
    // Until a session is initiated a connection may idle 30 s; after, the granted timer.
    let mut idle = Duration::from_secs(30);
    let mut head = [0u8; HEADER];
    loop {
        match tokio::time::timeout(idle, stream.read_exact(&mut head)).await {
            Ok(Ok(_)) => {}
            _ => return Ok(()),
        }
        let len = u16::from_be_bytes([head[6], head[7]]) as usize;
        if head[0] == 0 || !(HEADER..=MAX_MESSAGE).contains(&len) {
            return Ok(());
        }
        let mut msg = head.to_vec();
        msg.resize(len, 0);
        match tokio::time::timeout(
            Duration::from_secs(10),
            stream.read_exact(&mut msg[HEADER..]),
        )
        .await
        {
            Ok(Ok(_)) => {}
            _ => return Ok(()),
        }
        bucket.take().await;
        let (reply, after) = handle_message(&hart, &msg);
        if let Some(reply) = reply {
            stream.write_all(&reply).await?;
        }
        match after {
            After::Continue => {}
            After::Timer(t) => idle = t,
            After::Close => return Ok(()),
        }
    }
}

pub fn udp_limits() -> UdpLimits {
    UdpLimits {
        per_ip_packets: (20.0, 40.0),
        per_ip_bytes: (4096.0, 8192.0),
        total_packets: 400.0,
        total_bytes: 131_072.0,
    }
}

/// HART-IP over UDP: every datagram is one message, answered within the UDP budget. Sessions are
/// not tracked (the answer to Session Initiate is all a client needs).
pub async fn serve_udp(socket: UdpSocket, hart: Arc<Hart>) {
    let mut limiter = UdpLimiter::new(udp_limits());
    let mut buf = [0u8; 2048];
    loop {
        let Ok((n, peer)) = socket.recv_from(&mut buf).await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let msg = &buf[..n];
        if n < HEADER || u16::from_be_bytes([msg[6], msg[7]]) as usize != n {
            continue;
        }
        let (Some(reply), _) = handle_message(&hart, msg) else {
            continue;
        };
        if limiter.allow(peer.ip(), reply.len(), Instant::now()) {
            let _ = socket.send_to(&reply, peer).await;
        }
    }
}

/// Address in logs and docs.
pub fn describe(addr: SocketAddr) -> String {
    format!(
        "HART-IP gateway + {} devices on {addr} (TCP+UDP)",
        DEVICES.len() - 1
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdu(long: bool, address: &[u8], command: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![if long { 0x82 } else { 0x02 }];
        out.extend_from_slice(address);
        out.push(command);
        out.push(data.len() as u8);
        out.extend_from_slice(data);
        let ck = out.iter().fold(0u8, |a, b| a ^ b);
        out.push(ck);
        out
    }

    fn hart() -> Arc<Hart> {
        let p = plant::shared();
        {
            let mut s = p.write().unwrap();
            s.values[plant::index_of("distribution_pressure").unwrap()] = 4.25;
            s.values[plant::index_of("fcv201_pos").unwrap()] = 62.0;
        }
        Hart::new(p, utility::shared())
    }

    #[test]
    fn packed_ascii_round_trips() {
        let p = pack_ascii("PT-501", 6);
        assert_eq!(p.len(), 6);
        assert_eq!(unpack_ascii(&p), "PT-501");
    }

    #[test]
    fn command_0_by_polling_address_and_long_address() {
        let h = hart();
        let f = parse_frame(&pdu(false, &[0x81], 0, &[])).unwrap();
        let r = h.answer(&f).unwrap();
        assert_eq!(r[0], 0x06);
        let data = &r[6..r.len() - 1];
        assert_eq!(data[0], 254);
        assert_eq!(u16::from_be_bytes([data[1], data[2]]), 0xF1A1);
        assert_eq!(data[4], 7);
        // Long address from that answer.
        let addr = [
            0x80 | (data[1] & 0x3F),
            data[2],
            data[9],
            data[10],
            data[11],
        ];
        let f = parse_frame(&pdu(true, &addr, 1, &[])).unwrap();
        let r = h.answer(&f).unwrap();
        assert_eq!(r[0], 0x86);
        let data = &r[10..r.len() - 1];
        assert_eq!(data[0], UNIT_BAR);
        assert_eq!(
            f32::from_be_bytes([data[1], data[2], data[3], data[4]]),
            4.25
        );
        // Nothing at polling address 9.
        assert!(
            h.answer(&parse_frame(&pdu(false, &[0x89], 0, &[])).unwrap())
                .is_none()
        );
    }

    #[test]
    fn loop_current_and_command_9() {
        let h = hart();
        let r = h
            .answer(&parse_frame(&pdu(false, &[0x84], 2, &[])).unwrap())
            .unwrap();
        let data = &r[6..r.len() - 1];
        let ma = f32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        assert!((ma - (4.0 + 16.0 * 0.62)).abs() < 0.01, "{ma}");
        let r = h
            .answer(&parse_frame(&pdu(false, &[0x84], 9, &[246, 247, 7])).unwrap())
            .unwrap();
        let data = &r[6..r.len() - 1];
        assert_eq!(data.len(), 1 + 3 * 8 + 4);
        assert_eq!(data[1], 246);
        assert_eq!(data[3], UNIT_PCT);
        assert_eq!(data[8], 0xC0);
        assert_eq!(data[1 + 16], 7);
        assert_eq!(data[1 + 16 + 7], 0x00, "no variable 7");
    }

    #[test]
    fn sandbox_writes_and_refused_writes() {
        let h = hart();
        let tag = pack_ascii("MY-TAG", 6);
        let mut d = tag.clone();
        d.extend(pack_ascii("HELLO", 12));
        d.extend([1, 1, 126]);
        let r = h
            .answer(&parse_frame(&pdu(false, &[0x82], 18, &d)).unwrap())
            .unwrap();
        assert_eq!(r[4], RC_OK);
        let r = h
            .answer(&parse_frame(&pdu(false, &[0x82], 13, &[])).unwrap())
            .unwrap();
        assert_eq!(unpack_ascii(&r[6..12]), "MY-TAG");
        assert_eq!(r[5] & 0x40, 0x40, "configuration changed");
        // Command 11 finds the new tag.
        let r = h.answer(&parse_frame(&pdu(true, &[0x80, 0, 0, 0, 0], 11, &tag)).unwrap());
        assert!(r.is_some());
        h.reset_sandbox();
        let r = h
            .answer(&parse_frame(&pdu(false, &[0x82], 13, &[])).unwrap())
            .unwrap();
        assert_eq!(unpack_ascii(&r[6..12]), "TT-110");
        let r = h
            .answer(&parse_frame(&pdu(false, &[0x82], 6, &[5, 0])).unwrap())
            .unwrap();
        assert_eq!(r[4], RC_WRITE_PROTECT);
    }

    #[test]
    fn gateway_forwards_command_77() {
        let h = hart();
        // Card 0, channel 3 (FV-320 at polling address 4), 5 preambles, short frame cmd 1.
        let inner = [0x02u8, 0x84, 1, 0];
        let mut d = vec![0, 3, 5];
        d.extend_from_slice(&inner);
        let r = h
            .answer(&parse_frame(&pdu(false, &[0x80], 77, &d)).unwrap())
            .unwrap();
        assert_eq!(r[4], RC_OK);
        let data = &r[6..r.len() - 1];
        assert_eq!(&data[..2], &[0, 3]);
        assert_eq!(data[2], 0x06);
        assert_eq!(data[4], 1);
        let unit = data[8];
        assert_eq!(unit, UNIT_PCT);
    }

    #[test]
    fn hart_ip_session_and_pdu() {
        let h = hart();
        let mut init = vec![1, 0, 0, 0, 0, 7, 0, 13, 1];
        init.extend(60_000u32.to_be_bytes());
        let (r, after) = handle_message(&h, &init);
        let r = r.unwrap();
        assert_eq!(&r[..4], &[1, 1, 0, 0]);
        assert_eq!(u16::from_be_bytes([r[4], r[5]]), 7);
        assert!(matches!(after, After::Timer(t) if t == Duration::from_secs(60)));
        let p = pdu(false, &[0x80], 0, &[]);
        let mut msg = vec![1, 0, 3, 0, 0, 8];
        msg.extend(((HEADER + p.len()) as u16).to_be_bytes());
        msg.extend(p);
        let (r, _) = handle_message(&h, &msg);
        let r = r.unwrap();
        assert_eq!(r[1], MT_RESPONSE);
        assert_eq!(u16::from_be_bytes([r[6], r[7]]) as usize, r.len());
        let f = &r[HEADER..];
        assert_eq!(f[0], 0x06);
        assert_eq!(f[2], 0);
    }
}
