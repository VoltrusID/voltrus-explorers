//! The GStreamer `video` source (feature `rtsp`) on a small file made with `gst-launch-1.0`
//! (H.264 in MP4 when x264enc is installed, else MJPEG in AVI). Skipped when gst-launch-1.0 is missing.
#![cfg(feature = "rtsp")]

use oee_edge::camera::source;
use oee_edge::config::CameraSource;
use std::process::Command;

fn make_clip(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let attempts = [
        ("clip.mp4", "x264enc ! mp4mux"),
        ("clip.avi", "jpegenc ! avimux"),
    ];
    for (name, enc) in attempts {
        let path = dir.join(name);
        let pipeline = format!(
            "videotestsrc num-buffers=30 ! video/x-raw,width=320,height=240,framerate=30/1 ! {enc} ! filesink location={}",
            path.display()
        );
        let ok = Command::new("gst-launch-1.0")
            .arg("-q")
            .args(pipeline.split_whitespace())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok && path.metadata().map(|m| m.len() > 0).unwrap_or(false) {
            return Some(path);
        }
    }
    None
}

#[test]
fn the_video_source_decodes_a_file_to_grey_frames_and_ends() {
    if Command::new("gst-launch-1.0")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("gst-launch-1.0 not found: skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("oee-edge-video-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let Some(clip) = make_clip(&dir) else {
        eprintln!("no encoder for a test clip: skipped");
        return;
    };
    let mut src = source::open(&CameraSource::Video {
        path: clip,
        width: 160,
        realtime: false,
    })
    .unwrap();
    let mut frames = Vec::new();
    while let Some(f) = src.next_frame().unwrap() {
        frames.push(f);
        assert!(frames.len() <= 100, "the file should end");
    }
    assert!(!src.is_live());
    assert_eq!(frames.len(), 30);
    assert_eq!((frames[0].w, frames[0].h), (160, 120));
    // videotestsrc draws colour bars: not a flat picture.
    let (min, max) = frames[0]
        .px
        .iter()
        .fold((255u8, 0u8), |(a, b), &p| (a.min(p), b.max(p)));
    assert!(max - min > 100);
    assert!(frames.windows(2).all(|w| w[0].ts <= w[1].ts));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_file_is_an_error() {
    let r = source::open(&CameraSource::Video {
        path: "/nonexistent/clip.mp4".into(),
        width: 160,
        realtime: false,
    });
    assert!(r.is_err());
}
