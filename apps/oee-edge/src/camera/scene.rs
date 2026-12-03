//! Synthetic scenes: a textured static background with seeded noise and rectangles moving across it.
//! Used by the `fake` source (demos) and by the tests, which need exact, repeatable frames.

use super::frame::Frame;

/// xorshift64*: small, seeded, good enough for test noise.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `lo..=hi`.
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + (self.next_u64() % (hi - lo + 1) as u64) as i32
    }
}

/// A rectangle in scene pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Obj {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub value: u8,
}

/// A part moving in a straight line: at frame `start` it is at (`x`, `y`), then moves (`vx`, `vy`) per
/// frame; it is gone from frame `end` on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mover {
    pub start: u64,
    pub end: u64,
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub w: f64,
    pub h: f64,
    pub value: u8,
}

impl Mover {
    pub fn at(&self, frame: u64) -> Option<Obj> {
        if frame < self.start || frame >= self.end {
            return None;
        }
        let k = (frame - self.start) as f64;
        Some(Obj {
            x: self.x + self.vx * k,
            y: self.y + self.vy * k,
            w: self.w,
            h: self.h,
            value: self.value,
        })
    }
}

pub struct Scene {
    pub w: usize,
    pub h: usize,
    base: Vec<u8>,
    rng: Rng,
    /// Noise amplitude (± grey levels).
    pub noise: i32,
    /// Brightness factor applied to the whole picture (lighting).
    pub gain: f32,
    /// Camera displacement in pixels (the picture moves by this much).
    pub shift: (i32, i32),
}

impl Scene {
    /// A background of 8×8 tiles with random grey levels 80..150 and ±3 noise.
    pub fn new(w: usize, h: usize, seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let (tw, th) = (w.div_ceil(8) + 8, h.div_ceil(8) + 8);
        let tiles: Vec<u8> = (0..tw * th).map(|_| rng.range(80, 150) as u8).collect();
        let mut base = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                base[y * w + x] = tiles[(y / 8) * tw + x / 8];
            }
        }
        Self {
            w,
            h,
            base,
            rng,
            noise: 3,
            gain: 1.0,
            shift: (0, 0),
        }
    }

    /// One frame with `objs` drawn over the background.
    pub fn render(&mut self, objs: &[Obj], ts: u64) -> Frame {
        let (w, h) = (self.w as i32, self.h as i32);
        let (sx, sy) = self.shift;
        let mut px = vec![0u8; self.w * self.h];
        for y in 0..h {
            for x in 0..w {
                // The background seen through a displaced camera (edges wrap).
                let bx = (x - sx).rem_euclid(w);
                let by = (y - sy).rem_euclid(h);
                px[(y * w + x) as usize] = self.base[(by * w + bx) as usize];
            }
        }
        for o in objs {
            let x0 = (o.x.round() as i32 + sx).max(0);
            let y0 = (o.y.round() as i32 + sy).max(0);
            let x1 = ((o.x + o.w).round() as i32 + sx).min(w);
            let y1 = ((o.y + o.h).round() as i32 + sy).min(h);
            for y in y0..y1 {
                for x in x0..x1 {
                    px[(y * w + x) as usize] = o.value;
                }
            }
        }
        for p in &mut px {
            let n = if self.noise > 0 {
                self.rng.range(-self.noise, self.noise)
            } else {
                0
            };
            *p = (*p as f32 * self.gain + n as f32).round().clamp(0.0, 255.0) as u8;
        }
        Frame::new(self.w, self.h, px, ts)
    }

    /// One frame of `movers` at frame number `k`.
    pub fn frame(&mut self, movers: &[Mover], k: u64, ts: u64) -> Frame {
        let objs: Vec<Obj> = movers.iter().filter_map(|m| m.at(k)).collect();
        self.render(&objs, ts)
    }
}

/// `n` dark parts crossing left to right one after another, `gap` frames apart, starting at `first`.
pub fn parade(
    n: u64,
    first: u64,
    gap: u64,
    scene_w: f64,
    y: f64,
    size: f64,
    speed: f64,
) -> Vec<Mover> {
    let frames = ((scene_w + 2.0 * size) / speed).ceil() as u64 + 1;
    (0..n)
        .map(|i| Mover {
            start: first + i * gap,
            end: first + i * gap + frames,
            x: -size,
            y,
            vx: speed,
            vy: 0.0,
            w: size,
            h: size,
            value: 30,
        })
        .collect()
}
