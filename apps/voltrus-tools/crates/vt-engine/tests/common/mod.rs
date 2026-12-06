//! Helpers the engine's session tests share.

use std::net::{TcpListener, UdpSocket};
use std::sync::atomic::{AtomicU16, Ordering};

/// First of the ports tests take, and how many there are.
const FIRST: u16 = 20_000;
const COUNT: u16 = 12_000;

/// Ports one test process counts on before it reaches the next one's.
const STRIDE: u16 = 64;

/// Ports handed out by this test binary so far.
static TAKEN: AtomicU16 = AtomicU16::new(0);

/// A port free on every interface, for TCP and UDP, that a simulator can
/// bind later.
///
/// It comes from below every system's ephemeral range (Linux from 32768,
/// Windows and macOS from 49152), so no socket the system numbers itself, a
/// client's or another test's, takes it between this check and the bind. A
/// port bound to 0 and dropped has no such guarantee: on Windows another
/// socket was seen to get it in that window. Each process starts at its own
/// block of ports and never hands out a port twice.
///
/// Under cargo-nextest every test is a process of its own, run alongside
/// others: the block is the test's slot, which no other running test has
/// (two process ids can fall on the same block). Under cargo test, one
/// binary runs at a time and the process id spreads them out.
pub fn free_port() -> u16 {
    let blocks = u32::from(COUNT / STRIDE);
    let slot = std::env::var("NEXTEST_TEST_GLOBAL_SLOT")
        .ok()
        .and_then(|slot| slot.parse::<u32>().ok())
        .unwrap_or_else(std::process::id);
    let start = u16::try_from(slot % blocks).unwrap_or(0) * STRIDE;
    for _ in 0..COUNT {
        let offset = TAKEN.fetch_add(1, Ordering::Relaxed) % COUNT;
        let port = FIRST + (start + offset) % COUNT;
        let tcp = TcpListener::bind(("0.0.0.0", port));
        let udp = UdpSocket::bind(("0.0.0.0", port));
        if tcp.is_ok() && udp.is_ok() {
            return port;
        }
    }
    panic!("no free port between {FIRST} and {}", FIRST + COUNT - 1);
}
