//! The counter: frames in, counts out. Pure, synchronous and deterministic (time comes from the frames),
//! so it is tested with synthetic scenes.
//!
//! Per frame: crop the ROI, area-downscale it to `process_width`, 3×3 blur; normalise brightness against
//! the reference patch (or the ROI border); compare with a running-average background (learning frozen
//! under tracks and foreground); open/close the foreground mask; connected components within the area and
//! aspect limits; nearest-neighbour tracks that count when they cross both edges of the band around the
//! line. In presence mode the foreground fill of the ROI drives an empty/occupied state with a dwell time.
//! A sudden change of most of the ROI (a light switched) holds counting for three frames.

use super::blobs::components;
use super::frame::{Frame, Mask, Plane, patch_median};
use super::settings::{Foreground, Mode, RectPx, Settings};
use super::tracker::{Detection, LineTracker};

/// Tuning that is not part of the server's setup (fixed in production, small in tests).
#[derive(Debug, Clone)]
pub struct CounterParams {
    /// Frames averaged into the first background; no counts meanwhile.
    pub learn_frames: u32,
    /// Foreground that stays this long becomes background (line mode).
    pub absorb_ms: u64,
    /// Frames after a lighting event (besides its own) in which nothing is counted.
    pub lighting_hold_frames: u32,
    /// After a lighting event, a foreground share above this re-learns the background at once.
    pub relearn_fg_fraction: f64,
    /// Frames without counting after such a fast re-learn.
    pub relearn_hold_frames: u32,
    /// Frames a track may go unseen before it is dropped.
    pub max_missed: u32,
    /// Farthest a track may move between frames, in fractions of the ROI diagonal.
    pub max_jump: f64,
}

impl Default for CounterParams {
    fn default() -> Self {
        Self {
            learn_frames: 10,
            absorb_ms: 60_000,
            lighting_hold_frames: 2,
            relearn_fg_fraction: 0.3,
            relearn_hold_frames: 5,
            max_missed: 5,
            max_jump: 0.25,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Count {
    pub ts: u64,
    /// Parts in this count (more than 1 for merged parts).
    pub n: u32,
    pub low_confidence: bool,
    /// Came sooner than `min_gap_ms` after the previous count: reported, not added to the total.
    pub refused: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Step {
    pub counts: Vec<Count>,
    /// A lighting event started on this frame.
    pub lighting: bool,
    /// Counting is held on this frame (lighting event or fast re-learn).
    pub held: bool,
    /// Still learning the background.
    pub learning: bool,
    /// The background was replaced by the current frame after a lighting event.
    pub relearned: bool,
    /// Foreground share of the ROI.
    pub fill: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presence {
    Empty,
    Occupied,
}

pub struct Counter {
    s: Settings,
    p: CounterParams,
    frame_size: (usize, usize),
    roi: RectPx,
    reference: Option<RectPx>,
    pw: usize,
    ph: usize,
    tracker: LineTracker,
    min_area: f64,
    max_area: f64,
    part_area: Option<f64>,
    bg: Plane,
    learned: u32,
    ref_learn: f32,
    prev_raw: Option<Plane>,
    hold: u32,
    check_after_hold: bool,
    relearn_hold: u32,
    fg_since: Vec<u64>,
    presence: Presence,
    presence_since: Option<u64>,
    last_accepted: Option<u64>,
}

impl Counter {
    pub fn new(s: Settings, p: CounterParams, frame_w: usize, frame_h: usize) -> Self {
        let roi = s.roi.to_px(frame_w, frame_h);
        let reference = s.reference.map(|r| r.to_px(frame_w, frame_h));
        let pw = s.process_width.clamp(8, roi.w.max(8)).min(roi.w);
        let ph = ((roi.h * pw) as f64 / roi.w as f64).round().max(1.0) as usize;
        let (fw, fh) = (pw as f64, ph as f64);
        let diag = (fw * fw + fh * fh).sqrt();
        let tracker = LineTracker::new(
            (s.line.x1 * fw, s.line.y1 * fh),
            (s.line.x2 * fw, s.line.y2 * fh),
            s.band * diag,
            s.direction,
            p.max_jump * diag,
            p.max_missed,
        );
        let area = fw * fh;
        Self {
            min_area: s.min_area * area,
            max_area: s.max_area * area,
            part_area: s.part_area.filter(|a| *a > 0.0).map(|a| a * area),
            s,
            p,
            frame_size: (frame_w, frame_h),
            roi,
            reference,
            pw,
            ph,
            tracker,
            bg: Plane::filled(pw, ph, 0.0),
            learned: 0,
            ref_learn: 1.0,
            prev_raw: None,
            hold: 0,
            check_after_hold: false,
            relearn_hold: 0,
            fg_since: vec![0; pw * ph],
            presence: Presence::Empty,
            presence_since: None,
            last_accepted: None,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.s
    }

    /// The ROI in pixels of the full frame.
    pub fn roi(&self) -> RectPx {
        self.roi
    }

    /// Size of the processed ROI image.
    pub fn process_size(&self) -> (usize, usize) {
        (self.pw, self.ph)
    }

    pub fn is_learning(&self) -> bool {
        self.learned < self.p.learn_frames
    }

    /// Starts over: learn the background again, forget tracks and presence (after a pause in counting).
    pub fn relearn(&mut self) {
        self.learned = 0;
        self.prev_raw = None;
        self.hold = 0;
        self.check_after_hold = false;
        self.relearn_hold = 0;
        self.tracker.clear();
        self.fg_since.iter_mut().for_each(|t| *t = 0);
        self.presence = Presence::Empty;
        self.presence_since = None;
    }

    /// The blurred, downscaled ROI of a frame, before normalisation.
    fn raw_roi(&self, f: &Frame) -> Plane {
        f.crop(self.roi).downscale(self.pw, self.ph).box_blur3()
    }

    pub fn process(&mut self, f: &Frame) -> Step {
        if (f.w, f.h) != self.frame_size {
            *self = Counter::new(self.s.clone(), self.p.clone(), f.w, f.h);
        }
        let ts = f.ts;
        let raw = self.raw_roi(f);
        let ref_now = match self.reference {
            Some(r) => patch_median(f, r),
            None => raw.border_median(),
        }
        .max(1.0);
        let mut step = Step::default();

        // Lighting: most of the raw ROI jumped since the previous frame.
        let jump = 2.0 * self.s.threshold as f32;
        let mut changed = 0.0;
        if let Some(prev) = &self.prev_raw {
            let n = raw
                .v
                .iter()
                .zip(&prev.v)
                .filter(|(a, b)| (**a - **b).abs() > jump)
                .count();
            changed = n as f64 / raw.v.len() as f64;
            step.lighting = changed > self.s.lighting_fraction;
        }
        self.prev_raw = Some(raw.clone());

        if self.is_learning() {
            if step.lighting {
                self.learned = 0;
            }
            if self.learned == 0 {
                self.ref_learn = ref_now;
                self.bg = raw;
            } else {
                let k = 1.0 / (self.learned + 1) as f32;
                let gain = self.ref_learn / ref_now;
                for (b, r) in self.bg.v.iter_mut().zip(&raw.v) {
                    *b += (r * gain - *b) * k;
                }
            }
            self.learned += 1;
            step.learning = true;
            return step;
        }

        let gain = self.ref_learn / ref_now;
        let norm = Plane {
            w: raw.w,
            h: raw.h,
            v: raw.v.iter().map(|r| r * gain).collect(),
        };
        let fg = self.foreground(&norm);
        step.fill = fg.fraction();

        if step.lighting {
            tracing::info!(
                "lighting event: {:.0} % of the ROI changed at once",
                100.0 * changed
            );
            self.hold = self.p.lighting_hold_frames;
            self.check_after_hold = true;
            step.held = true;
            if self.hold == 0 {
                self.after_lighting(&norm, step.fill, &mut step);
            }
            return step;
        }
        if self.hold > 0 {
            self.hold -= 1;
            step.held = true;
            if self.hold == 0 {
                self.after_lighting(&norm, step.fill, &mut step);
            }
            return step;
        }
        let held = self.relearn_hold > 0;
        if held {
            self.relearn_hold -= 1;
            step.held = true;
        }

        let counts = match self.s.mode {
            Mode::Line if !held => self.track(&fg),
            Mode::Presence if !held => self.presence(step.fill, ts),
            _ => Vec::new(),
        };
        for (n, low_confidence) in counts {
            let refused = self.s.min_gap_ms > 0
                && self
                    .last_accepted
                    .is_some_and(|t| ts.saturating_sub(t) < self.s.min_gap_ms);
            if !refused {
                self.last_accepted = Some(ts);
            }
            step.counts.push(Count {
                ts,
                n,
                low_confidence,
                refused,
            });
        }
        self.update_background(&norm, &fg, ts);
        step
    }

    /// End of a lighting hold: if much of the ROI still differs, take the current frame as background.
    fn after_lighting(&mut self, norm: &Plane, fill: f64, step: &mut Step) {
        if !std::mem::take(&mut self.check_after_hold) || fill <= self.p.relearn_fg_fraction {
            return;
        }
        tracing::info!(
            "after the lighting change {:.0} % of the ROI differs: background re-learned",
            fill * 100.0
        );
        self.bg = norm.clone();
        self.tracker.clear();
        self.fg_since.iter_mut().for_each(|t| *t = 0);
        self.relearn_hold = self.p.relearn_hold_frames;
        step.relearned = true;
    }

    fn foreground(&self, norm: &Plane) -> Mask {
        let thr = self.s.threshold as f32;
        let m = match self.s.foreground {
            Foreground::Intensity => norm
                .v
                .iter()
                .zip(&self.bg.v)
                .map(|(a, b)| (a - b).abs() > thr)
                .collect(),
            // Edge strength of the difference, i.e. how far the gradient vectors differ: an outline
            // that falls on an existing background edge still shows (the magnitudes alone may match).
            Foreground::Edges => {
                let diff = Plane {
                    w: norm.w,
                    h: norm.h,
                    v: norm.v.iter().zip(&self.bg.v).map(|(a, b)| a - b).collect(),
                };
                diff.sobel().v.iter().map(|&e| e > thr).collect()
            }
        };
        let mask = Mask {
            w: norm.w,
            h: norm.h,
            m,
        };
        match self.s.foreground {
            Foreground::Intensity => mask.open_close(),
            // Edge differences are thin outlines in pieces: join them first (5×5 closing), then drop specks.
            Foreground::Edges => mask.dilate().dilate().erode().erode().erode().dilate(),
        }
    }

    fn track(&mut self, fg: &Mask) -> Vec<(u32, bool)> {
        let dets: Vec<Detection> = components(fg)
            .into_iter()
            .filter(|b| {
                let a = b.area as f64;
                a >= self.min_area && a <= self.max_area && b.aspect() <= self.s.max_aspect
            })
            .map(|b| {
                let (n, low_confidence) = match self.part_area {
                    Some(pa) if b.area as f64 >= 1.6 * pa => {
                        ((b.area as f64 / pa).round().max(2.0) as u32, true)
                    }
                    _ => (1, false),
                };
                Detection {
                    cx: b.cx,
                    cy: b.cy,
                    bbox: (b.x0, b.y0, b.x1, b.y1),
                    n,
                    low_confidence,
                }
            })
            .collect();
        self.tracker
            .update(&dets)
            .into_iter()
            .map(|c| (c.n, c.low_confidence))
            .collect()
    }

    fn presence(&mut self, fill: f64, ts: u64) -> Vec<(u32, bool)> {
        let (leaving, beyond) = match self.presence {
            Presence::Empty => (false, fill > self.s.presence_on),
            Presence::Occupied => (true, fill < self.s.presence_off),
        };
        if !beyond {
            self.presence_since = None;
            return Vec::new();
        }
        let since = *self.presence_since.get_or_insert(ts);
        if ts.saturating_sub(since) < self.s.dwell_ms {
            return Vec::new();
        }
        self.presence_since = None;
        if leaving {
            self.presence = Presence::Empty;
            vec![(1, false)]
        } else {
            self.presence = Presence::Occupied;
            Vec::new()
        }
    }

    /// Running average, except under tracks and (dilated) foreground; long-lived foreground is absorbed.
    fn update_background(&mut self, norm: &Plane, fg: &Mask, ts: u64) {
        let w = self.pw;
        let mut frozen = fg.dilate();
        if self.s.mode == Mode::Line {
            for t in self.tracker.tracks() {
                let (x0, y0, x1, y1) = t.bbox;
                for y in y0.saturating_sub(2)..(y1 + 3).min(self.ph) {
                    for x in x0.saturating_sub(2)..(x1 + 3).min(w) {
                        frozen.m[y * w + x] = true;
                    }
                }
            }
        }
        let occupied = self.s.mode == Mode::Presence && self.presence == Presence::Occupied;
        let lr = self.s.learn_rate as f32;
        for i in 0..self.bg.v.len() {
            if !occupied && !frozen.m[i] {
                self.bg.v[i] += (norm.v[i] - self.bg.v[i]) * lr;
            }
            if fg.m[i] && !occupied {
                if self.fg_since[i] == 0 {
                    self.fg_since[i] = ts.max(1);
                } else if ts.saturating_sub(self.fg_since[i]) >= self.p.absorb_ms {
                    self.bg.v[i] = norm.v[i];
                    self.fg_since[i] = 0;
                }
            } else {
                self.fg_since[i] = 0;
            }
        }
    }
}
