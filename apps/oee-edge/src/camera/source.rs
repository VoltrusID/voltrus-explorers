//! Frame sources: `fake` (synthetic parts, for demos and tests), `frames` (a directory of binary PGM
//! files) and, with the `rtsp` feature, `rtsp` and `video` through GStreamer (see `gst.rs`).
//! Sources are blocking; the runner calls them on their own thread.

use super::frame::Frame;
use super::scene::{Obj, Scene};
use crate::config::CameraSource;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub trait Source: Send {
    /// The next frame; `Ok(None)` at the end of a file input.
    fn next_frame(&mut self) -> anyhow::Result<Option<Frame>>;
    /// Live sources (cameras) are reopened after an error; files are not replayed.
    fn is_live(&self) -> bool {
        false
    }
}

/// Opens the configured source.
pub fn open(cfg: &CameraSource) -> anyhow::Result<Box<dyn Source>> {
    match cfg {
        CameraSource::Fake {
            fps,
            width,
            height,
            period_ms,
            realtime,
        } => Ok(Box::new(FakeSource::new(
            *width as usize,
            *height as usize,
            *fps,
            *period_ms,
            *realtime,
            crate::run::now_ms(),
        ))),
        CameraSource::Frames {
            dir,
            fps,
            repeat,
            realtime,
        } => Ok(Box::new(FramesSource::new(dir, *fps, *repeat, *realtime)?)),
        #[cfg(feature = "rtsp")]
        CameraSource::Rtsp { url, width, fps } => {
            Ok(Box::new(super::gst::GstSource::rtsp(url, *width, *fps)?))
        }
        #[cfg(feature = "rtsp")]
        CameraSource::Video {
            path,
            width,
            realtime,
        } => Ok(Box::new(super::gst::GstSource::video(
            path, *width, *realtime,
        )?)),
        #[cfg(not(feature = "rtsp"))]
        CameraSource::Rtsp { .. } | CameraSource::Video { .. } => {
            anyhow::bail!("built without RTSP support: cargo build --features rtsp")
        }
    }
}

/// Keeps a source at `fps` in real time (or not at all), and gives each frame its simulated timestamp.
struct Pace {
    start: Instant,
    start_ts: u64,
    interval_ms: f64,
    realtime: bool,
    n: u64,
}

impl Pace {
    fn new(fps: u32, realtime: bool, start_ts: u64) -> Self {
        Self {
            start: Instant::now(),
            start_ts,
            interval_ms: 1000.0 / fps.max(1) as f64,
            realtime,
            n: 0,
        }
    }

    /// Waits for frame `n` (when real time) and returns its timestamp.
    fn tick(&mut self) -> u64 {
        let offset = self.n as f64 * self.interval_ms;
        if self.realtime {
            let due = self.start + Duration::from_micros((offset * 1000.0) as u64);
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            }
        }
        self.n += 1;
        self.start_ts + offset.round() as u64
    }
}

/// Dark square parts crossing a textured scene left to right, one every `period_ms` (the first period
/// is empty, so the background is learned on an empty scene).
pub struct FakeSource {
    scene: Scene,
    pace: Pace,
    period_ms: u64,
}

impl FakeSource {
    pub fn new(
        w: usize,
        h: usize,
        fps: u32,
        period_ms: u64,
        realtime: bool,
        start_ts: u64,
    ) -> Self {
        Self {
            scene: Scene::new(w, h, 0x5EED),
            pace: Pace::new(fps, realtime, start_ts),
            period_ms: period_ms.max(100),
        }
    }

    /// The part in view `t` ms after the start, if any.
    pub fn part_at(&self, t: u64) -> Option<Obj> {
        let (w, h) = (self.scene.w as f64, self.scene.h as f64);
        let size = (h / 6.0).round();
        let slot = t / self.period_ms;
        if slot == 0 {
            return None;
        }
        let phase = (t % self.period_ms) as f64 / (0.6 * self.period_ms as f64);
        (phase < 1.0).then(|| Obj {
            x: -size + (w + 2.0 * size) * phase,
            y: (h - size) / 2.0,
            w: size,
            h: size,
            value: 30,
        })
    }
}

impl Source for FakeSource {
    fn next_frame(&mut self) -> anyhow::Result<Option<Frame>> {
        let ts = self.pace.tick();
        let objs: Vec<Obj> = self.part_at(ts - self.pace.start_ts).into_iter().collect();
        Ok(Some(self.scene.render(&objs, ts)))
    }
}

/// Binary PGM (P5, 8-bit) files of a directory, in name order.
pub struct FramesSource {
    files: Vec<PathBuf>,
    next: usize,
    repeat: bool,
    pace: Pace,
}

impl FramesSource {
    pub fn new(dir: &Path, fps: u32, repeat: bool, realtime: bool) -> anyhow::Result<Self> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|e| anyhow::anyhow!("{}: {e}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pgm")))
            .collect();
        files.sort();
        if files.is_empty() {
            anyhow::bail!("{}: no .pgm files", dir.display());
        }
        Ok(Self {
            files,
            next: 0,
            repeat,
            pace: Pace::new(fps, realtime, crate::run::now_ms()),
        })
    }
}

impl Source for FramesSource {
    fn next_frame(&mut self) -> anyhow::Result<Option<Frame>> {
        if self.next >= self.files.len() {
            if !self.repeat {
                return Ok(None);
            }
            self.next = 0;
        }
        let path = &self.files[self.next];
        self.next += 1;
        let bytes = std::fs::read(path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        let ts = self.pace.tick();
        parse_pgm(&bytes, ts)
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
            .map(Some)
    }
}

/// Parses a binary 8-bit PGM (P5).
pub fn parse_pgm(b: &[u8], ts: u64) -> anyhow::Result<Frame> {
    let mut pos = 0;
    let mut token = || -> anyhow::Result<String> {
        loop {
            while pos < b.len() && b[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos < b.len() && b[pos] == b'#' {
                while pos < b.len() && b[pos] != b'\n' {
                    pos += 1;
                }
                continue;
            }
            break;
        }
        let start = pos;
        while pos < b.len() && !b[pos].is_ascii_whitespace() {
            pos += 1;
        }
        anyhow::ensure!(pos > start, "truncated PGM header");
        Ok(String::from_utf8_lossy(&b[start..pos]).into_owned())
    };
    anyhow::ensure!(token()? == "P5", "not a binary PGM (P5)");
    let w: usize = token()?.parse()?;
    let h: usize = token()?.parse()?;
    let max: u32 = token()?.parse()?;
    anyhow::ensure!(max > 0 && max < 256, "only 8-bit PGM is supported");
    anyhow::ensure!(w > 0 && h > 0, "empty PGM");
    // Exactly one whitespace byte after maxval.
    let data = pos + 1;
    anyhow::ensure!(b.len() >= data + w * h, "PGM data is short");
    let px = if max == 255 {
        b[data..data + w * h].to_vec()
    } else {
        b[data..data + w * h]
            .iter()
            .map(|&v| ((v as u32 * 255) / max).min(255) as u8)
            .collect()
    };
    Ok(Frame::new(w, h, px, ts))
}

/// A frame as binary PGM (to write test inputs and debug dumps).
pub fn to_pgm(f: &Frame) -> Vec<u8> {
    let mut out = format!("P5\n{} {}\n255\n", f.w, f.h).into_bytes();
    out.extend_from_slice(&f.px);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pgm_round_trip_and_frames_in_name_order() {
        let f = Frame::new(3, 2, vec![1, 2, 3, 4, 5, 6], 0);
        let mut bytes = b"P5 # comment\n".to_vec();
        bytes.extend_from_slice(&to_pgm(&f)[3..]);
        assert_eq!(parse_pgm(&bytes, 0).unwrap(), f);
        assert!(parse_pgm(b"P2\n1 1\n255\n0", 0).is_err());

        let dir = std::env::temp_dir().join(format!("oee-edge-pgm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, v) in [("b.pgm", 2u8), ("a.pgm", 1), ("c.txt", 9)] {
            std::fs::write(dir.join(name), to_pgm(&Frame::new(1, 1, vec![v], 0))).unwrap();
        }
        let mut s = FramesSource::new(&dir, 10, false, false).unwrap();
        let a = s.next_frame().unwrap().unwrap();
        let b = s.next_frame().unwrap().unwrap();
        assert_eq!((a.px[0], b.px[0], b.ts - a.ts), (1, 2, 100));
        assert!(s.next_frame().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_fake_source_sends_one_part_per_period_after_an_empty_one() {
        let s = FakeSource::new(320, 240, 10, 1000, false, 0);
        assert!(s.part_at(500).is_none());
        let p = s.part_at(1300).unwrap();
        assert!(p.x > 0.0 && p.x < 320.0);
        assert!(s.part_at(1700).is_none());
    }
}
