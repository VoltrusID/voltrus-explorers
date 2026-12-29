//! The public EtherNet/IP endpoint: a Logix-style target on loopback (the Explorers' EtherNet/IP
//! adapter, mt-enip) holding the capper's tags, read-only, updated once a second from the line 2
//! snapshot. The public TCP port admits connections and pipes them to it; UDP ListIdentity is
//! answered here, rate-limited so the port cannot be used to amplify traffic.
//!
//! Tags: the Omron capper's `Capper_*` tags (see line.rs), plus `Heartbeat` (DINT, +1 per
//! second), `UnixTime` (DINT) and `Live` (BOOL, 1 while the values come from the demo plant).
//! Every Write Tag answers 0x0E (attribute not settable).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use mt_enip::server::assign_scalar;
use mt_enip::{CipDataType, CipTagDef, CipValue, EnipServerConfig, EnipServerState};
use tokio::net::UdpSocket;

use crate::line::{self, CipKind};

pub async fn start(internal: SocketAddr) -> Result<Arc<EnipServerState>> {
    let def = |name: &str, data_type: CipDataType, initial_value: CipValue| CipTagDef {
        name: name.to_owned(),
        data_type,
        element_count: 1,
        initial_value,
        template_id: None,
        read_only: true,
    };
    let mut tags: Vec<CipTagDef> = line::CAPPER_TAGS
        .iter()
        .map(|(name, kind)| match kind {
            CipKind::Bool => def(name, CipDataType::Bool, CipValue::Bool(false)),
            CipKind::Int => def(name, CipDataType::Int, CipValue::Int(0)),
            CipKind::Dint => def(name, CipDataType::Dint, CipValue::Dint(0)),
            CipKind::Real => def(name, CipDataType::Real, CipValue::Real(0.0)),
        })
        .collect();
    tags.push(def("Heartbeat", CipDataType::Dint, CipValue::Dint(0)));
    tags.push(def("UnixTime", CipDataType::Dint, CipValue::Dint(0)));
    tags.push(def("Live", CipDataType::Bool, CipValue::Bool(false)));
    let (state, mut log, _shutdown) = mt_enip::start_enip_server(
        EnipServerConfig {
            port: internal.port(),
            bind_addr: internal.ip().to_string(),
        },
        tags,
        Vec::new(),
    )
    .await
    .with_context(|| format!("EtherNet/IP on {internal}"))?;
    state
        .read_only
        .store(true, std::sync::atomic::Ordering::Relaxed);
    *state.program_name.lock() = "Voltrus_Line2_Capper".into();
    // The server logs every request to this channel; keep it drained.
    tokio::spawn(async move {
        let _shutdown = _shutdown;
        while log.recv().await.is_some() {}
    });
    Ok(state)
}

fn value(kind: CipKind, v: f64) -> CipValue {
    match kind {
        CipKind::Bool => CipValue::Bool(v >= 0.5),
        CipKind::Int => CipValue::Int(v.round().clamp(i16::MIN as f64, i16::MAX as f64) as i16),
        CipKind::Dint => CipValue::Dint(v.trunc().clamp(i32::MIN as f64, i32::MAX as f64) as i32),
        CipKind::Real => CipValue::Real(v as f32),
    }
}

pub async fn update(state: &EnipServerState, line: &line::Shared, unix: u32) {
    let (values, heartbeat, live) = {
        let snap = line.read().unwrap();
        let values: Vec<(&'static str, CipValue)> = line::CAPPER_TAGS
            .iter()
            .map(|(name, kind)| (*name, value(*kind, snap.capper[name])))
            .collect();
        (values, snap.heartbeat, snap.enip_live)
    };
    let mut tags = state.tags.lock().await;
    let mut set = |name: &str, v: CipValue| {
        if let Some(entry) = tags.get_mut(name) {
            assign_scalar(entry, v);
        }
    };
    for (name, v) in values {
        set(name, v);
    }
    set("Heartbeat", CipValue::Dint(heartbeat as i32));
    set("UnixTime", CipValue::Dint(unix as i32));
    set("Live", CipValue::Bool(live));
}

/// Answer UDP ListIdentity on `socket`, advertising `ip:44818`. At most one answer per address
/// every two seconds and 20 a second in total; the rest are dropped.
pub async fn answer_list_identity(socket: UdpSocket, ip: Ipv4Addr, tcp_port: u16) {
    let reply = mt_enip::packets::build_list_identity_response(ip.octets(), tcp_port);
    let mut last: HashMap<IpAddr, Instant> = HashMap::new();
    let mut window = (Instant::now(), 0u32);
    let mut buf = [0u8; 600];
    loop {
        let Ok((n, peer)) = socket.recv_from(&mut buf).await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        if !is_list_identity(&buf[..n]) {
            continue;
        }
        let now = Instant::now();
        if now.duration_since(window.0) >= Duration::from_secs(1) {
            window = (now, 0);
        }
        if window.1 >= 20 {
            continue;
        }
        if last
            .get(&peer.ip())
            .is_some_and(|at| now.duration_since(*at) < Duration::from_secs(2))
        {
            continue;
        }
        if last.len() > 4096 {
            last.retain(|_, at| now.duration_since(*at) < Duration::from_secs(2));
        }
        last.insert(peer.ip(), now);
        window.1 += 1;
        let mut answer = reply.clone();
        answer[12..20].copy_from_slice(&buf[12..20]);
        let _ = socket.send_to(&answer, peer).await;
    }
}

/// A ListIdentity request: command 0x63, no body (24 bytes).
pub fn is_list_identity(packet: &[u8]) -> bool {
    packet.len() == 24 && u16::from_le_bytes([packet[0], packet[1]]) == 0x63
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_convert_like_the_plc() {
        assert_eq!(value(CipKind::Bool, 1.0), CipValue::Bool(true));
        assert_eq!(value(CipKind::Int, 31.6), CipValue::Int(32));
        assert_eq!(value(CipKind::Int, 1e9), CipValue::Int(i16::MAX));
        assert_eq!(value(CipKind::Dint, 1234.9), CipValue::Dint(1234));
        assert_eq!(value(CipKind::Real, 0.5), CipValue::Real(0.5));
    }

    #[test]
    fn only_bare_list_identity_requests_are_answered() {
        let mut req = [0u8; 24];
        req[0] = 0x63;
        assert!(is_list_identity(&req));
        req[0] = 0x65;
        assert!(!is_list_identity(&req));
        let mut long = vec![0u8; 40];
        long[0] = 0x63;
        assert!(
            !is_list_identity(&long),
            "a request with a body could be an amplifier probe"
        );
    }
}

#[cfg(test)]
mod server_tests {
    use super::*;

    /// The target serves the snapshot, and the poller's own CIP client reads it.
    #[tokio::test]
    async fn serves_the_snapshot() {
        let state = start("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let line = line::shared();
        {
            let mut snap = line.write().unwrap();
            snap.capper.insert("Capper_Speed_bpm", 301.5);
            snap.capper.insert("Capper_GoodCount", 123_456.0);
            snap.capper.insert("Capper_Running", 1.0);
            snap.heartbeat = 7;
            snap.enip_live = true;
        }
        update(&state, &line, 1_800_000_000).await;
        let addr: SocketAddr = format!("127.0.0.1:{}", state.tcp_port()).parse().unwrap();
        let mut c = line::EnipConn::connect(addr).await.unwrap();
        assert_eq!(c.read_tag("Capper_Speed_bpm").await.unwrap(), 301.5);
        assert_eq!(c.read_tag("Capper_GoodCount").await.unwrap(), 123_456.0);
        assert_eq!(c.read_tag("Capper_Running").await.unwrap(), 1.0);
        assert_eq!(c.read_tag("Heartbeat").await.unwrap(), 7.0);
        assert_eq!(c.read_tag("Live").await.unwrap(), 1.0);
        assert!(c.read_tag("Nope").await.is_err());
        let tags = state.tags.lock().await;
        assert!(
            tags.values().all(|t| t.read_only),
            "every tag refuses writes"
        );
    }
}
