//! Binary logs: Vector BLF, and pcap / pcapng captures of a SocketCAN interface (Wireshark, tcpdump).

use std::io::Read;

use crate::error::CanError;
use crate::frame::{CanFrame, Direction, FD_LENGTHS};
use crate::log::{LogFormat, LogRecord, ParsedLog, days_from_civil};

/// Reads `b` when it is one of the binary formats; `None` when it is not (then it is text).
pub(crate) fn parse(b: &[u8]) -> Option<Result<ParsedLog, CanError>> {
    if b.starts_with(b"LOGG") {
        return Some(Out::new(LogFormat::Blf).read(b, blf));
    }
    let magic = b.get(..4)?;
    if matches!(magic, [0xA1, 0xB2, 0xC3, 0xD4] | [0xD4, 0xC3, 0xB2, 0xA1] | [0xA1, 0xB2, 0x3C, 0x4D] | [0x4D, 0x3C, 0xB2, 0xA1]) {
        return Some(Out::new(LogFormat::Pcap).read(b, pcap));
    }
    if magic == [0x0A, 0x0D, 0x0D, 0x0A] {
        return Some(Out::new(LogFormat::Pcap).read(b, pcapng));
    }
    None
}

struct Out(ParsedLog);

impl Out {
    fn new(format: LogFormat) -> Out {
        Out(ParsedLog { format, records: Vec::new(), bad_lines: 0, bad_examples: Vec::new(), error_frames: 0, synthesized_times: 0, truncated_last_line: false, markers: Vec::new() })
    }

    /// `f` returns false when the file ends in the middle of something.
    fn read(mut self, b: &[u8], f: fn(&mut Out, &[u8]) -> Result<bool, String>) -> Result<ParsedLog, CanError> {
        let name = self.0.format.name();
        self.0.truncated_last_line = !f(&mut self, b).map_err(|e| CanError::Unsupported(format!("This {name} file could not be read: {e}.")))?;
        if self.0.records.is_empty() {
            return Err(CanError::Unsupported(format!("The {name} file has no CAN frames.")));
        }
        Ok(self.0)
    }

    fn push(&mut self, ts_us: u64, channel: Option<u32>, dir: Direction, frame: Result<CanFrame, CanError>) {
        match frame {
            Ok(frame) => self.0.records.push(LogRecord { ts_us, iface: channel.map(|c| format!("can{c}")).unwrap_or_default(), dir, frame }),
            Err(e) => {
                self.0.bad_lines += 1;
                if self.0.bad_examples.len() < 5 {
                    self.0.bad_examples.push((self.0.records.len() + self.0.bad_lines, e.to_string()));
                }
            }
        }
    }
}

fn u16_le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_le(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

// ── Vector BLF ──

/// A container never unpacks to more than this (Vector writes 128 KiB ones).
const MAX_CONTAINER: u64 = 64 * 1024 * 1024;

fn blf(out: &mut Out, b: &[u8]) -> Result<bool, String> {
    let head = u32_le(b, 4).ok_or("the header is cut off")? as usize;
    // SYSTEMTIME of the measurement start: year, month, weekday, day, hour, minute, second, ms.
    let t = |i: usize| u16_le(b, 40 + i * 2).unwrap_or(0) as u64;
    let start = days_from_civil(t(0) as i64, t(1) as u32, t(3) as u32)
        .and_then(|d| u64::try_from(d).ok())
        .map(|d| ((d * 24 + t(4)) * 3600 + t(5) * 60 + t(6)) * 1_000_000 + t(7) * 1000)
        .unwrap_or(0);
    let mut pos = head;
    // Objects run over the end of a container into the next one.
    let mut data: Vec<u8> = Vec::new();
    while pos + 16 <= b.len() {
        if &b[pos..pos + 4] != b"LOBJ" {
            return Err(format!("no object at byte {pos}"));
        }
        let size = u32_le(b, pos + 8).unwrap_or(0) as usize;
        let kind = u32_le(b, pos + 12).unwrap_or(0);
        if size < 16 {
            return Err(format!("bad object size at byte {pos}"));
        }
        let Some(obj) = b.get(pos..pos + size) else { return Ok(false) };
        if kind == 10 {
            let method = u16_le(obj, 16).ok_or("bad container")?;
            let body = obj.get(32..).ok_or("bad container")?;
            match method {
                0 => data.extend_from_slice(body),
                2 => {
                    let mut z = flate2::read::ZlibDecoder::new(body).take(MAX_CONTAINER);
                    z.read_to_end(&mut data).map_err(|e| format!("damaged compressed data: {e}"))?;
                }
                m => return Err(format!("unknown compression {m}")),
            }
            let used = blf_objects(out, &data, start);
            data.drain(..used);
        } else {
            blf_object(out, obj, kind, start);
        }
        pos += size + size % 4;
    }
    Ok(data.len() < 16 && pos >= b.len())
}

/// Reads the whole objects in `d`; returns how many bytes they took.
fn blf_objects(out: &mut Out, d: &[u8], start: u64) -> usize {
    let mut pos = 0;
    loop {
        // Objects are padded to 4 bytes, but not always by the same rule: look for the next one nearby.
        let Some(skip) = (0..8).find(|s| d.get(pos + s..pos + s + 4) == Some(b"LOBJ")) else {
            return if d.len() >= pos + 12 { d.len() } else { pos };
        };
        let at = pos + skip;
        let (Some(size), Some(kind)) = (u32_le(d, at + 8), u32_le(d, at + 12)) else { return at };
        let Some(obj) = d.get(at..at + (size as usize).max(16)) else { return at };
        blf_object(out, obj, kind, start);
        pos = at + obj.len();
    }
}

fn blf_object(out: &mut Out, o: &[u8], kind: u32, start: u64) {
    if matches!(kind, 2 | 73 | 104) {
        out.0.error_frames += 1;
        return;
    }
    if !matches!(kind, 1 | 86 | 100 | 101) {
        return;
    }
    let read = || -> Option<(u64, u16, Direction, Result<CanFrame, CanError>)> {
        let head = u16_le(o, 4)? as usize;
        let stamp = u64_le(o, 24)?;
        // Flag 1: units of 10 µs; 2: nanoseconds.
        let ts = start.saturating_add(if u32_le(o, 16)? == 1 { stamp.saturating_mul(10) } else { stamp / 1000 });
        let p = o.get(head..)?;
        let (raw, dlc, channel, tx, rtr, fd, brs, esi, data);
        if kind == 101 {
            let flags = u32_le(p, 12)?;
            (raw, dlc, channel, tx, rtr) = (u32_le(p, 4)?, p[1], p[0] as u16, *p.get(34)? == 1, flags & 0x10 != 0);
            (fd, brs, esi) = (flags & 0x1000 != 0, flags & 0x2000 != 0, flags & 0x4000 != 0);
            data = p.get(40..40 + p[2] as usize)?;
        } else {
            let flags = *p.get(2)?;
            (raw, dlc, channel, tx, rtr) = (u32_le(p, 4)?, *p.get(3)?, u16_le(p, 0)?, flags & 1 != 0, flags & 0x80 != 0);
            if kind == 100 {
                let f = *p.get(13)?;
                (fd, brs, esi) = (f & 1 != 0, f & 2 != 0, f & 4 != 0);
                data = p.get(20..20 + (*p.get(14)? as usize).min(64))?;
            } else {
                (fd, brs, esi) = (false, false, false);
                data = p.get(8..8 + (dlc as usize).min(8))?;
            }
        }
        let (id, extended) = (raw & 0x1FFF_FFFF, raw & 0x8000_0000 != 0);
        let frame = if rtr {
            CanFrame::remote(id, extended, dlc.min(8))
        } else if fd {
            CanFrame::fd(id, extended, brs, data).map(|mut f| {
                f.esi = esi;
                f
            })
        } else {
            CanFrame::with_ext(id, extended, data)
        };
        Some((ts, channel, if tx { Direction::Tx } else { Direction::Rx }, frame))
    };
    match read() {
        Some((ts, ch, dir, f)) => out.push(ts, Some(ch as u32), dir, f),
        None => out.push(0, None, Direction::Rx, Err(CanError::Frame("a frame that is cut off".into()))),
    }
}

// ── pcap ──

const LINKTYPE_CAN_SOCKETCAN: u32 = 227;
/// "Linux cooked" captures of the `any` interface; CAN packets in them have ARPHRD type 280.
const LINKTYPE_LINUX_SLL: u32 = 113;
const NOT_CAN: &str = "it is not a capture of a CAN interface";

/// Reads integers in the byte order of the file.
#[derive(Clone, Copy)]
struct Order(bool);

impl Order {
    fn u16(self, b: &[u8], at: usize) -> Option<u16> {
        let v: [u8; 2] = b.get(at..at + 2)?.try_into().ok()?;
        Some(if self.0 { u16::from_be_bytes(v) } else { u16::from_le_bytes(v) })
    }
    fn u32(self, b: &[u8], at: usize) -> Option<u32> {
        let v: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
        Some(if self.0 { u32::from_be_bytes(v) } else { u32::from_le_bytes(v) })
    }
}

/// One captured SocketCAN frame (`struct can_frame` or `canfd_frame`, the identifier in network order).
fn socketcan(out: &mut Out, link: u32, ts: u64, iface: Option<u32>, p: &[u8]) {
    let (p, tx) = if link == LINKTYPE_LINUX_SLL {
        if p.get(2..4) != Some(&[0x01, 0x18]) {
            return;
        }
        (&p[p.len().min(16)..], p[1] == 4)
    } else {
        (p, false)
    };
    if p.len() < 8 {
        out.push(ts, iface, Direction::Rx, Err(CanError::Frame("a packet that is cut off".into())));
        return;
    }
    let raw = u32::from_be_bytes([p[0], p[1], p[2], p[3]]);
    if raw & 0x2000_0000 != 0 {
        out.0.error_frames += 1;
        return;
    }
    let extended = raw & 0x8000_0000 != 0;
    let id = raw & if extended { 0x1FFF_FFFF } else { 0x7FF };
    let len = p[4] as usize;
    let fd = p.len() == 72 || p[5] & 4 != 0;
    let frame = if raw & 0x4000_0000 != 0 {
        CanFrame::remote(id, extended, len.min(8) as u8)
    } else {
        let len = if fd { FD_LENGTHS.iter().copied().find(|l| *l >= len).unwrap_or(64) } else { len.min(8) };
        match p.get(8..8 + len) {
            None => Err(CanError::Frame("a packet that is cut off".into())),
            Some(d) if fd => CanFrame::fd(id, extended, p[5] & 1 != 0, d).map(|mut f| {
                f.esi = p[5] & 2 != 0;
                f
            }),
            Some(d) => CanFrame::with_ext(id, extended, d),
        }
    };
    out.push(ts, iface, if tx { Direction::Tx } else { Direction::Rx }, frame);
}

fn pcap(out: &mut Out, b: &[u8]) -> Result<bool, String> {
    let o = Order(b[0] == 0xA1);
    let nanos = b[..4].contains(&0x4D);
    let link = o.u32(b, 20).ok_or("the header is cut off")? & 0x0FFF_FFFF;
    if link != LINKTYPE_CAN_SOCKETCAN && link != LINKTYPE_LINUX_SLL {
        return Err(NOT_CAN.into());
    }
    let mut pos = 24;
    while pos < b.len() {
        let (Some(s), Some(f), Some(len)) = (o.u32(b, pos), o.u32(b, pos + 4), o.u32(b, pos + 8)) else { return Ok(false) };
        let Some(p) = b.get(pos + 16..pos + 16 + len as usize) else { return Ok(false) };
        socketcan(out, link, s as u64 * 1_000_000 + if nanos { f / 1000 } else { f } as u64, None, p);
        pos += 16 + len as usize;
    }
    Ok(true)
}

fn pcapng(out: &mut Out, b: &[u8]) -> Result<bool, String> {
    let mut o = Order(false);
    // Link type and timestamp units per second of each interface.
    let mut ifaces: Vec<(u32, u64)> = Vec::new();
    let mut can = false;
    let mut pos = 0;
    while pos + 12 <= b.len() {
        if b[pos..pos + 4] == [0x0A, 0x0D, 0x0D, 0x0A] {
            o = Order(b[pos + 8] == 0x1A);
            ifaces.clear();
        }
        let kind = o.u32(b, pos).unwrap_or(0);
        let size = o.u32(b, pos + 4).unwrap_or(0) as usize;
        if size < 12 || size % 4 != 0 {
            return Err(format!("bad block size at byte {pos}"));
        }
        let Some(block) = b.get(pos + 8..pos + size - 4) else { return if can { Ok(false) } else { Err(NOT_CAN.into()) } };
        match kind {
            1 => {
                let link = o.u16(block, 0).unwrap_or(0) as u32;
                can |= link == LINKTYPE_CAN_SOCKETCAN || link == LINKTYPE_LINUX_SLL;
                ifaces.push((link, pcapng_units(o, block)));
            }
            6 => {
                let (Some(i), Some(hi), Some(lo), Some(len)) = (o.u32(block, 0), o.u32(block, 4), o.u32(block, 8), o.u32(block, 12)) else {
                    return Err(format!("bad packet at byte {pos}"));
                };
                if let (Some(&(link, units)), Some(p)) = (ifaces.get(i as usize), block.get(20..20 + len as usize))
                    && (link == LINKTYPE_CAN_SOCKETCAN || link == LINKTYPE_LINUX_SLL)
                {
                    let t = (hi as u64) << 32 | lo as u64;
                    socketcan(out, link, (t as u128 * 1_000_000 / units as u128) as u64, Some(i), p);
                }
            }
            _ => {}
        }
        pos += size;
    }
    if can { Ok(pos == b.len()) } else { Err(NOT_CAN.into()) }
}

/// Timestamp units per second of an interface (option 9, `if_tsresol`); microseconds by default.
fn pcapng_units(o: Order, block: &[u8]) -> u64 {
    let mut at = 8;
    while let (Some(code), Some(len)) = (o.u16(block, at), o.u16(block, at + 2)) {
        if code == 0 {
            break;
        }
        if code == 9
            && let Some(&r) = block.get(at + 4)
        {
            let n = (r & 0x7F) as u32;
            return if r & 0x80 != 0 { 1u64.checked_shl(n) } else { 10u64.checked_pow(n) }.filter(|u| *u > 0).unwrap_or(1_000_000);
        }
        at += 4 + (len as usize).next_multiple_of(4);
    }
    1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::parse_log_bytes;
    use std::io::Write;

    fn object(kind: u32, flags: u32, stamp: u64, body: &[u8]) -> Vec<u8> {
        let mut o = b"LOBJ".to_vec();
        o.extend(32u16.to_le_bytes());
        o.extend(1u16.to_le_bytes());
        o.extend((32 + body.len() as u32).to_le_bytes());
        o.extend(kind.to_le_bytes());
        o.extend(flags.to_le_bytes());
        o.extend([0; 4]);
        o.extend(stamp.to_le_bytes());
        o.extend(body);
        o.resize(o.len().next_multiple_of(4), 0);
        o
    }

    fn container(method: u16, raw: &[u8]) -> Vec<u8> {
        let body = if method == 2 {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(raw).unwrap();
            z.finish().unwrap()
        } else {
            raw.to_vec()
        };
        let mut o = b"LOBJ".to_vec();
        o.extend(16u16.to_le_bytes());
        o.extend(1u16.to_le_bytes());
        o.extend((32 + body.len() as u32).to_le_bytes());
        o.extend(10u32.to_le_bytes());
        o.extend(method.to_le_bytes());
        o.extend([0; 6]);
        o.extend((raw.len() as u32).to_le_bytes());
        o.extend([0; 4]);
        let size = 32 + body.len();
        o.extend(body);
        o.resize(size + size % 4, 0);
        o
    }

    fn blf_file(containers: &[Vec<u8>]) -> Vec<u8> {
        let mut f = b"LOGG".to_vec();
        f.extend(144u32.to_le_bytes());
        f.resize(40, 0);
        for v in [2026u16, 12, 3, 30, 10, 0, 1, 500] {
            f.extend(v.to_le_bytes());
        }
        f.resize(144, 0);
        containers.iter().for_each(|c| f.extend(c));
        f
    }

    #[test]
    fn blf_all_frame_types() {
        let mut objs = object(1, 2, 1_500_000, &[1, 0, 1, 3, 0x23, 1, 0, 0, 0xAA, 0xBB, 0xCC, 0, 0, 0, 0, 0]);
        objs.extend(object(86, 1, 200, &[2, 0, 0x80, 8, 0, 0xF1, 0xFE, 0x98, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        objs.extend(object(73, 2, 0, &[0; 32]));
        let mut fd = vec![1, 0, 0, 9, 1, 2, 0, 0, 0, 0, 0, 0, 0, 3, 12, 0, 0, 0, 0, 0];
        fd.extend(0..64);
        objs.extend(object(100, 2, 3_000_000, &fd));
        let mut fd64 = vec![3, 9, 12, 0, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0x10, 0, 0];
        fd64.resize(40, 0);
        fd64[34] = 1;
        fd64.extend(0..12);
        objs.extend(object(101, 2, 4_000_000, &fd64));
        // Split in the middle of an object: the first part compressed, the second stored.
        let file = blf_file(&[container(2, &objs[..100]), container(0, &objs[100..])]);
        let p = parse_log_bytes(&file).unwrap();
        assert_eq!((p.format, p.records.len(), p.bad_lines, p.error_frames, p.truncated_last_line), (LogFormat::Blf, 4, 0, 1, false));
        let r = &p.records;
        let start = 1_798_624_801_500_000;
        assert_eq!((r[0].ts_us, r[0].frame.id, r[0].dir, r[0].frame.data.as_slice()), (start + 1500, 0x123, Direction::Tx, &[0xAA, 0xBB, 0xCC][..]));
        assert_eq!((r[1].ts_us, r[1].frame.id, r[1].frame.extended, r[1].frame.rtr, r[1].iface.as_str()), (start + 2000, 0x18FEF100, true, true, "can2"));
        assert!(r[2].frame.fd && r[2].frame.brs && !r[2].frame.esi && r[2].frame.data == (0..12).collect::<Vec<u8>>());
        assert!(r[3].frame.fd && !r[3].frame.brs && r[3].dir == Direction::Tx && r[3].frame.data.len() == 12);
        let cut = parse_log_bytes(&file[..file.len() - 20]);
        assert!(cut.is_err() || cut.unwrap().truncated_last_line);
        assert!(parse_log_bytes(b"LOGG").is_err());
        assert!(parse_log_bytes(&blf_file(&[])).is_err());
    }

    fn can_packet(id: u32, flags: u8, data: &[u8], size: usize) -> Vec<u8> {
        let mut p = id.to_be_bytes().to_vec();
        p.extend([data.len() as u8, flags, 0, 0]);
        p.extend(data);
        p.resize(size, 0);
        p
    }

    #[test]
    fn pcap_and_pcapng() {
        let packets = [can_packet(0x123, 0, &[1, 2], 16), can_packet(0x98FEF100, 1, &[7; 12], 72), can_packet(0x2000_0004, 0, &[0; 8], 16), can_packet(0x4000_0100, 0, &[], 16)];
        let mut f = vec![0xD4, 0xC3, 0xB2, 0xA1, 2, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 227, 0, 0, 0];
        for (i, p) in packets.iter().enumerate() {
            for v in [5, i as u32, p.len() as u32, p.len() as u32] {
                f.extend(v.to_le_bytes());
            }
            f.extend(p);
        }
        let check = |f: &[u8]| {
            let p = parse_log_bytes(f).unwrap();
            assert_eq!((p.format, p.records.len(), p.error_frames), (LogFormat::Pcap, 3, 1));
            assert_eq!((p.records[1].ts_us, p.records[1].frame.id), (5_000_001, 0x18FEF100));
            assert!(p.records[1].frame.fd && p.records[1].frame.brs && p.records[2].frame.rtr);
        };
        check(&f);
        assert!(parse_log_bytes(&f[..f.len() - 3]).unwrap().truncated_last_line);
        let mut eth = f.clone();
        eth[20] = 1;
        assert!(parse_log_bytes(&eth).unwrap_err().to_string().contains("not a capture of a CAN interface"));

        let block = |kind: u32, body: &[u8]| {
            let mut body = body.to_vec();
            body.resize(body.len().next_multiple_of(4), 0);
            let n = (body.len() as u32 + 12).to_be_bytes();
            [&kind.to_be_bytes()[..], &n, &body, &n].concat()
        };
        let mut g = block(0x0A0D0D0A, &[0x1A, 0x2B, 0x3C, 0x4D, 0, 1, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255]);
        g.extend(block(1, &[0, 227, 0, 0, 0, 0, 0, 0, 0, 9, 0, 1, 9, 0, 0, 0, 0, 0, 0, 0])); // nanoseconds
        for (i, p) in packets.iter().enumerate() {
            let t = (5_000_000_000u64 + i as u64 * 1000).to_be_bytes();
            let n = (p.len() as u32).to_be_bytes();
            g.extend(block(6, &[&[0, 0, 0, 0][..], &t, &n, &n, p].concat()));
        }
        check(&g);
    }
}
