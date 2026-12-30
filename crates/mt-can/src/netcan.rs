//! Buses behind a stream of bytes: GVRET devices (ESP32RET, Macchina M2 and A0, EVTV boards) on USB or Wi-Fi, and
//! socketcand servers on the network.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout, timeout_at};

use crate::bus::{BusEvent, CanHandle, Driver, channels, rate_text};
use crate::error::CanError;
use crate::frame::{CanFrame, Direction, FD_LENGTHS, TimedFrame, now_us};

/// How a device writes frames.
trait Codec: Send + 'static {
    /// Takes received bytes and returns the frames that are complete.
    fn feed(&mut self, bytes: &[u8]) -> Vec<CanFrame>;
    fn encode(&self, f: &CanFrame) -> Result<Vec<u8>, CanError>;
    /// Sent every second; the device answers it.
    fn alive(&self) -> Option<&'static [u8]>;
}

/// A device that answers [`Codec::alive`] is gone after this long without a byte.
const SILENCE: Duration = Duration::from_secs(5);
const CONNECT: Duration = Duration::from_secs(5);

async fn drive<S: AsyncRead + AsyncWrite + Unpin>(mut io: S, mut codec: impl Codec, mut d: Driver, first: Vec<CanFrame>) {
    let rx = |f| BusEvent::Frame(TimedFrame { ts_us: now_us(), dir: Direction::Rx, frame: f });
    for f in first {
        let _ = d.events.send(rx(f));
    }
    let mut buf = [0u8; 4096];
    let mut heard = Instant::now();
    let mut second = tokio::time::interval(Duration::from_secs(1));
    second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let reason = loop {
        tokio::select! {
            _ = &mut d.stop => break None,
            r = io.read(&mut buf) => match r {
                Ok(0) => break Some("The device closed the connection.".to_string()),
                Err(e) => break Some(format!("The connection to the device was lost: {e}")),
                Ok(n) => {
                    heard = Instant::now();
                    for f in codec.feed(&buf[..n]) {
                        let _ = d.events.send(rx(f));
                    }
                }
            },
            q = d.requests.recv() => {
                let Some((f, done)) = q else { break None };
                let sent = match codec.encode(&f) {
                    Ok(b) => io.write_all(&b).await.map_err(|e| CanError::Adapter(format!("sending failed: {e}"))),
                    Err(e) => Err(e),
                };
                if sent.is_ok() {
                    let _ = d.events.send(BusEvent::Frame(TimedFrame { ts_us: now_us(), dir: Direction::Tx, frame: f }));
                }
                let _ = done.send(sent);
            }
            _ = second.tick() => if let Some(b) = codec.alive() {
                if heard.elapsed() > SILENCE {
                    break Some("The device stopped answering.".to_string());
                }
                if let Err(e) = io.write_all(b).await {
                    break Some(format!("The connection to the device was lost: {e}"));
                }
            }
        }
    };
    let _ = io.shutdown().await;
    let _ = d.events.send(BusEvent::Closed(reason));
}

/// `host` or `host:port`, also `[v6]:port`.
async fn connect(address: &str, port: u16) -> Result<TcpStream, CanError> {
    let a = address.trim();
    let has_port = a.rsplit_once(':').is_some_and(|(h, p)| p.parse::<u16>().is_ok() && (!h.contains(':') || h.ends_with(']')));
    let target = if has_port { a.to_string() } else if a.contains(':') && !a.starts_with('[') { format!("[{a}]:{port}") } else { format!("{a}:{port}") };
    let s = timeout(CONNECT, TcpStream::connect(&target))
        .await
        .map_err(|_| CanError::Adapter(format!("{target} did not answer. Is the device on, and on the same network?")))?
        .map_err(|e| CanError::Adapter(format!("cannot connect to {target}: {e}")))?;
    let _ = s.set_nodelay(true);
    Ok(s)
}

// ── GVRET ──

pub(crate) struct Gvret {
    /// The bus of the device this connection shows, from 0.
    pub bus: u8,
    /// 0 keeps the rate the device has.
    pub bitrate: u32,
    pub listen_only: bool,
}

#[derive(Default)]
struct GvretCodec {
    bus: u8,
    buf: Vec<u8>,
    /// Bus parameters answered to command 6: flags and rate of the first two buses.
    params: Option<[(u8, u32); 2]>,
    /// Per bus: the flags answered to command 22 (bit 0: can do CAN FD, bit 1: on).
    fd: Vec<u8>,
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

impl GvretCodec {
    /// Takes one message off the front of `b` (after its 0xF1): how long it is, and a frame if it is one. `None` when
    /// it is not complete.
    fn message(&mut self, b: &[u8]) -> Option<(usize, Option<CanFrame>)> {
        let cmd = *b.first()?;
        let frame = |id: u32, fd: Option<bool>, data: &[u8]| {
            let (raw, ext) = (id & 0x7FFF_FFFF, id & 0x8000_0000 != 0);
            match fd {
                Some(brs) => CanFrame::fd(raw, ext, brs, data),
                None => CanFrame::with_ext(raw, ext, data),
            }
            .ok()
        };
        let whole = |n: usize| (b.len() > n).then_some((n + 1, None));
        match cmd {
            // Time (4), identifier (4), bus and length, data.
            0 => {
                let n = (*b.get(9)? & 0x0F) as usize;
                let data = b.get(10..10 + n)?;
                Some((10 + n, frame(u32_at(b, 5), None, data).filter(|_| b[9] >> 4 == self.bus)))
            }
            // CAN FD: time, identifier, length with bit rate switch in bit 7, bus, data, one more byte.
            20 => {
                let l = *b.get(9)?;
                let n = (l & 0x7F) as usize;
                if n > 64 {
                    return Some((1, None));
                }
                b.get(11 + n)?;
                Some((12 + n, frame(u32_at(b, 5), Some(l & 0x80 != 0), &b[11..11 + n]).filter(|_| b[10] == self.bus)))
            }
            6 => {
                b.get(10)?;
                self.params = Some([(b[1], u32_at(b, 2)), (b[6], u32_at(b, 7))]);
                Some((11, None))
            }
            22 => {
                let n = *b.get(1)? as usize;
                if n > 16 {
                    return Some((1, None));
                }
                let all = b.get(2..2 + n * 5)?;
                self.fd = all.chunks(5).map(|c| c[0]).collect();
                Some((2 + n * 5, None))
            }
            1 => whole(4),
            2 => whole(2),
            3 => whole(9),
            7 => whole(6),
            9 => whole(2),
            12 => whole(1),
            13 => whole(15),
            _ => Some((1, None)),
        }
    }
}

impl Codec for GvretCodec {
    fn feed(&mut self, bytes: &[u8]) -> Vec<CanFrame> {
        let mut buf = std::mem::take(&mut self.buf);
        buf.extend_from_slice(bytes);
        let (mut at, mut out) = (0, Vec::new());
        // Between messages there may be checksums and text; the next message starts at 0xF1.
        while let Some(p) = buf[at..].iter().position(|b| *b == 0xF1) {
            at += p;
            let Some((n, f)) = self.message(&buf[at + 1..]) else {
                self.buf = buf.split_off(at);
                return out;
            };
            out.extend(f);
            at += 1 + n;
        }
        out
    }

    fn encode(&self, f: &CanFrame) -> Result<Vec<u8>, CanError> {
        if f.rtr {
            return Err(CanError::Unsupported("GVRET devices cannot send remote frames".into()));
        }
        let mut b = vec![0xF1, if f.fd { 20 } else { 0 }];
        b.extend(f.key().to_le_bytes());
        b.extend([self.bus, f.data.len() as u8 | if f.fd && f.brs { 0x80 } else { 0 }]);
        b.extend(&f.data);
        b.push(0);
        Ok(b)
    }

    fn alive(&self) -> Option<&'static [u8]> {
        Some(&[0xF1, 9])
    }
}

/// Says hello until the device tells its bus settings, sets the rate, and hands back what it needs to run.
async fn gvret_setup<S: AsyncRead + AsyncWrite + Unpin>(io: &mut S, g: &Gvret, name: &str) -> Result<(GvretCodec, u32, bool, Vec<CanFrame>), CanError> {
    let lost = |e: std::io::Error| CanError::Adapter(format!("{name}: {e}"));
    let mut codec = GvretCodec { bus: g.bus, ..Default::default() };
    let mut first = Vec::new();
    let mut buf = [0u8; 1024];
    // Opening the port can restart an ESP32, which then takes a few seconds.
    for _ in 0..10 {
        // Binary mode; bus settings; CAN FD settings (22 is ignored by older firmware).
        io.write_all(&[0xE7, 0xE7, 0xF1, 6, 0xF1, 22]).await.map_err(lost)?;
        let until = Instant::now() + Duration::from_millis(500);
        while let Ok(r) = timeout_at(until, io.read(&mut buf)).await {
            match r.map_err(lost)? {
                0 => return Err(CanError::Adapter(format!("{name} closed the connection"))),
                n => first.extend(codec.feed(&buf[..n])),
            }
        }
        if codec.params.is_some() {
            break;
        }
    }
    let Some(params) = codec.params else {
        return Err(CanError::Adapter(format!("no GVRET device answered at {name}. Check that this is a device with GVRET firmware, such as ESP32RET or a Macchina M2 or A0.")));
    };
    let mut rate = params.get(g.bus as usize).map_or(0, |p| p.1);
    if g.bitrate > 0 || g.listen_only {
        if g.bitrate > 0 {
            rate = g.bitrate;
        }
        if g.bus > 1 {
            return Err(CanError::Unsupported("the bit rate and listen only can be set for the first two buses of a GVRET device; keep the device's own settings for the others".into()));
        }
        // Both buses are set in one command: the other one keeps what it has.
        let mut cmd = vec![0xF1, 5];
        for (i, (flags, r)) in params.into_iter().enumerate() {
            let v = if i == g.bus as usize {
                rate | 0xC000_0000 | if g.listen_only { 0x2000_0000 } else { 0 }
            } else {
                r | 0x8000_0000 | if flags & 0x0F != 0 { 0x4000_0000 } else { 0 } | if flags & 0x10 != 0 { 0x2000_0000 } else { 0 }
            };
            cmd.extend(v.to_le_bytes());
        }
        cmd.push(0);
        io.write_all(&cmd).await.map_err(lost)?;
    }
    let fd = codec.fd.get(g.bus as usize).is_some_and(|f| f & 3 == 3);
    Ok((codec, rate, fd, first))
}

async fn start_gvret<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(mut io: S, g: Gvret, name: String) -> Result<CanHandle, CanError> {
    let (codec, rate, fd, first) = gvret_setup(&mut io, &g, &name).await?;
    let at = if rate > 0 { format!(" at {}", rate_text(rate)) } else { String::new() };
    let lo = if g.listen_only { ", listen only" } else { "" };
    let (driver, make) = channels(format!("GVRET {name} bus {}{at}{lo}", g.bus + 1), fd);
    Ok(make(tokio::spawn(drive(io, codec, driver, first))))
}

/// `port` is a serial port; with `tcp`, the address of a device on the network (port 23).
pub(crate) async fn open_gvret(port: &str, tcp: bool, g: Gvret) -> Result<CanHandle, CanError> {
    if tcp {
        return start_gvret(connect(port, 23).await?, g, port.trim().to_string()).await;
    }
    use tokio_serial::SerialPortBuilderExt;
    // Native USB ports ignore the speed; ESP32 boards need this one.
    let serial = tokio_serial::new(port, 1_000_000).timeout(Duration::from_millis(100)).open_native_async().map_err(|e| CanError::Adapter(format!("cannot open {port}: {e}")))?;
    start_gvret(serial, g, port.to_string()).await
}

// ── socketcand ──

#[derive(Default)]
struct SocketcandCodec {
    buf: String,
}

impl SocketcandCodec {
    /// The next `< ... >` without its brackets.
    fn next(&mut self) -> Option<String> {
        let end = self.buf.find('>')?;
        let msg = self.buf[..end].rsplit('<').next().unwrap_or("").trim().to_string();
        self.buf.drain(..=end);
        Some(msg)
    }
}

fn socketcand_frame(msg: &str) -> Option<CanFrame> {
    let mut t = msg.split_whitespace();
    if t.next() != Some("frame") {
        return None;
    }
    let id = t.next()?;
    t.next()?; // time
    // Data comes as one run of digits or byte by byte, depending on the version.
    let data: Vec<u8> = t.map(crate::frame::parse_hex_bytes).collect::<Result<Vec<_>, _>>().ok()?.concat();
    let n = u32::from_str_radix(id, 16).ok()?;
    let ext = id.len() > 3 || n > 0x7FF;
    if data.len() > 8 && FD_LENGTHS.contains(&data.len()) { CanFrame::fd(n & 0x1FFF_FFFF, ext, false, &data) } else { CanFrame::with_ext(n & 0x1FFF_FFFF, ext, &data) }.ok()
}

impl Codec for SocketcandCodec {
    fn feed(&mut self, bytes: &[u8]) -> Vec<CanFrame> {
        self.buf.push_str(&String::from_utf8_lossy(bytes));
        let out = std::iter::from_fn(|| self.next()).filter_map(|m| socketcand_frame(&m)).collect();
        // Never keep more than a message can be long.
        if self.buf.len() > 4096 {
            self.buf.clear();
        }
        out
    }

    fn encode(&self, f: &CanFrame) -> Result<Vec<u8>, CanError> {
        if f.rtr || f.fd {
            return Err(CanError::Unsupported("socketcand sends classic data frames only".into()));
        }
        let data: String = f.data.iter().map(|b| format!("{b:02X} ")).collect();
        Ok(format!("< send {} {} {data}>", f.id_text(), f.data.len()).into_bytes())
    }

    fn alive(&self) -> Option<&'static [u8]> {
        None
    }
}

pub(crate) async fn open_socketcand(address: &str, bus: &str) -> Result<CanHandle, CanError> {
    if bus.is_empty() || !bus.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) {
        return Err(CanError::Adapter("enter the name of the bus on the server, such as can0".into()));
    }
    let mut io = connect(address, 29536).await?;
    let mut codec = SocketcandCodec::default();
    let mut buf = [0u8; 1024];
    let refuse = |what: &str| CanError::Adapter(format!("the socketcand server at {} {what}", address.trim()));
    for (say, expect) in [(None, "hi"), (Some(format!("< open {bus} >")), "ok"), (Some("< rawmode >".into()), "ok")] {
        if let Some(s) = say {
            io.write_all(s.as_bytes()).await.map_err(|e| refuse(&format!("closed the connection: {e}")))?;
        }
        let until = Instant::now() + CONNECT;
        loop {
            if let Some(m) = codec.next() {
                if m == expect {
                    break;
                }
                if m.starts_with("error") {
                    return Err(refuse(&format!("refused: {m}. Is {bus} up, and in the server's list?")));
                }
                continue;
            }
            match timeout_at(until, io.read(&mut buf)).await {
                Ok(Ok(n)) if n > 0 => codec.buf.push_str(&String::from_utf8_lossy(&buf[..n])),
                Err(_) => return Err(refuse("did not greet as socketcand does")),
                _ => return Err(refuse("closed the connection")),
            }
        }
    }
    let first = codec.feed(&[]);
    let (driver, make) = channels(format!("socketcand {} {bus}", address.trim()), false);
    Ok(make(tokio::spawn(drive(io, codec, driver, first))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// A GVRET device that says nothing to the first hello, then answers; it sends frames and repeats what it is sent.
    async fn fake_gvret(listener: TcpListener, seen: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 512];
        let mut hellos = 0;
        loop {
            let Ok(n) = s.read(&mut buf).await else { return };
            if n == 0 {
                return;
            }
            let b = &buf[..n];
            let _ = seen.send(b.to_vec());
            if b.starts_with(&[0xE7, 0xE7]) {
                hellos += 1;
                if hellos == 2 {
                    let mut a = b"boot text\r\n".to_vec();
                    a.extend([0xF1, 6, 0x01]);
                    a.extend(500_000u32.to_le_bytes());
                    a.push(0x11);
                    a.extend(250_000u32.to_le_bytes());
                    a.extend([0xF1, 22, 2, 1, 0, 0, 0, 0, 3, 0x80, 0x84, 0x1E, 0]);
                    s.write_all(&a).await.unwrap();
                }
            } else if b.starts_with(&[0xF1, 5]) {
                // Bus 0 (not shown), then bus 1: classic with 0xF1 in its data, and CAN FD, cut in two.
                let mut a = vec![0xF1, 0, 1, 0, 0, 0, 0x23, 1, 0, 0, 0x01, 0xAA, 0];
                a.extend([0xF1, 0, 1, 0, 0, 0, 0, 0xF1, 0xFE, 0x98, 0x12, 0xF1, 0x07, 0]);
                a.extend([0xF1, 20, 1, 0, 0, 0, 0x55, 0, 0, 0, 0x8C, 1]);
                a.extend(1..=12);
                a.push(0);
                s.write_all(&a[..30]).await.unwrap();
                s.flush().await.unwrap();
                tokio::time::sleep(Duration::from_millis(30)).await;
                s.write_all(&a[30..]).await.unwrap();
            } else if b == [0xF1, 9] {
                s.write_all(&[0xF1, 9, 0xDE, 0xAD]).await.unwrap();
            }
        }
    }

    async fn frames(h: &mut tokio::sync::mpsc::UnboundedReceiver<BusEvent>, n: usize) -> Vec<TimedFrame> {
        let mut out = Vec::new();
        while out.len() < n {
            match timeout(Duration::from_secs(3), h.recv()).await.expect("in time") {
                Some(BusEvent::Frame(f)) => out.push(f),
                Some(_) => {}
                None => panic!("closed"),
            }
        }
        out
    }

    #[tokio::test]
    async fn gvret_over_tcp() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let (tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(fake_gvret(l, tx));
        let mut h = open_gvret(&addr, true, Gvret { bus: 1, bitrate: 125_000, listen_only: false }).await.unwrap();
        assert_eq!(h.description, format!("GVRET {addr} bus 2 at 125 kbit/s"));
        let mut ev = h.take_events().unwrap();
        let f = frames(&mut ev, 2).await;
        assert_eq!((f[0].frame.id, f[0].frame.extended, f[0].frame.data.as_slice()), (0x18FEF100, true, &[0xF1, 7][..]));
        assert!(f[1].frame.fd && f[1].frame.brs && f[1].frame.data == (1..=12).collect::<Vec<u8>>());
        h.send(CanFrame::new(0x123, &[1, 2]).unwrap()).await.unwrap();
        h.send(CanFrame::fd(0x18FEF100, true, true, &[9; 12]).unwrap()).await.unwrap();
        assert!(h.send(CanFrame::remote(1, false, 0).unwrap()).await.is_err());
        assert_eq!(frames(&mut ev, 1).await[0].dir, Direction::Tx);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let all: Vec<u8> = std::iter::from_fn(|| seen.try_recv().ok()).flatten().collect();
        let has = |w: &[u8]| all.windows(w.len()).any(|x| x == w);
        // Bus 0 keeps 500 kbit/s and stays on; bus 1 gets 125 kbit/s without its listen-only mode.
        assert!(has(&[0xF1, 5, 0x20, 0xA1, 0x07, 0xC0, 0x48, 0xE8, 0x01, 0xC0, 0]), "{all:02X?}");
        assert!(has(&[0xF1, 0, 0x23, 1, 0, 0, 1, 2, 1, 2, 0]));
        assert!(has(&[0xF1, 20, 0, 0xF1, 0xFE, 0x98, 1, 0x8C, 9]));
        h.close().await;
    }

    #[tokio::test]
    async fn gvret_that_is_none() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            s.write_all(b"SSH-2.0-other\r\n").await.unwrap();
        });
        let e = open_gvret(&addr, true, Gvret { bus: 0, bitrate: 0, listen_only: false }).await.err().unwrap();
        assert!(e.to_string().contains(&addr), "{e}");
        assert!(open_gvret("127.0.0.1:1", true, Gvret { bus: 0, bitrate: 0, listen_only: false }).await.is_err());
    }

    #[tokio::test]
    async fn socketcand_server() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 256];
            let mut all = String::new();
            s.write_all(b"< hi >").await.unwrap();
            for answer in ["< ok >", "< ok >< frame 123 1.5 11 22 >< frame 18FE", "F100 2.0 AABBCC >< frame 7DF 2.1 >"] {
                if !answer.starts_with('F') {
                    let n = s.read(&mut buf).await.unwrap();
                    all.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
                s.write_all(answer.as_bytes()).await.unwrap();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let n = s.read(&mut buf).await.unwrap();
            all.push_str(&String::from_utf8_lossy(&buf[..n]));
            all
        });
        let mut h = open_socketcand(&addr, "vcan0").await.unwrap();
        let mut ev = h.take_events().unwrap();
        let f = frames(&mut ev, 3).await;
        assert_eq!((f[0].frame.id, f[0].frame.data.as_slice()), (0x123, &[0x11, 0x22][..]));
        assert_eq!((f[1].frame.id, f[1].frame.extended, f[1].frame.data.len(), f[2].frame.data.len()), (0x18FEF100, true, 3, 0));
        h.send(CanFrame::with_ext(0x12, true, &[1, 0xAB]).unwrap()).await.unwrap();
        assert_eq!(server.await.unwrap(), "< open vcan0 >< rawmode >< send 00000012 2 01 AB >");
        // The server hung up.
        while let Some(e) = timeout(Duration::from_secs(3), ev.recv()).await.unwrap() {
            if let BusEvent::Closed(r) = e {
                assert!(r.unwrap().contains("closed"));
                break;
            }
        }
        assert!(open_socketcand(&addr, "can0 >< x").await.is_err());
    }
}
