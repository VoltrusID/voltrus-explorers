//! The public S7 endpoint: an S7 CPU image on loopback (the Explorers' S7 simulator, mt-s7, in
//! read-only mode) that the line 2 snapshot updates once a second. The public port only admits
//! connections and pipes them to it, like the OPC UA proxy.
//!
//! Data blocks (big-endian, as on a Siemens CPU):
//! - DB1   M1 filler (S7-1500), the plant filler's DB1
//! - DB2   M4 case packer (S7-1200), the plant packer's DB1
//! - DB20  G120 drive of the case packer, bytes 100..122
//! - DB100 server status: heartbeat DINT at 0, Unix time DINT at 4, live BOOL at 8.0
//!
//! Every write is refused: Write Var items answer 0x03 (access not allowed), PLC stop/start and
//! block delete answer 0xD241. Reads of other DBs answer 0x0A (object does not exist).

use std::net::SocketAddr;

use anyhow::{Context, Result};
use mt_s7::{S7Area, S7Server, S7ServerOptions};

use crate::line;

pub const STATUS_DB: u16 = 100;

pub async fn start(internal: SocketAddr) -> Result<S7Server> {
    let server = S7Server::start_with_options(
        internal.port(),
        Vec::new(),
        S7ServerOptions {
            bind: internal.ip(),
            pdu_size: 480,
            traffic: None,
            read_only: true,
        },
    )
    .await
    .with_context(|| format!("S7 on {internal}"))?;
    for db in [1, 2, 20] {
        server.set_bytes(S7Area::DB, db, 0, &[0; 128]).await;
    }
    server.set_bytes(S7Area::DB, STATUS_DB, 0, &[0; 16]).await;
    Ok(server)
}

/// Copy the snapshot into the image.
pub async fn update(server: &S7Server, line: &line::Shared, unix: u32) {
    let (dbs, status) = {
        let snap = line.read().unwrap();
        let mut status = Vec::with_capacity(16);
        status.extend_from_slice(&snap.heartbeat.to_be_bytes());
        status.extend_from_slice(&unix.to_be_bytes());
        status.push(snap.s7_live as u8);
        (snap.dbs.clone(), status)
    };
    for (db, bytes) in dbs {
        server.set_bytes(S7Area::DB, db, 0, &bytes).await;
    }
    server.set_bytes(S7Area::DB, STATUS_DB, 0, &status).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The image serves what the snapshot holds, and the poller's own S7 client reads it.
    #[tokio::test]
    async fn serves_the_snapshot() {
        let server = start("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let line = line::shared();
        {
            let mut snap = line.write().unwrap();
            snap.dbs.get_mut(&1).unwrap()[4..8].copy_from_slice(&281.5f32.to_be_bytes());
            snap.dbs.get_mut(&20).unwrap()[102..106].copy_from_slice(&38.25f32.to_be_bytes());
            snap.heartbeat = 42;
            snap.s7_live = true;
        }
        update(&server, &line, 1_800_000_000).await;
        let addr: SocketAddr = format!("127.0.0.1:{}", server.port()).parse().unwrap();
        let mut c = line::S7Conn::connect(addr).await.unwrap();
        assert_eq!(c.read_db(1, 4, 4).await.unwrap(), 281.5f32.to_be_bytes());
        assert_eq!(c.read_db(20, 102, 4).await.unwrap(), 38.25f32.to_be_bytes());
        let status = c.read_db(STATUS_DB, 0, 9).await.unwrap();
        assert_eq!(&status[..4], &42u32.to_be_bytes());
        assert_eq!(&status[4..8], &1_800_000_000u32.to_be_bytes());
        assert_eq!(status[8], 1);
        assert!(c.read_db(5, 0, 4).await.is_err(), "no DB5");
    }
}
