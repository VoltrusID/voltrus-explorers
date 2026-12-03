//! Centroid tracker and line crossing. Greedy nearest-neighbour matching within `max_jump`; a track is
//! dropped after `max_missed` frames without a blob. A track counts once, and only when it was seen beyond
//! the band on the start side and later beyond the band on the far side, so a part that turns back or a
//! track lost on the line never counts.

/// A blob passed to the tracker, in ROI pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    pub cx: f64,
    pub cy: f64,
    /// Bounding box (x0, y0, x1, y1), inclusive.
    pub bbox: (usize, usize, usize, usize),
    /// Estimated parts in the blob (1, or area ÷ part area for merged parts).
    pub n: u32,
    pub low_confidence: bool,
}

#[derive(Debug, Clone)]
pub struct Track {
    pub id: u64,
    pub cx: f64,
    pub cy: f64,
    pub bbox: (usize, usize, usize, usize),
    pub missed: u32,
    /// Seen beyond the band on the start side.
    armed: bool,
    counted: bool,
    n: u32,
    low_confidence: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Crossing {
    pub track: u64,
    pub n: u32,
    pub low_confidence: bool,
}

pub struct LineTracker {
    /// Line points in ROI pixels.
    p1: (f64, f64),
    p2: (f64, f64),
    len: f64,
    band: f64,
    direction: f64,
    max_jump: f64,
    max_missed: u32,
    tracks: Vec<Track>,
    next_id: u64,
}

impl LineTracker {
    pub fn new(
        p1: (f64, f64),
        p2: (f64, f64),
        band_px: f64,
        direction: i32,
        max_jump: f64,
        max_missed: u32,
    ) -> Self {
        let len = ((p2.0 - p1.0).powi(2) + (p2.1 - p1.1).powi(2))
            .sqrt()
            .max(1e-9);
        Self {
            p1,
            p2,
            len,
            band: band_px,
            direction: if direction < 0 { -1.0 } else { 1.0 },
            max_jump,
            max_missed,
            tracks: Vec::new(),
            next_id: 1,
        }
    }

    /// Signed distance of a point from the line (positive on the counting side for direction 1).
    pub fn distance(&self, x: f64, y: f64) -> f64 {
        let (x1, y1) = self.p1;
        let (x2, y2) = self.p2;
        ((y2 - y1) * (x - x1) - (x2 - x1) * (y - y1)) / self.len
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
    }

    /// Feeds one frame's detections; returns the tracks that completed a crossing.
    pub fn update(&mut self, dets: &[Detection]) -> Vec<Crossing> {
        // Every (track, detection) pair within reach, nearest first.
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for (ti, t) in self.tracks.iter().enumerate() {
            for (di, d) in dets.iter().enumerate() {
                let dist = ((t.cx - d.cx).powi(2) + (t.cy - d.cy).powi(2)).sqrt();
                if dist <= self.max_jump {
                    pairs.push((dist, ti, di));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let mut t_used = vec![false; self.tracks.len()];
        let mut d_used = vec![false; dets.len()];
        let mut out = Vec::new();
        for (_, ti, di) in pairs {
            if t_used[ti] || d_used[di] {
                continue;
            }
            t_used[ti] = true;
            d_used[di] = true;
            let d = &dets[di];
            let s = self.distance(d.cx, d.cy) * self.direction;
            let (band, t) = (self.band, &mut self.tracks[ti]);
            t.cx = d.cx;
            t.cy = d.cy;
            t.bbox = d.bbox;
            t.missed = 0;
            // The largest estimate seen wins (parts that touch only for a moment are still two).
            if d.n > t.n {
                t.n = d.n;
                t.low_confidence = d.low_confidence;
            }
            if s < -band {
                t.armed = true;
            } else if s > band && t.armed && !t.counted {
                t.counted = true;
                out.push(Crossing {
                    track: t.id,
                    n: t.n,
                    low_confidence: t.low_confidence,
                });
            }
        }
        for (ti, t) in self.tracks.iter_mut().enumerate() {
            if !t_used[ti] {
                t.missed += 1;
            }
        }
        let max_missed = self.max_missed;
        self.tracks.retain(|t| t.missed <= max_missed);
        for (di, d) in dets.iter().enumerate() {
            if d_used[di] {
                continue;
            }
            let s = self.distance(d.cx, d.cy) * self.direction;
            self.tracks.push(Track {
                id: self.next_id,
                cx: d.cx,
                cy: d.cy,
                bbox: d.bbox,
                missed: 0,
                armed: s < -self.band,
                counted: false,
                n: d.n,
                low_confidence: d.low_confidence,
            });
            self.next_id += 1;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn det(x: f64) -> Detection {
        Detection {
            cx: x,
            cy: 50.0,
            bbox: (0, 0, 0, 0),
            n: 1,
            low_confidence: false,
        }
    }

    fn tracker() -> LineTracker {
        // Vertical line at x = 100, band 10.
        LineTracker::new((100.0, 0.0), (100.0, 100.0), 10.0, 1, 40.0, 5)
    }

    fn run(t: &mut LineTracker, xs: impl IntoIterator<Item = f64>) -> usize {
        xs.into_iter().map(|x| t.update(&[det(x)]).len()).sum()
    }

    #[test]
    fn counts_full_crossings_once_in_the_set_direction() {
        let mut t = tracker();
        assert_eq!(run(&mut t, (0..20).map(|i| 50.0 + 6.0 * i as f64)), 1);
        // Back the other way on the same track: nothing more.
        assert_eq!(run(&mut t, (0..20).map(|i| 164.0 - 6.0 * i as f64)), 0);
        let mut wrong = tracker();
        assert_eq!(run(&mut wrong, (0..20).map(|i| 160.0 - 6.0 * i as f64)), 0);
        let mut mirror = LineTracker::new((100.0, 0.0), (100.0, 100.0), 10.0, -1, 40.0, 5);
        assert_eq!(run(&mut mirror, (0..20).map(|i| 160.0 - 6.0 * i as f64)), 1);
    }

    #[test]
    fn into_the_band_and_back_or_lost_on_the_line_does_not_count() {
        let mut t = tracker();
        let xs = [60.0, 75.0, 90.0, 100.0, 108.0, 100.0, 85.0, 70.0];
        assert_eq!(run(&mut t, xs), 0);
        let mut lost = tracker();
        assert_eq!(run(&mut lost, [60.0, 75.0, 90.0, 105.0]), 0);
        for _ in 0..6 {
            assert!(lost.update(&[]).is_empty());
        }
        assert!(lost.tracks().is_empty());
        // A new part appearing beyond the band is a new, unarmed track.
        assert_eq!(run(&mut lost, [115.0, 130.0]), 0);
    }
}
