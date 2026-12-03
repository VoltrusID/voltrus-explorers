//! The counter and the health monitor together, with the camera's setup and running total: the
//! synchronous part of a camera, fed one frame at a time. Counting only happens while the picture is
//! healthy; after a pause (moved, frozen, blocked, lost) the background is learned again.

use super::counter::{Count, Counter, CounterParams};
use super::frame::Frame;
use super::health::{Health, HealthParams, Issue, Thumb};
use super::settings::{RectPx, Settings};

/// The state reported to OEE Line (`POST /line/api/camera/health`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ok,
    Learning,
    Lighting,
    Moved,
    Frozen,
    Blocked,
    Lost,
    Unconfigured,
    Inactive,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::Learning => "learning",
            State::Lighting => "lighting",
            State::Moved => "moved",
            State::Frozen => "frozen",
            State::Blocked => "blocked",
            State::Lost => "lost",
            State::Unconfigured => "unconfigured",
            State::Inactive => "inactive",
        }
    }

    /// Counts may be sent in this state.
    pub fn counting(self) -> bool {
        matches!(self, State::Ok | State::Lighting)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Params {
    pub counter: CounterParams,
    pub health: HealthParams,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PipelineStep {
    pub state: State,
    /// Accepted and refused counts of this frame.
    pub counts: Vec<Count>,
    /// The running total after this frame.
    pub total: u64,
    /// A new moved-detector reference was taken on this frame (save it).
    pub new_reference: Option<Thumb>,
}

pub struct Pipeline {
    params: Params,
    counter: Option<Counter>,
    /// A setup waiting for the first frame (the counter needs the frame size).
    pending: Option<Settings>,
    health: Health,
    active: bool,
    config_rev: i64,
    total: u64,
    paused: bool,
    state: State,
}

impl Pipeline {
    /// `total` continues from the saved state.
    pub fn new(params: Params, total: u64) -> Self {
        let health = Health::new(params.health.clone(), 60_000);
        Self {
            params,
            counter: None,
            pending: None,
            health,
            active: true,
            config_rev: 0,
            total,
            paused: false,
            state: State::Unconfigured,
        }
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn config_rev(&self) -> i64 {
        self.config_rev
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn settings(&self) -> Option<&Settings> {
        self.counter
            .as_ref()
            .map(|c| c.settings())
            .or(self.pending.as_ref())
    }

    pub fn reference(&self) -> Option<&Thumb> {
        self.health.reference()
    }

    /// Applies a setup from OEE Line. A new revision starts counting over (background, moved reference);
    /// `reference` is a saved moved reference for this revision, if any.
    pub fn configure(
        &mut self,
        settings: Option<Settings>,
        active: bool,
        config_rev: i64,
        reference: Option<Thumb>,
    ) {
        let changed = config_rev != self.config_rev || settings.as_ref() != self.settings();
        if !active && self.active {
            tracing::info!("camera switched off in OEE Line");
        }
        if active && !self.active {
            // Counting resumes on a fresh background.
            if let Some(c) = &mut self.counter {
                c.relearn();
            }
        }
        self.active = active;
        if !changed {
            return;
        }
        self.config_rev = config_rev;
        if let Some(s) = &settings {
            self.health
                .set_moved_check_ms(s.moved_check_sec.max(1) * 1000);
        }
        self.health.set_reference(reference);
        self.counter = None;
        self.pending = settings;
    }

    /// The source failed or went silent: counting pauses, and restarts on a new background.
    pub fn lost(&mut self) {
        self.paused = true;
        self.state = State::Lost;
    }

    /// The ROI in frame pixels (the whole frame when there is no setup).
    pub fn roi(&self, f: &Frame) -> RectPx {
        match (&self.counter, &self.pending) {
            (Some(c), _) => c.roi(),
            (None, Some(s)) => s.roi.to_px(f.w, f.h),
            (None, None) => RectPx {
                x: 0,
                y: 0,
                w: f.w,
                h: f.h,
            },
        }
    }

    pub fn process(&mut self, f: &Frame) -> PipelineStep {
        if let Some(s) = self.pending.take() {
            self.counter = Some(Counter::new(s, self.params.counter.clone(), f.w, f.h));
        }
        let mut step = PipelineStep {
            state: State::Ok,
            counts: Vec::new(),
            total: self.total,
            new_reference: None,
        };
        let roi = self.roi(f);
        let issue = self.health.observe(f, roi, f.ts);
        let state = if let Some(issue) = issue {
            self.paused = true;
            match issue {
                Issue::Blocked => State::Blocked,
                Issue::Frozen => State::Frozen,
                Issue::Moved => State::Moved,
            }
        } else if let Some(c) = self.counter.as_mut().filter(|_| self.active) {
            if std::mem::take(&mut self.paused) {
                c.relearn();
            }
            let was_learning = c.is_learning();
            let s = c.process(f);
            if was_learning && !c.is_learning() && self.health.reference().is_none() {
                step.new_reference = Some(self.health.capture_reference(f));
            }
            for count in s.counts {
                if !count.refused {
                    self.total += count.n as u64;
                }
                step.counts.push(count);
            }
            if s.learning {
                State::Learning
            } else if s.lighting || s.held {
                State::Lighting
            } else {
                State::Ok
            }
        } else if self.counter.is_some() {
            // Switched off in OEE Line: no counting; a fresh background when it is switched on again.
            self.paused = true;
            State::Inactive
        } else {
            State::Unconfigured
        };
        self.state = state;
        step.state = state;
        step.total = self.total;
        step
    }
}
