//! In-process numbers both apps report the same way (stderr lines starting `SPIKE `), so a
//! script can compare them: time to the first frame since the launcher's clock, and how long
//! each view build took. Process CPU and memory are read from outside (/proc).

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Builds {
    micros: Vec<u32>,
    since: Option<Instant>,
}

static BUILDS: Mutex<Builds> = Mutex::new(Builds { micros: Vec::new(), since: None });

fn enabled() -> bool {
    std::env::var_os("SPIKE_METRICS").is_some()
}

fn epoch_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Report the first frame once: ms since `SPIKE_T0_MS` (the launcher's epoch ms before exec).
pub fn first_frame(what: &str) {
    static DONE: Mutex<bool> = Mutex::new(false);
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if *done {
        return;
    }
    *done = true;
    if let Some(t0) = std::env::var("SPIKE_T0_MS").ok().and_then(|v| v.parse::<f64>().ok()) {
        eprintln!("SPIKE first_frame_ms={:.1} at={what}", epoch_ms() - t0);
    }
}

/// Record one view build. Every 5 s (with `SPIKE_METRICS` set) print count, p50, p95 and max.
pub fn view_built(took: Duration) {
    if !enabled() {
        return;
    }
    let mut b = BUILDS.lock().unwrap_or_else(|e| e.into_inner());
    b.micros.push(took.as_micros().min(u32::MAX as u128) as u32);
    let since = *b.since.get_or_insert_with(Instant::now);
    if since.elapsed() >= Duration::from_secs(5) {
        let mut v = std::mem::take(&mut b.micros);
        v.sort_unstable();
        let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize] as f64 / 1000.0;
        eprintln!(
            "SPIKE builds={} per_s={:.1} build_ms_p50={:.3} p95={:.3} max={:.3}",
            v.len(),
            v.len() as f64 / since.elapsed().as_secs_f64(),
            at(0.5),
            at(0.95),
            at(1.0)
        );
        b.since = Some(Instant::now());
    }
}
