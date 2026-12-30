//! FlexRay, listening only, with a pico-flexray board (<https://github.com/dynm/pico-flexray>) on USB.
//!
//! The board sends records, in one of three layouts depending on its firmware:
//!
//! ```text
//! 1  length (2)            source (1)                                                       frame
//! 2  length | 8000 (2)  2  flags (1)  source (1)  time in us (4)                            frame
//! 3  length | 8000 (2)  3  flags (1)  source (1)  time in us (4)  clock (2)  number (4)      frame
//! ```
//!
//! where the frame is the FlexRay header (5 bytes), the data and the checksum (3 bytes).

use std::time::Duration;

use nusb::transfer::{Buffer, Bulk, ControlIn, ControlOut, ControlType, In, Out, Recipient};

use crate::bus::{BusEvent, CanHandle, channels};
use crate::error::CanError;
use crate::frame::{CanFrame, Direction, FLEXRAY_MAX, FlexRay, TimedFrame, now_us};
use crate::gsusb::GsUsbDevice;

/// The board uses the USB numbers of a comma.ai panda; its serial number tells them apart.
const ID: (u16, u16) = (0x3801, 0xDDCC);
const SERIAL: &str = "picoflex";

const EP_IN: u8 = 0x81;
const EP_OUT: u8 = 0x03;
const READ: usize = 16 * 1024;
const TIMEOUT: Duration = Duration::from_millis(500);

const SET_LAYOUT: u8 = 0xA0;
/// Only firmware that knows layout 3 answers this.
const GET_TIME_INFO: u8 = 0xA2;
const CLEAR: u8 = 0xC0;
/// Switches the board's own frame replacement (0 = off).
const INJECTOR: u8 = 0x91;

const FRAME_CRC_OK: u8 = 1;
const HEADER_CRC_OK: u8 = 2;

/// The board's clock and ours may drift apart this far before they are matched anew.
const REANCHOR_US: i64 = 1_000_000;

/// Takes the board's records apart.
#[derive(Default)]
struct Parser {
    buf: Vec<u8>,
    /// The board's clock, which wraps every 71 minutes, counted on.
    clock: Option<(u32, i64)>,
    /// Our time minus the board's.
    offset: Option<i64>,
    number: Option<u32>,
    /// Frames the board could not hand over in time.
    lost: u64,
}

impl Parser {
    /// Channel (0 or 1), time and frame of every complete record. `now` is when `bytes` arrived.
    fn feed(&mut self, bytes: &[u8], now: u64) -> Vec<(u8, u64, CanFrame)> {
        let mut buf = std::mem::take(&mut self.buf);
        buf.extend_from_slice(bytes);
        let (mut at, mut out) = (0, Vec::new());
        while let Some(&[a, b]) = buf.get(at..at + 2) {
            let field = u16::from_le_bytes([a, b]);
            let body = (field & 0x7FFF) as usize;
            let prefix = if field & 0x8000 == 0 {
                1
            } else {
                match buf.get(at + 2) {
                    None => break,
                    Some(2) => 7,
                    Some(3) => 13,
                    Some(_) => {
                        at += 1;
                        continue;
                    }
                }
            };
            // Not a record: look one byte further.
            if !(prefix + 8..=prefix + 8 + FLEXRAY_MAX).contains(&body) {
                at += 1;
                continue;
            }
            let Some(&words) = buf.get(at + 2 + prefix + 2) else { break };
            let n = (words >> 1) as usize * 2;
            if prefix + 8 + n != body {
                at += 1;
                continue;
            }
            let Some(r) = buf.get(at + 2..at + 2 + body) else { break };
            at += 2 + body;
            let (h, data) = (&r[prefix..prefix + 5], &r[prefix + 5..prefix + 5 + n]);
            let (flags, source, device) = if prefix == 1 { (FRAME_CRC_OK | HEADER_CRC_OK, r[0], None) } else { (r[1], r[2], Some(u32::from_le_bytes([r[3], r[4], r[5], r[6]]))) };
            if prefix == 13 {
                let number = u32::from_le_bytes([r[9], r[10], r[11], r[12]]);
                let gap = self.number.map_or(0, |last| number.wrapping_sub(last).wrapping_sub(1));
                self.lost += if gap < 1 << 31 { gap as u64 } else { 0 };
                self.number = Some(number);
            }
            let time = device.map(|raw| {
                let t = self.clock.map_or(raw as i64, |(last, t)| t + raw.wrapping_sub(last) as i32 as i64);
                self.clock = Some((raw, t));
                t
            });
            // Bit 5 of the header is 0 on a null frame.
            let info = FlexRay { cycle: h[4] & 63, null: h[0] & 0x20 == 0, crc_error: flags & (FRAME_CRC_OK | HEADER_CRC_OK) != FRAME_CRC_OK | HEADER_CRC_OK };
            // The source reads as decimal digits, the first of them the channel.
            let channel = match source.to_string().as_bytes()[0] {
                b'2' => 1,
                _ => 0,
            };
            if let Ok(f) = CanFrame::flexray(((h[0] & 7) as u32) << 8 | h[1] as u32, info, data) {
                out.push((channel, time, f));
            }
        }
        self.buf = buf.split_off(at);
        // The last frame of a transfer ended just before it arrived: the shortest delay seen gives the offset.
        if let Some(t) = out.iter().rev().find_map(|f| f.1) {
            let new = now as i64 - t;
            if self.offset.is_none_or(|o| new < o || new - o > REANCHOR_US) {
                self.offset = Some(new);
            }
        }
        let offset = self.offset.unwrap_or(0);
        out.into_iter().map(|(c, t, f)| (c, t.map_or(now, |t| (t + offset).max(0) as u64), f)).collect()
    }
}

fn is_board(d: &nusb::DeviceInfo) -> bool {
    (d.vendor_id(), d.product_id()) == ID && d.serial_number().is_some_and(|s| s.starts_with(SERIAL))
}

fn usb(what: &str, e: impl std::fmt::Display) -> CanError {
    CanError::Adapter(format!("{what}: {e}"))
}

/// pico-flexray boards that are plugged in.
pub async fn list_devices() -> Result<Vec<GsUsbDevice>, CanError> {
    let all = nusb::list_devices().await.map_err(|e| usb("cannot list USB devices", e))?;
    Ok(all
        .filter(is_board)
        .map(|d| {
            let id = d.serial_number().unwrap_or_default().to_string();
            GsUsbDevice { description: format!("pico-flexray {id}"), id, vid: d.vendor_id(), pid: d.product_id() }
        })
        .collect())
}

pub(crate) async fn open(id: Option<&str>, channel: u8, description: String) -> Result<CanHandle, CanError> {
    let all = nusb::list_devices().await.map_err(|e| usb("cannot list USB devices", e))?;
    let info = all.filter(is_board).find(|d| id.is_none_or(|i| d.serial_number() == Some(i))).ok_or_else(|| CanError::Adapter("no pico-flexray board is plugged in (or another app has it open)".into()))?;
    let hint = if cfg!(windows) { "cannot open the pico-flexray board (it needs the WinUSB driver: install it once with Zadig)" } else { "cannot open the pico-flexray board (does another program use it?)" };
    let device = info.open().await.map_err(|e| usb(hint, e))?;
    let iface = device.detach_and_claim_interface(0).await.map_err(|e| usb(hint, e))?;
    let command = async |request: u8, value: u16| iface.control_out(ControlOut { control_type: ControlType::Vendor, recipient: Recipient::Device, request, value, index: 0, data: &[] }, TIMEOUT).await.is_ok();
    let timed = iface.control_in(ControlIn { control_type: ControlType::Vendor, recipient: Recipient::Device, request: GET_TIME_INFO, value: 0, index: 0, length: 64 }, TIMEOUT).await.is_ok_and(|b| !b.is_empty());
    // Original firmware refuses this and sends layout 1.
    let own_clock = command(SET_LAYOUT, if timed { 3 } else { 2 }).await;
    command(CLEAR, 0).await;
    // The board starts with frame replacement on; a connection that only listens switches it off.
    if let Ok(mut out) = iface.endpoint::<Bulk, Out>(EP_OUT) {
        out.submit(Buffer::from(vec![INJECTOR, 0]));
        let _ = tokio::time::timeout(TIMEOUT, out.next_complete()).await;
    }
    let mut ep = iface.endpoint::<Bulk, In>(EP_IN).map_err(|e| usb("the board has no FlexRay stream", e))?;
    for _ in 0..4 {
        ep.submit(Buffer::new(READ));
    }
    let (mut d, make) = channels(description, false);
    let _ = d.events.send(BusEvent::Info(if own_clock { "The board stamps the frames with its own clock.".into() } else { "Original pico-flexray firmware: frames get the time they arrive at the computer.".into() }));
    Ok(make(tokio::spawn(async move {
        let mut parser = Parser::default();
        let (mut errors, mut lost) = (0, 0);
        let reason = loop {
            tokio::select! {
                _ = &mut d.stop => break None,
                q = d.requests.recv() => {
                    let Some((_, done)) = q else { break None };
                    let _ = done.send(Err(CanError::Unsupported("the FlexRay connection only listens".into())));
                }
                c = ep.next_complete() => {
                    if let Err(e) = c.status {
                        errors += 1;
                        if errors >= 4 || matches!(e, nusb::transfer::TransferError::Disconnected | nusb::transfer::TransferError::Cancelled) {
                            break Some(format!("the pico-flexray board is gone: {e}"));
                        }
                        ep.submit(Buffer::new(READ));
                        continue;
                    }
                    errors = 0;
                    for (ch, ts_us, frame) in parser.feed(&c.buffer[..c.actual_len], now_us()) {
                        if ch == channel {
                            let _ = d.events.send(BusEvent::Frame(TimedFrame { ts_us, dir: Direction::Rx, frame }));
                        }
                    }
                    if parser.lost > lost {
                        let _ = d.events.send(BusEvent::Error(format!("the board lost {} frames: the computer did not take them in time", parser.lost - lost)));
                        lost = parser.lost;
                    }
                    let mut buf = c.buffer;
                    buf.clear();
                    buf.set_requested_len(READ);
                    ep.submit(buf);
                }
            }
        };
        if reason.is_none() && own_clock {
            // Back to the layout other programs expect.
            let _ = iface.control_out(ControlOut { control_type: ControlType::Vendor, recipient: Recipient::Device, request: SET_LAYOUT, value: 1, index: 0, data: &[] }, TIMEOUT).await;
        }
        let _ = d.events.send(BusEvent::Closed(reason));
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Header, data and checksum of a frame.
    fn frame(slot: u16, cycle: u8, null: bool, data: &[u8]) -> Vec<u8> {
        let mut f = vec![if null { 0 } else { 0x20 } | (slot >> 8) as u8, slot as u8, (data.len() as u8 / 2) << 1, 0, cycle];
        f.extend(data);
        f.extend([1, 2, 3]);
        f
    }

    fn record(layout: u8, source: u8, flags: u8, time: u32, number: u32, f: &[u8]) -> Vec<u8> {
        let mut b = match layout {
            1 => vec![source],
            2 => [&[2, flags, source][..], &time.to_le_bytes()].concat(),
            _ => [&[3, flags, source][..], &time.to_le_bytes(), &[0, 0], &number.to_le_bytes()].concat(),
        };
        b.extend(f);
        let len = b.len() as u16 | if layout > 1 { 0x8000 } else { 0 };
        [&len.to_le_bytes()[..], &b].concat()
    }

    #[test]
    fn records_of_every_layout() {
        let mut p = Parser::default();
        let bytes = [vec![0xFF, 0x00, 0x13], record(1, 13, 0, 0, 0, &frame(0x0B5, 7, false, &[1, 2, 3, 4])), record(1, 2, 0, 0, 0, &frame(0x400, 63, true, &[]))].concat();
        // In pieces, one byte at a time.
        let got: Vec<_> = bytes.iter().flat_map(|b| p.feed(&[*b], 5000)).collect();
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].0, got[0].1, got[0].2.id, got[0].2.data.as_slice()), (0, 5000, 0xB5, &[1, 2, 3, 4][..]));
        assert_eq!(got[0].2.flexray, Some(FlexRay { cycle: 7, null: false, crc_error: false }));
        assert_eq!((got[1].0, got[1].2.id, got[1].2.flexray), (1, 0x400, Some(FlexRay { cycle: 63, null: true, crc_error: false })));

        // The board's clock wraps between these two; the second is 300 µs later.
        let long = vec![9u8; 254];
        let bytes = [record(2, 1, 3, u32::MAX - 99, 0, &frame(1, 0, false, &long)), record(2, 1, 2, 200, 0, &frame(2, 1, false, &[0, 0]))].concat();
        let got = Parser::default().feed(&bytes, 1_000_000);
        assert_eq!((got[0].1, got[1].1, got[0].2.data.len()), (999_700, 1_000_000, 254));
        assert!(!got[0].2.flexray.unwrap().crc_error && got[1].2.flexray.unwrap().crc_error);
    }

    #[test]
    fn lost_frames_are_counted() {
        let mut p = Parser::default();
        for n in [5, 6, 9, 10] {
            assert_eq!(p.feed(&record(3, 24, 7, n * 100, n, &frame(3, n as u8, false, &[1, 1])), 1).len(), 1);
        }
        assert_eq!(p.lost, 2);
    }

    #[test]
    fn frames_through_logs_and_dbc() {
        use crate::log::{LogRecord, candump_frame, parse_frame, parse_log};
        use crate::logsave::{SaveFormat, save};
        let info = |cycle, null| FlexRay { cycle, null, crc_error: false };
        let recs: Vec<LogRecord> = [CanFrame::flexray(0x48, info(3, false), &[0x10, 0x27]).unwrap(), CanFrame::flexray(0x7FF, info(63, true), &[7; 254]).unwrap(), CanFrame::flexray(1, info(0, false), &[]).unwrap()]
            .into_iter()
            .enumerate()
            .map(|(i, frame)| LogRecord { ts_us: 1_000_000 + i as u64, iface: "fr1".into(), dir: Direction::Rx, frame })
            .collect();
        for format in [SaveFormat::Candump, SaveFormat::Gvret] {
            let mut out = Vec::new();
            save(&mut out, format, recs.iter()).unwrap();
            let back = parse_log(std::str::from_utf8(&out).unwrap()).unwrap();
            assert_eq!(back.bad_lines, 0, "{:?}", back.bad_examples);
            assert_eq!(back.records.iter().map(|r| &r.frame).collect::<Vec<_>>(), recs.iter().map(|r| &r.frame).collect::<Vec<_>>());
        }
        assert!(save(&mut Vec::new(), SaveFormat::Asc, recs.iter()).is_err());
        assert_eq!(parse_frame(&candump_frame(&recs[1].frame)).unwrap(), recs[1].frame);
        assert!(CanFrame::flexray(0, info(0, false), &[]).is_err() && CanFrame::flexray(1, info(64, false), &[]).is_err());

        // The way DBC files for FlexRay are made: the cycle count first, and signals that depend on it.
        let dbc = crate::Dbc::parse("VERSION \"\"\nBU_: X\nBO_ 72 Steering: 3 X\n SG_ Cycle M : 0|8@1+ (1,0) [0|63] \"\" X\n SG_ Angle m3 : 8|16@1- (0.1,0) [0|0] \"deg\" X\n SG_ Other m4 : 8|16@1- (1,0) [0|0] \"\" X\n").unwrap();
        let (m, v) = dbc.decode(&recs[0].frame).unwrap();
        assert_eq!((m.name.as_str(), v.iter().map(|s| (s.name.as_str(), s.value)).collect::<Vec<_>>()), ("Steering", vec![("Cycle", 3.0), ("Angle", 1000.0)]));
        assert!(dbc.decode(&CanFrame::flexray(0x48, info(3, true), &[0, 0]).unwrap()).is_none());
    }
}
