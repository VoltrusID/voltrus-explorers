//! Frames and the few image operations the counter needs: crop, area downscale, 3×3 box blur, Sobel,
//! 3×3 morphology on masks, median and standard deviation. Plain loops over grey planes, no SIMD tricks:
//! at a 160–320 px wide ROI this is a few hundred thousand operations per frame.

use super::settings::RectPx;

/// One grey (8-bit) video frame. `ts` is Unix milliseconds of its capture (or simulated time).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    pub ts: u64,
}

impl Frame {
    pub fn new(w: usize, h: usize, px: Vec<u8>, ts: u64) -> Self {
        assert_eq!(px.len(), w * h, "frame size");
        Self { w, h, px, ts }
    }

    /// The pixels of `r` as a float plane.
    pub fn crop(&self, r: RectPx) -> Plane {
        let mut v = Vec::with_capacity(r.w * r.h);
        for y in r.y..r.y + r.h {
            let row = &self.px[y * self.w + r.x..y * self.w + r.x + r.w];
            v.extend(row.iter().map(|&p| p as f32));
        }
        Plane { w: r.w, h: r.h, v }
    }

    pub fn as_plane(&self) -> Plane {
        self.crop(RectPx {
            x: 0,
            y: 0,
            w: self.w,
            h: self.h,
        })
    }
}

/// A float image plane (grey levels 0..255, or derived values such as edge strength).
#[derive(Debug, Clone, PartialEq)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub v: Vec<f32>,
}

impl Plane {
    pub fn filled(w: usize, h: usize, value: f32) -> Self {
        Self {
            w,
            h,
            v: vec![value; w * h],
        }
    }

    #[inline]
    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.v[y * self.w + x]
    }

    /// Area-average downscale to `ow` wide (aspect kept); never upscales.
    pub fn downscale_to_width(&self, ow: usize) -> Plane {
        let ow = ow.clamp(1, self.w);
        if ow == self.w {
            return self.clone();
        }
        let oh = ((self.h * ow) as f64 / self.w as f64).round().max(1.0) as usize;
        self.downscale(ow, oh)
    }

    /// Area-average downscale to `ow`×`oh` (each output pixel = the mean of its source box).
    pub fn downscale(&self, ow: usize, oh: usize) -> Plane {
        let xs: Vec<(usize, usize)> = (0..ow)
            .map(|o| {
                let a = o * self.w / ow;
                (a, ((o + 1) * self.w / ow).max(a + 1))
            })
            .collect();
        let mut v = Vec::with_capacity(ow * oh);
        for oy in 0..oh {
            let y0 = oy * self.h / oh;
            let y1 = ((oy + 1) * self.h / oh).max(y0 + 1);
            for &(x0, x1) in &xs {
                let mut sum = 0.0f32;
                for y in y0..y1 {
                    sum += self.v[y * self.w + x0..y * self.w + x1].iter().sum::<f32>();
                }
                v.push(sum / ((x1 - x0) * (y1 - y0)) as f32);
            }
        }
        Plane { w: ow, h: oh, v }
    }

    /// 3×3 mean, edges clamped.
    pub fn box_blur3(&self) -> Plane {
        let (w, h) = (self.w, self.h);
        // Separable: horizontal then vertical.
        let mut tmp = vec![0.0f32; w * h];
        for y in 0..h {
            let row = &self.v[y * w..(y + 1) * w];
            for x in 0..w {
                let l = row[x.saturating_sub(1)];
                let r = row[(x + 1).min(w - 1)];
                tmp[y * w + x] = (l + row[x] + r) / 3.0;
            }
        }
        let mut v = vec![0.0f32; w * h];
        for y in 0..h {
            let up = y.saturating_sub(1) * w;
            let dn = (y + 1).min(h - 1) * w;
            for x in 0..w {
                v[y * w + x] = (tmp[up + x] + tmp[y * w + x] + tmp[dn + x]) / 3.0;
            }
        }
        Plane { w, h, v }
    }

    /// Sobel gradient magnitude (|gx| + |gy|, divided by 4 so a 0→255 step gives about 255), edges clamped.
    pub fn sobel(&self) -> Plane {
        let (w, h) = (self.w, self.h);
        let p = |x: isize, y: isize| {
            let x = x.clamp(0, w as isize - 1) as usize;
            let y = y.clamp(0, h as isize - 1) as usize;
            self.v[y * w + x]
        };
        let mut v = Vec::with_capacity(w * h);
        for y in 0..h as isize {
            for x in 0..w as isize {
                let gx = (p(x + 1, y - 1) + 2.0 * p(x + 1, y) + p(x + 1, y + 1))
                    - (p(x - 1, y - 1) + 2.0 * p(x - 1, y) + p(x - 1, y + 1));
                let gy = (p(x - 1, y + 1) + 2.0 * p(x, y + 1) + p(x + 1, y + 1))
                    - (p(x - 1, y - 1) + 2.0 * p(x, y - 1) + p(x + 1, y - 1));
                v.push((gx.abs() + gy.abs()) / 4.0);
            }
        }
        Plane { w, h, v }
    }

    pub fn mean_std(&self) -> (f32, f32) {
        let n = self.v.len().max(1) as f64;
        let mean = self.v.iter().map(|&x| x as f64).sum::<f64>() / n;
        let var = self
            .v
            .iter()
            .map(|&x| (x as f64 - mean).powi(2))
            .sum::<f64>()
            / n;
        (mean as f32, var.sqrt() as f32)
    }

    /// Median of the 2-pixel border ring.
    pub fn border_median(&self) -> f32 {
        let (w, h) = (self.w, self.h);
        let ring = 2.min(w / 2).min(h / 2).max(1);
        let mut s = Vec::with_capacity(2 * ring * (w + h));
        for y in 0..h {
            for x in 0..w {
                if x < ring || y < ring || x >= w - ring || y >= h - ring {
                    s.push(self.v[y * w + x]);
                }
            }
        }
        median(&mut s)
    }

    /// Clamped to 0..255 and rounded, as 8-bit pixels.
    pub fn to_u8(&self) -> Vec<u8> {
        self.v
            .iter()
            .map(|&x| x.round().clamp(0.0, 255.0) as u8)
            .collect()
    }
}

/// Median of `s` (reordered in place); 0 for an empty slice.
pub fn median(s: &mut [f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    let mid = s.len() / 2;
    let (_, m, _) = s.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
    *m
}

/// Median grey level of rectangle `r` of a frame, sampling at most about 4096 pixels.
pub fn patch_median(f: &Frame, r: RectPx) -> f32 {
    let step = (((r.w * r.h) as f64 / 4096.0).sqrt().ceil() as usize).max(1);
    let mut s = Vec::new();
    for y in (r.y..r.y + r.h).step_by(step) {
        for x in (r.x..r.x + r.w).step_by(step) {
            s.push(f.px[y * f.w + x] as f32);
        }
    }
    median(&mut s)
}

/// A boolean mask (foreground) with 3×3 morphology.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mask {
    pub w: usize,
    pub h: usize,
    pub m: Vec<bool>,
}

impl Mask {
    pub fn count(&self) -> usize {
        self.m.iter().filter(|&&b| b).count()
    }

    pub fn fraction(&self) -> f64 {
        self.count() as f64 / self.m.len().max(1) as f64
    }

    /// 3×3 erosion (`all`) or dilation (`any`); pixels outside the image do not count against erosion.
    fn morph(&self, erode: bool) -> Mask {
        let (w, h) = (self.w, self.h);
        // Separable: rows then columns.
        let mut tmp = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let a = self.m[y * w + x.saturating_sub(1)];
                let b = self.m[y * w + x];
                let c = self.m[y * w + (x + 1).min(w - 1)];
                tmp[y * w + x] = if erode { a && b && c } else { a || b || c };
            }
        }
        let mut m = vec![false; w * h];
        for y in 0..h {
            let up = y.saturating_sub(1) * w;
            let dn = (y + 1).min(h - 1) * w;
            for x in 0..w {
                let (a, b, c) = (tmp[up + x], tmp[y * w + x], tmp[dn + x]);
                m[y * w + x] = if erode { a && b && c } else { a || b || c };
            }
        }
        Mask { w, h, m }
    }

    pub fn erode(&self) -> Mask {
        self.morph(true)
    }

    pub fn dilate(&self) -> Mask {
        self.morph(false)
    }

    /// Opening (removes specks) then closing (fills small holes).
    pub fn open_close(&self) -> Mask {
        self.erode().dilate().dilate().erode()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_averages_boxes() {
        let p = Plane {
            w: 4,
            h: 2,
            v: vec![0., 2., 4., 6., 2., 4., 6., 8.],
        };
        let d = p.downscale(2, 1);
        assert_eq!(d.v, vec![2.0, 6.0]);
        assert_eq!(p.downscale_to_width(8), p);
    }

    #[test]
    fn opening_removes_specks_and_keeps_blocks() {
        let (w, h) = (12, 12);
        let mut m = vec![false; w * h];
        m[2 * w + 2] = true; // a speck
        for y in 5..10 {
            for x in 5..10 {
                m[y * w + x] = true;
            }
        }
        let out = Mask { w, h, m }.open_close();
        assert!(!out.m[2 * w + 2]);
        assert_eq!(out.count(), 25);
    }

    #[test]
    fn median_and_sobel() {
        assert_eq!(median(&mut [5.0, 1.0, 3.0]), 3.0);
        let p = Plane {
            w: 4,
            h: 3,
            v: vec![0., 0., 255., 255., 0., 0., 255., 255., 0., 0., 255., 255.],
        };
        let s = p.sobel();
        assert_eq!(s.at(0, 1), 0.0);
        assert_eq!(s.at(1, 1), 255.0);
    }
}
