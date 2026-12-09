//! The watch list's live side: what each pinned point did since it was
//! pinned, fed by the sessions' events. What is pinned is saved with the
//! workspace (`vt_app_core::watch`); this is rebuilt from the sessions.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{Context, Task};
use vt_app_core::ConnectionId;
use vt_app_core::watch::{WatchEntry, WatchId, WatchTrack};
use vt_protocol::{EventKind, PointText, Protocol, Quality, Reading};

use super::AppModel;
use super::live::Live;

#[derive(Default)]
pub struct WatchModel {
    pub tracks: HashMap<WatchId, WatchTrack>,
    /// Each row's point index in its session, found by name and address.
    index: HashMap<WatchId, u32>,
    /// Rows shown stale at the last tick: a change redraws the list.
    stale: HashSet<WatchId>,
    ticker: Option<Task<()>>,
    /// When the app started watching: rows nothing arrived for since count
    /// from here.
    pub started_ms: u64,
    /// "Try demo"'s rows pinned before their session listed its points:
    /// each row says "Connecting…" under its pick's name from the start,
    /// and takes the point's own name and address once the session lists it.
    pub pending: Vec<Pending>,
}

/// A row pinned from a pick (`vt_app_core::demo::picks`) whose point its
/// session hasn't listed yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub connection: ConnectionId,
    pub pick: String,
    pub row: WatchId,
}

impl WatchModel {
    pub fn new() -> Self {
        Self {
            started_ms: now(),
            ..Self::default()
        }
    }
}

/// What a session event means for the watch list, taken before the live
/// state consumes the event.
pub(super) enum Observed {
    Values {
        at_ms: u64,
        readings: Vec<Reading>,
    },
    Payloads(Vec<PointText>),
    /// The session listed its points again or added some: find the rows'
    /// indexes again.
    Points,
}

impl Observed {
    pub(super) fn of(kind: &EventKind) -> Option<Self> {
        Some(match kind {
            EventKind::Values(frame) => Self::Values {
                at_ms: frame.at_ms,
                readings: frame.readings.clone(),
            },
            EventKind::Payloads(texts) => Self::Payloads(texts.clone()),
            EventKind::Points(_) | EventKind::PointsAdded(_) => Self::Points,
            _ => return None,
        })
    }
}

/// Protocols whose sessions report a point only when a message for it
/// arrives (and then repeat every other point's last value): a repeated
/// value there is no update; a message is.
pub fn message_protocol(protocol: Protocol) -> bool {
    matches!(
        protocol,
        Protocol::Mqtt | Protocol::Nats | Protocol::Can | Protocol::Ble | Protocol::Cfx
    )
}

/// The index of `entry`'s point in `live`: by name and address, else by the
/// name alone when exactly one point has it.
pub fn resolve(live: &Live, entry: &WatchEntry) -> Option<u32> {
    if let Some(point) = live
        .points
        .iter()
        .find(|point| point.name == entry.name && point.address == entry.address)
    {
        return Some(point.id);
    }
    let mut named = live.points.iter().filter(|point| point.name == entry.name);
    match (named.next(), named.next()) {
        (Some(point), None) => Some(point.id),
        _ => None,
    }
}

impl AppModel {
    /// Whether any row watches a point of `connection`, or will.
    pub(super) fn watches(&self, connection: ConnectionId) -> bool {
        self.workspace
            .watch
            .entries
            .iter()
            .any(|entry| entry.connection == connection)
            || self
                .watch
                .pending
                .iter()
                .any(|pending| pending.connection == connection)
    }

    /// Pin `picks` of `connection` ("Try demo") as rows now, in their order,
    /// under the picks' names: they say "Connecting…" until the session
    /// lists the points and reads them.
    pub(super) fn pin_picks(&mut self, connection: ConnectionId, picks: Vec<String>) {
        let since = now();
        for pick in picks {
            let row = self
                .workspace
                .watch
                .add(connection, vt_app_core::demo::pick_name(&pick), "");
            // Rows count towards stale from now, not from when the app started.
            self.watch
                .tracks
                .entry(row)
                .or_insert_with(|| WatchTrack::new(since));
            self.watch.pending.push(Pending {
                connection,
                pick,
                row,
            });
        }
    }

    /// Give the rows pinned from picks their point's name and address once
    /// `connection`'s session lists them.
    fn pin_pending(&mut self, connection: ConnectionId) -> bool {
        let Some(live) = self.live.get(&connection) else {
            return false;
        };
        let mut found = Vec::new();
        self.watch.pending.retain(|pending| {
            if pending.connection != connection {
                return true;
            }
            match live
                .points
                .iter()
                .find(|point| vt_app_core::demo::picks(&pending.pick, &point.name))
            {
                Some(point) => {
                    found.push((
                        pending.row,
                        point.name.clone(),
                        point.address.clone(),
                        point.id,
                    ));
                    false
                }
                None => true,
            }
        });
        for (row, name, address, point) in &found {
            if let Some(entry) = self
                .workspace
                .watch
                .entries
                .iter_mut()
                .find(|entry| entry.id == *row)
            {
                entry.name.clone_from(name);
                entry.address.clone_from(address);
                self.watch.index.insert(*row, *point);
            }
        }
        !found.is_empty()
    }

    /// Whether row `id` waits for its session to list its point (a "Try
    /// demo" pick).
    pub fn watch_pending(&self, id: WatchId) -> bool {
        self.watch.pending.iter().any(|pending| pending.row == id)
    }

    /// Feed an event of `connection`'s session to its rows.
    pub(super) fn watch_observe(
        &mut self,
        connection: ConnectionId,
        observed: Observed,
        cx: &mut Context<Self>,
    ) {
        if matches!(observed, Observed::Points) && self.pin_pending(connection) {
            self.start_watch_ticker(cx);
            self.save(cx);
        }
        let message = self
            .workspace
            .connection(connection)
            .is_some_and(|saved| message_protocol(saved.spec.protocol()));
        let Some(live) = self.live.get(&connection) else {
            return;
        };
        let entries: Vec<WatchEntry> = self
            .workspace
            .watch
            .entries
            .iter()
            .filter(|entry| entry.connection == connection)
            .cloned()
            .collect();
        if matches!(observed, Observed::Points) {
            for entry in &entries {
                match resolve(live, entry) {
                    Some(point) => self.watch.index.insert(entry.id, point),
                    None => self.watch.index.remove(&entry.id),
                };
            }
            return;
        }
        let since = now();
        for entry in entries {
            let point = match self.watch.index.get(&entry.id) {
                Some(point) => *point,
                None => match resolve(live, &entry) {
                    Some(point) => {
                        self.watch.index.insert(entry.id, point);
                        point
                    }
                    None => continue,
                },
            };
            let Ok(slot) = usize::try_from(point) else {
                continue;
            };
            let track = self
                .watch
                .tracks
                .entry(entry.id)
                .or_insert_with(|| WatchTrack::new(since));
            match &observed {
                Observed::Values { at_ms, readings } => {
                    if let Some(reading) = readings.get(slot) {
                        let good = reading.quality == Quality::Good;
                        // A polled point is updated by every good read; a
                        // message point by a new value (its message comes
                        // as a payload).
                        let changed = !track.seen()
                            || good != track.good
                            || reading.value.to_bits() != track.value.to_bits();
                        track.observe(*at_ms, reading.value, good, !message || changed);
                    }
                }
                Observed::Payloads(texts) => {
                    if let Some(text) = texts.iter().find(|text| text.point == point) {
                        let at = if live.last_frame_ms > 0 {
                            live.last_frame_ms
                        } else {
                            since
                        };
                        track.message(at, text.text.clone());
                    }
                }
                Observed::Points => {}
            }
        }
    }

    /// Pin a point of `connection` to the watch list, or take it off when
    /// it is pinned already.
    pub fn toggle_watch(&mut self, connection: ConnectionId, point: u32, cx: &mut Context<Self>) {
        let Some((name, address)) = self
            .live
            .get(&connection)
            .and_then(|live| live.point(point))
            .map(|(info, _)| (info.name.clone(), info.address.clone()))
        else {
            return;
        };
        if let Some(id) = self.workspace.watch.find(connection, &name, &address) {
            self.unwatch(id, cx);
            return;
        }
        self.watch_add(connection, point, cx);
    }

    /// Pin a point of `connection` (left alone when it is pinned already) and
    /// show the list.
    pub fn watch_add(&mut self, connection: ConnectionId, point: u32, cx: &mut Context<Self>) {
        let Some(live) = self.live.get(&connection) else {
            return;
        };
        let Some((info, reading)) = live.point(point) else {
            return;
        };
        let (name, address) = (info.name.clone(), info.address.clone());
        let payload = live.payload(point).map(str::to_owned);
        let at = if live.last_frame_ms > 0 {
            live.last_frame_ms
        } else {
            now()
        };
        let fresh = live.state.is_live();
        let id = self.workspace.watch.add(connection, name, address);
        self.watch.index.insert(id, point);
        let track = self
            .watch
            .tracks
            .entry(id)
            .or_insert_with(|| WatchTrack::new(now()));
        // Start from what the table shows now.
        if !track.seen() && reading.quality == Quality::Good {
            track.observe(at, reading.value, true, fresh);
            if let Some(text) = payload {
                track.message(at, text);
            }
        }
        self.workspace.ui.watch_open = true;
        self.start_watch_ticker(cx);
        self.save(cx);
        cx.notify();
    }

    /// Pin the focused pane's selected point.
    pub fn watch_selected(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = self.focused_connection() else {
            return;
        };
        let Some(point) = self.live.get(&connection).and_then(|live| live.selected) else {
            self.show_toast("Select a point to add it to the watch list", false, cx);
            return;
        };
        self.watch_add(connection, point, cx);
    }

    /// Forget the rows of connections that were deleted.
    pub(super) fn prune_watch(&mut self) {
        let kept: HashSet<WatchId> = self
            .workspace
            .watch
            .entries
            .iter()
            .map(|entry| entry.id)
            .collect();
        self.watch.tracks.retain(|id, _| kept.contains(id));
        self.watch.index.retain(|id, _| kept.contains(id));
        self.watch.stale.retain(|id| kept.contains(id));
        self.watch
            .pending
            .retain(|pending| kept.contains(&pending.row));
    }

    pub fn unwatch(&mut self, id: WatchId, cx: &mut Context<Self>) {
        if self.workspace.watch.remove(id) {
            self.watch.tracks.remove(&id);
            self.watch.index.remove(&id);
            self.watch.stale.remove(&id);
            self.watch.pending.retain(|pending| pending.row != id);
            self.save(cx);
            cx.notify();
        }
    }

    /// Whether `point` of `connection` is on the watch list.
    pub fn is_watched(&self, connection: ConnectionId, point: u32) -> bool {
        self.live
            .get(&connection)
            .and_then(|live| live.point(point))
            .is_some_and(|(info, _)| {
                self.workspace
                    .watch
                    .find(connection, &info.name, &info.address)
                    .is_some()
            })
    }

    /// Show a row's point: its connection's pane, the point selected.
    pub fn reveal_watched(&mut self, id: WatchId, cx: &mut Context<Self>) {
        let Some(connection) = self.workspace.watch.entry(id).map(|entry| entry.connection) else {
            return;
        };
        self.workspace.open(connection);
        if let Some(point) = self.watch_point(id) {
            self.select_point(connection, point, cx);
        }
        cx.notify();
    }

    pub fn toggle_watch_list(&mut self, cx: &mut Context<Self>) {
        self.workspace.ui.watch_open = !self.workspace.ui.watch_open;
        if self.workspace.ui.watch_open {
            self.start_watch_ticker(cx);
        }
        self.save(cx);
        cx.notify();
    }

    pub fn set_stale_after(&mut self, seconds: u32, cx: &mut Context<Self>) {
        self.workspace.watch.stale_after_s = seconds.max(1);
        self.save(cx);
        cx.notify();
    }

    /// The row's point index in its session, if the session lists it.
    pub fn watch_point(&self, id: WatchId) -> Option<u32> {
        self.watch.index.get(&id).copied()
    }

    /// When the row went stale, if it is now.
    pub fn stale_since(&self, entry: &WatchEntry, now_ms: u64) -> Option<u64> {
        let after = self.workspace.watch.stale_after_ms();
        match self.watch.tracks.get(&entry.id) {
            Some(track) => track.stale_since(now_ms, after),
            None => {
                // Nothing came since the app started: stale once the
                // threshold passed since then.
                let since = self.watch.started_ms;
                (now_ms.saturating_sub(since) >= after).then_some(since)
            }
        }
    }

    /// Redraw the list once a second while rows may go stale without any
    /// event arriving (a session that went quiet).
    pub(super) fn start_watch_ticker(&mut self, cx: &mut Context<Self>) {
        if self.watch.ticker.is_some() || self.workspace.watch.is_empty() {
            return;
        }
        self.watch.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |model, cx| model.watch_tick(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// Notice rows that went stale (or fresh) since the last tick.
    pub fn watch_tick(&mut self, cx: &mut Context<Self>) {
        let now = now();
        self.demo_fault_tick(now, cx);
        let stale: HashSet<WatchId> = self
            .workspace
            .watch
            .entries
            .iter()
            .filter(|entry| self.stale_since(entry, now).is_some())
            .map(|entry| entry.id)
            .collect();
        if stale != self.watch.stale {
            self.watch.stale = stale;
            cx.notify();
        }
    }
}

/// The palette's watch list commands: pin the focused pane's selected point
/// (or take it off), and show or hide the list.
pub fn palette_entries(model: &AppModel) -> Vec<super::palette::Entry> {
    use super::palette::{Command, Entry};
    use vt_ui::Icon;
    let mut entries = Vec::new();
    if let Some(connection) = model.focused_connection()
        && let Some(live) = model.live.get(&connection)
        && let Some(point) = live.selected
        && let Some((info, _)) = live.point(point)
    {
        let device = model
            .workspace
            .connection(connection)
            .map(|saved| saved.name.clone())
            .unwrap_or_default();
        let watched = model.is_watched(connection, point);
        entries.push(Entry {
            title: if watched {
                format!("Remove {} from the watch list", info.name)
            } else {
                format!("Add {} to the watch list", info.name)
            }
            .into(),
            detail: format!("{device} · {} · {}", info.address, vt_ui::shortcut("⇧⌘J")).into(),
            icon: Icon::Eye,
            command: Command::Watch(connection, point),
        });
    }
    let open = model.workspace.ui.watch_open;
    entries.push(Entry {
        title: if open {
            "Hide the watch list"
        } else {
            "Show the watch list"
        }
        .into(),
        detail: format!(
            "{} pinned · {}",
            model.workspace.watch.len(),
            vt_ui::shortcut("⌘J")
        )
        .into(),
        icon: Icon::Eye,
        command: Command::ToggleWatchList,
    });
    entries
}

/// Now on the sessions' clock, in milliseconds since the Unix epoch.
pub fn now() -> u64 {
    let now = crate::views::now_ms();
    if now.is_finite() && now > 0.0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let now = now as u64;
        now
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use vt_app_core::ConnectionId;
    use vt_app_core::watch::WatchList;
    use vt_protocol::{EventKind, PointInfo, SessionId};

    use super::*;

    fn point(id: u32, name: &str, address: &str) -> PointInfo {
        PointInfo {
            id,
            name: name.into(),
            address: address.into(),
            data_type: "UInt16".into(),
            unit: String::new(),
            writable: false,
            boolean: false,
            states: Vec::new(),
        }
    }

    #[test]
    fn rows_find_their_point_by_name_and_address() {
        let mut live = Live::default();
        live.restart(SessionId(1), 1000);
        live.apply(EventKind::Points(vec![
            point(0, "Speed", "40001"),
            point(1, "Count", "40002"),
            point(2, "Count", "40010"),
        ]));
        let mut list = WatchList::default();
        let exact = list.add(ConnectionId(1), "Count", "40010");
        let moved = list.add(ConnectionId(1), "Speed", "HR 0");
        let ambiguous = list.add(ConnectionId(1), "Count", "40099");
        let entry = |id| list.entry(id).unwrap();
        assert_eq!(resolve(&live, entry(exact)), Some(2));
        assert_eq!(resolve(&live, entry(moved)), Some(0), "by its unique name");
        assert_eq!(resolve(&live, entry(ambiguous)), None);
    }
}
