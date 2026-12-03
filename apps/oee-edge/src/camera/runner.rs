//! One camera at run time. A blocking thread reads the source and runs the [`Pipeline`]; it queues a
//! snapshot per count on disk and reports state, totals, stills and references over a channel. An async
//! task talks to OEE Line: fetches the setup, posts health (every 15 s and on a change), uploads stills,
//! saves the state and hands count events to the shared outbox. A second task uploads queued snapshots.

use super::client::{ApiError, Client, HealthReport};
use super::pipeline::{Params, Pipeline, State};
use super::settings::CameraConfig;
use super::snapshots::Queue;
use super::state::{CameraState, camera_dir};
use super::worker::{Ctrl, Out, frame_loop};
use crate::config::Camera;
use crate::machine::Event;
use crate::run::now_ms;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc, watch};

/// Timings, fixed in production; tests may shorten them.
#[derive(Debug, Clone)]
pub struct Options {
    pub health_every: Duration,
    pub config_every: Duration,
    /// Wait after a 401 from the camera API.
    pub refused_wait: Duration,
    /// At most one count event per this interval (always with the latest total).
    pub debounce: Duration,
    /// Silence from the source thread after which the camera is reported lost.
    pub lost_after: Duration,
    pub heartbeat: Duration,
    pub params: Params,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            health_every: Duration::from_secs(15),
            config_every: Duration::from_secs(300),
            refused_wait: Duration::from_secs(300),
            debounce: Duration::from_millis(500),
            lost_after: Duration::from_secs(10),
            heartbeat: Duration::from_secs(60),
            params: Params::default(),
        }
    }
}

/// Fetches the setup until it succeeds (or `stop`). 401 waits `refused_wait`; other errors back off.
async fn first_config(
    client: &Client,
    opts: &Options,
    stop: &mut watch::Receiver<bool>,
) -> Option<CameraConfig> {
    let mut wait = Duration::from_secs(2);
    loop {
        let pause = match client.config().await {
            Ok(c) => return Some(c),
            Err(ApiError::Unauthorized) => {
                tracing::error!("camera: token refused by OEE Line (401); next try in 5 min");
                opts.refused_wait
            }
            Err(e) => {
                tracing::warn!("camera: cannot fetch the setup: {e}; next try in {wait:?}");
                wait = (wait * 2).min(Duration::from_secs(60));
                wait / 2
            }
        };
        tokio::select! {
            _ = tokio::time::sleep(pause) => {}
            _ = stop.changed() => return None,
        }
    }
}

pub async fn run_camera(
    cam: Camera,
    base: String,
    state_dir: PathBuf,
    boot: u64,
    events: mpsc::Sender<Event>,
    mut stop: watch::Receiver<bool>,
    opts: Options,
) -> anyhow::Result<()> {
    let client = Client::new(&base, &cam.token)?;
    let Some(cfg) = first_config(&client, &opts, &mut stop).await else {
        return Ok(());
    };
    let id = cfg.camera.id.clone();
    let dir = camera_dir(&state_dir, &id);
    let mut saved = CameraState::load(&dir)?;
    tracing::info!(
        "camera {id} ({}): total {} from {}, machine {:?}",
        cfg.camera.name.as_deref().unwrap_or("unnamed"),
        saved.total,
        dir.display(),
        cfg.camera.machine
    );
    let queue = Queue::new(dir.join("snapshots"));
    let pipeline = Pipeline::new(opts.params.clone(), saved.total);
    let (ctrl_tx, ctrl_rx) = std_mpsc::channel();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel();
    let halt = Arc::new(AtomicBool::new(false));
    let snap_prefix = format!("cam-{}-{boot:x}-s", dir_id(&id));
    let thread = {
        let (source_cfg, queue, halt) = (cam.source.clone(), queue.clone(), halt.clone());
        std::thread::Builder::new()
            .name(format!("camera-{id}"))
            .spawn(move || {
                frame_loop(
                    &source_cfg,
                    pipeline,
                    ctrl_rx,
                    out_tx,
                    queue,
                    snap_prefix,
                    halt,
                )
            })?
    };
    let notify = Arc::new(Notify::new());
    let uploader = tokio::spawn(upload_snapshots(
        client.clone(),
        queue,
        notify.clone(),
        opts.refused_wait,
        stop.clone(),
    ));

    let mut machine = cfg.camera.machine.clone();
    let mut rev = cfg.config_rev;
    let mut active = cfg.active;
    let mut inactive_reason = cfg.inactive_reason.clone();
    let apply = |c: CameraConfig, saved: &CameraState| Ctrl::Configure {
        reference: saved
            .reference
            .clone()
            .filter(|_| saved.config_rev == Some(c.config_rev)),
        settings: c.config.map(Box::new),
        active: c.active,
        rev: c.config_rev,
    };
    let _ = ctrl_tx.send(apply(cfg, &saved));
    if saved.config_rev != Some(rev) {
        saved.config_rev = Some(rev);
        saved.reference = None;
    }

    let (mut state, mut detail) = (State::Unconfigured, None::<String>);
    let mut total = saved.total;
    let mut fps = 0.0;
    let mut seq = 0u64;
    let mut pending = false;
    let mut last_event: Option<Instant> = None;
    let mut last_alive = Instant::now();
    let mut next_config = Instant::now() + opts.config_every;
    let mut health_tick = tokio::time::interval(opts.health_every);
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut send_health_now = true;
    let mut refetch = false;

    loop {
        tokio::select! {
            msg = out_rx.recv() => match msg {
                Some(Out::State(s, d)) => {
                    if s != state || d != detail {
                        if s != state {
                            tracing::info!("camera {id}: {} {}", s.as_str(), d.as_deref().unwrap_or(""));
                        }
                        send_health_now |= s != state;
                        state = s;
                        detail = d;
                    }
                }
                Some(Out::Total(t)) => {
                    total = t;
                    pending = true;
                }
                Some(Out::Reference(r)) => {
                    saved.reference = Some(r);
                    saved.config_rev = Some(rev);
                    saved.updated_at = now_ms();
                    if let Err(e) = saved.save(&dir) {
                        tracing::error!("camera {id}: cannot save state: {e:#}");
                    }
                }
                Some(Out::Still(ts, jpeg)) => match client.still(ts, jpeg).await {
                    Ok(()) => tracing::debug!("camera {id}: still sent"),
                    Err(e) => tracing::warn!("camera {id}: still not sent: {e}"),
                },
                Some(Out::Snapshot) => notify.notify_one(),
                Some(Out::Alive(f)) => {
                    fps = f;
                    last_alive = Instant::now();
                }
                None => break,
            },
            _ = health_tick.tick() => send_health_now = true,
            _ = tick.tick() => {}
            _ = stop.changed() => break,
        }

        // The source thread went silent (a stuck read): lost.
        if last_alive.elapsed() > opts.lost_after && state != State::Lost {
            state = State::Lost;
            detail = Some(format!("no frame for {:?}", opts.lost_after));
            send_health_now = true;
        }

        // Count events: debounced, then heartbeats; only while counting is trustworthy.
        let due = match last_event {
            None => true,
            Some(t) => (pending && t.elapsed() >= opts.debounce) || t.elapsed() >= opts.heartbeat,
        };
        if state.counting()
            && due
            && let Some(m) = &machine
        {
            if total != saved.total {
                saved.total = total;
                saved.updated_at = now_ms();
                if let Err(e) = saved.save(&dir) {
                    // Without a saved total a restart could send a lower one: hold the event.
                    tracing::error!("camera {id}: cannot save state, count held back: {e:#}");
                    continue;
                }
            }
            seq += 1;
            let e = Event {
                good_total: Some(total),
                source: Some("camera".into()),
                camera: Some(id.clone()),
                ..Event::new(m.clone(), now_ms(), format!("cam-{id}-{boot:x}-{seq}"))
            };
            if events.send(e).await.is_err() {
                break;
            }
            pending = false;
            last_event = Some(Instant::now());
        }

        if send_health_now {
            send_health_now = false;
            let report = HealthReport {
                state: state.as_str(),
                detail: match state {
                    State::Inactive => inactive_reason.clone().or(detail.clone()),
                    _ => detail.clone(),
                },
                total,
                ts: now_ms(),
                config_rev: rev,
                fps: (fps * 10.0_f64).round() / 10.0,
            };
            match client.health(&report).await {
                Ok(reply) => {
                    refetch |= reply.config_rev.is_some_and(|r| r != rev)
                        || reply.active.is_some_and(|a| a != active);
                    if reply.still_requested {
                        let _ = ctrl_tx.send(Ctrl::Still);
                    }
                }
                Err(ApiError::Unauthorized) => {
                    tracing::error!("camera {id}: token refused by OEE Line (401)")
                }
                Err(e) => tracing::warn!("camera {id}: health not sent: {e}"),
            }
        }

        if refetch || Instant::now() >= next_config {
            refetch = false;
            match client.config().await {
                Ok(c) => {
                    next_config = Instant::now() + opts.config_every;
                    if c.config_rev != rev {
                        tracing::info!("camera {id}: setup revision {} -> {}", rev, c.config_rev);
                        saved.reference = None;
                        saved.config_rev = Some(c.config_rev);
                    }
                    machine = c.camera.machine.clone();
                    rev = c.config_rev;
                    active = c.active;
                    inactive_reason = c.inactive_reason.clone();
                    let _ = ctrl_tx.send(apply(c, &saved));
                }
                Err(ApiError::Unauthorized) => {
                    tracing::error!(
                        "camera {id}: token refused by OEE Line (401); next try in 5 min"
                    );
                    next_config = Instant::now() + opts.refused_wait;
                }
                Err(e) => {
                    tracing::warn!("camera {id}: cannot fetch the setup: {e}");
                    next_config = Instant::now() + Duration::from_secs(30);
                }
            }
        }
    }
    halt.store(true, Ordering::Relaxed);
    drop(ctrl_tx);
    let _ = tokio::task::spawn_blocking(move || thread.join()).await;
    uploader.abort();
    Ok(())
}

/// The camera id as used in file names and snapshot uids.
fn dir_id(id: &str) -> String {
    camera_dir(std::path::Path::new(""), id)
        .to_string_lossy()
        .trim_start_matches("camera-")
        .to_string()
}

/// Uploads queued snapshots, oldest first; deletes each after a 2xx (or a 4xx other than 401/429).
async fn upload_snapshots(
    client: Client,
    queue: Queue,
    notify: Arc<Notify>,
    refused_wait: Duration,
    mut stop: watch::Receiver<bool>,
) {
    let mut backoff = Duration::ZERO;
    loop {
        let mut pause = Duration::from_secs(30);
        if let Some((path, meta)) = queue.oldest() {
            match std::fs::read(&path) {
                Err(e) => {
                    tracing::warn!("snapshot {}: {e}; deleted", path.display());
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                Ok(jpeg) => match client.snapshot(&meta.query(), jpeg).await {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&path);
                        backoff = Duration::ZERO;
                        continue;
                    }
                    Err(ApiError::Rejected(code, m)) => {
                        tracing::warn!("snapshot {} refused ({code}): {m}; deleted", meta.uid);
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    Err(ApiError::Unauthorized) => {
                        tracing::error!("snapshots: token refused (401); next try in 5 min");
                        pause = refused_wait;
                    }
                    Err(e) => {
                        backoff = (backoff.max(Duration::from_millis(500)) * 2)
                            .min(Duration::from_secs(60));
                        tracing::warn!("snapshot upload: {e}; next try in {backoff:?}");
                        pause = backoff;
                    }
                },
            }
            tokio::select! {
                _ = tokio::time::sleep(pause) => {}
                _ = stop.changed() => return,
            }
            continue;
        }
        tokio::select! {
            _ = tokio::time::sleep(pause) => {}
            _ = notify.notified() => {}
            _ = stop.changed() => return,
        }
    }
}
