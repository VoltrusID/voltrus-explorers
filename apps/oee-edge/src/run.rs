//! Putting it together: one polling task per device (all its machines' tags in one read), one sender that
//! owns the outbox and delivers in order with backoff.

use crate::config::{Config, Machine};
use crate::machine::{Event, Sample, Tracker};
use crate::outbox::Outbox;
use crate::reader::{DeviceTag, Reader, parse_tag};
use crate::sink::{SendError, Sink};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, watch};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Where each of a machine's signals sits in the device's tag list.
struct Slots {
    run: Option<usize>,
    shots: Option<usize>,
    reject: Option<usize>,
    fault: Option<usize>,
}

struct DeviceJob {
    reader: Reader,
    tags: Vec<DeviceTag>,
    machines: Vec<(Tracker, Slots)>,
    poll: Duration,
}

fn plan(cfg: &Config, boot: u64) -> anyhow::Result<Vec<DeviceJob>> {
    let heartbeat = cfg.heartbeat_sec * 1000;
    let mut jobs = Vec::new();
    for d in &cfg.devices {
        let mine: Vec<&Machine> = cfg.machines.iter().filter(|m| m.device == d.name).collect();
        if mine.is_empty() {
            continue;
        }
        let mut tags = Vec::new();
        let mut machines = Vec::new();
        let slot = |t: Option<&crate::config::Tag>, tags: &mut Vec<DeviceTag>, code: &str| {
            t.map(|t| {
                parse_tag(&d.protocol, t)
                    .map(|p| {
                        tags.push(p);
                        tags.len() - 1
                    })
                    .map_err(|e| anyhow::anyhow!("machine {code}: {e}"))
            })
            .transpose()
        };
        for m in &mine {
            let slots = Slots {
                run: slot(m.run.as_ref().map(|r| &r.tag), &mut tags, &m.code)?,
                shots: slot(m.shots_total.as_ref(), &mut tags, &m.code)?,
                reject: slot(m.reject_total.as_ref(), &mut tags, &m.code)?,
                fault: slot(m.fault.as_ref().map(|f| &f.tag), &mut tags, &m.code)?,
            };
            machines.push((Tracker::new((*m).clone(), heartbeat, boot), slots));
        }
        let poll = Duration::from_millis(mine.iter().map(|m| m.poll_ms).min().unwrap_or(1000));
        jobs.push(DeviceJob {
            reader: Reader::new(d.clone()),
            tags,
            machines,
            poll,
        });
    }
    Ok(jobs)
}

async fn poll_device(mut job: DeviceJob, tx: mpsc::Sender<Event>, mut stop: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(job.poll);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut failing = false;
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = stop.changed() => return,
        }
        let values = match job.reader.read(&job.tags).await {
            Ok(v) => {
                if failing {
                    tracing::info!("{}: reading again", job.reader.name());
                    failing = false;
                }
                v
            }
            Err(e) => {
                if !failing {
                    tracing::warn!("{}: {e:#}", job.reader.name());
                    failing = true;
                }
                // Nothing known: no event (the machines' state stays as last sent).
                continue;
            }
        };
        let at = |i: Option<usize>| i.and_then(|i| values.get(i).copied().flatten());
        let now = now_ms();
        for (tracker, s) in &mut job.machines {
            let sample = Sample {
                run: at(s.run),
                shots: at(s.shots),
                reject: at(s.reject),
                fault: at(s.fault),
            };
            if let Some(e) = tracker.update(sample, now)
                && tx.send(e).await.is_err()
            {
                return;
            }
        }
    }
}

/// The outbox in `<state_dir>/outbox`, or in memory when that cannot be opened (logged: events then do
/// not survive a restart).
pub fn open_outbox(state_dir: &std::path::Path, max: usize) -> Outbox {
    let dir = state_dir.join("outbox");
    match Outbox::open(&dir, max) {
        Ok(o) => {
            if !o.is_empty() {
                tracing::info!(
                    "outbox: {} event(s) from before the restart to deliver",
                    o.len()
                );
            }
            o
        }
        Err(e) => {
            tracing::error!(
                "cannot open the outbox in {}: {e}; events are kept in memory only and a restart loses them",
                dir.display()
            );
            Outbox::memory(max)
        }
    }
}

async fn deliver(
    mut sink: Sink,
    mut outbox: Outbox,
    mut rx: mpsc::Receiver<Event>,
    mut stop: watch::Receiver<bool>,
) {
    let mut wait = Duration::ZERO;
    let mut reported_drops = 0;
    loop {
        // Take everything that is waiting; then deliver, or wait for more (or for the backoff to pass).
        while let Ok(e) = rx.try_recv() {
            outbox.push(e);
        }
        outbox.flush();
        if outbox.dropped() > reported_drops {
            tracing::warn!(
                "outbox full: {} old event(s) dropped so far",
                outbox.dropped()
            );
            reported_drops = outbox.dropped();
        }
        if outbox.is_empty() || !wait.is_zero() {
            let sleep = if outbox.is_empty() {
                Duration::from_secs(3600)
            } else {
                wait
            };
            tokio::select! {
                e = rx.recv() => match e {
                    Some(e) => {
                        outbox.push(e);
                        outbox.flush();
                    }
                    None if outbox.is_empty() => return,
                    None => {}
                },
                _ = tokio::time::sleep(sleep) => wait = Duration::ZERO,
                _ = stop.changed() => {
                    // Whatever the pollers sent last is kept for the next start.
                    while let Ok(e) = rx.try_recv() {
                        outbox.push(e);
                    }
                    outbox.flush();
                    return;
                }
            }
            continue;
        }
        let batch = outbox.peek(sink.batch());
        match sink.send(&batch).await {
            Ok(()) => outbox.confirm(batch.len()),
            Err(SendError::Retry(m)) => {
                wait = (wait.max(Duration::from_millis(500)) * 2).min(Duration::from_secs(30));
                tracing::warn!(
                    "{m}; {} event(s) waiting, next try in {:?}",
                    outbox.len(),
                    wait
                );
            }
            Err(SendError::Refused(m)) => {
                wait = Duration::from_secs(300);
                tracing::error!(
                    "{m}; check the ingest key; {} event(s) kept, next try in 5 min",
                    outbox.len()
                );
            }
        }
    }
}

/// Refuses a configuration this build cannot run (cameras without the `camera` feature, RTSP or video
/// sources without `rtsp`).
pub fn check_features(cfg: &Config) -> anyhow::Result<()> {
    if !cfg.cameras.is_empty() && !cfg!(feature = "camera") {
        anyhow::bail!("built without camera support: cargo build --features camera");
    }
    if cfg.cameras.iter().any(|c| c.source.needs_gstreamer()) && !cfg!(feature = "rtsp") {
        anyhow::bail!("built without RTSP support: cargo build --features rtsp");
    }
    Ok(())
}

/// Runs until `stop` turns true (or forever). Errors only for a configuration the devices cannot use.
pub async fn run(cfg: Config, stop: watch::Receiver<bool>) -> anyhow::Result<()> {
    check_features(&cfg)?;
    let boot = now_ms();
    let jobs = plan(&cfg, boot)?;
    let sink = Sink::new(&cfg.output)?;
    let outbox = open_outbox(&cfg.state_dir, cfg.outbox.max_events);
    let (tx, rx) = mpsc::channel(1024);
    let mut tasks = Vec::new();
    for job in jobs {
        tracing::info!(
            "{}: {} machine(s), every {:?}",
            job.reader.name(),
            job.machines.len(),
            job.poll
        );
        tasks.push(tokio::spawn(poll_device(job, tx.clone(), stop.clone())));
    }
    #[cfg(feature = "camera")]
    let cameras: Vec<_> = cfg
        .cameras
        .iter()
        .map(|cam| {
            let base = cfg.camera_server(cam).unwrap_or_default();
            tokio::spawn(crate::camera::runner::run_camera(
                cam.clone(),
                base,
                cfg.state_dir.clone(),
                boot,
                tx.clone(),
                stop.clone(),
                crate::camera::runner::Options {
                    heartbeat: Duration::from_secs(cfg.heartbeat_sec),
                    ..Default::default()
                },
            ))
        })
        .collect();
    drop(tx);
    let sender = tokio::spawn(deliver(sink, outbox, rx, stop));
    for t in tasks {
        let _ = t.await;
    }
    #[cfg(feature = "camera")]
    for t in cameras {
        match t.await {
            Ok(Err(e)) => tracing::error!("camera: {e:#}"),
            Err(e) => tracing::error!("camera task: {e}"),
            Ok(Ok(())) => {}
        }
    }
    let _ = sender.await;
    Ok(())
}

/// `--check`: connect to every device once, read each machine's tags and print them.
pub async fn check(cfg: Config) -> anyhow::Result<()> {
    check_features(&cfg)?;
    if !cfg.cameras.is_empty() {
        println!(
            "{} camera(s): not checked here (run, and watch the camera's health in OEE Line)",
            cfg.cameras.len()
        );
    }
    for mut job in plan(&cfg, now_ms())? {
        match job.reader.read(&job.tags).await {
            Err(e) => println!("{}: cannot read: {e:#}", job.reader.name()),
            Ok(values) => {
                let at = |i: Option<usize>| i.and_then(|i| values.get(i).copied().flatten());
                for (tracker, s) in &job.machines {
                    println!(
                        "{} on {}: run={:?} shots_total={:?} reject_total={:?} fault={:?}",
                        tracker.code(),
                        job.reader.name(),
                        at(s.run),
                        at(s.shots),
                        at(s.reject),
                        at(s.fault)
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cameras_need_the_features_they_use() {
        let cfg = |kind: &str| -> Config {
            serde_yaml::from_str(&format!(
                "output: {{ kind: http, url: http://x, api_key: k }}\ncameras: [{{ token: vlc_a, source: {kind} }}]"
            ))
            .unwrap()
        };
        let fake = check_features(&cfg("{ kind: fake }"));
        let rtsp = check_features(&cfg("{ kind: rtsp, url: rtsp://cam }"));
        if cfg!(feature = "camera") {
            assert!(fake.is_ok());
        } else {
            assert!(fake.unwrap_err().to_string().contains("--features camera"));
        }
        if cfg!(feature = "rtsp") {
            assert!(rtsp.is_ok());
        } else {
            assert!(rtsp.unwrap_err().to_string().contains("--features"));
        }
    }
}
