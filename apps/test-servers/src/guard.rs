//! Connection admission for the public listeners: a cap on open connections in total and per
//! client address, and on new connections per address per minute.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Limits {
    pub max_total: usize,
    pub max_per_ip: usize,
    pub max_new_per_minute: u32,
}

#[derive(Default)]
struct PerIp {
    open: usize,
    window: Option<Instant>,
    new_in_window: u32,
}

pub struct Guard {
    name: &'static str,
    limits: Limits,
    state: Mutex<(usize, HashMap<IpAddr, PerIp>)>,
}

/// Held for the life of a connection; frees its slot when dropped.
pub struct Permit {
    guard: Arc<Guard>,
    ip: IpAddr,
}

impl Guard {
    pub fn new(name: &'static str, limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            name,
            limits,
            state: Mutex::new((0, HashMap::new())),
        })
    }

    /// A slot for a new connection from `ip`, or `None` (and the caller closes the socket).
    pub fn admit(self: &Arc<Self>, ip: IpAddr) -> Option<Permit> {
        let mut state = self.state.lock().unwrap();
        let (total, per_ip) = &mut *state;
        if *total >= self.limits.max_total {
            tracing::debug!("{}: refused {ip}: {} connections open", self.name, total);
            return None;
        }
        let entry = per_ip.entry(ip).or_default();
        let now = Instant::now();
        match entry.window {
            Some(start) if now.duration_since(start) < Duration::from_secs(60) => {}
            _ => {
                entry.window = Some(now);
                entry.new_in_window = 0;
            }
        }
        if entry.open >= self.limits.max_per_ip
            || entry.new_in_window >= self.limits.max_new_per_minute
        {
            tracing::debug!("{}: refused {ip}: per-address limit", self.name);
            return None;
        }
        entry.open += 1;
        entry.new_in_window += 1;
        *total += 1;
        Some(Permit {
            guard: self.clone(),
            ip,
        })
    }

    pub fn open(&self) -> usize {
        self.state.lock().unwrap().0
    }

    /// Forget addresses with nothing open and an old window (keeps the map small).
    pub fn sweep(&self) {
        let mut state = self.state.lock().unwrap();
        state.1.retain(|_, e| {
            e.open > 0
                || e.window
                    .is_some_and(|w| w.elapsed() < Duration::from_secs(60))
        });
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self.guard.state.lock().unwrap();
        let (total, per_ip) = &mut *state;
        *total = total.saturating_sub(1);
        if let Some(entry) = per_ip.get_mut(&self.ip) {
            entry.open = entry.open.saturating_sub(1);
        }
    }
}

/// A token bucket: `rate` requests per second, bursts up to `burst`. `take` waits when empty, so
/// a fast client is slowed down rather than cut off.
pub struct Bucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last: Instant,
}

impl Bucket {
    pub fn new(rate: f64, burst: f64) -> Self {
        Self {
            rate,
            burst,
            tokens: burst,
            last: Instant::now(),
        }
    }

    pub async fn take(&mut self) {
        let now = Instant::now();
        self.tokens =
            (self.tokens + now.duration_since(self.last).as_secs_f64() * self.rate).min(self.burst);
        self.last = now;
        if self.tokens < 1.0 {
            let wait = (1.0 - self.tokens) / self.rate;
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
            self.tokens = 1.0;
            self.last = Instant::now();
        }
        self.tokens -= 1.0;
    }
}

/// Answer budget for a public UDP port (FINS, BACnet). Requests are not connections, so the source
/// address can be forged: every answer is charged to the address it goes to, in packets and bytes,
/// and to a total budget. An answer over budget is not sent. The per-address budget keeps what
/// anyone can aim at one victim negligible; the total keeps the port small whatever happens.
pub struct UdpLimits {
    /// Answers per second per address, and the burst.
    pub per_ip_packets: (f64, f64),
    /// Answer bytes per second per address, and the burst.
    pub per_ip_bytes: (f64, f64),
    /// Answers and bytes per second over all addresses (burst = one second's worth).
    pub total_packets: f64,
    pub total_bytes: f64,
}

#[derive(Clone, Copy)]
struct Tokens {
    packets: f64,
    bytes: f64,
    at: Instant,
}

pub struct UdpLimiter {
    limits: UdpLimits,
    per_ip: HashMap<IpAddr, Tokens>,
    total: Tokens,
}

impl UdpLimiter {
    pub fn new(limits: UdpLimits) -> Self {
        let total = Tokens {
            packets: limits.total_packets,
            bytes: limits.total_bytes,
            at: Instant::now(),
        };
        Self {
            limits,
            per_ip: HashMap::new(),
            total,
        }
    }

    /// May an answer of `len` bytes go to `ip` now? Charges the budgets when it may.
    pub fn allow(&mut self, ip: IpAddr, len: usize, now: Instant) -> bool {
        let l = &self.limits;
        let refill = |t: &mut Tokens, (pr, pb): (f64, f64), (br, bb): (f64, f64)| {
            let dt = now.saturating_duration_since(t.at).as_secs_f64();
            t.packets = (t.packets + dt * pr).min(pb);
            t.bytes = (t.bytes + dt * br).min(bb);
            t.at = now;
        };
        refill(
            &mut self.total,
            (l.total_packets, l.total_packets),
            (l.total_bytes, l.total_bytes),
        );
        if self.per_ip.len() >= 8192 {
            // Forget addresses whose budget has refilled (they have been quiet).
            let full = l.per_ip_packets.1 / l.per_ip_packets.0;
            self.per_ip
                .retain(|_, t| now.saturating_duration_since(t.at).as_secs_f64() < full);
            if self.per_ip.len() >= 8192 {
                return false;
            }
        }
        let entry = self.per_ip.entry(ip).or_insert(Tokens {
            packets: l.per_ip_packets.1,
            bytes: l.per_ip_bytes.1,
            at: now,
        });
        refill(entry, l.per_ip_packets, l.per_ip_bytes);
        let len = len as f64;
        if entry.packets < 1.0
            || entry.bytes < len
            || self.total.packets < 1.0
            || self.total.bytes < len
        {
            return false;
        }
        entry.packets -= 1.0;
        entry.bytes -= len;
        self.total.packets -= 1.0;
        self.total.bytes -= len;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_budget_per_address_and_total() {
        let mut l = UdpLimiter::new(UdpLimits {
            per_ip_packets: (2.0, 4.0),
            per_ip_bytes: (1000.0, 1000.0),
            total_packets: 6.0,
            total_bytes: 100_000.0,
        });
        let t0 = Instant::now();
        let a: IpAddr = "10.0.0.1".parse().unwrap();
        let b: IpAddr = "10.0.0.2".parse().unwrap();
        for _ in 0..4 {
            assert!(l.allow(a, 10, t0));
        }
        assert!(!l.allow(a, 10, t0), "burst used up");
        assert!(
            l.allow(a, 10, t0 + Duration::from_millis(500)),
            "refills at 2/s"
        );
        assert!(
            !l.allow(b, 2000, t0 + Duration::from_millis(500)),
            "bytes cap"
        );
        assert!(l.allow(b, 10, t0 + Duration::from_millis(500)));
        // Total: 6 a second, 3 left now; a fresh address still has its own 4.
        let c: IpAddr = "10.0.0.3".parse().unwrap();
        let t1 = t0 + Duration::from_millis(500);
        for _ in 0..3 {
            assert!(l.allow(c, 10, t1));
        }
        assert!(!l.allow(c, 10, t1), "total cap");
    }

    #[test]
    fn caps_per_address_and_total() {
        let g = Guard::new(
            "t",
            Limits {
                max_total: 3,
                max_per_ip: 2,
                max_new_per_minute: 10,
            },
        );
        let a: IpAddr = "10.0.0.1".parse().unwrap();
        let b: IpAddr = "10.0.0.2".parse().unwrap();
        let p1 = g.admit(a).unwrap();
        let _p2 = g.admit(a).unwrap();
        assert!(g.admit(a).is_none(), "third from one address");
        let _p3 = g.admit(b).unwrap();
        assert!(g.admit(b).is_none(), "total cap");
        drop(p1);
        assert!(g.admit(b).is_some(), "slot freed");
    }

    #[test]
    fn caps_new_connections_per_minute() {
        let g = Guard::new(
            "t",
            Limits {
                max_total: 100,
                max_per_ip: 100,
                max_new_per_minute: 3,
            },
        );
        let a: IpAddr = "10.0.0.1".parse().unwrap();
        for _ in 0..3 {
            drop(g.admit(a).unwrap());
        }
        assert!(g.admit(a).is_none());
    }
}
