//! The counting setup drawn in OEE Line (`GET /line/api/camera/config`). Every field but `roi` and `mode`
//! may be missing and then takes the default below.

use serde::{Deserialize, Serialize};

/// A rectangle in fractions (0..1) of the frame (ROI, reference patch).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl RectF {
    /// In pixels of a `fw`×`fh` frame, clamped to it and at least 1×1.
    pub fn to_px(self, fw: usize, fh: usize) -> RectPx {
        let cl = |v: f64| v.clamp(0.0, 1.0);
        let x0 = ((cl(self.x) * fw as f64).round() as usize).min(fw.saturating_sub(1));
        let y0 = ((cl(self.y) * fh as f64).round() as usize).min(fh.saturating_sub(1));
        let x1 = ((cl(self.x + self.w) * fw as f64).round() as usize).clamp(x0 + 1, fw);
        let y1 = ((cl(self.y + self.h) * fh as f64).round() as usize).clamp(y0 + 1, fh);
        RectPx {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectPx {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// The counting line in ROI fractions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LineF {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Count tracks that cross the line in the set direction.
    Line,
    /// Count each time a part leaves a fixture (ROI occupied, then empty).
    Presence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Foreground {
    /// Grey level differs from the background by more than `threshold`.
    Intensity,
    /// Sobel edge strength of the difference from the background above `threshold` (clear, shiny parts).
    Edges,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub roi: RectF,
    pub mode: Mode,
    #[serde(default = "d_line")]
    pub line: LineF,
    /// 1: count tracks going from the negative to the positive side of the line; -1 the other way.
    #[serde(default = "d_direction")]
    pub direction: i32,
    /// Half-width of the hysteresis band around the line, in fractions of the ROI diagonal.
    #[serde(default = "d_band")]
    pub band: f64,
    /// Blob area limits in fractions of the ROI area.
    #[serde(default = "d_min_area")]
    pub min_area: f64,
    #[serde(default = "d_max_area")]
    pub max_area: f64,
    /// One part's area (fraction of the ROI); a blob of 1.6× or more counts as several (low confidence).
    #[serde(default)]
    pub part_area: Option<f64>,
    /// Longest over shortest bounding-box side.
    #[serde(default = "d_max_aspect")]
    pub max_aspect: f64,
    #[serde(default = "d_threshold")]
    pub threshold: f64,
    #[serde(default = "d_foreground")]
    pub foreground: Foreground,
    /// Background learning rate per frame.
    #[serde(default = "d_learn_rate")]
    pub learn_rate: f64,
    #[serde(default = "d_presence_on")]
    pub presence_on: f64,
    #[serde(default = "d_presence_off")]
    pub presence_off: f64,
    #[serde(default = "d_dwell_ms")]
    pub dwell_ms: u64,
    /// A count sooner than this after the previous accepted one is refused (0 = off).
    #[serde(default)]
    pub min_gap_ms: u64,
    /// A static patch (fractions of the frame) used to normalise brightness; none = the ROI border.
    #[serde(default)]
    pub reference: Option<RectF>,
    /// Share of ROI pixels that must jump at once for a lighting event.
    #[serde(default = "d_lighting_fraction")]
    pub lighting_fraction: f64,
    #[serde(default = "d_moved_check_sec")]
    pub moved_check_sec: u64,
    /// ROI width after downscaling (never upscaled).
    #[serde(default = "d_process_width")]
    pub process_width: usize,
}

fn d_line() -> LineF {
    LineF {
        x1: 0.5,
        y1: 0.0,
        x2: 0.5,
        y2: 1.0,
    }
}
fn d_direction() -> i32 {
    1
}
fn d_band() -> f64 {
    0.05
}
fn d_min_area() -> f64 {
    0.01
}
fn d_max_area() -> f64 {
    0.3
}
fn d_max_aspect() -> f64 {
    4.0
}
fn d_threshold() -> f64 {
    25.0
}
fn d_foreground() -> Foreground {
    Foreground::Intensity
}
fn d_learn_rate() -> f64 {
    0.02
}
fn d_presence_on() -> f64 {
    0.15
}
fn d_presence_off() -> f64 {
    0.05
}
fn d_dwell_ms() -> u64 {
    800
}
fn d_lighting_fraction() -> f64 {
    0.5
}
fn d_moved_check_sec() -> u64 {
    60
}
fn d_process_width() -> usize {
    240
}

impl Settings {
    /// Defaults for everything but the ROI and the mode.
    pub fn new(roi: RectF, mode: Mode) -> Self {
        serde_json::from_value(serde_json::json!({ "roi": roi, "mode": mode }))
            .expect("defaults deserialize")
    }
}

/// The whole answer of `GET /line/api/camera/config`.
#[derive(Debug, Clone, Deserialize)]
pub struct CameraConfig {
    pub camera: CameraInfo,
    #[serde(default = "d_true")]
    pub active: bool,
    #[serde(default)]
    pub inactive_reason: Option<String>,
    #[serde(default)]
    pub config_rev: i64,
    #[serde(default)]
    pub config: Option<Settings>,
}

fn d_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct CameraInfo {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// The machine code counts are booked to.
    #[serde(default)]
    pub machine: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        let c: CameraConfig = serde_json::from_str(
            r#"{"camera":{"id":"c1","name":"Packing cam","machine":"PACK-1"},"active":true,
            "inactive_reason":null,"config_rev":3,
            "config":{"roi":{"x":0.1,"y":0.2,"w":0.5,"h":0.4},"mode":"line","part_area":null,"min_gap_ms":250}}"#,
        )
        .unwrap();
        let s = c.config.unwrap();
        assert_eq!(s.line, d_line());
        assert_eq!((s.direction, s.band, s.threshold), (1, 0.05, 25.0));
        assert_eq!((s.min_gap_ms, s.process_width), (250, 240));
        assert_eq!(s.foreground, Foreground::Intensity);
        assert_eq!(c.camera.machine.as_deref(), Some("PACK-1"));
        let none: CameraConfig =
            serde_json::from_str(r#"{"camera":{"id":"c1"},"config_rev":0,"config":null}"#).unwrap();
        assert!(none.config.is_none() && none.active);
    }

    #[test]
    fn roi_to_pixels_is_clamped() {
        let r = RectF {
            x: 0.1,
            y: 0.2,
            w: 0.5,
            h: 0.4,
        }
        .to_px(200, 100);
        assert_eq!(
            r,
            RectPx {
                x: 20,
                y: 20,
                w: 100,
                h: 40
            }
        );
        let r = RectF {
            x: 0.9,
            y: -1.0,
            w: 0.5,
            h: 3.0,
        }
        .to_px(200, 100);
        assert_eq!(
            r,
            RectPx {
                x: 180,
                y: 0,
                w: 20,
                h: 100
            }
        );
    }
}
