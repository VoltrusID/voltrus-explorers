//! The public Mitsubishi MC protocol (SLMP) endpoint: the M3 labeller of line 2, a MELSEC iQ-R
//! (R04ENCPU). A MELSEC CPU image on loopback (the Explorers' MC simulator, mt-melsec, in read-only
//! mode) that the sites snapshot updates once a second; the public TCP ports only admit
//! connections and pipe them to it, like the S7 proxy. 3E and 4E frames, binary and ASCII.
//!
//! Devices:
//! - D5000..D5014: the labeller, exactly as its PLC holds them (see `sites::LABELLER`; 32-bit
//!   counts low word first, percentages and downtime × 10)
//! - D5100 heartbeat (+1 per second), D5101..D5102 Unix time (low word first), D5103 1 = live
//! - M0 running, M1 fault, M2 live
//!
//! Batch writes (words or bits) answer end code 0xC055 and remote RUN/STOP 0xC05F; commands the
//! simulator does not have (random read/write, …) 0xC059. Everything else in the CPU reads as 0.

use std::net::SocketAddr;

use anyhow::{Context, Result};
use mt_melsec::{McAddress, McDevice, McServer};

use crate::sites;

pub const STATUS_BASE: u32 = 5100;

pub async fn start(internal: SocketAddr) -> Result<McServer> {
    let server = McServer::start_on(internal.ip(), internal.port(), None)
        .await
        .with_context(|| format!("MC on {internal}"))?;
    {
        let mem = server.memory();
        let mut m = mem.lock().unwrap();
        m.read_only = true;
        m.model = "R04ENCPU".into();
        m.model_code = 0x4805;
    }
    Ok(server)
}

pub fn update(server: &McServer, sites: &sites::Shared, unix: u32) {
    let (words, heartbeat, live) = {
        let s = sites.read().unwrap();
        (s.labeller, s.heartbeat, s.labeller_live)
    };
    let mem = server.memory();
    let mut m = mem.lock().unwrap();
    let d = |n: u32| McAddress::new(McDevice::D, n);
    let _ = m.write_words(d(sites::LABELLER_BASE as u32), &words);
    let status = [
        heartbeat as u16,
        unix as u16,
        (unix >> 16) as u16,
        live as u16,
    ];
    let _ = m.write_words(d(STATUS_BASE), &status);
    m.set_bit(McDevice::M, 0, words[0] != 0);
    m.set_bit(McDevice::M, 1, words[1] != 0);
    m.set_bit(McDevice::M, 2, live);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_melsec::{McClient, McConfig, McError};

    #[tokio::test]
    async fn serves_the_labeller_and_refuses_writes() {
        let server = start("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let sites = sites::shared();
        {
            let mut s = sites.write().unwrap();
            s.labeller[0] = 1;
            s.labeller[3] = 312;
            s.labeller[5] = 0x2345;
            s.labeller[6] = 0x0001;
            s.heartbeat = 9;
            s.labeller_live = true;
        }
        update(&server, &sites, 1_800_000_000);
        let mut cfg = McConfig::new("127.0.0.1", server.port());
        cfg.timeout_ms = 2000;
        let c = McClient::connect(cfg, None).await.unwrap();
        let w = c
            .read_words(McAddress::new(McDevice::D, 5000), 7)
            .await
            .unwrap();
        assert_eq!(w, vec![1, 0, 0, 312, 0, 0x2345, 1]);
        let st = c
            .read_words(McAddress::new(McDevice::D, 5100), 4)
            .await
            .unwrap();
        assert_eq!(st[0], 9);
        assert_eq!(((st[2] as u32) << 16) | st[1] as u32, 1_800_000_000);
        assert_eq!(st[3], 1);
        assert_eq!(
            c.read_bits(McAddress::new(McDevice::M, 0), 3)
                .await
                .unwrap(),
            vec![true, false, true]
        );
        let err = c
            .write_words(McAddress::new(McDevice::D, 5003), &[0])
            .await
            .unwrap_err();
        assert!(matches!(err, McError::EndCode { code: 0xC055 }), "{err}");
        assert!(c.remote_stop().await.is_err());
        assert_eq!(c.read_cpu_model().await.unwrap().0, "R04ENCPU");
        assert_eq!(
            c.read_words(McAddress::new(McDevice::D, 5003), 1)
                .await
                .unwrap(),
            vec![312]
        );
    }
}
