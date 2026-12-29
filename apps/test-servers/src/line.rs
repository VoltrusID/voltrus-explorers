//! Line 2 of the demo plant, the PET bottle packaging line: two Siemens PLCs on S7comm (the
//! S7-1500 filler and the S7-1200 case packer with its G120 drive) and an Omron NJ capper on
//! EtherNet/IP, all served by the plant simulator on loopback. Read once a second with the
//! smallest clients that work: an S7 Read Var per data block and a CIP Read Tag per capper tag.
//! Nothing here ever writes to the plant.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// One block mirrored from a plant S7 PLC: the plant's DB `source_db` bytes `start..start+len`,
/// served publicly as DB `public_db` at the same offsets.
pub struct Block {
    pub public_db: u16,
    pub source_db: u16,
    pub start: usize,
    pub len: usize,
}

/// The public S7 data blocks. DB1 is the filler's DB1, DB2 the case packer's DB1 and DB20 the
/// packer's G120 drive block (offsets 100..122, as in the plant). Layouts are in the README.
pub const FILLER_BLOCKS: &[Block] = &[Block {
    public_db: 1,
    source_db: 1,
    start: 0,
    len: 80,
}];
pub const PACKER_BLOCKS: &[Block] = &[
    Block {
        public_db: 2,
        source_db: 1,
        start: 0,
        len: 40,
    },
    Block {
        public_db: 20,
        source_db: 20,
        start: 100,
        len: 22,
    },
];

/// CIP types of the capper's tags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CipKind {
    Bool,
    Int,
    Dint,
    Real,
}

/// The Omron capper's tags (names as the PLC has them) and their types.
pub const CAPPER_TAGS: &[(&str, CipKind)] = &[
    ("Capper_Running", CipKind::Bool),
    ("Capper_Fault", CipKind::Bool),
    ("Capper_StopCode", CipKind::Int),
    ("Capper_Speed_bpm", CipKind::Real),
    ("Capper_CycleTime_ms", CipKind::Real),
    ("Capper_GoodCount", CipKind::Dint),
    ("Capper_RejectCount", CipKind::Dint),
    ("Capper_OEE", CipKind::Real),
    ("Capper_Availability", CipKind::Real),
    ("Capper_Performance", CipKind::Real),
    ("Capper_Quality", CipKind::Real),
    ("Capper_Downtime_min", CipKind::Real),
    ("Capper_CapTorque_Ncm", CipKind::Real),
];

#[derive(Default)]
pub struct Snapshot {
    /// Public DB number -> bytes from offset 0 (zeros before the mirrored range).
    pub dbs: BTreeMap<u16, Vec<u8>>,
    /// Capper tag -> value.
    pub capper: BTreeMap<&'static str, f64>,
    /// Whether the S7 blocks and the capper tags came from the plant in the last few seconds.
    pub s7_live: bool,
    pub enip_live: bool,
    /// +1 per second.
    pub heartbeat: u32,
}

pub type Shared = Arc<RwLock<Snapshot>>;

pub fn shared() -> Shared {
    let mut snap = Snapshot::default();
    for b in FILLER_BLOCKS.iter().chain(PACKER_BLOCKS) {
        snap.dbs.insert(b.public_db, vec![0; b.start + b.len]);
    }
    for (name, _) in CAPPER_TAGS {
        snap.capper.insert(name, 0.0);
    }
    Arc::new(RwLock::new(snap))
}

pub struct Sources {
    pub filler: SocketAddr,
    pub packer: SocketAddr,
    pub capper: SocketAddr,
}

/// Poll the three PLCs once a second until the process ends.
pub async fn run_poller(src: Sources, shared: Shared) {
    let mut filler: Option<S7Conn> = None;
    let mut packer: Option<S7Conn> = None;
    let mut capper: Option<EnipConn> = None;
    let (mut s7_ok, mut enip_ok): (Option<Instant>, Option<Instant>) = (None, None);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let mut blocks: Vec<(u16, usize, Vec<u8>)> = Vec::new();
        let mut s7_good = true;
        for (conn, addr, list) in [
            (&mut filler, src.filler, FILLER_BLOCKS),
            (&mut packer, src.packer, PACKER_BLOCKS),
        ] {
            match read_blocks(conn, addr, list).await {
                Some(mut read) => blocks.append(&mut read),
                None => s7_good = false,
            }
        }
        let capper_values = read_capper(&mut capper, src.capper).await;

        let mut snap = shared.write().unwrap();
        snap.heartbeat = snap.heartbeat.wrapping_add(1);
        for (db, start, bytes) in blocks {
            let image = snap.dbs.entry(db).or_default();
            if image.len() < start + bytes.len() {
                image.resize(start + bytes.len(), 0);
            }
            image[start..start + bytes.len()].copy_from_slice(&bytes);
        }
        if s7_good {
            s7_ok = Some(Instant::now());
        }
        if let Some(values) = capper_values {
            for (name, value) in values {
                snap.capper.insert(name, value);
            }
            enip_ok = Some(Instant::now());
        }
        let fresh = |at: Option<Instant>| at.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
        let (s7_live, enip_live) = (fresh(s7_ok), fresh(enip_ok));
        if s7_live != snap.s7_live {
            tracing::info!(
                "line 2 S7 PLCs {}",
                if s7_live { "read" } else { "unreachable" }
            );
        }
        if enip_live != snap.enip_live {
            tracing::info!(
                "line 2 capper {}",
                if enip_live { "read" } else { "unreachable" }
            );
        }
        snap.s7_live = s7_live;
        snap.enip_live = enip_live;
    }
}

async fn read_blocks(
    conn: &mut Option<S7Conn>,
    addr: SocketAddr,
    list: &[Block],
) -> Option<Vec<(u16, usize, Vec<u8>)>> {
    if conn.is_none() {
        match tokio::time::timeout(IO_TIMEOUT, S7Conn::connect(addr)).await {
            Ok(Ok(c)) => *conn = Some(c),
            other => {
                tracing::debug!("S7 connect {addr}: {other:?}");
                return None;
            }
        }
    }
    let c = conn.as_mut()?;
    let mut out = Vec::new();
    for b in list {
        match tokio::time::timeout(IO_TIMEOUT, c.read_db(b.source_db, b.start, b.len)).await {
            Ok(Ok(bytes)) => out.push((b.public_db, b.start, bytes)),
            other => {
                tracing::debug!("S7 read {addr} DB{}: {other:?}", b.source_db);
                *conn = None;
                return None;
            }
        }
    }
    Some(out)
}

async fn read_capper(
    conn: &mut Option<EnipConn>,
    addr: SocketAddr,
) -> Option<Vec<(&'static str, f64)>> {
    if conn.is_none() {
        match tokio::time::timeout(IO_TIMEOUT, EnipConn::connect(addr)).await {
            Ok(Ok(c)) => *conn = Some(c),
            other => {
                tracing::debug!("EtherNet/IP connect {addr}: {other:?}");
                return None;
            }
        }
    }
    let c = conn.as_mut()?;
    let mut out = Vec::with_capacity(CAPPER_TAGS.len());
    for (name, _) in CAPPER_TAGS {
        match tokio::time::timeout(IO_TIMEOUT, c.read_tag(name)).await {
            Ok(Ok(v)) => out.push((*name, v)),
            other => {
                tracing::debug!("EtherNet/IP read {name}: {other:?}");
                *conn = None;
                return None;
            }
        }
    }
    Some(out)
}

fn bad(what: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned())
}

// ── S7comm client (ISO-on-TCP) ──

#[derive(Debug)]
pub struct S7Conn {
    stream: TcpStream,
    pdu_ref: u16,
}

impl S7Conn {
    pub async fn connect(addr: SocketAddr) -> std::io::Result<Self> {
        let mut stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;
        // COTP Connection Request, rack 0 slot 1 (TSAP 0x0101 -> 0x0102).
        let cr = [
            0x11, 0xE0, 0, 0, 0, 1, 0, 0xC1, 2, 1, 0, 0xC2, 2, 1, 2, 0xC0, 1, 0x0A,
        ];
        write_tpkt(&mut stream, &cr).await?;
        let cc = read_tpkt(&mut stream).await?;
        if cc.get(1) != Some(&0xD0) {
            return Err(bad("COTP connection refused"));
        }
        let mut c = Self { stream, pdu_ref: 0 };
        // Setup Communication, PDU 240 (every block read here fits).
        let resp = c.job(&[0xF0, 0, 0, 1, 0, 1, 0, 240], &[]).await?;
        if resp.0.first() != Some(&0xF0) {
            return Err(bad("setup communication refused"));
        }
        Ok(c)
    }

    /// Send one S7 job; returns (parameters, data) of the ACK_DATA.
    async fn job(&mut self, params: &[u8], data: &[u8]) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
        self.pdu_ref = self.pdu_ref.wrapping_add(1);
        let mut pkt = vec![0x02, 0xF0, 0x80, 0x32, 0x01, 0, 0];
        pkt.extend_from_slice(&self.pdu_ref.to_be_bytes());
        pkt.extend_from_slice(&(params.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&(data.len() as u16).to_be_bytes());
        pkt.extend_from_slice(params);
        pkt.extend_from_slice(data);
        write_tpkt(&mut self.stream, &pkt).await?;
        let resp = read_tpkt(&mut self.stream).await?;
        let s7 = resp.get(3..).ok_or_else(|| bad("short S7 frame"))?;
        if s7.len() < 12 || s7[0] != 0x32 || s7[1] != 3 {
            return Err(bad("not an S7 ACK_DATA"));
        }
        if s7[10] != 0 || s7[11] != 0 {
            return Err(bad("S7 error"));
        }
        let plen = u16::from_be_bytes([s7[6], s7[7]]) as usize;
        let dlen = u16::from_be_bytes([s7[8], s7[9]]) as usize;
        let params = s7.get(12..12 + plen).ok_or_else(|| bad("short params"))?;
        let data = s7
            .get(12 + plen..12 + plen + dlen)
            .ok_or_else(|| bad("short data"))?;
        Ok((params.to_vec(), data.to_vec()))
    }

    /// Read `len` bytes of DB `db` from byte `start`.
    pub async fn read_db(&mut self, db: u16, start: usize, len: usize) -> std::io::Result<Vec<u8>> {
        let bit = (start * 8) as u32;
        let mut item = vec![0x04, 1, 0x12, 0x0A, 0x10, 0x02];
        item.extend_from_slice(&(len as u16).to_be_bytes());
        item.extend_from_slice(&db.to_be_bytes());
        item.push(0x84);
        item.extend_from_slice(&bit.to_be_bytes()[1..]);
        let (_, data) = self.job(&item, &[]).await?;
        if data.first() != Some(&0xFF) {
            return Err(bad("item refused"));
        }
        let bytes = data.get(4..4 + len).ok_or_else(|| bad("short item"))?;
        Ok(bytes.to_vec())
    }
}

async fn write_tpkt(s: &mut TcpStream, payload: &[u8]) -> std::io::Result<()> {
    let mut out = vec![3, 0];
    out.extend_from_slice(&((payload.len() + 4) as u16).to_be_bytes());
    out.extend_from_slice(payload);
    s.write_all(&out).await
}

async fn read_tpkt(s: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await?;
    let len = (u16::from_be_bytes([head[2], head[3]]) as usize)
        .checked_sub(4)
        .ok_or_else(|| bad("bad TPKT length"))?;
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).await?;
    Ok(body)
}

// ── EtherNet/IP client (unconnected CIP Read Tag) ──

#[derive(Debug)]
pub struct EnipConn {
    stream: TcpStream,
    session: u32,
}

impl EnipConn {
    pub async fn connect(addr: SocketAddr) -> std::io::Result<Self> {
        let stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;
        let mut c = Self { stream, session: 0 };
        let (session, _) = c.request(0x65, &[1, 0, 0, 0]).await?;
        c.session = session;
        Ok(c)
    }

    /// Send one encapsulation command; returns (session handle, body).
    async fn request(&mut self, command: u16, body: &[u8]) -> std::io::Result<(u32, Vec<u8>)> {
        let mut out = Vec::with_capacity(24 + body.len());
        out.extend_from_slice(&command.to_le_bytes());
        out.extend_from_slice(&(body.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.session.to_le_bytes());
        out.extend_from_slice(&[0; 16]); // status, sender context, options
        out.extend_from_slice(body);
        self.stream.write_all(&out).await?;
        let mut head = [0u8; 24];
        self.stream.read_exact(&mut head).await?;
        let len = u16::from_le_bytes([head[2], head[3]]) as usize;
        let mut reply = vec![0u8; len];
        self.stream.read_exact(&mut reply).await?;
        if u32::from_le_bytes([head[8], head[9], head[10], head[11]]) != 0 {
            return Err(bad("encapsulation error"));
        }
        Ok((
            u32::from_le_bytes([head[4], head[5], head[6], head[7]]),
            reply,
        ))
    }

    pub async fn read_tag(&mut self, name: &str) -> std::io::Result<f64> {
        let mut path = vec![0x91, name.len() as u8];
        path.extend_from_slice(name.as_bytes());
        if path.len() % 2 == 1 {
            path.push(0);
        }
        let mut cip = vec![0x4C, (path.len() / 2) as u8];
        cip.extend_from_slice(&path);
        cip.extend_from_slice(&1u16.to_le_bytes());
        let mut body = vec![0, 0, 0, 0, 10, 0, 2, 0, 0, 0, 0, 0, 0xB2, 0];
        body.extend_from_slice(&(cip.len() as u16).to_le_bytes());
        body.extend_from_slice(&cip);
        let (_, reply) = self.request(0x6F, &body).await?;
        let resp = reply.get(16..).ok_or_else(|| bad("short reply"))?;
        parse_read_reply(resp)
    }
}

/// A Read Tag reply: [service|0x80, 0, status, ext, type (LE u16), data].
pub fn parse_read_reply(resp: &[u8]) -> std::io::Result<f64> {
    if resp.len() < 6 || resp[0] != 0xCC || resp[2] != 0 {
        return Err(bad("read tag refused"));
    }
    let data = &resp[6..];
    let get = |n: usize| data.get(..n).ok_or_else(|| bad("short value"));
    Ok(match u16::from_le_bytes([resp[4], resp[5]]) {
        0xC1 => (get(1)?[0] != 0) as u8 as f64,
        0xC3 => i16::from_le_bytes(get(2)?.try_into().unwrap()) as f64,
        0xC4 => i32::from_le_bytes(get(4)?.try_into().unwrap()) as f64,
        0xCA => f32::from_le_bytes(get(4)?.try_into().unwrap()) as f64,
        _ => return Err(bad("unexpected CIP type")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_read_replies() {
        assert_eq!(parse_read_reply(&[0xCC, 0, 0, 0, 0xC1, 0, 1]).unwrap(), 1.0);
        assert_eq!(
            parse_read_reply(&[0xCC, 0, 0, 0, 0xC3, 0, 0xFE, 0xFF]).unwrap(),
            -2.0
        );
        let mut real = vec![0xCC, 0, 0, 0, 0xCA, 0];
        real.extend_from_slice(&12.5f32.to_le_bytes());
        assert_eq!(parse_read_reply(&real).unwrap(), 12.5);
        assert!(
            parse_read_reply(&[0xCC, 0, 0x05, 0]).is_err(),
            "unknown tag"
        );
    }

    #[test]
    fn blocks_fit_their_public_images() {
        let snap = shared();
        let snap = snap.read().unwrap();
        for b in FILLER_BLOCKS.iter().chain(PACKER_BLOCKS) {
            assert!(snap.dbs[&b.public_db].len() >= b.start + b.len);
        }
        assert_eq!(snap.capper.len(), CAPPER_TAGS.len());
    }
}
