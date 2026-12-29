//! The public Modbus TCP server. A small MBAP loop rather than a general slave: the plant's
//! registers are read-only, writes only land in the sandbox (reset on a timer), and every
//! connection is admitted, rate-limited and timed out.
//!
//! Map (any unit id; holding FC03 and input FC04 read the same image):
//! - 0..=93     plant tags, float32 big-endian (high word first), `2 * tag index`, read-only
//! - 100        heartbeat, uint16, +1 per second
//! - 101        seconds until the sandbox resets, uint16
//! - 102..=103  Unix time, uint32 (high word first)
//! - 104        1 while the values come from the demo plant, 0 on the built-in simulation
//! - 200..=246  plant tags as int16 × 10 (saturating), `200 + tag index`, read-only
//! - 1000..=1099 sandbox registers, read/write (FC06/FC16), reset to 0 every sandbox period
//! - coils 0..=63 sandbox coils, read/write (FC01/FC05/FC15), reset with the sandbox
//! - discrete inputs 0..: the plant's on/off tags in tag order (FC02), read-only
//!
//! Unmapped addresses below 1100 read as 0; anything from 1100 up is Illegal Data Address.
//! FC43/14 (Read Device Identification) answers vendor, product code and revision.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::guard::{Bucket, Guard, Permit};
use crate::plant::{self, N, Shared, TAGS};

pub const SANDBOX_REGS_START: u16 = 1000;
pub const SANDBOX_REGS: usize = 100;
pub const SANDBOX_COILS: usize = 64;
const MAP_END: u16 = 1100;

const IDLE: Duration = Duration::from_secs(60);
const LIFETIME: Duration = Duration::from_secs(30 * 60);
const REQUESTS_PER_SECOND: f64 = 20.0;
const BURST: f64 = 40.0;

const ILLEGAL_FUNCTION: u8 = 1;
const ILLEGAL_ADDRESS: u8 = 2;
const ILLEGAL_VALUE: u8 = 3;

pub struct Sandbox {
    pub regs: [u16; SANDBOX_REGS],
    pub coils: [bool; SANDBOX_COILS],
}

impl Sandbox {
    pub fn new() -> Self {
        Self {
            regs: [0; SANDBOX_REGS],
            coils: [false; SANDBOX_COILS],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

pub struct Ctx {
    pub plant: Shared,
    pub sandbox: Arc<Mutex<Sandbox>>,
    pub reset_period: u64,
    pub version: &'static str,
}

pub async fn serve(listener: TcpListener, guard: Arc<Guard>, ctx: Arc<Ctx>) {
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!("modbus accept: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Some(permit) = guard.admit(peer.ip()) else {
            drop(stream);
            continue;
        };
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(LIFETIME, connection(stream, peer, permit, ctx)).await;
        });
    }
}

async fn connection(mut stream: TcpStream, peer: SocketAddr, _permit: Permit, ctx: Arc<Ctx>) {
    let _ = stream.set_nodelay(true);
    let mut bucket = Bucket::new(REQUESTS_PER_SECOND, BURST);
    let mut header = [0u8; 7];
    let mut pdu = [0u8; 253];
    loop {
        match tokio::time::timeout(IDLE, stream.read_exact(&mut header)).await {
            Ok(Ok(_)) => {}
            _ => break,
        }
        let protocol = u16::from_be_bytes([header[2], header[3]]);
        let length = u16::from_be_bytes([header[4], header[5]]) as usize;
        if protocol != 0 || !(2..=254).contains(&length) {
            tracing::debug!("{peer}: not Modbus TCP, closing");
            break;
        }
        let pdu = &mut pdu[..length - 1];
        match tokio::time::timeout(Duration::from_secs(5), stream.read_exact(pdu)).await {
            Ok(Ok(_)) => {}
            _ => break,
        }
        bucket.take().await;
        let reply = handle(pdu, &ctx);
        let mut frame = Vec::with_capacity(7 + reply.len());
        frame.extend_from_slice(&header[..4]);
        frame.extend_from_slice(&((reply.len() + 1) as u16).to_be_bytes());
        frame.push(header[6]);
        frame.extend_from_slice(&reply);
        if stream.write_all(&frame).await.is_err() {
            break;
        }
    }
}

fn exception(function: u8, code: u8) -> Vec<u8> {
    vec![function | 0x80, code]
}

fn u16_at(pdu: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*pdu.get(at)?, *pdu.get(at + 1)?]))
}

/// One request PDU to its response PDU.
pub fn handle(pdu: &[u8], ctx: &Ctx) -> Vec<u8> {
    let function = pdu[0];
    match function {
        1 | 2 => read_bits(function, pdu, ctx),
        3 | 4 => read_registers(function, pdu, ctx),
        5 => {
            let (Some(addr), Some(value)) = (u16_at(pdu, 1), u16_at(pdu, 3)) else {
                return exception(function, ILLEGAL_VALUE);
            };
            let on = match value {
                0xFF00 => true,
                0x0000 => false,
                _ => return exception(function, ILLEGAL_VALUE),
            };
            if addr as usize >= SANDBOX_COILS {
                return exception(function, ILLEGAL_ADDRESS);
            }
            ctx.sandbox.lock().unwrap().coils[addr as usize] = on;
            pdu[..5].to_vec()
        }
        6 => {
            let (Some(addr), Some(value)) = (u16_at(pdu, 1), u16_at(pdu, 3)) else {
                return exception(function, ILLEGAL_VALUE);
            };
            match sandbox_index(addr, 1) {
                Some(i) => {
                    ctx.sandbox.lock().unwrap().regs[i] = value;
                    pdu[..5].to_vec()
                }
                None => exception(function, ILLEGAL_ADDRESS),
            }
        }
        15 => {
            let (Some(addr), Some(qty)) = (u16_at(pdu, 1), u16_at(pdu, 3)) else {
                return exception(function, ILLEGAL_VALUE);
            };
            let bytes = *pdu.get(5).unwrap_or(&0) as usize;
            if !(1..=0x07B0).contains(&qty)
                || bytes != (qty as usize).div_ceil(8)
                || pdu.len() < 6 + bytes
            {
                return exception(function, ILLEGAL_VALUE);
            }
            if addr as usize + qty as usize > SANDBOX_COILS {
                return exception(function, ILLEGAL_ADDRESS);
            }
            let mut sandbox = ctx.sandbox.lock().unwrap();
            for i in 0..qty as usize {
                sandbox.coils[addr as usize + i] = pdu[6 + i / 8] >> (i % 8) & 1 == 1;
            }
            pdu[..5].to_vec()
        }
        16 => {
            let (Some(addr), Some(qty)) = (u16_at(pdu, 1), u16_at(pdu, 3)) else {
                return exception(function, ILLEGAL_VALUE);
            };
            let bytes = *pdu.get(5).unwrap_or(&0) as usize;
            if !(1..=123).contains(&qty) || bytes != qty as usize * 2 || pdu.len() < 6 + bytes {
                return exception(function, ILLEGAL_VALUE);
            }
            let Some(start) = sandbox_index(addr, qty) else {
                return exception(function, ILLEGAL_ADDRESS);
            };
            let mut sandbox = ctx.sandbox.lock().unwrap();
            for i in 0..qty as usize {
                sandbox.regs[start + i] = u16::from_be_bytes([pdu[6 + 2 * i], pdu[7 + 2 * i]]);
            }
            pdu[..5].to_vec()
        }
        43 if pdu.get(1) == Some(&14) => device_identification(pdu, ctx),
        _ => exception(function, ILLEGAL_FUNCTION),
    }
}

fn sandbox_index(addr: u16, qty: u16) -> Option<usize> {
    let start = addr.checked_sub(SANDBOX_REGS_START)? as usize;
    (start + qty as usize <= SANDBOX_REGS).then_some(start)
}

fn digital_tags() -> impl Iterator<Item = usize> {
    TAGS.iter()
        .enumerate()
        .filter(|(_, t)| t.digital)
        .map(|(i, _)| i)
}

#[cfg(test)]
pub fn discrete_input_count() -> usize {
    digital_tags().count()
}

fn read_bits(function: u8, pdu: &[u8], ctx: &Ctx) -> Vec<u8> {
    let (Some(addr), Some(qty)) = (u16_at(pdu, 1), u16_at(pdu, 3)) else {
        return exception(function, ILLEGAL_VALUE);
    };
    if !(1..=2000).contains(&qty) {
        return exception(function, ILLEGAL_VALUE);
    }
    let bits: Vec<bool> = if function == 1 {
        ctx.sandbox.lock().unwrap().coils.to_vec()
    } else {
        let snap = ctx.plant.read().unwrap();
        digital_tags().map(|i| snap.values[i] >= 0.5).collect()
    };
    let (start, end) = (addr as usize, addr as usize + qty as usize);
    if end > bits.len() {
        return exception(function, ILLEGAL_ADDRESS);
    }
    let mut out = vec![function, (qty as usize).div_ceil(8) as u8];
    out.resize(2 + (qty as usize).div_ceil(8), 0);
    for (i, bit) in bits[start..end].iter().enumerate() {
        if *bit {
            out[2 + i / 8] |= 1 << (i % 8);
        }
    }
    out
}

fn read_registers(function: u8, pdu: &[u8], ctx: &Ctx) -> Vec<u8> {
    let (Some(addr), Some(qty)) = (u16_at(pdu, 1), u16_at(pdu, 3)) else {
        return exception(function, ILLEGAL_VALUE);
    };
    if !(1..=125).contains(&qty) {
        return exception(function, ILLEGAL_VALUE);
    }
    if addr as u32 + qty as u32 > MAP_END as u32 {
        return exception(function, ILLEGAL_ADDRESS);
    }
    let image = Image::take(ctx);
    let mut out = Vec::with_capacity(2 + 2 * qty as usize);
    out.push(function);
    out.push((qty * 2) as u8);
    for a in addr..addr + qty {
        out.extend_from_slice(&image.word(a).to_be_bytes());
    }
    out
}

/// A consistent copy of everything a register read may cover.
struct Image {
    values: [f32; N],
    live: bool,
    heartbeat: u32,
    reset_in: u64,
    now: u64,
    sandbox: [u16; SANDBOX_REGS],
}

impl Image {
    fn take(ctx: &Ctx) -> Self {
        let snap = ctx.plant.read().unwrap();
        Self {
            values: snap.values,
            live: snap.live,
            heartbeat: snap.heartbeat,
            reset_in: plant::reset_in(ctx.reset_period),
            now: plant::unix_secs(),
            sandbox: ctx.sandbox.lock().unwrap().regs,
        }
    }

    fn word(&self, a: u16) -> u16 {
        let a = a as usize;
        match a {
            _ if a < 2 * N => {
                let bits = self.values[a / 2].to_bits();
                if a % 2 == 0 {
                    (bits >> 16) as u16
                } else {
                    bits as u16
                }
            }
            100 => self.heartbeat as u16,
            101 => self.reset_in.min(u16::MAX as u64) as u16,
            102 => (self.now >> 16) as u16,
            103 => self.now as u16,
            104 => self.live as u16,
            _ if (200..200 + N).contains(&a) => {
                let scaled = (self.values[a - 200] as f64 * 10.0).round();
                scaled.clamp(i16::MIN as f64, i16::MAX as f64) as i16 as u16
            }
            _ if (SANDBOX_REGS_START as usize..SANDBOX_REGS_START as usize + SANDBOX_REGS)
                .contains(&a) =>
            {
                self.sandbox[a - SANDBOX_REGS_START as usize]
            }
            _ => 0,
        }
    }
}

fn device_identification(pdu: &[u8], ctx: &Ctx) -> Vec<u8> {
    let code = *pdu.get(2).unwrap_or(&0);
    if !(1..=4).contains(&code) {
        return exception(43, ILLEGAL_VALUE);
    }
    let objects: [(u8, &str); 5] = [
        (0, "Voltrus"),
        (1, "VOLTRUS-TEST-SERVER"),
        (2, ctx.version),
        (3, "https://voltrus.id/test-servers/"),
        (4, "Voltrus public Modbus TCP test server"),
    ];
    let wanted: Vec<&(u8, &str)> = match code {
        1 => objects[..3].iter().collect(),
        2 | 3 => objects.iter().collect(),
        _ => {
            let id = *pdu.get(3).unwrap_or(&0);
            match objects.iter().find(|(o, _)| *o == id) {
                Some(o) => vec![o],
                None => return exception(43, ILLEGAL_ADDRESS),
            }
        }
    };
    let mut out = vec![43, 14, code, 0x83, 0, 0, wanted.len() as u8];
    for (id, text) in wanted {
        out.push(*id);
        out.push(text.len() as u8);
        out.extend_from_slice(text.as_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx {
            plant: plant::shared(),
            sandbox: Arc::new(Mutex::new(Sandbox::new())),
            reset_period: 300,
            version: "t",
        }
    }

    #[test]
    fn plant_registers_are_read_only() {
        let c = ctx();
        assert_eq!(handle(&[6, 0, 0, 0, 1], &c), vec![0x86, ILLEGAL_ADDRESS]);
        assert_eq!(
            handle(&[16, 0, 2, 0, 1, 2, 0, 1], &c),
            vec![0x90, ILLEGAL_ADDRESS]
        );
        assert_eq!(
            handle(&[16, 3, 0xE7, 0, 2, 4, 0, 1, 0, 2], &c),
            vec![0x90, ILLEGAL_ADDRESS],
            "999..1000 straddles"
        );
    }

    #[test]
    fn sandbox_takes_writes_and_reads_back() {
        let c = ctx();
        assert_eq!(
            handle(&[6, 0x03, 0xE8, 0x12, 0x34], &c),
            vec![6, 0x03, 0xE8, 0x12, 0x34]
        );
        assert_eq!(
            handle(&[16, 0x04, 0x4A, 0, 2, 4, 0, 7, 0, 8], &c),
            vec![16, 0x04, 0x4A, 0, 2]
        );
        assert_eq!(handle(&[3, 0x03, 0xE8, 0, 1], &c), vec![3, 2, 0x12, 0x34]);
        assert_eq!(handle(&[3, 0x04, 0x4A, 0, 2], &c), vec![3, 4, 0, 7, 0, 8]);
        c.sandbox.lock().unwrap().reset();
        assert_eq!(handle(&[3, 0x03, 0xE8, 0, 1], &c), vec![3, 2, 0, 0]);
    }

    #[test]
    fn coils_and_discrete_inputs() {
        let c = ctx();
        assert_eq!(handle(&[5, 0, 3, 0xFF, 0], &c), vec![5, 0, 3, 0xFF, 0]);
        assert_eq!(handle(&[1, 0, 0, 0, 8], &c), vec![1, 1, 0b0000_1000]);
        assert_eq!(
            handle(&[15, 0, 8, 0, 3, 1, 0b101], &c),
            vec![15, 0, 8, 0, 3]
        );
        assert_eq!(handle(&[1, 0, 8, 0, 3], &c), vec![1, 1, 0b101]);
        assert_eq!(
            handle(&[5, 0, 64, 0xFF, 0], &c),
            vec![0x85, ILLEGAL_ADDRESS]
        );
        let di = discrete_input_count() as u16;
        assert_eq!(handle(&[2, 0, 0, 0, di as u8], &c)[0], 2);
        assert_eq!(
            handle(&[2, 0, 0, 0, di as u8 + 1], &c),
            vec![0x82, ILLEGAL_ADDRESS]
        );
    }

    #[test]
    fn floats_status_and_limits() {
        let c = ctx();
        c.plant.write().unwrap().values[0] = 1234.5;
        let r = handle(&[3, 0, 0, 0, 2], &c);
        assert_eq!(
            f32::from_bits(u32::from_be_bytes([r[2], r[3], r[4], r[5]])),
            1234.5
        );
        let r = handle(&[4, 0, 200, 0, 1], &c);
        assert_eq!(i16::from_be_bytes([r[2], r[3]]), 12345);
        assert_eq!(handle(&[3, 0, 0, 0, 126], &c), vec![0x83, ILLEGAL_VALUE]);
        assert_eq!(
            handle(&[3, 0x04, 0x4C, 0, 1], &c),
            vec![0x83, ILLEGAL_ADDRESS],
            "1100"
        );
        assert_eq!(
            handle(&[3, 0, 94, 0, 125], &c).len(),
            252,
            "gap reads as zeros"
        );
        assert_eq!(handle(&[8, 0, 0, 0, 0], &c), vec![0x88, ILLEGAL_FUNCTION]);
    }

    #[test]
    fn device_identification_basic() {
        let c = ctx();
        let r = handle(&[43, 14, 1, 0], &c);
        assert_eq!(&r[..7], &[43, 14, 1, 0x83, 0, 0, 3]);
        assert_eq!(&r[7..9], &[0, 7]);
        assert_eq!(&r[9..16], b"Voltrus");
    }
}
