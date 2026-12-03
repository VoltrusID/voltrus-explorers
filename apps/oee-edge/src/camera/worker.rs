//! The camera's source thread: reads frames (reopening a live source with backoff after an error), runs
//! them through the [`Pipeline`], queues a snapshot per count and tells the async side what happened.

use super::health::Thumb;
use super::picture;
use super::pipeline::{Pipeline, State};
use super::settings::Settings;
use super::snapshots::{Kind, Meta, Queue};
use super::source::{self, Source};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// From the async side to the source thread.
pub enum Ctrl {
    Configure {
        settings: Option<Box<Settings>>,
        active: bool,
        rev: i64,
        reference: Option<Thumb>,
    },
    Still,
}

/// From the source thread to the async side.
pub enum Out {
    State(State, Option<String>),
    Total(u64),
    Reference(Thumb),
    Still(u64, Vec<u8>),
    Snapshot,
    /// Once a second, with the frame rate.
    Alive(f64),
}

/// The source thread: frames through the pipeline, snapshots to the queue, news to the async side.
pub fn frame_loop(
    source_cfg: &crate::config::CameraSource,
    mut pipeline: Pipeline,
    ctrl: std_mpsc::Receiver<Ctrl>,
    out: mpsc::UnboundedSender<Out>,
    queue: Queue,
    snap_prefix: String,
    halt: Arc<AtomicBool>,
) {
    let mut src: Option<Box<dyn Source>> = None;
    let mut backoff = Duration::from_secs(1);
    let mut want_still = true;
    let mut snap_seq = 0u64;
    let mut last_state = None;
    let (mut frames, mut window) = (0u32, Instant::now());
    let report = |s: State, d: Option<String>, last: &mut Option<(State, Option<String>)>| {
        let now = (s, d);
        if last.as_ref() != Some(&now) {
            let _ = out.send(Out::State(now.0, now.1.clone()));
            *last = Some(now);
        }
    };
    // Sleeps up to `d` in short steps; false when asked to stop.
    let nap = |d: Duration| {
        let until = Instant::now() + d;
        while Instant::now() < until {
            if halt.load(Ordering::Relaxed) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50).min(until - Instant::now()));
        }
        true
    };
    while !halt.load(Ordering::Relaxed) {
        loop {
            match ctrl.try_recv() {
                Ok(Ctrl::Configure {
                    settings,
                    active,
                    rev,
                    reference,
                }) => pipeline.configure(settings.map(|s| *s), active, rev, reference),
                Ok(Ctrl::Still) => want_still = true,
                Err(std_mpsc::TryRecvError::Empty) => break,
                Err(std_mpsc::TryRecvError::Disconnected) => return,
            }
        }
        if window.elapsed() >= Duration::from_secs(1) {
            let fps = frames as f64 / window.elapsed().as_secs_f64();
            let _ = out.send(Out::Alive(fps));
            (frames, window) = (0, Instant::now());
        }
        let Some(s) = src.as_mut() else {
            match source::open(source_cfg) {
                Ok(s) => {
                    src = Some(s);
                }
                Err(e) => {
                    pipeline.lost();
                    report(State::Lost, Some(format!("{e:#}")), &mut last_state);
                    tracing::warn!("camera source: {e:#}; next try in {backoff:?}");
                    let _ = out.send(Out::Alive(0.0));
                    if !nap(backoff) {
                        return;
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                }
            }
            continue;
        };
        let frame = match s.next_frame() {
            Ok(Some(f)) => f,
            Ok(None) => {
                pipeline.lost();
                report(State::Lost, Some("end of input".into()), &mut last_state);
                let _ = out.send(Out::Alive(0.0));
                if !nap(Duration::from_secs(1)) {
                    return;
                }
                continue;
            }
            Err(e) => {
                pipeline.lost();
                report(State::Lost, Some(format!("{e:#}")), &mut last_state);
                tracing::warn!("camera source: {e:#}");
                if s.is_live() {
                    src = None;
                    if !nap(backoff) {
                        return;
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                }
                continue;
            }
        };
        backoff = Duration::from_secs(1);
        frames += 1;
        let step = pipeline.process(&frame);
        if std::mem::take(&mut want_still) {
            match picture::still(&frame) {
                Ok(j) => {
                    let _ = out.send(Out::Still(frame.ts, j));
                }
                Err(e) => tracing::warn!("still: {e:#}"),
            }
        }
        if let Some(r) = step.new_reference {
            let _ = out.send(Out::Reference(r));
        }
        if !step.counts.is_empty() {
            let accepted: u64 = step
                .counts
                .iter()
                .filter(|c| !c.refused)
                .map(|c| c.n as u64)
                .sum();
            let mut running = step.total - accepted;
            for c in &step.counts {
                if !c.refused {
                    running += c.n as u64;
                } else {
                    tracing::info!("count refused: too soon after the previous one");
                }
                snap_seq += 1;
                let meta = Meta {
                    kind: if c.refused {
                        Kind::Refused
                    } else {
                        Kind::Count
                    },
                    ts: c.ts,
                    total: running,
                    n: c.n,
                    low_confidence: c.low_confidence,
                    uid: format!("{snap_prefix}{snap_seq}"),
                };
                let queued = pipeline
                    .settings()
                    .ok_or_else(|| anyhow::anyhow!("no setup"))
                    .and_then(|s| picture::snapshot(&frame, s))
                    .and_then(|jpeg| queue.push(&meta, &jpeg));
                match queued {
                    Ok(()) => {
                        let _ = out.send(Out::Snapshot);
                    }
                    Err(e) => tracing::warn!("snapshot not queued: {e:#}"),
                }
            }
            if accepted > 0 {
                let _ = out.send(Out::Total(step.total));
            }
        }
        let detail = match step.state {
            State::Moved => Some("camera moved".to_string()),
            State::Frozen => Some("picture frozen".to_string()),
            State::Blocked => Some("view blocked".to_string()),
            _ => None,
        };
        report(step.state, detail, &mut last_state);
    }
}
