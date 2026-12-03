//! Camera counter (feature `camera`): counts parts crossing a line, or leaving a fixture, in an IP
//! camera's picture, and sends the running total to OEE Line like any other count source. Pure-Rust image
//! processing (no OpenCV), no model, no training; the setup (ROI, line, limits) is drawn in OEE Line.
//! RTSP and video files need the `rtsp` feature (GStreamer). See README.md, "Camera counter".

pub mod blobs;
pub mod client;
pub mod counter;
pub mod frame;
#[cfg(feature = "rtsp")]
pub mod gst;
pub mod health;
pub mod picture;
pub mod pipeline;
pub mod runner;
pub mod scene;
pub mod settings;
pub mod snapshots;
pub mod source;
pub mod state;
pub mod tracker;
pub mod worker;
