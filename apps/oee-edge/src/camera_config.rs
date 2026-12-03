//! The `cameras:` part of the YAML configuration. Always parsed (serde only), so a build without the
//! `camera` feature can refuse a configuration with cameras clearly instead of failing to parse it.

use serde::Deserialize;

/// A camera counter. Its counting setup (ROI, line, mode, limits) is drawn in OEE Line and fetched with
/// the camera token; only the video source is configured here.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    /// The camera token (`vlc_...`) from OEE Line, Setup, Cameras.
    pub token: String,
    /// Base address of OEE Line for the camera API. Defaults to `output.url` when the output is HTTP;
    /// required with an MQTT output.
    #[serde(default)]
    pub server: Option<String>,
    pub source: CameraSource,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum CameraSource {
    /// An IP camera's RTSP stream (feature `rtsp`).
    Rtsp {
        url: String,
        /// Frames are scaled to this width (aspect kept) before processing and stills.
        #[serde(default = "default_cam_width")]
        width: u32,
        /// Frames per second taken from the stream (extra frames are dropped).
        #[serde(default = "default_cam_fps")]
        fps: u32,
    },
    /// A video file, decoded once (feature `rtsp`); for trying a setup on a recording.
    Video {
        path: std::path::PathBuf,
        #[serde(default = "default_cam_width")]
        width: u32,
        /// Pace frames at the file's own rate (true) or as fast as they decode (false).
        #[serde(default = "default_true")]
        realtime: bool,
    },
    /// Binary PGM (P5) files in a directory, read in name order.
    Frames {
        dir: std::path::PathBuf,
        #[serde(default = "default_cam_fps")]
        fps: u32,
        /// Start again from the first file after the last.
        #[serde(default)]
        repeat: bool,
        #[serde(default = "default_true")]
        realtime: bool,
    },
    /// Synthetic parts crossing a textured scene, for demos and tests.
    Fake {
        #[serde(default = "default_cam_fps")]
        fps: u32,
        #[serde(default = "default_fake_width")]
        width: u32,
        #[serde(default = "default_fake_height")]
        height: u32,
        /// One part crosses every `period_ms`.
        #[serde(default = "default_fake_period")]
        period_ms: u64,
        #[serde(default = "default_true")]
        realtime: bool,
    },
}

fn default_cam_width() -> u32 {
    960
}
fn default_cam_fps() -> u32 {
    10
}
fn default_fake_width() -> u32 {
    320
}
fn default_fake_height() -> u32 {
    240
}
fn default_fake_period() -> u64 {
    2000
}
fn default_true() -> bool {
    true
}

impl CameraSource {
    /// Sources that need GStreamer (the `rtsp` feature).
    pub fn needs_gstreamer(&self) -> bool {
        matches!(self, CameraSource::Rtsp { .. } | CameraSource::Video { .. })
    }
}
