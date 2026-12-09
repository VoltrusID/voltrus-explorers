//! The watch list: points pinned from any session (a Modbus register, an
//! OPC UA node, an MQTT topic, an S7 tag) side by side in one live list.
//!
//! [`WatchList`] is what the workspace saves: which connection and which
//! point, by name and address, because a point's index changes when a
//! session lists its points again (MQTT topics arrive in any order).
//! [`WatchTrack`] is what one row saw since it was pinned: its value and
//! quality, when it last changed, when it was last updated, its minimum and
//! maximum, and the changes over time a report lists. Neither depends on the
//! window, so the command line's demo uses them too.

use std::collections::{HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::ConnectionId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WatchId(pub u64);

/// One pinned point.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchEntry {
    pub id: WatchId,
    pub connection: ConnectionId,
    /// The point's name as its session lists it.
    pub name: String,
    /// Its address as its session lists it (`40001`, `ns=2;s=Line3.Count`,
    /// a topic, `DB1.DBD0`).
    pub address: String,
}

/// How long a row may go without an update before it shows as stale, in
/// seconds: the choices the list offers.
pub const STALE_CHOICES: [u32; 5] = [10, 30, 60, 300, 900];
pub const STALE_DEFAULT: u32 = 30;

/// The pinned points, in the order they were pinned, and when a row goes
/// stale. Saved with the workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchList {
    pub entries: Vec<WatchEntry>,
    /// Seconds without an update before a row shows "stale since".
    pub stale_after_s: u32,
    next_id: u64,
}

impl Default for WatchList {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            stale_after_s: STALE_DEFAULT,
            next_id: 0,
        }
    }
}

impl WatchList {
    /// Nothing pinned and the default threshold: not worth saving.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn entry(&self, id: WatchId) -> Option<&WatchEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// The entry pinning `name` at `address` of `connection`, if any.
    pub fn find(&self, connection: ConnectionId, name: &str, address: &str) -> Option<WatchId> {
        self.entries
            .iter()
            .find(|entry| {
                entry.connection == connection && entry.name == name && entry.address == address
            })
            .map(|entry| entry.id)
    }

    /// Pin a point. Pinning one already in the list returns its entry.
    pub fn add(
        &mut self,
        connection: ConnectionId,
        name: impl Into<String>,
        address: impl Into<String>,
    ) -> WatchId {
        let (name, address) = (name.into(), address.into());
        if let Some(id) = self.find(connection, &name, &address) {
            return id;
        }
        self.next_id += 1;
        let id = WatchId(self.next_id);
        self.entries.push(WatchEntry {
            id,
            connection,
            name,
            address,
        });
        id
    }

    pub fn remove(&mut self, id: WatchId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != id);
        self.entries.len() != before
    }

    /// Forget the rows of connections that are gone.
    pub fn retain_connections(&mut self, connections: &HashSet<ConnectionId>) {
        self.entries
            .retain(|entry| connections.contains(&entry.connection));
    }

    /// The stale threshold in milliseconds, kept to a sane range for a
    /// hand-edited file.
    pub fn stale_after_ms(&self) -> u64 {
        u64::from(self.stale_after_s.clamp(1, 24 * 3600)) * 1000
    }

    /// Fix what a stored or hand-edited file may break: ids repeat or run
    /// ahead of the counter.
    pub fn repair(&mut self) {
        let mut seen = HashSet::new();
        self.entries.retain(|entry| seen.insert(entry.id));
        let highest = self.entries.iter().map(|entry| entry.id.0).max();
        self.next_id = self.next_id.max(highest.unwrap_or(0));
        if self.stale_after_s == 0 {
            self.stale_after_s = STALE_DEFAULT;
        }
    }
}

/// One value a row took, kept for the report.
#[derive(Clone, Debug, PartialEq)]
pub struct WatchSample {
    /// Milliseconds since the Unix epoch, the session's clock.
    pub at_ms: u64,
    pub value: f64,
    pub good: bool,
    /// The message behind it, for message protocols (an MQTT payload).
    pub text: Option<String>,
}

/// Changes a row keeps for the report: a counter stepping every second
/// fills it in about five hours.
pub const SAMPLES_KEPT: usize = 20_000;

/// What one row saw since it was pinned (or since the app started).
#[derive(Clone, Debug, PartialEq)]
pub struct WatchTrack {
    /// When watching began.
    pub since_ms: u64,
    pub value: f64,
    pub good: bool,
    pub text: Option<String>,
    /// When the value or quality last changed.
    pub changed_ms: Option<u64>,
    /// When the device last reported it: every good poll of a polled
    /// protocol, every message of a message protocol.
    pub updated_ms: Option<u64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// Every change, oldest first, at most [`SAMPLES_KEPT`].
    pub samples: VecDeque<WatchSample>,
}

impl WatchTrack {
    pub fn new(since_ms: u64) -> Self {
        Self {
            since_ms,
            value: f64::NAN,
            good: false,
            text: None,
            changed_ms: None,
            updated_ms: None,
            min: None,
            max: None,
            samples: VecDeque::new(),
        }
    }

    /// Whether anything arrived yet.
    pub fn seen(&self) -> bool {
        self.changed_ms.is_some()
    }

    /// Take a reading at `at_ms`. `fresh`: the device reported this point now
    /// (a good poll, or a message for it), which keeps the row from going
    /// stale even when the value stays the same. Returns whether the value
    /// or quality changed.
    pub fn observe(&mut self, at_ms: u64, value: f64, good: bool, fresh: bool) -> bool {
        let same = self.seen() && good == self.good && same_value(value, self.value);
        if fresh && good {
            self.updated_ms = Some(at_ms);
        }
        if same {
            return false;
        }
        self.value = value;
        self.good = good;
        self.changed_ms = Some(at_ms);
        if good && good_number(value) {
            self.min = Some(self.min.map_or(value, |min| min.min(value)));
            self.max = Some(self.max.map_or(value, |max| max.max(value)));
        }
        self.push(WatchSample {
            at_ms,
            value,
            good,
            text: self.text.clone(),
        });
        true
    }

    /// A message for this point arrived at `at_ms` (message protocols): an
    /// update even when it repeats the last value. A text that differs is a
    /// change of its own.
    pub fn message(&mut self, at_ms: u64, text: String) {
        self.updated_ms = Some(at_ms);
        if self.text.as_deref() == Some(text.as_str()) {
            return;
        }
        self.text = Some(text.clone());
        let numeric = good_number(self.value);
        // The value of the same message, logged a moment ago: add its text.
        if let Some(last) = self.samples.back_mut()
            && last.at_ms == at_ms
        {
            last.text = Some(text);
            if !numeric {
                self.changed_ms = Some(at_ms);
            }
            return;
        }
        // Text-only values (a JSON object, a word) change with their text.
        if !numeric {
            self.changed_ms = Some(at_ms);
            self.good = true;
            self.push(WatchSample {
                at_ms,
                value: self.value,
                good: true,
                text: Some(text),
            });
        }
    }

    fn push(&mut self, sample: WatchSample) {
        if self.samples.len() == SAMPLES_KEPT {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    /// When the row went stale, if it is at `now_ms`: no update for
    /// `after_ms`. A row that never got one counts from when watching began.
    pub fn stale_since(&self, now_ms: u64, after_ms: u64) -> Option<u64> {
        let last = self.updated_ms.unwrap_or(self.since_ms);
        (now_ms.saturating_sub(last) >= after_ms).then_some(last)
    }
}

fn good_number(value: f64) -> bool {
    value.is_finite()
}

/// Equal, with every NaN equal to every other (a text value's number).
fn same_value(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinning_twice_keeps_one_row() {
        let mut list = WatchList::default();
        let plc = ConnectionId(1);
        let first = list.add(plc, "Counter", "40001");
        let again = list.add(plc, "Counter", "40001");
        assert_eq!(first, again);
        assert_eq!(list.len(), 1);
        let other = list.add(ConnectionId(2), "Counter", "40001");
        assert_ne!(first, other, "the same address on another device");
        assert!(list.remove(first));
        assert!(!list.remove(first));
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn the_list_round_trips_and_repairs() {
        let mut list = WatchList::default();
        assert!(list.is_default());
        list.add(ConnectionId(1), "Count", "ns=2;s=Line3.Count");
        list.add(ConnectionId(2), "line3/count", "line3/count");
        list.stale_after_s = 60;
        let text = serde_json::to_string(&list).unwrap();
        let mut back: WatchList = serde_json::from_str(&text).unwrap();
        assert_eq!(back, list);
        // A hand-edited file: a repeated id and a counter behind them.
        back.entries.push(back.entries[0].clone());
        back.next_id = 0;
        back.stale_after_s = 0;
        back.repair();
        assert_eq!(back.len(), 2);
        assert_eq!(back.stale_after_s, STALE_DEFAULT);
        let next = back.add(ConnectionId(3), "x", "y");
        assert_eq!(next, WatchId(3));
        // An old file without a watch list reads as the default.
        let empty: WatchList = serde_json::from_str("{}").unwrap();
        assert!(empty.is_default());
    }

    #[test]
    fn rows_of_deleted_connections_go() {
        let mut list = WatchList::default();
        list.add(ConnectionId(1), "a", "1");
        list.add(ConnectionId(2), "b", "2");
        list.retain_connections(&HashSet::from([ConnectionId(2)]));
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].connection, ConnectionId(2));
    }

    #[test]
    fn a_track_keeps_last_change_and_min_max() {
        let mut track = WatchTrack::new(1_000);
        assert!(track.observe(1_000, 5.0, true, true));
        assert!(!track.observe(2_000, 5.0, true, true), "no change");
        assert_eq!(track.changed_ms, Some(1_000));
        assert_eq!(track.updated_ms, Some(2_000), "but an update");
        assert!(track.observe(3_000, 9.0, true, true));
        assert!(track.observe(4_000, 2.0, true, true));
        assert_eq!((track.min, track.max), (Some(2.0), Some(9.0)));
        // A failed read is a change of quality, not a new extreme.
        assert!(track.observe(5_000, f64::NAN, false, true));
        assert_eq!((track.min, track.max), (Some(2.0), Some(9.0)));
        assert_eq!(track.updated_ms, Some(4_000), "a failed read is no update");
        assert_eq!(track.samples.len(), 4);
        assert_eq!(track.samples.back().map(|s| s.good), Some(false));
    }

    #[test]
    fn a_row_goes_stale_after_the_threshold() {
        let mut track = WatchTrack::new(0);
        // Never updated: counted from when watching began.
        assert_eq!(track.stale_since(29_999, 30_000), None);
        assert_eq!(track.stale_since(30_000, 30_000), Some(0));
        track.observe(40_000, 1.0, true, true);
        assert_eq!(track.stale_since(60_000, 30_000), None);
        assert_eq!(track.stale_since(70_000, 30_000), Some(40_000));
        // A message protocol's repeated message keeps it fresh.
        track.observe(70_000, 1.0, true, false);
        assert_eq!(track.stale_since(70_000, 30_000), Some(40_000));
        track.message(71_000, "1".into());
        assert_eq!(track.stale_since(80_000, 30_000), None);
    }

    #[test]
    fn text_values_change_with_their_text() {
        let mut track = WatchTrack::new(0);
        track.observe(1_000, f64::NAN, true, false);
        track.message(1_000, "{\"state\":\"run\"}".into());
        track.message(2_000, "{\"state\":\"run\"}".into());
        assert_eq!(track.updated_ms, Some(2_000));
        assert_eq!(track.changed_ms, Some(1_000));
        track.message(3_000, "{\"state\":\"stop\"}".into());
        assert_eq!(track.changed_ms, Some(3_000));
        assert_eq!(
            track.samples.back().and_then(|s| s.text.as_deref()),
            Some("{\"state\":\"stop\"}")
        );
        assert_eq!((track.min, track.max), (None, None));
    }

    #[test]
    fn the_sample_log_is_bounded() {
        let mut track = WatchTrack::new(0);
        for step in 0..(SAMPLES_KEPT + 10) {
            #[allow(clippy::cast_precision_loss)]
            track.observe(step as u64, step as f64, true, true);
        }
        assert_eq!(track.samples.len(), SAMPLES_KEPT);
        assert_eq!(track.samples.front().map(|s| s.at_ms), Some(10));
    }
}
