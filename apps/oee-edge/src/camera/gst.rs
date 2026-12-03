//! RTSP cameras and video files through GStreamer (feature `rtsp`). Decoding, scaling and the grey
//! conversion happen in GStreamer; frames arrive as GRAY8 at the configured width (aspect kept).
//!
//! - RTSP: `rtspsrc (TCP, 200 ms latency) ! decodebin ! videoconvert ! videoscale ! videorate (max fps)
//!   ! GRAY8 ! appsink (drop, 1 buffer)`: always the newest frame, never a backlog.
//! - Video file: `filesrc ! decodebin ! ... ! appsink`, paced at the file's rate when `realtime`.

use super::frame::Frame;
use super::source::Source;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use std::path::Path;

/// No frame for this long = the stream is lost.
const PULL_TIMEOUT_SEC: u64 = 10;

pub struct GstSource {
    pipeline: gst::Pipeline,
    sink: gst_app::AppSink,
    live: bool,
    start_ts: u64,
}

impl GstSource {
    pub fn rtsp(url: &str, width: u32, fps: u32) -> anyhow::Result<Self> {
        let desc = format!(
            "rtspsrc name=src protocols=tcp latency=200 drop-on-latency=true ! decodebin ! videoconvert \
             ! videoscale ! videorate drop-only=true max-rate={fps} \
             ! video/x-raw,format=GRAY8,width={width},pixel-aspect-ratio=1/1 \
             ! appsink name=sink drop=true max-buffers=1 sync=false"
        );
        Self::start(&desc, |src| src.set_property("location", url), true)
    }

    pub fn video(path: &Path, width: u32, realtime: bool) -> anyhow::Result<Self> {
        anyhow::ensure!(path.is_file(), "{}: no such file", path.display());
        let desc = format!(
            "filesrc name=src ! decodebin ! videoconvert ! videoscale \
             ! video/x-raw,format=GRAY8,width={width},pixel-aspect-ratio=1/1 \
             ! appsink name=sink max-buffers=2 sync={realtime}"
        );
        let location = path.to_string_lossy().into_owned();
        Self::start(&desc, |src| src.set_property("location", &location), false)
    }

    fn start(
        desc: &str,
        set_location: impl FnOnce(&gst::Element),
        live: bool,
    ) -> anyhow::Result<Self> {
        gst::init()?;
        let pipeline = gst::parse::launch(desc)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| anyhow::anyhow!("not a pipeline"))?;
        let src = pipeline
            .by_name("src")
            .ok_or_else(|| anyhow::anyhow!("no src element"))?;
        set_location(&src);
        let sink = pipeline
            .by_name("sink")
            .ok_or_else(|| anyhow::anyhow!("no sink element"))?
            .downcast::<gst_app::AppSink>()
            .map_err(|_| anyhow::anyhow!("sink is not an appsink"))?;
        pipeline.set_state(gst::State::Playing)?;
        Ok(Self {
            pipeline,
            sink,
            live,
            start_ts: crate::run::now_ms(),
        })
    }

    /// The first error on the pipeline's bus, if any.
    fn bus_error(&self) -> Option<String> {
        let bus = self.pipeline.bus()?;
        while let Some(msg) = bus.pop_filtered(&[gst::MessageType::Error]) {
            if let gst::MessageView::Error(e) = msg.view() {
                return Some(format!("{} ({:?})", e.error(), e.debug()));
            }
        }
        None
    }
}

impl Source for GstSource {
    fn next_frame(&mut self) -> anyhow::Result<Option<Frame>> {
        let sample = self
            .sink
            .try_pull_sample(gst::ClockTime::from_seconds(PULL_TIMEOUT_SEC));
        let Some(sample) = sample else {
            if let Some(e) = self.bus_error() {
                anyhow::bail!("gstreamer: {e}");
            }
            if self.sink.is_eos() {
                if self.live {
                    anyhow::bail!("the stream ended");
                }
                return Ok(None);
            }
            anyhow::bail!("no frame for {PULL_TIMEOUT_SEC} s");
        };
        let caps = sample
            .caps()
            .ok_or_else(|| anyhow::anyhow!("sample without caps"))?;
        let info = gstreamer_video::VideoInfo::from_caps(caps)?;
        let buffer = sample
            .buffer()
            .ok_or_else(|| anyhow::anyhow!("sample without buffer"))?;
        let map = buffer.map_readable()?;
        let (w, h) = (info.width() as usize, info.height() as usize);
        let stride = info.stride()[0] as usize;
        let offset = info.offset()[0];
        anyhow::ensure!(
            map.len() >= offset + stride * (h - 1) + w,
            "short video buffer"
        );
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            let row = offset + y * stride;
            px.extend_from_slice(&map[row..row + w]);
        }
        let ts = match (self.live, buffer.pts()) {
            (false, Some(pts)) => self.start_ts + pts.mseconds(),
            _ => crate::run::now_ms(),
        };
        Ok(Some(Frame::new(w, h, px, ts)))
    }

    fn is_live(&self) -> bool {
        self.live
    }
}

impl Drop for GstSource {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}
