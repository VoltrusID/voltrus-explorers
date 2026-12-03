//! JPEG pictures sent to OEE Line: the still (whole frame, for drawing the setup) and the small snapshot
//! of each count (the ROI with some margin, the ROI rectangle and the counting line drawn in). Grey JPEG,
//! encoded with the pure-Rust `jpeg-encoder`.

use super::frame::{Frame, Plane};
use super::settings::{RectPx, Settings};

pub const STILL_MAX: usize = 512 * 1024;
pub const SNAPSHOT_MAX: usize = 64 * 1024;
pub const SNAPSHOT_WIDTH: usize = 320;

pub fn encode_gray(w: usize, h: usize, px: &[u8], quality: u8) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    let enc = jpeg_encoder::Encoder::new(&mut out, quality);
    enc.encode(
        px,
        u16::try_from(w)?,
        u16::try_from(h)?,
        jpeg_encoder::ColorType::Luma,
    )?;
    Ok(out)
}

/// Encodes at `quality`, lowering it (and then halving the size) until the JPEG fits in `max` bytes.
fn encode_within(mut img: Plane, mut quality: u8, max: usize) -> anyhow::Result<Vec<u8>> {
    loop {
        let jpeg = encode_gray(img.w, img.h, &img.to_u8(), quality)?;
        if jpeg.len() <= max {
            return Ok(jpeg);
        }
        if quality > 40 {
            quality -= 15;
        } else if img.w > 32 {
            img = img.downscale(img.w / 2, (img.h / 2).max(1));
        } else {
            anyhow::bail!("picture does not fit in {max} bytes");
        }
    }
}

/// The whole frame at its delivered resolution, quality 80, at most 512 KB.
pub fn still(f: &Frame) -> anyhow::Result<Vec<u8>> {
    encode_within(f.as_plane(), 80, STILL_MAX)
}

/// The ROI with a quarter of its size as margin on every side, about 320 px wide, with the ROI
/// rectangle and (line mode) the counting line drawn in; at most 64 KB.
pub fn snapshot(f: &Frame, s: &Settings) -> anyhow::Result<Vec<u8>> {
    let roi = s.roi.to_px(f.w, f.h);
    let (mx, my) = (roi.w / 4, roi.h / 4);
    let x0 = roi.x.saturating_sub(mx);
    let y0 = roi.y.saturating_sub(my);
    let region = RectPx {
        x: x0,
        y: y0,
        w: (roi.x + roi.w + mx).min(f.w) - x0,
        h: (roi.y + roi.h + my).min(f.h) - y0,
    };
    let mut img = f.crop(region).downscale_to_width(SNAPSHOT_WIDTH);
    let k = img.w as f64 / region.w as f64;
    let map = |fx: f64, fy: f64| ((fx - region.x as f64) * k, (fy - region.y as f64) * k);
    let (rx0, ry0) = map(roi.x as f64, roi.y as f64);
    let (rx1, ry1) = map((roi.x + roi.w) as f64 - 1.0, (roi.y + roi.h) as f64 - 1.0);
    for (a, b) in [
        ((rx0, ry0), (rx1, ry0)),
        ((rx1, ry0), (rx1, ry1)),
        ((rx1, ry1), (rx0, ry1)),
        ((rx0, ry1), (rx0, ry0)),
    ] {
        draw_line(&mut img, a, b, false);
    }
    if s.mode == super::settings::Mode::Line {
        let p = |x: f64, y: f64| {
            map(
                roi.x as f64 + x * roi.w as f64,
                roi.y as f64 + y * roi.h as f64,
            )
        };
        draw_line(
            &mut img,
            p(s.line.x1, s.line.y1),
            p(s.line.x2, s.line.y2),
            true,
        );
    }
    encode_within(img, 75, SNAPSHOT_MAX)
}

/// A 1-px line: white, or dashed black and white so it shows on any background.
fn draw_line(img: &mut Plane, a: (f64, f64), b: (f64, f64), dashed: bool) {
    let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().max(1.0) as usize;
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let x = (a.0 + (b.0 - a.0) * t).round();
        let y = (a.1 + (b.1 - a.1) * t).round();
        if x < 0.0 || y < 0.0 || x as usize >= img.w || y as usize >= img.h {
            continue;
        }
        let v = if dashed && (i / 4) % 2 == 1 {
            0.0
        } else {
            255.0
        };
        img.v[y as usize * img.w + x as usize] = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::scene::Scene;
    use crate::camera::settings::{Mode, RectF};

    #[test]
    fn still_and_snapshot_are_jpegs_within_their_limits() {
        let f = Scene::new(960, 540, 7).render(&[], 0);
        let s = still(&f).unwrap();
        assert!(s.starts_with(&[0xFF, 0xD8]) && s.len() <= STILL_MAX);
        let set = Settings::new(
            RectF {
                x: 0.2,
                y: 0.2,
                w: 0.5,
                h: 0.5,
            },
            Mode::Line,
        );
        let snap = snapshot(&f, &set).unwrap();
        assert!(snap.starts_with(&[0xFF, 0xD8]) && snap.len() <= SNAPSHOT_MAX);
    }
}
