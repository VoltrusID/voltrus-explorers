//! Change detection for one machine: turns successive tag readings into OEE Line ingest events. Pure
//! (no I/O), so it is unit tested directly.
//!
//! - An event goes out when the run signal, a counter or the fault changes, and as a heartbeat (all
//!   current values) every `heartbeat` when nothing changed, and right after start.
//! - Counters are sent as running totals (`shots_total`, `reject_total`): OEE Line turns them into
//!   counts and handles counter resets, so a lost message loses no parts.
//! - An active fault sends `state: "down"` with its reason code, and holds back the run signal
//!   (the ingest refuses `run` and `state` in one event); when the fault clears, the run signal follows.
//! - Every event has a `uid` unique per process start and sequence, so a resend is ignored.

use crate::config::Machine;
use serde::Serialize;

/// One reading of a machine's tags; None = the tag is not configured or could not be read.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    pub run: Option<f64>,
    pub shots: Option<f64>,
    pub reject: Option<f64>,
    pub fault: Option<f64>,
}

/// An OEE Line ingest event (docs: voltrus-oee-line docs/api.md, "HTTP ingest").
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct Event {
    pub machine: String,
    /// Unix milliseconds.
    pub ts: u64,
    pub uid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shots_total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reject_total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Cumulative good parts (the camera counter's total).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub good_total: Option<u64>,
    /// Count source, `"camera"` for the camera counter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The OEE Line camera id the count came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<String>,
}

impl Event {
    /// An event with only the machine, time and uid set.
    pub fn new(machine: impl Into<String>, ts: u64, uid: impl Into<String>) -> Self {
        Self {
            machine: machine.into(),
            ts,
            uid: uid.into(),
            run: None,
            shots_total: None,
            reject_total: None,
            state: None,
            reason: None,
            good_total: None,
            source: None,
            camera: None,
        }
    }
}

pub struct Tracker {
    machine: Machine,
    uid_prefix: String,
    seq: u64,
    heartbeat_ms: u64,
    last_run: Option<bool>,
    last_shots: Option<u64>,
    last_reject: Option<u64>,
    /// None = never read; Some(None) = no fault; Some(Some(code)) = fault with reason code ("" = none).
    last_fault: Option<Option<String>>,
    last_sent: Option<u64>,
}

/// A counter value as an integer; negative, NaN or infinite readings are not counters.
fn counter(v: Option<f64>) -> Option<u64> {
    v.filter(|x| x.is_finite() && *x >= 0.0)
        .map(|x| x.round() as u64)
}

impl Tracker {
    /// `boot` makes uids unique across restarts (the process start time is a good value).
    pub fn new(machine: Machine, heartbeat_ms: u64, boot: u64) -> Self {
        let uid_prefix = format!("edge-{}-{boot:x}", machine.code);
        Self {
            machine,
            uid_prefix,
            seq: 0,
            heartbeat_ms,
            last_run: None,
            last_shots: None,
            last_reject: None,
            last_fault: None,
            last_sent: None,
        }
    }

    pub fn code(&self) -> &str {
        &self.machine.code
    }

    /// The event to send for this reading at `now`, if any.
    pub fn update(&mut self, s: Sample, now: u64) -> Option<Event> {
        let run = match (&self.machine.run, s.run) {
            (Some(sig), Some(v)) if !v.is_nan() => Some(sig.is_running(v)),
            _ => None,
        };
        let fault: Option<Option<String>> = match (&self.machine.fault, s.fault) {
            (Some(sig), Some(v)) if !v.is_nan() => Some(sig.reason_for(v)),
            _ => None,
        };
        let shots = counter(s.shots);
        let reject = counter(s.reject);

        let heartbeat = self
            .last_sent
            .is_none_or(|t| now.saturating_sub(t) >= self.heartbeat_ms);
        let run_changed = run.is_some() && run != self.last_run;
        let fault_changed = fault.is_some() && fault != self.last_fault;
        let shots_changed = shots.is_some() && shots != self.last_shots;
        let reject_changed = reject.is_some() && reject != self.last_reject;

        // The fault in force now: from this reading, else the last one known.
        let active_fault = fault.clone().or_else(|| self.last_fault.clone()).flatten();
        let fault_cleared = fault_changed && fault == Some(None);

        let mut e = Event::new(self.machine.code.clone(), now, String::new());
        let mut send = false;
        if let Some(code) = &active_fault {
            if fault_changed || heartbeat {
                e.state = Some("down".into());
                e.reason = (!code.is_empty()).then(|| code.clone());
                send = true;
            }
        } else if run.is_some() && (run_changed || fault_cleared || heartbeat) {
            e.run = run;
            send = true;
        }
        if shots.is_some() && (shots_changed || heartbeat) {
            e.shots_total = shots;
            send = true;
        }
        if reject.is_some() && (reject_changed || heartbeat) {
            e.reject_total = reject;
            send = true;
        }

        if run.is_some() {
            self.last_run = run;
        }
        if fault.is_some() {
            self.last_fault = fault;
        }
        if shots.is_some() {
            self.last_shots = shots;
        }
        if reject.is_some() {
            self.last_reject = reject;
        }
        if !send {
            return None;
        }
        self.seq += 1;
        e.uid = format!("{}-{}", self.uid_prefix, self.seq);
        self.last_sent = Some(now);
        Some(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FaultSignal, RunSignal, Tag};
    use std::collections::BTreeMap;

    fn tag(a: &str) -> Tag {
        Tag {
            address: a.into(),
            data_type: None,
        }
    }

    fn machine() -> Machine {
        Machine {
            code: "P1".into(),
            device: "plc".into(),
            poll_ms: 1000,
            run: Some(RunSignal {
                tag: tag("coil:0"),
                above: None,
                equals: None,
                invert: false,
            }),
            shots_total: Some(tag("hr:10")),
            reject_total: Some(tag("hr:12")),
            fault: Some(FaultSignal {
                tag: tag("hr:20"),
                reasons: BTreeMap::from([("7".into(), "breakdown".into())]),
                other: None,
            }),
        }
    }

    fn s(run: f64, shots: f64, reject: f64, fault: f64) -> Sample {
        Sample {
            run: Some(run),
            shots: Some(shots),
            reject: Some(reject),
            fault: Some(fault),
        }
    }

    #[test]
    fn first_reading_is_a_full_report_then_only_changes() {
        let mut t = Tracker::new(machine(), 60_000, 1);
        let e = t.update(s(1.0, 100.0, 2.0, 0.0), 1_000).unwrap();
        assert_eq!(
            (e.run, e.shots_total, e.reject_total, e.state.clone()),
            (Some(true), Some(100), Some(2), None)
        );
        assert_eq!(e.uid, "edge-P1-1-1");
        assert_eq!(t.update(s(1.0, 100.0, 2.0, 0.0), 2_000), None);
        let e = t.update(s(1.0, 101.0, 2.0, 0.0), 3_000).unwrap();
        assert_eq!(
            (e.run, e.shots_total, e.reject_total),
            (None, Some(101), None)
        );
        let e = t.update(s(0.0, 101.0, 2.0, 0.0), 4_000).unwrap();
        assert_eq!((e.run, e.shots_total), (Some(false), None));
        assert_eq!(e.uid, "edge-P1-1-3");
    }

    #[test]
    fn heartbeat_resends_everything() {
        let mut t = Tracker::new(machine(), 10_000, 1);
        t.update(s(1.0, 5.0, 0.0, 0.0), 0).unwrap();
        assert_eq!(t.update(s(1.0, 5.0, 0.0, 0.0), 9_999), None);
        let e = t.update(s(1.0, 5.0, 0.0, 0.0), 10_000).unwrap();
        assert_eq!(
            (e.run, e.shots_total, e.reject_total),
            (Some(true), Some(5), Some(0))
        );
    }

    #[test]
    fn a_fault_sends_down_with_its_reason_and_the_run_signal_follows_when_it_clears() {
        let mut t = Tracker::new(machine(), 60_000, 1);
        t.update(s(1.0, 5.0, 0.0, 0.0), 0).unwrap();
        let e = t.update(s(1.0, 5.0, 0.0, 7.0), 1_000).unwrap();
        assert_eq!(
            (e.state.as_deref(), e.reason.as_deref(), e.run),
            (Some("down"), Some("breakdown"), None)
        );
        // The run bit dropping while the fault holds sends nothing more.
        assert_eq!(t.update(s(0.0, 5.0, 0.0, 7.0), 2_000), None);
        // An unmapped fault value: down without a reason.
        let e = t.update(s(0.0, 5.0, 0.0, 9.0), 3_000).unwrap();
        assert_eq!((e.state.as_deref(), e.reason), (Some("down"), None));
        // Cleared: the run signal goes out even though it did not change since the last reading.
        let e = t.update(s(0.0, 5.0, 0.0, 0.0), 4_000).unwrap();
        assert_eq!((e.run, e.state), (Some(false), None));
    }

    #[test]
    fn unreadable_or_invalid_values_are_left_out() {
        let mut t = Tracker::new(machine(), 60_000, 1);
        // Nothing readable: no event (an empty one would be refused by the ingest).
        let nothing = Sample {
            run: Some(f64::NAN),
            shots: Some(-3.0),
            reject: None,
            fault: None,
        };
        assert_eq!(t.update(nothing, 0), None);
        // Partly readable: only what was read goes out.
        let e = t
            .update(
                Sample {
                    run: Some(1.0),
                    ..nothing
                },
                1_000,
            )
            .unwrap();
        assert_eq!(
            (e.run, e.shots_total, e.reject_total),
            (Some(true), None, None)
        );
    }

    #[test]
    fn counters_round_and_follow_resets() {
        let mut t = Tracker::new(machine(), 60_000, 1);
        t.update(s(1.0, 999.6, 0.0, 0.0), 0).unwrap();
        let e = t.update(s(1.0, 3.0, 0.0, 0.0), 1_000).unwrap();
        // A reset is passed on as is; OEE Line treats a smaller total as a counter reset.
        assert_eq!(e.shots_total, Some(3));
    }
}
