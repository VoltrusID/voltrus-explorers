//! What a live check of a Voltrus Commissioning point has to show, and when a
//! value shows it. Pure: the app feeds it the values it reads, signs what it
//! captures (`vt_store::commissioning`) and posts it.
//!
//! The rules are the server's (`src/shared/verify.ts` in Voltrus
//! Commissioning, documented in its `docs/live-verify-api.md`), so the app
//! only sends readings that can count. The server decides: a check is done
//! when the server says the point is verified.

use crate::commissioning::CommissioningLink;

/// How long a value has to stay at a step before it is taken.
pub const HOLD_MS: u64 = 2_000;
/// The points of the range an analog signal is proven at, in percent.
pub const RANGE_STEPS: [u8; 3] = [0, 50, 100];

/// One thing the check still has to see.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// "On", "50 %", "20 °C".
    pub label: String,
    /// What to do for it, in the imperative.
    pub hint: String,
    want: Want,
    pub taken: Option<Taken>,
}

/// The value captured for a step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Taken {
    pub value: f64,
    /// Where the signed reading is.
    pub sent: Sent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// Signed and kept on this computer until the server answers.
    Waiting,
    /// The server has it.
    Received,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Want {
    State(bool),
    Near { value: f64, tolerance: f64 },
    Anything,
}

impl Want {
    fn is_met(self, value: f64) -> bool {
        match self {
            Self::State(on) => state(value) == Some(on),
            Self::Near {
                value: want,
                tolerance,
            } => (value - want).abs() <= tolerance + 1e-9,
            Self::Anything => value.is_finite(),
        }
    }
}

/// A digital value: exactly 1 or 0, as the server reads it.
#[allow(clippy::float_cmp)]
fn state(value: f64) -> Option<bool> {
    if value == 1.0 {
        Some(true)
    } else if value == 0.0 {
        Some(false)
    } else {
        None
    }
}

fn number(value: f64) -> String {
    let rounded = (value * 1e4).round() / 1e4;
    // No "-0".
    format!("{}", if rounded == 0.0 { 0.0 } else { rounded })
}

/// The steps for a point, or why a live reading can't prove it.
fn steps(link: &CommissioningLink) -> Result<Vec<Step>, String> {
    let step = |label: String, hint: String, want| Step {
        label,
        hint,
        want,
        taken: None,
    };
    let expected = link.expected.trim();
    match link.io_type.as_str() {
        "DI" | "DO" => {
            let on = || {
                step(
                    "On".into(),
                    "Switch the signal on".into(),
                    Want::State(true),
                )
            };
            let off = || {
                step(
                    "Off".into(),
                    "Switch the signal off".into(),
                    Want::State(false),
                )
            };
            Ok(match expected.to_ascii_lowercase().as_str() {
                "1" | "true" | "on" | "high" | "closed" => vec![on()],
                "0" | "false" | "off" | "low" | "open" => vec![off()],
                _ => vec![on(), off()],
            })
        }
        "AI" | "AO" => {
            let span = match (link.lo, link.hi) {
                (Some(lo), Some(hi)) if hi > lo => Some((lo, hi - lo)),
                _ => None,
            };
            let tolerance = link
                .tolerance
                .unwrap_or_else(|| span.map_or(0.01, |(_, span)| span * 0.01));
            let shown = |value: f64| {
                if link.eu.is_empty() {
                    number(value)
                } else {
                    format!("{} {}", number(value), link.eu)
                }
            };
            if let Ok(want) = expected.parse::<f64>() {
                return Ok(vec![step(
                    shown(want),
                    format!("Bring the signal to {}", shown(want)),
                    Want::Near {
                        value: want,
                        tolerance,
                    },
                )]);
            }
            let Some((lo, span)) = span else {
                return Err(
                    "The I/O list has no range for this point, so a live reading can't prove it. \
                     Add the range in Commissioning and open the point again."
                        .into(),
                );
            };
            // One value can't be two steps, however wide the tolerance.
            let tolerance = tolerance.min(span * 0.1);
            Ok(RANGE_STEPS
                .iter()
                .map(|percent| {
                    let value = lo + span * f64::from(*percent) / 100.0;
                    step(
                        format!("{percent} %"),
                        format!("Bring the signal to {percent} % ({})", shown(value)),
                        Want::Near { value, tolerance },
                    )
                })
                .collect())
        }
        _ => Ok(vec![step(
            "Answers".into(),
            "Waiting for a good value".into(),
            Want::Anything,
        )]),
    }
}

/// Where a check is.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// Not started.
    Ready,
    /// Taking the steps as the signal reaches them.
    Running,
    /// The server verified the point.
    Verified,
    /// The server took the readings but did not verify, or refused them.
    Stopped(String),
}

/// A live check of one point.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveCheck {
    pub link: CommissioningLink,
    pub steps: Vec<Step>,
    pub phase: Phase,
    /// The step the value is at now, and since when.
    holding: Option<(usize, u64)>,
}

/// A value to sign.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capture {
    pub step: usize,
    pub value: f64,
}

impl LiveCheck {
    /// `Err` says why this point can't be checked live.
    pub fn new(link: CommissioningLink) -> Result<Self, String> {
        Ok(Self {
            steps: steps(&link)?,
            link,
            phase: Phase::Ready,
            holding: None,
        })
    }

    /// Start, or start over.
    pub fn start(&mut self) {
        for step in &mut self.steps {
            step.taken = None;
        }
        self.holding = None;
        self.phase = Phase::Running;
    }

    /// Whether the readings are signed as on/off instead of a number.
    pub fn is_digital(&self) -> bool {
        matches!(self.link.io_type.as_str(), "DI" | "DO")
    }

    /// The value now (`None`: bad quality or no connection). A capture once
    /// the value has stayed at a step not yet taken for [`HOLD_MS`].
    pub fn observe(&mut self, now_ms: u64, value: Option<f64>) -> Option<Capture> {
        if self.phase != Phase::Running {
            return None;
        }
        let value = value.filter(|value| value.is_finite());
        let at = value.and_then(|value| {
            self.steps
                .iter()
                .position(|step| step.taken.is_none() && step.want.is_met(value))
        });
        let Some((step, value)) = at.zip(value) else {
            self.holding = None;
            return None;
        };
        match self.holding {
            Some((held, since)) if held == step => {
                if now_ms.saturating_sub(since) < HOLD_MS {
                    return None;
                }
                self.holding = None;
                self.steps[step].taken = Some(Taken {
                    value,
                    sent: Sent::Waiting,
                });
                Some(Capture { step, value })
            }
            _ => {
                self.holding = Some((step, now_ms));
                None
            }
        }
    }

    /// The step the value is being held at.
    pub fn holding(&self) -> Option<usize> {
        self.holding.map(|(step, _)| step)
    }

    /// The next step to take, for the hint.
    pub fn next(&self) -> Option<&Step> {
        self.holding()
            .and_then(|step| self.steps.get(step))
            .or_else(|| self.steps.iter().find(|step| step.taken.is_none()))
    }

    /// The server has the reading of `step`.
    pub fn received(&mut self, step: usize, verified: bool, reason: Option<&str>) {
        if let Some(taken) = self.steps.get_mut(step).and_then(|s| s.taken.as_mut()) {
            taken.sent = Sent::Received;
        }
        if verified {
            self.phase = Phase::Verified;
        } else if self.phase == Phase::Running && self.all_received() {
            self.phase = Phase::Stopped(match reason {
                Some(reason) => format!("Commissioning did not verify the point: {reason}."),
                None => "Commissioning did not verify the point.".into(),
            });
        }
    }

    /// The server refused a reading for good.
    pub fn refused(&mut self, reason: String) {
        if self.phase != Phase::Verified {
            self.phase = Phase::Stopped(reason);
        }
    }

    /// Every step taken, some still waiting for the server.
    pub fn is_waiting_for_server(&self) -> bool {
        self.phase == Phase::Running && self.steps.iter().all(|step| step.taken.is_some())
    }

    fn all_received(&self) -> bool {
        self.steps
            .iter()
            .all(|step| step.taken.is_some_and(|taken| taken.sent == Sent::Received))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commissioning::parse;

    fn check(fields: &str) -> Result<LiveCheck, String> {
        LiveCheck::new(
            parse(&format!(
                "voltrus-tools://open?v=1&project=p&point=x&tag=T-1&{fields}"
            ))
            .expect("the link is valid"),
        )
    }

    /// Feed `value` for `ms`, every 500 ms, from `*now`.
    fn hold(check: &mut LiveCheck, now: &mut u64, value: f64, ms: u64) -> Vec<Capture> {
        let end = *now + ms;
        let mut taken = Vec::new();
        while *now < end {
            taken.extend(check.observe(*now, Some(value)));
            *now += 500;
        }
        taken
    }

    #[test]
    fn an_analog_point_needs_three_steps_held_two_seconds() {
        let mut check = check("type=AI&lo=0&hi=50&eu=%C2%B0C").unwrap();
        assert_eq!(check.steps.len(), 3);
        let mut now = 1_000;
        assert!(
            check.observe(now, Some(0.0)).is_none() && check.holding().is_none(),
            "nothing is taken before the start"
        );
        check.start();
        assert_eq!(check.next().unwrap().hint, "Bring the signal to 0 % (0 °C)");
        assert!(hold(&mut check, &mut now, 12.0, 5_000).is_empty());
        assert_eq!(check.holding(), None);
        // Passing through is not enough.
        assert!(hold(&mut check, &mut now, 25.0, 1_500).is_empty());
        assert!(hold(&mut check, &mut now, 30.0, 500).is_empty());
        assert!(hold(&mut check, &mut now, 25.0, 1_500).is_empty());
        assert_eq!(check.holding(), Some(1));
        assert_eq!(
            hold(&mut check, &mut now, 25.3, 1_500),
            [Capture {
                step: 1,
                value: 25.3
            }]
        );
        assert!(
            hold(&mut check, &mut now, 25.3, 5_000).is_empty(),
            "a stuck signal is taken once"
        );
        assert_eq!(hold(&mut check, &mut now, 0.1, 3_000).len(), 1);
        assert_eq!(hold(&mut check, &mut now, 50.4, 3_000).len(), 1);
        assert!(check.is_waiting_for_server());
        check.received(1, false, None);
        check.received(0, false, None);
        assert_eq!(check.phase, Phase::Running);
        check.received(2, true, None);
        assert_eq!(check.phase, Phase::Verified);
    }

    #[test]
    fn a_bad_value_starts_the_hold_over() {
        let mut check = check("type=DI").unwrap();
        check.start();
        assert!(check.observe(0, Some(1.0)).is_none());
        assert!(check.observe(1_500, None).is_none());
        assert!(check.observe(2_500, Some(1.0)).is_none());
        assert!(check.observe(4_500, Some(1.0)).is_some());
    }

    #[test]
    fn a_digital_point_needs_both_states_or_the_expected_one() {
        let labels = |fields: &str| {
            check(fields)
                .unwrap()
                .steps
                .iter()
                .map(|step| step.label.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(labels("type=DI"), ["On", "Off"]);
        assert_eq!(labels("type=DO&expected=1"), ["On"]);
        assert_eq!(labels("type=DI&expected=off"), ["Off"]);
        let mut now = 0;
        let mut check = check("type=DI").unwrap();
        check.start();
        assert!(
            hold(&mut check, &mut now, 7.0, 5_000).is_empty(),
            "7 is no state"
        );
        assert_eq!(hold(&mut check, &mut now, 0.0, 3_000).len(), 1);
        assert_eq!(hold(&mut check, &mut now, 1.0, 3_000).len(), 1);
    }

    #[test]
    fn expected_values_ranges_and_links() {
        let one = check("type=AI&lo=0&hi=200&expected=50&tol=5&eu=bar").unwrap();
        assert_eq!(one.steps[0].label, "50 bar");
        assert!(one.steps[0].want.is_met(54.9) && !one.steps[0].want.is_met(55.1));
        // 1 % of the span unless the list says otherwise.
        let one = check("type=AO&lo=0&hi=200&expected=50").unwrap();
        assert!(one.steps[0].want.is_met(52.0) && !one.steps[0].want.is_met(52.1));
        // However wide the tolerance, one value is one step.
        let wide = check("type=AI&lo=0&hi=100&tol=100").unwrap();
        assert_eq!(
            wide.steps
                .iter()
                .filter(|step| step.want.is_met(42.0))
                .count(),
            1
        );
        assert!(check("type=AI").unwrap_err().contains("no range"));
        assert!(check("type=AI&lo=5&hi=5").is_err());
        assert_eq!(check("type=COMM").unwrap().steps.len(), 1);
    }

    #[test]
    fn the_servers_no_is_shown() {
        let mut check = check("type=COMM").unwrap();
        check.start();
        check.observe(0, Some(3.0));
        assert!(check.observe(HOLD_MS, Some(3.0)).is_some());
        check.received(0, false, Some("taken before the point was changed"));
        assert_eq!(
            check.phase,
            Phase::Stopped(
                "Commissioning did not verify the point: taken before the point was changed."
                    .into()
            )
        );
        check.start();
        assert_eq!(check.phase, Phase::Running);
        assert!(check.steps.iter().all(|step| step.taken.is_none()));
    }
}
