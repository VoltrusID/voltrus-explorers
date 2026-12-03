//! Health of the picture, independent of counting: a frozen stream (thumbnail byte-identical for a
//! while), a blocked lens (ROI nearly uniform), or a moved camera (edge thumbnail of the whole frame no
//! longer lines up with the reference taken after learning). Any of these stops counting; the counter
//! sends "No data" instead of wrong numbers. A lost stream is detected by the runner.

use super::frame::{Frame, Plane};
use super::settings::RectPx;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue {
    Blocked,
    Frozen,
    Moved,
}

#[derive(Debug, Clone)]
pub struct HealthParams {
    pub frozen_ms: u64,
    pub blocked_ms: u64,
    /// ROI standard deviation (grey levels) below which the view counts as blocked.
    pub blocked_std: f32,
    pub thumb_width: usize,
    /// Shifts searched, in thumbnail pixels, each way.
    pub max_shift: i32,
    /// A best shift of this many thumbnail pixels or more means moved.
    pub moved_shift: i32,
    /// A best correlation below this means moved.
    pub moved_corr: f64,
    /// Consecutive bad checks before moved is reported.
    pub moved_checks: u32,
}

impl Default for HealthParams {
    fn default() -> Self {
        Self {
            frozen_ms: 20_000,
            blocked_ms: 10_000,
            blocked_std: 2.0,
            thumb_width: 64,
            max_shift: 6,
            moved_shift: 2,
            moved_corr: 0.5,
            moved_checks: 2,
        }
    }
}

/// An edge-strength thumbnail of the whole frame (the moved detector's reference).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thumb {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

/// Result of comparing a thumbnail with the reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Alignment {
    pub dx: i32,
    pub dy: i32,
    pub corr: f64,
}

pub struct Health {
    p: HealthParams,
    moved_check_ms: u64,
    last_thumb: Option<Vec<u8>>,
    same_since: Option<u64>,
    low_std_since: Option<u64>,
    reference: Option<Thumb>,
    last_check: Option<u64>,
    strikes: u32,
    moved: bool,
    pub last_alignment: Option<Alignment>,
}

impl Health {
    pub fn new(p: HealthParams, moved_check_ms: u64) -> Self {
        Self {
            p,
            moved_check_ms: moved_check_ms.max(1),
            last_thumb: None,
            same_since: None,
            low_std_since: None,
            reference: None,
            last_check: None,
            strikes: 0,
            moved: false,
            last_alignment: None,
        }
    }

    pub fn set_moved_check_ms(&mut self, ms: u64) {
        self.moved_check_ms = ms.max(1);
    }

    pub fn reference(&self) -> Option<&Thumb> {
        self.reference.as_ref()
    }

    /// Sets (or clears) the moved reference; clears a moved state.
    pub fn set_reference(&mut self, r: Option<Thumb>) {
        self.reference = r;
        self.moved = false;
        self.strikes = 0;
        self.last_check = None;
    }

    pub fn edge_thumb(&self, f: &Frame) -> Thumb {
        let t = f.as_plane().downscale_to_width(self.p.thumb_width).sobel();
        Thumb {
            w: t.w,
            h: t.h,
            data: t.to_u8(),
        }
    }

    /// Takes the current frame as the moved reference.
    pub fn capture_reference(&mut self, f: &Frame) -> Thumb {
        let t = self.edge_thumb(f);
        self.set_reference(Some(t.clone()));
        t
    }

    /// Looks at one frame; `roi` is where blocking is judged.
    pub fn observe(&mut self, f: &Frame, roi: RectPx, ts: u64) -> Option<Issue> {
        let thumb = f.as_plane().downscale_to_width(self.p.thumb_width).to_u8();
        if self.last_thumb.as_deref() == Some(&thumb[..]) {
            self.same_since.get_or_insert(ts);
        } else {
            self.same_since = None;
        }
        self.last_thumb = Some(thumb);

        let std = roi_std(f, roi);
        if std < self.p.blocked_std {
            self.low_std_since.get_or_insert(ts);
        } else {
            self.low_std_since = None;
        }
        let held = |since: Option<u64>, ms: u64| since.is_some_and(|s| ts.saturating_sub(s) >= ms);
        if held(self.low_std_since, self.p.blocked_ms) {
            return Some(Issue::Blocked);
        }
        if held(self.same_since, self.p.frozen_ms) {
            return Some(Issue::Frozen);
        }
        if self.reference.is_some()
            && self
                .last_check
                .is_none_or(|t| ts.saturating_sub(t) >= self.moved_check_ms)
        {
            self.last_check = Some(ts);
            self.check_moved(f);
        }
        self.moved.then_some(Issue::Moved)
    }

    fn check_moved(&mut self, f: &Frame) {
        let Some(reference) = &self.reference else {
            return;
        };
        let cur = self.edge_thumb(f);
        let a = align(reference, &cur, self.p.max_shift);
        self.last_alignment = Some(a);
        let bad = a.dx.abs().max(a.dy.abs()) >= self.p.moved_shift || a.corr < self.p.moved_corr;
        if self.moved {
            if a.dx == 0 && a.dy == 0 && a.corr >= self.p.moved_corr {
                tracing::info!("camera back in place (correlation {:.2})", a.corr);
                self.moved = false;
                self.strikes = 0;
            }
        } else if bad {
            self.strikes += 1;
            if self.strikes >= self.p.moved_checks {
                tracing::warn!(
                    "camera moved: best shift ({}, {}) thumbnail px, correlation {:.2}",
                    a.dx,
                    a.dy,
                    a.corr
                );
                self.moved = true;
            }
        } else {
            self.strikes = 0;
        }
    }
}

/// Standard deviation of the ROI, sampled at about 4096 pixels.
fn roi_std(f: &Frame, r: RectPx) -> f32 {
    let step = (((r.w * r.h) as f64 / 4096.0).sqrt().ceil() as usize).max(1);
    let mut v = Vec::new();
    for y in (r.y..r.y + r.h).step_by(step) {
        for x in (r.x..r.x + r.w).step_by(step) {
            v.push(f.px[y * f.w + x] as f32);
        }
    }
    Plane {
        w: v.len(),
        h: 1,
        v,
    }
    .mean_std()
    .1
}

/// The shift of `cur` against `reference` (within ±`max` px) with the best normalised correlation.
/// Compares the same inner part of the reference for every shift. Ties go to the smaller shift.
pub fn align(reference: &Thumb, cur: &Thumb, max: i32) -> Alignment {
    let mut best = Alignment {
        dx: 0,
        dy: 0,
        corr: f64::NEG_INFINITY,
    };
    if reference.w != cur.w || reference.h != cur.h {
        return Alignment { corr: 0.0, ..best };
    }
    let (w, h) = (reference.w as i32, reference.h as i32);
    let m = max.min((w - 2) / 2).min((h - 2) / 2).max(0);
    let mut shifts: Vec<(i32, i32)> = (-m..=m)
        .flat_map(|dy| (-m..=m).map(move |dx| (dx, dy)))
        .collect();
    shifts.sort_by_key(|&(dx, dy)| dx.abs().max(dy.abs()) * 100 + dx.abs() + dy.abs());
    for (dx, dy) in shifts {
        let (mut n, mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0f64, 0.0, 0.0, 0.0, 0.0, 0.0);
        for y in m..h - m {
            for x in m..w - m {
                let a = reference.data[(y * w + x) as usize] as f64;
                let b = cur.data[((y + dy) * w + x + dx) as usize] as f64;
                n += 1.0;
                sa += a;
                sb += b;
                saa += a * a;
                sbb += b * b;
                sab += a * b;
            }
        }
        let va = saa - sa * sa / n;
        let vb = sbb - sb * sb / n;
        let corr = if va < 1e-6 || vb < 1e-6 {
            0.0
        } else {
            (sab - sa * sb / n) / (va * vb).sqrt()
        };
        if corr > best.corr + 1e-9 {
            best = Alignment { dx, dy, corr };
        }
    }
    if best.corr == f64::NEG_INFINITY {
        best.corr = 0.0;
    }
    best
}
