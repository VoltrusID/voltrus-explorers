//! The public Omron FINS endpoint: the M2 capper of line 2, an Omron NJ501 (the same machine the
//! EtherNet/IP endpoint shows, values from the line 2 snapshot). A CPU image on loopback (the
//! Explorers' FINS simulator, mt-fins, in read-only mode) updated once a second.
//! - FINS/TCP: the public port admits connections and pipes them to the loopback server.
//! - FINS/UDP: answered here against the same memory, within a per-address and total answer
//!   budget, and reads over UDP are capped at 64 words / 128 bits (answers stay small).
//!
//! DM layout (32-bit values low word first, as Omron CPUs store them):
//! - D0 running, D1 fault (0/1), D2 stop code
//! - D4 speed (bottles/min, REAL), D6 cycle time (ms, REAL), D8 good count (DINT), D10 reject count
//!   (DINT), D12 OEE, D14 availability, D16 performance, D18 quality (%, REAL), D20 downtime (min,
//!   REAL), D22 cap torque (N·cm, REAL)
//! - D100 heartbeat (+1 per second), D101..D102 Unix time (UDINT), D103 1 = live
//! - CIO 0.00 running, 0.01 fault, 0.02 live
//!
//! Every write (memory area write, bit or word) and RUN/STOP answers end code 0x2102.

use std::net::SocketAddr;
use std::time::Instant;

use anyhow::{Context, Result};
use mt_fins::frame::{HEADER_LEN, encode_response};
use mt_fins::{Command, FinsAddress, FinsArea, FinsHeader, FinsServer};
use tokio::net::UdpSocket;

use crate::guard::{UdpLimiter, UdpLimits};
use crate::line::{self, CipKind};

/// The capper's FINS node number (TCP clients learn it in the handshake).
pub const NODE: u8 = 1;
pub const STATUS_WORD: u16 = 100;
/// Largest read answered over UDP.
pub const UDP_MAX_WORDS: u16 = 64;
pub const UDP_MAX_BITS: u16 = 128;
/// "The response would be too long".
const RESPONSE_TOO_LONG: u16 = 0x110B;

/// (DM word, capper tag): each tag in DM, in the order of the EtherNet/IP tags.
pub fn layout() -> Vec<(u16, &'static str, CipKind)> {
    let mut out = Vec::new();
    let mut word = 0u16;
    for (name, kind) in line::CAPPER_TAGS {
        // Bools and INTs take one word, then 32-bit values start on an even word.
        if matches!(kind, CipKind::Dint | CipKind::Real) && word % 2 == 1 {
            word += 1;
        }
        out.push((word, *name, *kind));
        word += match kind {
            CipKind::Bool | CipKind::Int => 1,
            _ => 2,
        };
    }
    out
}

pub async fn start(internal: SocketAddr) -> Result<FinsServer> {
    let server = FinsServer::start_on(internal.ip(), internal.port(), NODE, None)
        .await
        .with_context(|| format!("FINS on {internal}"))?;
    {
        let mem = server.memory();
        let mut m = mem.lock().unwrap();
        m.read_only = true;
        m.model = "NJ501-1300".into();
        m.version = "01.60".into();
    }
    Ok(server)
}

/// The DM words for the snapshot's capper values.
pub fn words(line: &line::Snapshot) -> Vec<u16> {
    let map = layout();
    let len = map.last().map_or(0, |(w, _, k)| {
        *w as usize
            + match k {
                CipKind::Bool | CipKind::Int => 1,
                _ => 2,
            }
    });
    let mut out = vec![0u16; len];
    for (w, name, kind) in map {
        let v = line.capper.get(name).copied().unwrap_or(0.0);
        let w = w as usize;
        match kind {
            CipKind::Bool => out[w] = (v >= 0.5) as u16,
            CipKind::Int => {
                out[w] = (v.round().clamp(i16::MIN as f64, i16::MAX as f64) as i16) as u16
            }
            CipKind::Dint => {
                let x = v.trunc().clamp(i32::MIN as f64, i32::MAX as f64) as i32 as u32;
                out[w] = x as u16;
                out[w + 1] = (x >> 16) as u16;
            }
            CipKind::Real => {
                let x = (v as f32).to_bits();
                out[w] = x as u16;
                out[w + 1] = (x >> 16) as u16;
            }
        }
    }
    out
}

pub fn update(server: &FinsServer, line: &line::Shared, unix: u32) {
    let (dm, heartbeat, live) = {
        let snap = line.read().unwrap();
        (words(&snap), snap.heartbeat, snap.enip_live)
    };
    let mem = server.memory();
    let mut m = mem.lock().unwrap();
    let _ = m.write_words(FinsAddress::new(FinsArea::Dm, 0), &dm);
    let status = [
        heartbeat as u16,
        unix as u16,
        (unix >> 16) as u16,
        live as u16,
    ];
    let _ = m.write_words(FinsAddress::new(FinsArea::Dm, STATUS_WORD), &status);
    let cio = (dm[0] & 1) | ((dm[1] & 1) << 1) | ((live as u16) << 2);
    let _ = m.write_words(FinsAddress::new(FinsArea::Cio, 0), &[cio]);
}

/// The answer to one FINS/UDP datagram, or None (not a command, or no response wanted).
pub fn answer_udp(server: &FinsServer, frame: &[u8]) -> Option<Vec<u8>> {
    let header = FinsHeader::decode(frame)?;
    if header.is_response() || frame.len() < HEADER_LEN + 2 {
        return None;
    }
    let body = &frame[HEADER_LEN..];
    let too_big = match Command::decode(body) {
        Ok(Command::ReadWords { count, .. }) => count > UDP_MAX_WORDS,
        Ok(Command::ReadBits { count, .. }) => count > UDP_MAX_BITS,
        _ => false,
    };
    if too_big {
        if header.icf & 0x01 != 0 {
            return None;
        }
        let code = u16::from_be_bytes([body[0], body[1]]);
        return Some(encode_response(
            &header.reply(),
            code,
            RESPONSE_TOO_LONG,
            &[],
        ));
    }
    let mem = server.memory();
    let (reply, _) = mt_fins::server::handle(&mem, frame)?;
    (!reply.is_empty()).then_some(reply)
}

pub fn udp_limits() -> UdpLimits {
    UdpLimits {
        per_ip_packets: (20.0, 40.0),
        per_ip_bytes: (4096.0, 8192.0),
        total_packets: 400.0,
        total_bytes: 131_072.0,
    }
}

pub async fn serve_udp(socket: UdpSocket, server: std::sync::Arc<FinsServer>) {
    let mut limiter = UdpLimiter::new(udp_limits());
    let mut buf = [0u8; 2048];
    loop {
        let Ok((n, peer)) = socket.recv_from(&mut buf).await else {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            continue;
        };
        let Some(reply) = answer_udp(&server, &buf[..n]) else {
            continue;
        };
        if limiter.allow(peer.ip(), reply.len(), Instant::now()) {
            let _ = socket.send_to(&reply, peer).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_fins::{FinsClient, FinsConfig, Transport};

    #[test]
    fn layout_matches_the_docs() {
        let map = layout();
        let at = |name: &str| map.iter().find(|m| m.1 == name).unwrap().0;
        assert_eq!(at("Capper_Running"), 0);
        assert_eq!(at("Capper_Fault"), 1);
        assert_eq!(at("Capper_StopCode"), 2);
        assert_eq!(at("Capper_Speed_bpm"), 4);
        assert_eq!(at("Capper_GoodCount"), 8);
        assert_eq!(at("Capper_RejectCount"), 10);
        assert_eq!(at("Capper_OEE"), 12);
        assert_eq!(at("Capper_Downtime_min"), 20);
        assert_eq!(at("Capper_CapTorque_Ncm"), 22);
        assert!(STATUS_WORD as usize > 24);
    }

    #[tokio::test]
    async fn serves_the_capper_over_tcp_and_udp_and_refuses_writes() {
        let server = std::sync::Arc::new(start("127.0.0.1:0".parse().unwrap()).await.unwrap());
        let line = line::shared();
        {
            let mut s = line.write().unwrap();
            s.capper.insert("Capper_Running", 1.0);
            s.capper.insert("Capper_Speed_bpm", 301.5);
            s.capper.insert("Capper_GoodCount", 123_456.0);
            s.heartbeat = 5;
            s.enip_live = true;
        }
        update(&server, &line, 1_800_000_000);
        // UDP through our own answer loop on another port.
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let udp_port = udp.local_addr().unwrap().port();
        tokio::spawn(serve_udp(udp, server.clone()));
        for (transport, port) in [(Transport::Tcp, server.port()), (Transport::Udp, udp_port)] {
            let mut cfg = FinsConfig::new("127.0.0.1", port);
            cfg.transport = transport;
            cfg.timeout_ms = 2000;
            let c = FinsClient::connect(cfg, None).await.unwrap();
            let w = c
                .read_words(FinsAddress::new(FinsArea::Dm, 0), 12)
                .await
                .unwrap();
            assert_eq!(w[0], 1, "{transport:?}");
            let speed = f32::from_bits(((w[5] as u32) << 16) | w[4] as u32);
            assert_eq!(speed, 301.5);
            assert_eq!(((w[9] as u32) << 16) | w[8] as u32, 123_456);
            let st = c
                .read_words(FinsAddress::new(FinsArea::Dm, STATUS_WORD), 4)
                .await
                .unwrap();
            assert_eq!(st[0], 5);
            assert_eq!(st[3], 1);
            let cio = FinsAddress {
                area: FinsArea::Cio,
                word: 0,
                bit: Some(0),
            };
            assert_eq!(c.read_bits(cio, 3).await.unwrap(), vec![true, false, true]);
            let err = c
                .write_words(FinsAddress::new(FinsArea::Dm, 4), &[0])
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("write-protected"),
                "{transport:?}: {err}"
            );
            assert!(c.stop().await.is_err());
            assert_eq!(c.controller_data().await.unwrap().model, "NJ501-1300");
            c.disconnect().await;
        }
    }

    #[test]
    fn large_udp_reads_are_refused_small() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let server = rt.block_on(start("127.0.0.1:0".parse().unwrap())).unwrap();
        let h = FinsHeader::command(0, 1, 0, 0, 2, 0, 7);
        let mut frame = Vec::new();
        h.encode(&mut frame);
        // Memory area read, DM (0x82) word 0, 500 words.
        frame.extend_from_slice(&[0x01, 0x01, 0x82, 0x00, 0x00, 0x00, 0x01, 0xF4]);
        let reply = answer_udp(&server, &frame).unwrap();
        assert!(
            reply.len() <= frame.len(),
            "no amplification: {} > {}",
            reply.len(),
            frame.len()
        );
        assert_eq!(&reply[12..14], &[0x11, 0x0B]);
        // 64 words are answered.
        let n = frame.len();
        frame[n - 2..].copy_from_slice(&64u16.to_be_bytes());
        assert_eq!(answer_udp(&server, &frame).unwrap().len(), 14 + 128);
    }
}
