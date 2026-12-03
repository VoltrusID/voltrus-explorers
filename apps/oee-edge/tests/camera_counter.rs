//! The camera counter on synthetic scenes (no camera, no GStreamer): exact counts for line crossings,
//! wrong-way and aborted crossings, merged parts, refused counts, lighting changes, a moved, frozen or
//! blocked camera, and presence mode. Frames: 160×120 at 10 fps, ROI 128×96 processed at 96×72, parts
//! are dark 16×16 squares crossing at 4 px per frame; the counting line is the ROI's vertical middle
//! (frame x = 80).
#![cfg(feature = "camera")]

use oee_edge::camera::counter::{Counter, CounterParams, Step};
use oee_edge::camera::frame::Frame;
use oee_edge::camera::health::HealthParams;
use oee_edge::camera::pipeline::{Params, Pipeline, PipelineStep, State};
use oee_edge::camera::scene::{Mover, Scene, parade};
use oee_edge::camera::settings::{Foreground, Mode, RectF, Settings};

const W: usize = 160;
const H: usize = 120;
const MS: u64 = 100;

fn line_settings() -> Settings {
    Settings {
        process_width: 96,
        ..Settings::new(
            RectF {
                x: 0.1,
                y: 0.1,
                w: 0.8,
                h: 0.8,
            },
            Mode::Line,
        )
    }
}

/// `n` parts, one every 60 frames from frame 15 (after learning).
fn parts(n: u64) -> Vec<Mover> {
    parade(n, 15, 60, W as f64, 52.0, 16.0, 4.0)
}

fn last_frame(movers: &[Mover]) -> u64 {
    movers.iter().map(|m| m.end).max().unwrap_or(0) + 10
}

/// Runs a counter over `frames` frames; `tweak` may change the scene before each frame.
fn count(
    s: Settings,
    movers: &[Mover],
    frames: u64,
    mut tweak: impl FnMut(u64, &mut Scene),
) -> Vec<Step> {
    let mut scene = Scene::new(W, H, 42);
    let mut c = Counter::new(s, CounterParams::default(), W, H);
    (0..frames)
        .map(|k| {
            tweak(k, &mut scene);
            let f = scene.frame(movers, k, k * MS);
            c.process(&f)
        })
        .collect()
}

fn total(steps: &[Step]) -> u64 {
    steps
        .iter()
        .flat_map(|s| &s.counts)
        .filter(|c| !c.refused)
        .map(|c| c.n as u64)
        .sum()
}

#[test]
fn n_parts_crossing_count_exactly_n() {
    let m = parts(5);
    let steps = count(line_settings(), &m, last_frame(&m), |_, _| {});
    assert_eq!(total(&steps), 5);
    assert!(
        steps
            .iter()
            .flat_map(|s| &s.counts)
            .all(|c| c.n == 1 && !c.low_confidence)
    );
    assert!(steps.iter().all(|s| !s.lighting));
}

#[test]
fn edge_foreground_counts_exactly_too() {
    let m = parts(3);
    let s = Settings {
        foreground: Foreground::Edges,
        ..line_settings()
    };
    assert_eq!(total(&count(s, &m, last_frame(&m), |_, _| {})), 3);
}

#[test]
fn parts_going_the_wrong_way_do_not_count_and_direction_minus_one_counts_them() {
    let m: Vec<Mover> = parts(3)
        .into_iter()
        .map(|p| Mover {
            x: W as f64,
            vx: -4.0,
            ..p
        })
        .collect();
    assert_eq!(
        total(&count(line_settings(), &m, last_frame(&m), |_, _| {})),
        0
    );
    let back = Settings {
        direction: -1,
        ..line_settings()
    };
    assert_eq!(total(&count(back, &m, last_frame(&m), |_, _| {})), 3);
}

#[test]
fn a_part_that_enters_the_band_and_turns_back_does_not_count() {
    // In from the left until its centre is 4 px past the line (inside the band), then back out.
    let p = Mover {
        start: 15,
        end: 37,
        x: -16.0,
        y: 52.0,
        vx: 4.0,
        vy: 0.0,
        w: 16.0,
        h: 16.0,
        value: 30,
    };
    let back = Mover {
        start: 37,
        end: 37 + 25,
        x: 76.0,
        vx: -4.0,
        ..p
    };
    assert_eq!(total(&count(line_settings(), &[p, back], 80, |_, _| {})), 0);
}

#[test]
fn a_track_lost_on_the_line_does_not_count() {
    // Gone when its centre is on the line; then one normal part, which counts.
    let lost = Mover {
        start: 15,
        end: 37,
        x: -16.0,
        y: 52.0,
        vx: 4.0,
        vy: 0.0,
        w: 16.0,
        h: 16.0,
        value: 30,
    };
    let later = parade(1, 60, 0, W as f64, 52.0, 16.0, 4.0);
    let mut all = vec![lost];
    all.extend(later.iter().copied());
    let steps = count(line_settings(), &all, last_frame(&all), |_, _| {});
    assert_eq!(total(&steps[..60]), 0);
    assert_eq!(total(&steps), 1);
}

#[test]
fn two_touching_parts_count_two_with_low_confidence() {
    let s = Settings {
        part_area: Some(144.0 / (96.0 * 72.0)),
        ..line_settings()
    };
    let single = parts(1);
    let pair = parade(1, 80, 0, W as f64, 52.0, 16.0, 4.0);
    let mut m = single.clone();
    m.push(pair[0]);
    m.push(Mover {
        x: pair[0].x - 16.0,
        ..pair[0]
    });
    let steps = count(s, &m, last_frame(&m), |_, _| {});
    let counts: Vec<_> = steps.iter().flat_map(|s| &s.counts).collect();
    assert_eq!(counts.len(), 2);
    assert_eq!((counts[0].n, counts[0].low_confidence), (1, false));
    assert_eq!((counts[1].n, counts[1].low_confidence), (2, true));
    assert_eq!(total(&steps), 3);
}

#[test]
fn a_count_too_soon_after_the_previous_is_refused() {
    let s = Settings {
        min_gap_ms: 1000,
        ..line_settings()
    };
    // Two parts 6 frames (600 ms, 24 px) apart, then one well after.
    let mut m = parade(2, 15, 6, W as f64, 52.0, 16.0, 4.0);
    m.extend(parade(1, 100, 0, W as f64, 52.0, 16.0, 4.0));
    let steps = count(s, &m, last_frame(&m), |_, _| {});
    let counts: Vec<_> = steps.iter().flat_map(|s| &s.counts).collect();
    assert_eq!(counts.len(), 3);
    assert_eq!(
        counts.iter().map(|c| c.refused).collect::<Vec<_>>(),
        vec![false, true, false]
    );
    assert_eq!(total(&steps), 2);
}

#[test]
fn a_lighting_step_up_and_back_neither_adds_nor_loses_counts() {
    let m = parts(4);
    // Brighter while part 1 is on its way in, darker again while part 3 is.
    let steps = count(line_settings(), &m, last_frame(&m), |k, sc| {
        if k == 15 + 60 + 12 {
            sc.gain = 1.6;
        }
        if k == 15 + 180 + 12 {
            sc.gain = 1.0;
        }
    });
    assert_eq!(steps.iter().filter(|s| s.lighting).count(), 2);
    assert!(steps.iter().all(|s| !s.relearned));
    assert_eq!(total(&steps), 4);
}

#[test]
fn a_slow_brightness_ramp_is_no_lighting_event() {
    let m = parts(4);
    let steps = count(line_settings(), &m, last_frame(&m), |k, sc| {
        sc.gain = 1.0 + 0.5 * (k as f32 / 250.0).min(1.0);
    });
    assert!(steps.iter().all(|s| !s.lighting));
    assert_eq!(total(&steps), 4);
}

#[test]
fn a_local_light_change_relearns_the_background() {
    // A lamp on the left goes on while the right side gets darker: a lighting event that one gain
    // cannot undo.
    let m = parade(1, 120, 0, W as f64, 52.0, 16.0, 4.0);
    let mut scene = Scene::new(W, H, 42);
    let mut c = Counter::new(line_settings(), CounterParams::default(), W, H);
    let mut steps = Vec::new();
    for k in 0..last_frame(&m) {
        let mut f = scene.frame(&m, k, k * MS);
        if k >= 40 {
            for y in 0..H {
                for x in 0..W {
                    let p = &mut f.px[y * W + x];
                    let k = if x < 100 { 1.8 } else { 0.6 };
                    *p = (*p as f32 * k).min(255.0) as u8;
                }
            }
        }
        steps.push(c.process(&f));
    }
    assert!(steps[40].lighting);
    assert_eq!(steps.iter().filter(|s| s.relearned).count(), 1);
    assert_eq!(total(&steps), 1);
}

fn pipeline(settings: Settings, health: HealthParams) -> Pipeline {
    let mut p = Pipeline::new(
        Params {
            counter: CounterParams::default(),
            health,
        },
        0,
    );
    p.configure(Some(settings), true, 1, None);
    p
}

fn states(steps: &[PipelineStep]) -> Vec<State> {
    let mut v: Vec<State> = steps.iter().map(|s| s.state).collect();
    v.dedup();
    v
}

#[test]
fn a_moved_camera_stops_counting_until_it_is_back() {
    let s = Settings {
        moved_check_sec: 1,
        ..line_settings()
    };
    let mut p = pipeline(s, HealthParams::default());
    let mut scene = Scene::new(W, H, 42);
    let mut m = parts(2); // frames 15..~150
    m.extend(parade(2, 200, 60, W as f64, 52.0, 16.0, 4.0)); // after the shift
    m.extend(parade(1, 400, 0, W as f64, 52.0, 16.0, 4.0)); // after it is back
    let mut steps = Vec::new();
    for k in 0..last_frame(&m) {
        scene.shift = if (160..360).contains(&k) {
            (8, 0)
        } else {
            (0, 0)
        };
        steps.push(p.process(&scene.frame(&m, k, k * MS)));
    }
    assert_eq!(steps[159].total, 2);
    assert_eq!(steps[199].state, State::Moved, "detected within 4 s");
    assert!(
        steps[200..360]
            .iter()
            .all(|s| s.state == State::Moved && s.counts.is_empty())
    );
    assert_eq!(steps[359].total, 2);
    assert_eq!(steps.last().unwrap().state, State::Ok);
    assert_eq!(steps.last().unwrap().total, 3);
    assert_eq!(
        states(&steps),
        vec![
            State::Learning,
            State::Ok,
            State::Moved,
            State::Learning,
            State::Ok
        ]
    );
}

#[test]
fn a_frozen_stream_and_a_black_picture_stop_counting() {
    let hp = HealthParams {
        frozen_ms: 2000,
        blocked_ms: 1000,
        ..HealthParams::default()
    };
    let mut p = pipeline(line_settings(), hp);
    let mut scene = Scene::new(W, H, 42);
    let m = parts(1);
    let mut steps = Vec::new();
    for k in 0..20 {
        steps.push(p.process(&scene.frame(&m, k, k * MS)));
    }
    // The stream freezes with a part in view, short of the line.
    let still = scene.frame(&m, 20, 0);
    for k in 20..60 {
        steps.push(p.process(&Frame {
            ts: k * MS,
            ..still.clone()
        }));
    }
    assert_eq!(steps.last().unwrap().state, State::Frozen);
    // Black frames.
    let black = Frame::new(W, H, vec![0; W * H], 0);
    for k in 60..90 {
        steps.push(p.process(&Frame {
            ts: k * MS,
            ..black.clone()
        }));
    }
    assert_eq!(steps.last().unwrap().state, State::Blocked);
    assert!(steps.iter().all(|s| s.counts.is_empty()));
    assert_eq!(
        states(&steps),
        vec![
            State::Learning,
            State::Ok,
            State::Frozen,
            State::Learning,
            State::Blocked
        ]
    );
}

#[test]
fn presence_counts_each_part_taken_out_of_the_fixture_and_ignores_a_passing_hand() {
    let s = Settings {
        process_width: 48,
        ..Settings::new(
            RectF {
                x: 0.35,
                y: 0.35,
                w: 0.3,
                h: 0.3,
            },
            Mode::Presence,
        )
    };
    let n = 4u64;
    let mut m: Vec<Mover> = (0..n)
        .map(|i| Mover {
            start: 20 + i * 40,
            end: 20 + i * 40 + 20,
            x: 68.0,
            y: 48.0,
            vx: 0.0,
            vy: 0.0,
            w: 24.0,
            h: 24.0,
            value: 30,
        })
        .collect();
    // A hand sweeping down through the empty fixture in 5 frames (shorter than the 800 ms dwell).
    for start in [45, 125] {
        m.push(Mover {
            start,
            end: start + 5,
            x: 62.0,
            y: 30.0,
            vx: 0.0,
            vy: 12.0,
            w: 14.0,
            h: 30.0,
            value: 200,
        });
    }
    let steps = count(s, &m, 20 + n * 40 + 20, |_, _| {});
    assert!(
        steps[45..50].iter().any(|s| s.fill > 0.15),
        "the hand was seen"
    );
    assert_eq!(total(&steps), n);
}
