//! Historian connections: the tag picker, the range trend and its table, Follow, compare with a
//! live point, CSV export, saved tag sets, and Community's limits (3 tags, the last 7 days).
//!
//! The engine answers one read at a time per session, so the chart's read and the table's run one
//! after the other. Chart reads ask for buckets (two per pixel); the table reads raw rows or steps.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Bounds, Context, Entity, Pixels, Subscription, Task, Window};
use vt_app_core::ConnectionId;
use vt_protocol::{
    Command as EngineCommand, HistorianBucket, HistorianEvent, HistorianInfo, HistorianReadMode,
    HistorianRequest, HistorianRows, HistorianSample, HistorianSpec, HistorianTag, HistorianTagSet,
    HistorianTags, HistorianType, HistorianValue, SessionId, SessionSpec,
};
use vt_store::Feature;
use vt_ui::chart::History;
use vt_ui::text_input::{InputEvent, InputKind, TextInput};

use super::AppModel;
use super::licence::Upsell;

/// Tags on one chart in Community, and with Pro.
pub const COMMUNITY_TAGS: usize = 3;
pub const PRO_TAGS: usize = 16;
/// How far back Community reads.
pub const COMMUNITY_SPAN_MS: i64 = 7 * DAY;
/// Slack on Community's week: a "7 d" range starts a week before the clock
/// reading it was made from, and the check reads the clock again a moment
/// later (or the read runs minutes later), so a start just past the week
/// still counts as the last week.
const COMMUNITY_GRACE_MS: i64 = 10 * 60 * 1000;
/// Raw rows per read for the table.
pub const COMMUNITY_ROWS: u64 = 20_000;
pub const PRO_ROWS: u64 = 100_000;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// Buckets per pixel of chart width.
const BUCKETS_PER_PIXEL: f32 = 2.0;
/// A compared live point keeps this many samples (about 24 h at a few a second).
const COMPARE_SAMPLES: usize = 200_000;

/// Which Community limit a refused action hit, for the upsell sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistorianLimit {
    /// More than three tags on a chart.
    Tags,
    /// History older than seven days.
    Range,
    Export,
    Compare,
    TagSets,
}

impl HistorianLimit {
    /// The upsell's title: what Pro adds.
    pub fn title(self) -> &'static str {
        match self {
            Self::Tags => "More than 3 tags on a historian chart is part of Voltrus Tools Pro",
            Self::Range => "History older than 7 days is part of Voltrus Tools Pro",
            Self::Export => "Exporting history to CSV is part of Voltrus Tools Pro",
            Self::Compare => "Comparing history with a live point is part of Voltrus Tools Pro",
            Self::TagSets => "Saved tag sets are part of Voltrus Tools Pro",
        }
    }
}

/// Whether a range starting at `start_ms` lies in Community's last week.
fn within_community_week(start_ms: i64, now_ms: i64) -> bool {
    start_ms >= now_ms - COMMUNITY_SPAN_MS - COMMUNITY_GRACE_MS
}

/// The first Community limit a read breaks, if any. `now_ms` is the wall clock.
pub fn read_limit(tags: usize, start_ms: i64, now_ms: i64) -> Option<HistorianLimit> {
    if tags > COMMUNITY_TAGS {
        Some(HistorianLimit::Tags)
    } else if !within_community_week(start_ms, now_ms) {
        Some(HistorianLimit::Range)
    } else {
        None
    }
}

/// The range bar's presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Minutes15,
    Hour1,
    Hours8,
    Hours24,
    Days7,
    Days30,
}

impl Preset {
    pub const ALL: [Preset; 6] = [
        Preset::Minutes15,
        Preset::Hour1,
        Preset::Hours8,
        Preset::Hours24,
        Preset::Days7,
        Preset::Days30,
    ];

    pub fn span_ms(self) -> i64 {
        match self {
            Self::Minutes15 => 15 * MINUTE,
            Self::Hour1 => HOUR,
            Self::Hours8 => 8 * HOUR,
            Self::Hours24 => DAY,
            Self::Days7 => 7 * DAY,
            Self::Days30 => 30 * DAY,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Minutes15 => "15 min",
            Self::Hour1 => "1 h",
            Self::Hours8 => "8 h",
            Self::Hours24 => "24 h",
            Self::Days7 => "7 d",
            Self::Days30 => "30 d",
        }
    }
}

/// How the table (and the chart, for Raw) reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadMode {
    /// Buckets for the chart, raw rows for the table.
    Auto,
    /// Every stored sample, for both.
    Raw,
    /// One row per step (bucket means) for the table.
    Step,
}

impl ReadMode {
    pub const ALL: [ReadMode; 3] = [ReadMode::Auto, ReadMode::Raw, ReadMode::Step];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Raw => "Raw",
            Self::Step => "Step",
        }
    }
}

/// The steps the Step mode offers.
pub const STEPS: [(&str, i64); 4] = [
    ("10 s", 10_000),
    ("1 min", MINUTE),
    ("5 min", 5 * MINUTE),
    ("1 h", HOUR),
];

/// Which of a connection's two reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadKind {
    Chart,
    Table,
}

/// One row of the table.
#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub at_ms: i64,
    /// Index into the picked tags.
    pub tag: u32,
    pub value: String,
    pub good: bool,
    /// The stored quality (`192`), or the bucket's count for steps.
    pub quality: String,
}

/// A live point drawn over the historian's chart.
#[derive(Debug, Clone, PartialEq)]
pub struct Compare {
    pub source: ConnectionId,
    pub point: u32,
    /// The picked historian tag it is compared with.
    pub tag: usize,
    pub scale: f64,
    pub offset: f64,
    pub tolerance: f64,
}

/// An export on its way, or how it ended.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportJob {
    pub id: u64,
    pub path: String,
    pub rows: u64,
    pub progress: (u32, u32),
    pub result: Option<Result<u64, String>>,
}

/// Where Tags answers go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagsAsk {
    Browse,
    Search,
}

/// One historian connection's state beside its `Live`.
pub struct HistorianState {
    pub info: Option<Result<HistorianInfo, String>>,
    pub browse: Option<Result<HistorianTags, String>>,
    /// Search results while the search field has text.
    pub found: Option<Result<Vec<HistorianTag>, String>>,
    asks: Vec<TagsAsk>,
    pub include_retired: bool,
    /// Open folders of the tag tree, by path prefix.
    pub expanded: BTreeSet<String>,
    /// The tree's rows, until the tags or the open folders change.
    tree_cache: RefCell<Option<Rc<Vec<TreeRow>>>>,
    pub picked: Vec<HistorianTag>,
    /// The chart's line per picked tag.
    pub series: Vec<Rc<History>>,
    /// Breaks a line where samples stop: per series, the last time and the smallest spacing.
    spacing: Vec<(f64, f64)>,
    pub preset: Option<Preset>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub follow: bool,
    /// A demo with a fixed end time: its clock stops there.
    pub clock_end: Option<i64>,
    pub mode: ReadMode,
    pub step_ms: i64,
    pub table_open: bool,
    pub rows: Vec<TableRow>,
    pub rows_truncated: bool,
    pub running: Option<(u64, ReadKind)>,
    queue: Vec<ReadKind>,
    /// Tags of the running read that sent their first chunk (their line is replaced).
    seen: Vec<bool>,
    pub progress: Option<(u32, u32)>,
    pub error: Option<String>,
    /// The span the last finished chart read covered.
    pub charted: Option<(i64, i64)>,
    pub cursor: Option<f64>,
    pub drag: Option<(f64, f64)>,
    /// The chart's plot area at its last paint.
    pub plot: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub compare: Option<Compare>,
    pub picking_compare: bool,
    pub export: Option<ExportJob>,
    pub sets_open: bool,
    last_follow: Option<Instant>,
}

impl HistorianState {
    fn new(clock_end: Option<i64>) -> Self {
        let end = clock_end.unwrap_or_else(wall_ms);
        Self {
            info: None,
            browse: None,
            found: None,
            asks: Vec::new(),
            include_retired: false,
            expanded: BTreeSet::new(),
            tree_cache: RefCell::default(),
            picked: Vec::new(),
            series: Vec::new(),
            spacing: Vec::new(),
            preset: Some(Preset::Hour1),
            start_ms: end - HOUR,
            end_ms: end,
            follow: clock_end.is_none(),
            clock_end,
            mode: ReadMode::Auto,
            step_ms: MINUTE,
            table_open: true,
            rows: Vec::new(),
            rows_truncated: false,
            running: None,
            queue: Vec::new(),
            seen: Vec::new(),
            progress: None,
            error: None,
            charted: None,
            cursor: None,
            drag: None,
            plot: Rc::default(),
            compare: None,
            picking_compare: false,
            export: None,
            sets_open: false,
            last_follow: None,
        }
    }

    /// Now on this connection's clock.
    pub fn now_ms(&self) -> i64 {
        self.clock_end.unwrap_or_else(wall_ms)
    }

    pub fn span_ms(&self) -> i64 {
        (self.end_ms - self.start_ms).max(1)
    }

    /// The tags on the chart: numbers (text tags show in the table only).
    pub fn charted_tag(&self, index: usize) -> bool {
        self.picked
            .get(index)
            .is_some_and(|tag| !matches!(tag.data_type, HistorianType::Text))
    }

    /// The chart's width in pixels at its last paint (or a guess).
    fn chart_width(&self) -> f32 {
        self.plot
            .get()
            .map_or(1000.0, |plot| f32::from(plot.size.width))
            .max(100.0)
    }

    fn max_buckets(&self) -> u32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let buckets = (self.chart_width() * BUCKETS_PER_PIXEL) as u32;
        buckets.clamp(200, 8000)
    }

    /// Ask for a read once the one running ends.
    fn enqueue(&mut self, kind: ReadKind) {
        if !self.queue.contains(&kind) {
            self.queue.push(kind);
        }
    }

    /// How often Follow reads again.
    fn follow_every(&self) -> Duration {
        let ms = u64::try_from((self.span_ms() / 400).max(5_000)).unwrap_or(5_000);
        Duration::from_millis(ms)
    }

    /// The tree rows of the browse result: folders and tags under open folders.
    pub fn tree(&self) -> Rc<Vec<TreeRow>> {
        if let Some(rows) = self.tree_cache.borrow().as_ref() {
            return rows.clone();
        }
        let rows = Rc::new(match &self.browse {
            Some(Ok(HistorianTags::Tags { tags })) => tree_rows(tags, &self.expanded),
            _ => Vec::new(),
        });
        *self.tree_cache.borrow_mut() = Some(rows.clone());
        rows
    }

    pub fn is_picked(&self, tag: &HistorianTag) -> bool {
        self.picked.iter().any(|p| same_tag(p, tag))
    }
}

/// Two tags are the same when key and source match.
fn same_tag(a: &HistorianTag, b: &HistorianTag) -> bool {
    a.key == b.key && a.source == b.source
}

/// One row of the tag tree.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeRow {
    Folder {
        path: String,
        name: String,
        depth: usize,
        open: bool,
    },
    Tag {
        tag: HistorianTag,
        name: String,
        depth: usize,
    },
}

/// The folder tree of `tags` (paths split on `/`, a source as the top folder when there are
/// several), showing the contents of `expanded` folders.
pub fn tree_rows(tags: &[HistorianTag], expanded: &BTreeSet<String>) -> Vec<TreeRow> {
    let sources: BTreeSet<&str> = tags.iter().filter_map(|t| t.source.as_deref()).collect();
    let with_source = sources.len() > 1;
    let mut entries: Vec<(Vec<String>, &HistorianTag)> = tags
        .iter()
        .map(|tag| {
            let mut parts: Vec<String> = Vec::new();
            if with_source && let Some(source) = &tag.source {
                parts.push(source.clone());
            }
            parts.extend(
                tag.path
                    .split('/')
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned),
            );
            (parts, tag)
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut rows = Vec::new();
    let mut shown: BTreeSet<String> = BTreeSet::new();
    for (parts, tag) in &entries {
        let Some((leaf, folders)) = parts.split_last() else {
            continue;
        };
        let mut prefix = String::new();
        let mut visible = true;
        for (depth, folder) in folders.iter().enumerate() {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(folder);
            if shown.insert(prefix.clone()) {
                rows.push(TreeRow::Folder {
                    path: prefix.clone(),
                    name: folder.clone(),
                    depth,
                    open: expanded.contains(&prefix),
                });
            }
            if !expanded.contains(&prefix) {
                visible = false;
                break;
            }
        }
        if visible {
            rows.push(TreeRow::Tag {
                tag: (*tag).clone(),
                name: if tag.retired {
                    format!("{leaf} (retired)")
                } else {
                    leaf.clone()
                },
                depth: folders.len(),
            });
        }
    }
    rows
}

/// Wall-clock now in epoch milliseconds.
pub fn wall_ms() -> i64 {
    #[allow(clippy::cast_possible_truncation)]
    let now = crate::views::now_ms() as i64;
    now
}

/// What the compare panel shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompareStats {
    /// Live samples with a historian value to compare.
    pub compared: usize,
    pub max_abs: Option<f64>,
    pub mean_abs: Option<f64>,
    /// Share of compared samples within the tolerance, 0–100.
    pub within: Option<f64>,
    /// Historian rows in the window, and the live changes.
    pub stored: usize,
    pub changes: usize,
    /// Median of historian time minus live time over matching changes, ms.
    pub lag_ms: Option<f64>,
    /// The historian's newest row is old while the live value keeps changing.
    pub stale: bool,
}

/// Compares `stored` historian samples with `live` samples (already scaled), both `(ms, value)`
/// oldest first, over `[since, now]`. The historian value holds until its next row.
pub fn compare_stats(
    stored: &[(f64, f64)],
    live: &[(f64, f64)],
    tolerance: f64,
    since: f64,
    now: f64,
    poll_ms: f64,
) -> CompareStats {
    let stored: Vec<(f64, f64)> = stored
        .iter()
        .copied()
        .filter(|(_, v)| v.is_finite())
        .collect();
    let live: Vec<(f64, f64)> = live
        .iter()
        .copied()
        .filter(|(at, v)| v.is_finite() && *at >= since && *at <= now)
        .collect();
    let mut stats = CompareStats::default();
    if live.is_empty() {
        return stats;
    }
    let live_from = live[0].0;
    stats.stored = stored
        .iter()
        .filter(|(at, _)| *at >= live_from && *at <= now)
        .count();
    let mut previous = None;
    let mut changes: Vec<(f64, f64)> = Vec::new();
    for &(at, value) in &live {
        if previous != Some(value) {
            changes.push((at, value));
            previous = Some(value);
        }
    }
    stats.changes = changes.len();
    let held = |at: f64| -> Option<f64> {
        let index = stored.partition_point(|(t, _)| *t <= at);
        index.checked_sub(1).map(|i| stored[i].1)
    };
    let mut sum = 0.0;
    let mut max: f64 = 0.0;
    let mut within = 0usize;
    for &(at, value) in &live {
        let Some(historian) = held(at) else { continue };
        let delta = (historian - value).abs();
        stats.compared += 1;
        sum += delta;
        max = max.max(delta);
        if delta <= tolerance {
            within += 1;
        }
    }
    if stats.compared > 0 {
        #[allow(clippy::cast_precision_loss)]
        let n = stats.compared as f64;
        stats.max_abs = Some(max);
        stats.mean_abs = Some(sum / n);
        #[allow(clippy::cast_precision_loss)]
        let share = within as f64 * 100.0 / n;
        stats.within = Some(share);
    }
    // Lag: each stored row after the first, against the latest live change to the same value
    // (within the tolerance) at or before it, no further back than the previous stored row.
    let mut lags: Vec<f64> = Vec::new();
    for pair in stored.windows(2) {
        let ((before, previous), (at, value)) = (pair[0], pair[1]);
        // Only stored changes: a row repeating the value says nothing about delay.
        if at < live_from || (value - previous).abs() <= tolerance {
            continue;
        }
        if let Some((live_at, _)) = changes
            .iter()
            .rev()
            .filter(|(t, _)| *t <= at + poll_ms && *t > before - poll_ms)
            .find(|(_, v)| (v - value).abs() <= tolerance)
        {
            lags.push(at - live_at);
        }
    }
    if !lags.is_empty() {
        lags.sort_by(f64::total_cmp);
        stats.lag_ms = Some(lags[lags.len() / 2]);
    }
    // Stale: nothing stored for three polls, or three of the historian's own intervals when it
    // stores slower than that (a 30 s scan class), while the live value keeps changing.
    let newest = stored.last().map_or(f64::NEG_INFINITY, |(at, _)| *at);
    let mut spacing: Vec<f64> = stored.windows(2).map(|w| w[1].0 - w[0].0).collect();
    spacing.sort_by(f64::total_cmp);
    let interval = spacing.get(spacing.len() / 2).copied().unwrap_or(0.0);
    let recent_changes = changes.iter().filter(|(at, _)| *at > newest).count();
    stats.stale = now - newest > 3.0 * poll_ms.max(interval) && recent_changes >= 2;
    stats
}

/// The text of a stored value.
pub fn value_text(value: &HistorianValue) -> String {
    match value {
        HistorianValue::Null => "—".to_owned(),
        HistorianValue::Number(n) => vt_ui::chart::format_value(*n),
        HistorianValue::Text(text) => text.clone(),
        HistorianValue::Time(ms) => local_time(*ms, true),
    }
}

/// `2026-12-05 11:04:00` in this computer's zone (`seconds` false: `11:04`-precision).
pub fn local_time(ms: i64, seconds: bool) -> String {
    use chrono::TimeZone as _;
    match chrono::Local.timestamp_millis_opt(ms).single() {
        Some(t) if seconds => t.format("%Y-%m-%d %H:%M:%S").to_string(),
        Some(t) => t.format("%Y-%m-%d %H:%M").to_string(),
        None => ms.to_string(),
    }
}

/// This computer's offset from UTC now, in ms.
pub fn zone_offset_ms() -> f64 {
    f64::from(chrono::Local::now().offset().local_minus_utc()) * 1000.0
}

/// `UTC+7`, `UTC-3:30`, `UTC`.
pub fn zone_label() -> String {
    let seconds = chrono::Local::now().offset().local_minus_utc();
    if seconds == 0 {
        return "UTC".to_owned();
    }
    let sign = if seconds < 0 { '-' } else { '+' };
    let (hours, minutes) = (seconds.abs() / 3600, seconds.abs() % 3600 / 60);
    if minutes == 0 {
        format!("UTC{sign}{hours}")
    } else {
        format!("UTC{sign}{hours}:{minutes:02}")
    }
}

/// A chart tick's label: dates for day ticks, minutes or seconds otherwise.
pub fn tick_label(at_ms: f64, step_ms: f64) -> String {
    use chrono::TimeZone as _;
    #[allow(clippy::cast_possible_truncation)]
    let Some(t) = chrono::Local.timestamp_millis_opt(at_ms as i64).single() else {
        return String::new();
    };
    if step_ms >= 86_400_000.0 {
        t.format("%b %d").to_string()
    } else if step_ms >= 60_000.0 {
        t.format("%H:%M").to_string()
    } else {
        t.format("%H:%M:%S").to_string()
    }
}

/// Parses `2026-12-05 11:04` (or with seconds, or only `11:04` on the day of `day_of`) as local
/// time.
pub fn parse_local(text: &str, day_of: i64) -> Option<i64> {
    use chrono::{NaiveDate, NaiveDateTime, NaiveTime, TimeZone as _};
    let text = text.trim();
    let full = ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(text, f).ok())
        .or_else(|| {
            NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
        });
    let naive = match full {
        Some(naive) => naive,
        None => {
            let time = ["%H:%M:%S", "%H:%M"]
                .iter()
                .find_map(|f| NaiveTime::parse_from_str(text, f).ok())?;
            let day = chrono::Local
                .timestamp_millis_opt(day_of)
                .single()?
                .date_naive();
            day.and_time(time)
        }
    };
    chrono::Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.timestamp_millis())
}

/// The historian part of the model: per connection state and the shared inputs.
pub struct HistorianModel {
    pub states: HashMap<ConnectionId, HistorianState>,
    /// Each connection's tag search field.
    pub search: HashMap<ConnectionId, Entity<TextInput>>,
    /// The range bar's custom start and end (the focused historian pane's).
    pub range_start: Entity<TextInput>,
    pub range_end: Entity<TextInput>,
    /// The compare panel's scale, offset and tolerance.
    pub scale: Entity<TextInput>,
    pub offset: Entity<TextInput>,
    pub tolerance: Entity<TextInput>,
    /// The name of a new tag set.
    pub set_name: Entity<TextInput>,
    /// Which connection the shared inputs act on.
    pub target: Option<ConnectionId>,
    next_read: u64,
    ticker: Option<Task<()>>,
    subscriptions: Vec<Subscription>,
}

fn text_input(
    placeholder: &'static str,
    kind: InputKind,
    cx: &mut Context<AppModel>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        TextInput::new(cx)
            .placeholder(placeholder)
            .kind(kind)
            .mono()
    })
}

impl HistorianModel {
    pub fn new(window: &mut Window, cx: &mut Context<AppModel>) -> Self {
        let range_start = text_input("2026-12-05 11:04", InputKind::Text, cx);
        let range_end = text_input("now", InputKind::Text, cx);
        let scale = text_input("1", InputKind::Number, cx);
        let offset = text_input("0", InputKind::Number, cx);
        let tolerance = text_input("0.1", InputKind::Number, cx);
        let set_name = cx.new(|cx| TextInput::new(cx).placeholder("Set name"));
        let mut subscriptions = Vec::new();
        for field in [range_start.clone(), range_end.clone()] {
            subscriptions.push(cx.subscribe_in(
                &field,
                window,
                |model, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Submitted => model.historian_custom_range(window, cx),
                    InputEvent::Cancelled => window.focus(&model.focus),
                    InputEvent::Changed | InputEvent::Blurred => {}
                },
            ));
        }
        for field in [scale.clone(), offset.clone(), tolerance.clone()] {
            subscriptions.push(cx.subscribe_in(
                &field,
                window,
                |model, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Changed | InputEvent::Submitted => {
                        model.historian_compare_inputs(cx);
                    }
                    InputEvent::Cancelled => window.focus(&model.focus),
                    InputEvent::Blurred => {}
                },
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &set_name,
            window,
            |model, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submitted => model.historian_save_set(cx),
                InputEvent::Cancelled => window.focus(&model.focus),
                InputEvent::Changed | InputEvent::Blurred => {}
            },
        ));
        Self {
            states: HashMap::new(),
            search: HashMap::new(),
            range_start,
            range_end,
            scale,
            offset,
            tolerance,
            set_name,
            target: None,
            next_read: 0,
            ticker: None,
            subscriptions,
        }
    }
}

impl AppModel {
    fn historian_spec(&self, connection: ConnectionId) -> Option<&HistorianSpec> {
        match &self.workspace.connection(connection)?.spec {
            SessionSpec::HistorianClient(spec) => Some(spec),
            _ => None,
        }
    }

    fn historian_session(&self, connection: ConnectionId) -> Option<SessionId> {
        self.live.get(&connection).and_then(|live| live.session)
    }

    fn historian_send(&mut self, connection: ConnectionId, request: HistorianRequest) -> bool {
        let Some(session) = self.historian_session(connection) else {
            return false;
        };
        self.engine
            .send(EngineCommand::Historian { session, request })
    }

    /// Whether Pro's historian features may be used. If not, the upsell sheet names `limit`.
    pub fn historian_allows(&mut self, limit: HistorianLimit, cx: &mut Context<Self>) -> bool {
        if self.licensing.licence.allows(Feature::HistorianPro) {
            return true;
        }
        self.open_licence_sheet(super::licence::Sheet::Upsell(Upsell::Historian(limit)), cx);
        false
    }

    fn historian_pro(&self) -> bool {
        self.licensing.licence.allows(Feature::HistorianPro)
    }

    /// Called as a historian session starts: its state, search field and the Follow ticker.
    pub(super) fn historian_prepare(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(spec) = self.historian_spec(connection) else {
            return;
        };
        let clock_end = spec.demo_end_ms;
        let state = self
            .historian
            .states
            .entry(connection)
            .or_insert_with(|| HistorianState::new(clock_end));
        state.clock_end = clock_end;
        state.info = None;
        state.running = None;
        state.queue.clear();
        state.asks.clear();
        if !self.historian.search.contains_key(&connection) {
            let input = cx.new(|cx| {
                TextInput::new(cx)
                    .placeholder("Search tags…")
                    .kind(InputKind::Text)
            });
            let subscription = cx.subscribe(&input, move |model, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed | InputEvent::Submitted) {
                    model.historian_search(connection, cx);
                }
            });
            self.historian.subscriptions.push(subscription);
            self.historian.search.insert(connection, input);
        }
        if self.historian.ticker.is_none() {
            self.historian.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this
                        .update(cx, |model, cx| model.historian_tick(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
    }

    /// A historian session's answer.
    pub(super) fn historian_event(
        &mut self,
        session: SessionId,
        event: HistorianEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = self.sessions.get(&session).copied() else {
            // The editor's "Test connection" runs under a request id.
            if let HistorianEvent::Info(result) = event
                && let Some(editor) = self.editor_mut()
                && editor.historian.probe == Some(session)
            {
                editor.historian.probe = None;
                editor.historian.tested = Some(result);
                cx.notify();
            }
            return;
        };
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        match event {
            HistorianEvent::Info(result) => {
                let connected = result.is_ok();
                state.info = Some(result);
                if connected {
                    state.asks.push(TagsAsk::Browse);
                    let include_retired = state.include_retired;
                    let picked = state.picked.clone();
                    self.historian_send(connection, HistorianRequest::Browse { include_retired });
                    if !picked.is_empty() {
                        self.historian_send(connection, HistorianRequest::Pick { tags: picked });
                        self.historian_read(connection, cx);
                    }
                }
            }
            HistorianEvent::Tags(result) => match state.asks.first().copied() {
                Some(TagsAsk::Search) => {
                    state.asks.remove(0);
                    state.found = Some(result.map(|tags| match tags {
                        HistorianTags::Tags { tags } => tags,
                        HistorianTags::TooMany { .. } => Vec::new(),
                    }));
                }
                Some(TagsAsk::Browse) | None => {
                    if !state.asks.is_empty() {
                        state.asks.remove(0);
                    }
                    // A single top folder starts open.
                    if let Ok(HistorianTags::Tags { tags }) = &result
                        && state.expanded.is_empty()
                    {
                        let rows = tree_rows(tags, &BTreeSet::new());
                        if let [TreeRow::Folder { path, .. }] = rows.as_slice() {
                            state.expanded.insert(path.clone());
                        }
                    }
                    state.browse = Some(result);
                    state.tree_cache.take();
                }
            },
            HistorianEvent::Chunk {
                id,
                tag,
                rows,
                done,
                total,
            } => {
                let Some((running, kind)) = state.running else {
                    return;
                };
                if running != id {
                    return;
                }
                state.progress = Some((done, total));
                let index = usize::try_from(tag).unwrap_or(usize::MAX);
                match kind {
                    ReadKind::Chart => apply_chart(state, index, rows),
                    ReadKind::Table => apply_table(state, tag, rows),
                }
            }
            HistorianEvent::Done {
                id,
                rows: _,
                truncated,
            } => {
                if state.running.is_some_and(|(running, _)| running == id) {
                    let (_, kind) = state.running.take().unwrap_or((id, ReadKind::Chart));
                    state.progress = None;
                    match kind {
                        ReadKind::Chart => {
                            // Tags with nothing in the range: an empty line.
                            for (index, seen) in state.seen.iter().enumerate() {
                                if !seen && let Some(series) = state.series.get(index) {
                                    series.clear();
                                }
                            }
                            // A state (int or bool) holds until it changes: draw it to the end.
                            #[allow(clippy::cast_precision_loss)]
                            let end = state.end_ms.min(state.now_ms()) as f64;
                            for (tag, series) in state.picked.iter().zip(&state.series) {
                                if matches!(tag.data_type, HistorianType::Int | HistorianType::Bool)
                                    && let Some((at, value)) = series.latest()
                                    && at < end
                                    && value.is_finite()
                                {
                                    series.push(end, value);
                                }
                            }
                            state.charted = Some((state.start_ms, state.end_ms));
                        }
                        ReadKind::Table => state.rows_truncated = truncated,
                    }
                    self.historian_next(connection, cx);
                }
            }
            HistorianEvent::Failed { id, error } => {
                if state.running.is_some_and(|(running, _)| running == id) {
                    state.running = None;
                    state.progress = None;
                    state.error = Some(error);
                    self.historian_next(connection, cx);
                } else if let Some(job) = state.export.as_mut().filter(|job| job.id == id) {
                    job.result = Some(Err(error));
                }
            }
            HistorianEvent::Progress {
                id,
                rows,
                done,
                total,
            } => {
                if let Some(job) = state.export.as_mut().filter(|job| job.id == id) {
                    job.rows = rows;
                    job.progress = (done, total);
                }
            }
            HistorianEvent::Exported {
                id,
                path,
                rows,
                truncated: _,
            } => {
                if let Some(job) = state.export.as_mut().filter(|job| job.id == id) {
                    job.rows = rows;
                    job.path = path;
                    job.result = Some(Ok(rows));
                }
            }
        }
        cx.notify();
    }

    /// Reads the chart (and then the table) for the current range and tags.
    pub fn historian_read(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let pro = self.historian_pro();
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        if state.picked.is_empty() {
            state.series.clear();
            state.rows.clear();
            return;
        }
        if !pro && let Some(limit) = read_limit(state.picked.len(), state.start_ms, wall_ms()) {
            self.open_licence_sheet(super::licence::Sheet::Upsell(Upsell::Historian(limit)), cx);
            return;
        }
        state.error = None;
        state.enqueue(ReadKind::Chart);
        if state.table_open {
            state.enqueue(ReadKind::Table);
        }
        if state.running.is_none() {
            self.historian_next(connection, cx);
        } else if let Some((id, _)) = state.running {
            // A new range replaces the read running for the old one.
            state.running = None;
            self.historian_send(connection, HistorianRequest::Cancel { id });
            self.historian_next(connection, cx);
        }
    }

    /// Starts the next queued read.
    fn historian_next(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let pro = self.historian_pro();
        // Until the session is connected the reads wait: its `Info` starts them.
        let connected = self
            .live
            .get(&connection)
            .is_some_and(|live| live.state == vt_protocol::SessionState::Connected);
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        if !connected || state.running.is_some() || state.queue.is_empty() {
            return;
        }
        let kind = state.queue.remove(0);
        self.historian.next_read += 1;
        let id = self.historian.next_read;
        let row_cap = if pro { PRO_ROWS } else { COMMUNITY_ROWS };
        let span = state.span_ms();
        let mode = match (kind, state.mode) {
            (ReadKind::Chart, ReadMode::Raw) => HistorianReadMode::Raw {
                seed: true,
                row_cap: Some(row_cap),
            },
            (ReadKind::Chart, _) => HistorianReadMode::Buckets {
                max: state.max_buckets(),
            },
            (ReadKind::Table, ReadMode::Step) => HistorianReadMode::Buckets {
                max: u32::try_from((span / state.step_ms.max(1)).max(1)).unwrap_or(u32::MAX),
            },
            (ReadKind::Table, _) => HistorianReadMode::Raw {
                seed: false,
                row_cap: Some(row_cap),
            },
        };
        let capacity = match &mode {
            HistorianReadMode::Buckets { max } => usize::try_from(*max).unwrap_or(8000) * 2 + 16,
            HistorianReadMode::Raw { row_cap, .. } => {
                usize::try_from(row_cap.unwrap_or(PRO_ROWS)).unwrap_or(100_000) + 16
            }
        };
        match kind {
            ReadKind::Chart => {
                while state.series.len() < state.picked.len() {
                    state.series.push(History::new(capacity));
                }
                state.series.truncate(state.picked.len());
                for series in &state.series {
                    series.set_capacity(capacity);
                }
                state.spacing = vec![(f64::NEG_INFINITY, f64::INFINITY); state.picked.len()];
                state.seen = vec![false; state.picked.len()];
            }
            ReadKind::Table => {
                state.rows.clear();
                state.rows_truncated = false;
            }
        }
        state.running = Some((id, kind));
        state.progress = Some((0, 1));
        let request = HistorianRequest::Read {
            id,
            tags: state.picked.clone(),
            start_ms: state.start_ms,
            end_ms: state.end_ms,
            mode,
        };
        if !self.historian_send(connection, request)
            && let Some(state) = self.historian.states.get_mut(&connection)
        {
            state.running = None;
            state.queue.clear();
            state.progress = None;
        }
        cx.notify();
    }

    /// Every second: Follow reads again, compared points keep a long history.
    fn historian_tick(&mut self, cx: &mut Context<Self>) {
        let connections: Vec<ConnectionId> = self.historian.states.keys().copied().collect();
        let mut changed = false;
        for connection in connections {
            if self.historian_session(connection).is_none() {
                continue;
            }
            let compare = self
                .historian
                .states
                .get(&connection)
                .and_then(|state| state.compare.clone());
            if let Some(compare) = compare
                && let Some(history) = self
                    .live
                    .get(&compare.source)
                    .and_then(|live| live.history(compare.point))
                && history.capacity() < COMPARE_SAMPLES
            {
                history.set_capacity(COMPARE_SAMPLES);
            }
            let Some(state) = self.historian.states.get_mut(&connection) else {
                continue;
            };
            if state.compare.is_some() {
                changed = true;
            }
            if !state.follow || state.picked.is_empty() || state.running.is_some() {
                continue;
            }
            if state
                .last_follow
                .is_some_and(|at| at.elapsed() < state.follow_every())
            {
                continue;
            }
            state.last_follow = Some(Instant::now());
            let span = state.span_ms();
            state.end_ms = state.now_ms();
            state.start_ms = state.end_ms - span;
            self.historian_read(connection, cx);
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    // ── Tags ──────────────────────────────────────────────────────────────

    fn historian_search(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(text) = self
            .historian
            .search
            .get(&connection)
            .map(|input| input.read(cx).value().trim().to_owned())
        else {
            return;
        };
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        if text.is_empty() {
            state.found = None;
            cx.notify();
            return;
        }
        state.asks.push(TagsAsk::Search);
        let include_retired = state.include_retired;
        self.historian_send(
            connection,
            HistorianRequest::Search {
                text,
                include_retired,
            },
        );
        cx.notify();
    }

    pub fn historian_toggle_retired(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        state.include_retired = !state.include_retired;
        let include_retired = state.include_retired;
        state.asks.push(TagsAsk::Browse);
        self.historian_send(connection, HistorianRequest::Browse { include_retired });
        self.historian_search(connection, cx);
        cx.notify();
    }

    pub fn historian_toggle_folder(
        &mut self,
        connection: ConnectionId,
        path: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.historian.states.get_mut(&connection) {
            if !state.expanded.remove(&path) {
                state.expanded.insert(path);
            }
            state.tree_cache.take();
            cx.notify();
        }
    }

    /// Adds a tag to the chart, or takes it off.
    pub fn historian_pick(
        &mut self,
        connection: ConnectionId,
        tag: HistorianTag,
        cx: &mut Context<Self>,
    ) {
        let pro = self.historian_pro();
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        if let Some(index) = state.picked.iter().position(|p| same_tag(p, &tag)) {
            state.picked.remove(index);
            if index < state.series.len() {
                state.series.remove(index);
            }
            state.rows.retain(|row| row.tag as usize != index);
            for row in &mut state.rows {
                if row.tag as usize > index {
                    row.tag -= 1;
                }
            }
            // The compare follows its tag: it ends with it, and moves up when a tag before it goes.
            match state.compare.as_ref().map(|compare| compare.tag) {
                Some(tag) if tag == index => state.compare = None,
                Some(tag) if tag > index => {
                    if let Some(compare) = state.compare.as_mut() {
                        compare.tag -= 1;
                    }
                }
                _ => {}
            }
        } else {
            if state.picked.len() >= PRO_TAGS {
                self.show_toast(format!("A chart holds up to {PRO_TAGS} tags"), true, cx);
                return;
            }
            if state.picked.len() >= COMMUNITY_TAGS && !pro {
                self.historian_allows(HistorianLimit::Tags, cx);
                return;
            }
            state.picked.push(tag);
        }
        let tags = state.picked.clone();
        self.historian_send(connection, HistorianRequest::Pick { tags });
        self.historian_read(connection, cx);
        cx.notify();
    }

    // ── Range ─────────────────────────────────────────────────────────────

    pub(crate) fn historian_set_range(
        &mut self,
        connection: ConnectionId,
        start_ms: i64,
        end_ms: i64,
        preset: Option<Preset>,
        follow: bool,
        cx: &mut Context<Self>,
    ) {
        let pro = self.historian_pro();
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        if !pro && !within_community_week(start_ms, wall_ms()) {
            self.historian_allows(HistorianLimit::Range, cx);
            return;
        }
        state.start_ms = start_ms;
        state.end_ms = end_ms.max(start_ms + 1000);
        state.preset = preset;
        state.follow = follow && state.clock_end.is_none();
        state.last_follow = Some(Instant::now());
        state.drag = None;
        self.historian_read(connection, cx);
        if self.historian.target == Some(connection) {
            self.historian_show_range(connection, cx);
        }
        cx.notify();
    }

    pub fn historian_preset(
        &mut self,
        connection: ConnectionId,
        preset: Preset,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.historian.states.get(&connection) else {
            return;
        };
        // Following stays on; otherwise the range keeps its end.
        let end = if state.follow || state.preset.is_some() {
            state.now_ms()
        } else {
            state.end_ms
        };
        let follow = state.follow;
        self.historian_set_range(
            connection,
            end - preset.span_ms(),
            end,
            Some(preset),
            follow,
            cx,
        );
    }

    /// ◂ ▸: one range back or forward (never past now).
    pub fn historian_step(
        &mut self,
        connection: ConnectionId,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.historian.states.get(&connection) else {
            return;
        };
        let span = state.span_ms();
        let now = state.now_ms();
        let (start, end) = if forward {
            let end = (state.end_ms + span).min(now);
            (end - span, end)
        } else {
            (state.start_ms - span, state.end_ms - span)
        };
        let preset = state.preset;
        self.historian_set_range(connection, start, end, preset, false, cx);
    }

    pub fn historian_toggle_follow(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(state) = self.historian.states.get(&connection) else {
            return;
        };
        if state.follow {
            if let Some(state) = self.historian.states.get_mut(&connection) {
                state.follow = false;
                // Compare needs the live window.
                state.compare = None;
            }
            cx.notify();
            return;
        }
        let span = state.span_ms();
        let now = state.now_ms();
        let preset = state.preset;
        self.historian_set_range(connection, now - span, now, preset, true, cx);
    }

    /// The range bar's start and end fields, submitted.
    fn historian_custom_range(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection) = self.historian.target else {
            return;
        };
        let Some(state) = self.historian.states.get(&connection) else {
            return;
        };
        let start_text = self.historian.range_start.read(cx).value().to_owned();
        let end_text = self.historian.range_end.read(cx).value().to_owned();
        let now = state.now_ms();
        let start = parse_local(&start_text, state.start_ms);
        let end = match end_text.trim() {
            "" | "now" => Some(now),
            text => parse_local(text, start.unwrap_or(state.end_ms)),
        };
        match (start, end) {
            (Some(start), Some(end)) if start < end => {
                let follow = end_text.trim().is_empty() || end_text.trim() == "now";
                window.focus(&self.focus);
                self.historian_set_range(connection, start, end.min(now), None, follow, cx);
            }
            _ => self.show_toast(
                "Enter the range as 2026-12-05 11:04 → 12:04 (this computer's time)",
                true,
                cx,
            ),
        }
    }

    /// Shows the range in the start and end fields (as a historian pane takes focus).
    pub fn historian_show_range(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(state) = self.historian.states.get(&connection) else {
            return;
        };
        let start = local_time(state.start_ms, false);
        let end = if state.follow {
            "now".to_owned()
        } else {
            local_time(state.end_ms, false)
        };
        self.historian.target = Some(connection);
        self.historian
            .range_start
            .update(cx, |input, cx| input.set_text(start, cx));
        self.historian
            .range_end
            .update(cx, |input, cx| input.set_text(end, cx));
    }

    pub fn historian_set_mode(
        &mut self,
        connection: ConnectionId,
        mode: ReadMode,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.historian.states.get_mut(&connection) {
            state.mode = mode;
            state.table_open = true;
        }
        self.historian_read(connection, cx);
    }

    pub fn historian_set_step(
        &mut self,
        connection: ConnectionId,
        step_ms: i64,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.historian.states.get_mut(&connection) {
            state.step_ms = step_ms;
            state.mode = ReadMode::Step;
        }
        self.historian_read(connection, cx);
    }

    pub fn historian_toggle_table(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        state.table_open = !state.table_open;
        if state.table_open {
            state.enqueue(ReadKind::Table);
            self.historian_next(connection, cx);
        }
        cx.notify();
    }

    // ── Chart pointer ─────────────────────────────────────────────────────

    /// The time under `x` on the chart, if it is over the plot.
    fn historian_time_at(&self, connection: ConnectionId, x: Pixels) -> Option<f64> {
        let state = self.historian.states.get(&connection)?;
        let plot = state.plot.get()?;
        let fraction = f64::from(f32::from(x - plot.left()) / f32::from(plot.size.width).max(1.0));
        #[allow(clippy::cast_precision_loss)]
        let at = state.start_ms as f64 + fraction.clamp(0.0, 1.0) * state.span_ms() as f64;
        Some(at)
    }

    pub fn historian_pointer(
        &mut self,
        connection: ConnectionId,
        x: Pixels,
        pressed: bool,
        cx: &mut Context<Self>,
    ) {
        let at = self.historian_time_at(connection, x);
        if let Some(state) = self.historian.states.get_mut(&connection) {
            state.cursor = at;
            if pressed && let (Some(drag), Some(at)) = (state.drag.as_mut(), at) {
                drag.1 = at;
            }
            cx.notify();
        }
    }

    pub fn historian_pointer_left(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if let Some(state) = self.historian.states.get_mut(&connection) {
            state.cursor = None;
            cx.notify();
        }
    }

    pub fn historian_drag_start(
        &mut self,
        connection: ConnectionId,
        x: Pixels,
        cx: &mut Context<Self>,
    ) {
        let at = self.historian_time_at(connection, x);
        if let Some(state) = self.historian.states.get_mut(&connection) {
            state.drag = at.map(|at| (at, at));
            cx.notify();
        }
    }

    /// The end of a drag: zoom to the span dragged over (a click does nothing).
    pub fn historian_drag_end(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        let Some((a, b)) = state.drag.take() else {
            return;
        };
        #[allow(clippy::cast_precision_loss)]
        let span = state.span_ms() as f64;
        if (b - a).abs() < span / 200.0 || (b - a).abs() < 1000.0 {
            cx.notify();
            return;
        }
        #[allow(clippy::cast_possible_truncation)]
        let (start, end) = (a.min(b) as i64, a.max(b) as i64);
        self.historian_set_range(connection, start, end, None, false, cx);
    }

    // ── Compare with live ─────────────────────────────────────────────────

    /// Opens the picker of live points (Pro).
    pub fn historian_open_compare(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if !self.historian_allows(HistorianLimit::Compare, cx) {
            return;
        }
        if let Some(state) = self.historian.states.get_mut(&connection) {
            state.picking_compare = !state.picking_compare;
            cx.notify();
        }
    }

    /// Puts `point` of `source` on the chart against picked tag `tag`; Follow turns on.
    pub fn historian_compare(
        &mut self,
        connection: ConnectionId,
        source: ConnectionId,
        point: u32,
        tag: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.historian_allows(HistorianLimit::Compare, cx) {
            return;
        }
        if let Some(history) = self.live.get(&source).and_then(|live| live.history(point)) {
            history.set_capacity(COMPARE_SAMPLES);
        }
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        let (scale, offset, tolerance) = state
            .compare
            .as_ref()
            .map_or((1.0, 0.0, 0.1), |c| (c.scale, c.offset, c.tolerance));
        state.compare = Some(Compare {
            source,
            point,
            tag,
            scale,
            offset,
            tolerance,
        });
        state.picking_compare = false;
        let follow = state.follow;
        self.historian_show_range(connection, cx);
        if !follow {
            self.historian_toggle_follow(connection, cx);
        }
        cx.notify();
    }

    pub fn historian_stop_compare(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if let Some(state) = self.historian.states.get_mut(&connection) {
            state.compare = None;
            state.picking_compare = false;
            cx.notify();
        }
    }

    /// Sets the compare inputs' text from `connection`'s compare.
    pub fn historian_show_compare(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(compare) = self
            .historian
            .states
            .get(&connection)
            .and_then(|state| state.compare.clone())
        else {
            return;
        };
        self.historian.target = Some(connection);
        let number = |v: f64| vt_ui::chart::format_value(v);
        for (input, value) in [
            (self.historian.scale.clone(), compare.scale),
            (self.historian.offset.clone(), compare.offset),
            (self.historian.tolerance.clone(), compare.tolerance),
        ] {
            let text = number(value);
            input.update(cx, |input, cx| {
                if input.value().trim().parse::<f64>().ok() != Some(value) {
                    input.set_text(text, cx);
                }
            });
        }
    }

    fn historian_compare_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = self.historian.target else {
            return;
        };
        let read = |input: &Entity<TextInput>, cx: &Context<Self>| {
            input
                .read(cx)
                .value()
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
        };
        let scale = read(&self.historian.scale, cx);
        let offset = read(&self.historian.offset, cx);
        let tolerance = read(&self.historian.tolerance, cx);
        if let Some(compare) = self
            .historian
            .states
            .get_mut(&connection)
            .and_then(|state| state.compare.as_mut())
        {
            if let Some(scale) = scale {
                compare.scale = scale;
            }
            if let Some(offset) = offset {
                compare.offset = offset;
            }
            if let Some(tolerance) = tolerance {
                compare.tolerance = tolerance.abs();
            }
            cx.notify();
        }
    }

    /// The compare panel's figures for `connection` now.
    pub fn historian_compare_stats(&self, connection: ConnectionId) -> Option<CompareStats> {
        let state = self.historian.states.get(&connection)?;
        let compare = state.compare.as_ref()?;
        let stored = state.series.get(compare.tag)?;
        let live = self.live.get(&compare.source)?.history(compare.point)?;
        #[allow(clippy::cast_precision_loss)]
        let (since, now) = (
            state.start_ms as f64,
            state.end_ms.max(state.now_ms()) as f64,
        );
        let live: Vec<(f64, f64)> = live
            .between(since, now)
            .into_iter()
            .map(|(at, v)| (at, v * compare.scale + compare.offset))
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let poll = self
            .historian_spec(connection)
            .and_then(|spec| spec.latest_poll_ms)
            .unwrap_or(HistorianSpec::DEFAULT_LATEST_POLL_MS) as f64;
        Some(compare_stats(
            &stored.between(since, now),
            &live,
            compare.tolerance,
            since,
            now,
            poll,
        ))
    }

    // ── Export ────────────────────────────────────────────────────────────

    /// Export CSV (Pro): the picked tags over the range, raw or the step in view, with a column in
    /// this computer's zone.
    pub fn historian_export(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if !self.historian_allows(HistorianLimit::Export, cx) {
            return;
        }
        let Some(state) = self.historian.states.get(&connection) else {
            return;
        };
        if state.picked.is_empty() {
            self.show_toast("Pick the tags to export first", true, cx);
            return;
        }
        let name = self.workspace.connection(connection).map_or_else(
            || "history".to_owned(),
            |saved| super::serial::file_stem(&saved.name),
        );
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let directory = home
            .as_ref()
            .map(|home| home.join("Documents"))
            .filter(|documents| documents.is_dir())
            .or(home)
            .unwrap_or_else(std::env::temp_dir);
        let stamp = local_time(state.start_ms, false).replace([':', ' '], "-");
        let suggested = format!("{name} {stamp}.csv");
        let answer = cx.prompt_for_new_path(&directory, Some(suggested.as_str()));
        cx.spawn(async move |this, cx| {
            let picked = answer.await;
            let _ = this.update(cx, |model, cx| match picked {
                Ok(Ok(Some(path))) => model.historian_export_to(connection, path, cx),
                Ok(Err(error)) => {
                    model.show_toast(format!("The save panel failed: {error}"), true, cx);
                }
                Ok(Ok(None)) | Err(_) => {}
            });
        })
        .detach();
    }

    fn historian_export_to(
        &mut self,
        connection: ConnectionId,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        self.historian.next_read += 1;
        let id = self.historian.next_read;
        let mode = if state.mode == ReadMode::Step {
            HistorianReadMode::Buckets {
                max: u32::try_from((state.span_ms() / state.step_ms.max(1)).max(1))
                    .unwrap_or(u32::MAX),
            }
        } else {
            HistorianReadMode::Raw {
                seed: false,
                row_cap: None,
            }
        };
        let path = path.to_string_lossy().into_owned();
        // The export takes the read slot: a running read stops, and reads wait for it.
        state.running = None;
        state.queue.clear();
        state.progress = None;
        state.export = Some(ExportJob {
            id,
            path: path.clone(),
            rows: 0,
            progress: (0, 1),
            result: None,
        });
        let request = HistorianRequest::Export {
            id,
            tags: state.picked.clone(),
            start_ms: state.start_ms,
            end_ms: state.end_ms,
            mode,
            path,
            zone: Some("local".to_owned()),
        };
        self.historian_send(connection, request);
        cx.notify();
    }

    pub fn historian_cancel_export(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let Some(job) = self
            .historian
            .states
            .get_mut(&connection)
            .and_then(|state| state.export.take())
        else {
            return;
        };
        if job.result.is_none() {
            self.historian_send(connection, HistorianRequest::Cancel { id: job.id });
        }
        cx.notify();
    }

    // ── Tag sets ──────────────────────────────────────────────────────────

    pub fn historian_toggle_sets(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if !self.historian_allows(HistorianLimit::TagSets, cx) {
            return;
        }
        if let Some(state) = self.historian.states.get_mut(&connection) {
            state.sets_open = !state.sets_open;
            self.historian.target = Some(connection);
            cx.notify();
        }
    }

    fn historian_update_sets(
        &mut self,
        connection: ConnectionId,
        change: impl FnOnce(&mut Vec<HistorianTagSet>),
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self.workspace.connection(connection) else {
            return;
        };
        if self.connection_locked(saved) {
            self.show_toast("Only its creator can change a team connection", true, cx);
            return;
        }
        let name = saved.name.clone();
        let SessionSpec::HistorianClient(mut spec) = saved.spec.clone() else {
            return;
        };
        change(&mut spec.tag_sets);
        self.workspace
            .update_connection(connection, name, SessionSpec::HistorianClient(spec));
        self.save(cx);
        cx.notify();
    }

    /// Saves the picked tags under the name typed (Pro).
    pub fn historian_save_set(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = self.historian.target else {
            return;
        };
        if !self.historian_allows(HistorianLimit::TagSets, cx) {
            return;
        }
        let Some(tags) = self
            .historian
            .states
            .get(&connection)
            .map(|state| state.picked.clone())
            .filter(|tags| !tags.is_empty())
        else {
            self.show_toast("Pick tags to save as a set first", true, cx);
            return;
        };
        let typed = self.historian.set_name.read(cx).value().trim().to_owned();
        let count = self
            .historian_spec(connection)
            .map_or(0, |spec| spec.tag_sets.len());
        let name = if typed.is_empty() {
            format!("Set {}", count + 1)
        } else {
            typed
        };
        self.historian_update_sets(
            connection,
            move |sets| {
                sets.retain(|set| set.name != name);
                sets.push(HistorianTagSet { name, tags });
            },
            cx,
        );
        self.historian
            .set_name
            .update(cx, |input, cx| input.set_text("", cx));
    }

    pub fn historian_load_set(
        &mut self,
        connection: ConnectionId,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.historian_allows(HistorianLimit::TagSets, cx) {
            return;
        }
        let Some(set) = self
            .historian_spec(connection)
            .and_then(|spec| spec.tag_sets.get(index).cloned())
        else {
            return;
        };
        let Some(state) = self.historian.states.get_mut(&connection) else {
            return;
        };
        state.picked = set.tags.into_iter().take(PRO_TAGS).collect();
        state.series.clear();
        state.rows.clear();
        state.compare = None;
        state.sets_open = false;
        let tags = state.picked.clone();
        self.historian_send(connection, HistorianRequest::Pick { tags });
        self.historian_read(connection, cx);
        cx.notify();
    }

    pub fn historian_delete_set(
        &mut self,
        connection: ConnectionId,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        self.historian_update_sets(
            connection,
            move |sets| {
                if index < sets.len() {
                    sets.remove(index);
                }
            },
            cx,
        );
    }

    // ── Demo ──────────────────────────────────────────────────────────────

    /// The built-in demo historian, connected, with three tags picked.
    pub fn start_historian_demo(&mut self, cx: &mut Context<Self>) -> Option<ConnectionId> {
        self.start_historian_demo_at(None, cx)
    }

    /// [`AppModel::start_historian_demo`] with the demo's clock stopped at `end_ms` (screenshots).
    pub fn start_historian_demo_at(
        &mut self,
        end_ms: Option<i64>,
        cx: &mut Context<Self>,
    ) -> Option<ConnectionId> {
        let mut spec = HistorianSpec::demo();
        spec.demo_end_ms = end_ms;
        self.start_historian_demo_with(spec, cx)
    }

    /// The demo historian of `spec` (its folder and clock), connected, with three tags picked.
    pub fn start_historian_demo_with(
        &mut self,
        spec: HistorianSpec,
        cx: &mut Context<Self>,
    ) -> Option<ConnectionId> {
        let end_ms = spec.demo_end_ms;
        let connection = self.workspace.add_connection(
            "Demo historian",
            SessionSpec::HistorianClient(Box::new(spec)),
        );
        self.workspace.open(connection);
        self.connect(connection, cx);
        let state = self
            .historian
            .states
            .entry(connection)
            .or_insert_with(|| HistorianState::new(end_ms));
        // Keyed as the Ignition driver keys them: `<driver id>:<tag path>`.
        for (path, data_type) in [
            ("Line1/Pump1/Pressure", HistorianType::Float),
            ("Line1/Tank1/Level", HistorianType::Float),
            ("Line1/Pump1/Running", HistorianType::Int),
        ] {
            state.picked.push(HistorianTag {
                key: format!("1:{path}"),
                path: path.to_owned(),
                data_type,
                unit: None,
                source: Some("demo-gateway/default".to_owned()),
                retired: false,
            });
        }
        self.save(cx);
        Some(connection)
    }
}

/// A chart chunk: replaces the tag's line on its first chunk of the read.
fn apply_chart(state: &mut HistorianState, index: usize, rows: HistorianRows) {
    let start_ms = state.start_ms;
    let (Some(series), Some(seen)) = (state.series.get(index), state.seen.get_mut(index)) else {
        return;
    };
    if !*seen {
        series.clear();
        *seen = true;
        if let Some(spacing) = state.spacing.get_mut(index) {
            *spacing = (f64::NEG_INFINITY, f64::INFINITY);
        }
    }
    let Some(spacing) = state.spacing.get_mut(index) else {
        return;
    };
    // A gap: the next time is more than three steps (the smallest spacing so far) after the last.
    let mut gap_before = |at: f64| -> bool {
        let (last, step) = *spacing;
        let gap = at - last;
        let broken =
            last.is_finite() && step.is_finite() && gap > 3.0 * step.max(1000.0) && gap > 0.0;
        if last.is_finite() && gap > 0.0 {
            spacing.1 = spacing.1.min(gap);
        }
        spacing.0 = at;
        broken
    };
    match rows {
        HistorianRows::Samples(samples) => {
            for HistorianSample {
                at_ms, value, good, ..
            } in samples
            {
                // The seed (the last row before the range) is the value in force at its start: a
                // historian that logs on change (Ignition) may have no row in a short range.
                #[allow(clippy::cast_precision_loss)]
                let at = at_ms.max(start_ms) as f64;
                let value = match value {
                    HistorianValue::Number(v) if good => v,
                    HistorianValue::Number(_) | HistorianValue::Null => f64::NAN,
                    HistorianValue::Text(_) | HistorianValue::Time(_) => continue,
                };
                if gap_before(at) {
                    series.push(at, f64::NAN);
                }
                series.push(at, value);
            }
        }
        HistorianRows::Buckets(buckets) => {
            // Buckets break where whole buckets are missing (by their starts), not inside one.
            // Each draws its low and high, in the order the line is heading.
            let mut previous = f64::NAN;
            for HistorianBucket {
                start_ms,
                lo,
                hi,
                mean,
                count,
                first_at,
                last_at,
                ..
            } in buckets
            {
                #[allow(clippy::cast_precision_loss)]
                let (start, first, last) = (start_ms as f64, first_at as f64, last_at as f64);
                if gap_before(start) {
                    series.push(first, f64::NAN);
                }
                let (a, b) = if mean < previous { (hi, lo) } else { (lo, hi) };
                series.push(first, a);
                if count > 1 && last > first {
                    series.push(last, b);
                }
                previous = mean;
            }
        }
    }
}

/// A table chunk: rows in time order.
fn apply_table(state: &mut HistorianState, tag: u32, rows: HistorianRows) {
    match rows {
        HistorianRows::Samples(samples) => {
            for sample in samples {
                state.rows.push(TableRow {
                    at_ms: sample.at_ms,
                    tag,
                    value: value_text(&sample.value),
                    good: sample.good,
                    quality: sample
                        .quality
                        .unwrap_or_else(|| if sample.good { "Good" } else { "Bad" }.to_owned()),
                });
            }
        }
        HistorianRows::Buckets(buckets) => {
            for bucket in buckets {
                state.rows.push(TableRow {
                    at_ms: bucket.start_ms,
                    tag,
                    value: vt_ui::chart::format_value(bucket.mean),
                    good: bucket.not_good.unwrap_or(0) == 0,
                    quality: format!(
                        "{} · {}…{}",
                        bucket.count,
                        vt_ui::chart::format_value(bucket.lo),
                        vt_ui::chart::format_value(bucket.hi)
                    ),
                });
            }
        }
    }
    state.rows.sort_by_key(|row| (row.at_ms, row.tag));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(path: &str, source: &str) -> HistorianTag {
        HistorianTag {
            key: format!("{source}:{path}"),
            path: path.to_owned(),
            data_type: HistorianType::Float,
            unit: None,
            source: Some(source.to_owned()),
            retired: false,
        }
    }

    #[test]
    fn community_reads_three_tags_of_the_last_week() {
        let now = 1_796_428_800_000;
        assert_eq!(read_limit(3, now - COMMUNITY_SPAN_MS, now), None);
        assert_eq!(read_limit(4, now - HOUR, now), Some(HistorianLimit::Tags));
        // The "7 d" preset made a moment before the check still passes.
        assert_eq!(read_limit(1, now - COMMUNITY_SPAN_MS - 2_000, now), None);
        assert_eq!(
            read_limit(1, now - COMMUNITY_SPAN_MS - COMMUNITY_GRACE_MS - 1, now),
            Some(HistorianLimit::Range)
        );
        assert_eq!(
            read_limit(1, now - 8 * DAY, now),
            Some(HistorianLimit::Range)
        );
    }

    #[test]
    fn the_tag_tree_opens_folder_by_folder() {
        let tags = vec![
            tag("Line1/Pump1/Pressure", "gw/default"),
            tag("Line1/Pump1/Running", "gw/default"),
            tag("Line1/Tank1/Level", "gw/default"),
            tag("Utility/Air", "gw/default"),
        ];
        let closed = tree_rows(&tags, &BTreeSet::new());
        assert_eq!(closed.len(), 2, "{closed:?}");
        let open: BTreeSet<String> = ["Line1".to_owned(), "Line1/Pump1".to_owned()].into();
        let rows = tree_rows(&tags, &open);
        let names: Vec<String> = rows
            .iter()
            .map(|row| match row {
                TreeRow::Folder { name, depth, .. } => format!("{depth}+{name}"),
                TreeRow::Tag { name, depth, .. } => format!("{depth} {name}"),
            })
            .collect();
        assert_eq!(
            names,
            [
                "0+Line1",
                "1+Pump1",
                "2 Pressure",
                "2 Running",
                "1+Tank1",
                "0+Utility"
            ]
        );
        // Several gateways: each is a top folder.
        let two = vec![tag("A/x", "gw1/default"), tag("A/y", "gw2/default")];
        let rows = tree_rows(&two, &BTreeSet::new());
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn compare_holds_the_stored_value_until_the_next_row() {
        // Stored every 10 s; live every second, 0.05 off, then a jump the historian follows 2 s late.
        let stored: Vec<(f64, f64)> = vec![(0.0, 1.0), (10_000.0, 1.0), (12_000.0, 5.0)];
        let mut live: Vec<(f64, f64)> = (0..10).map(|s| (f64::from(s) * 1000.0, 1.05)).collect();
        live.extend((10..15).map(|s| (f64::from(s) * 1000.0, 5.0)));
        let stats = compare_stats(&stored, &live, 0.1, 0.0, 14_000.0, 5_000.0);
        assert_eq!(stats.compared, 15);
        // 10 s and 11 s still hold 1.0 against a live 5.0.
        assert!((stats.max_abs.unwrap() - 4.0).abs() < 1e-9);
        let within = stats.within.unwrap();
        assert!((within - 13.0 * 100.0 / 15.0).abs() < 1e-9, "{within}");
        assert_eq!(stats.changes, 2);
        assert_eq!(stats.stored, 3);
        assert_eq!(stats.lag_ms, Some(2000.0));
        assert!(!stats.stale);
    }

    #[test]
    fn compare_warns_when_the_historian_stops_storing() {
        let stored = vec![(0.0, 1.0)];
        let live: Vec<(f64, f64)> = (0..60)
            .map(|s| (f64::from(s) * 1000.0, f64::from(s)))
            .collect();
        let stats = compare_stats(&stored, &live, 0.5, 0.0, 60_000.0, 5_000.0);
        assert!(stats.stale);
        assert_eq!(stats.lag_ms, None);
        assert_eq!(
            compare_stats(&stored, &[], 0.5, 0.0, 1.0, 5_000.0),
            CompareStats::default()
        );
    }

    #[test]
    fn chart_chunks_replace_the_line_and_break_at_gaps() {
        let mut state = HistorianState::new(Some(100_000_000));
        state.start_ms = 0;
        state.picked = vec![tag("A", "s")];
        state.series = vec![History::new(100)];
        state.series[0].push(1.0, 99.0);
        state.spacing = vec![(f64::NEG_INFINITY, f64::INFINITY)];
        state.seen = vec![false];
        let sample = |at_ms: i64, v: f64| HistorianSample {
            at_ms,
            value: HistorianValue::Number(v),
            good: true,
            quality: None,
        };
        apply_chart(
            &mut state,
            0,
            HistorianRows::Samples(vec![
                sample(0, 1.0),
                sample(10_000, 2.0),
                sample(20_000, 3.0),
                // A minute with nothing stored.
                sample(80_000, 4.0),
            ]),
        );
        let points = state.series[0].between(0.0, 1e9);
        assert_eq!(points.len(), 5, "{points:?}");
        assert!(points[3].1.is_nan());
        assert_eq!(points[4], (80_000.0, 4.0));
    }

    #[test]
    fn the_seed_is_drawn_at_the_start_of_the_range() {
        // Ignition logs on change: a pump state stored 9 minutes before a 15-minute range starts and
        // not since. Its seed holds from the range's start, with no gap after it.
        let mut state = HistorianState::new(Some(100_000_000));
        state.start_ms = 99_100_000;
        state.picked = vec![tag("Run", "s")];
        state.series = vec![History::new(100)];
        state.spacing = vec![(f64::NEG_INFINITY, f64::INFINITY)];
        state.seen = vec![false];
        let sample = |at_ms: i64, v: f64| HistorianSample {
            at_ms,
            value: HistorianValue::Number(v),
            good: true,
            quality: None,
        };
        apply_chart(
            &mut state,
            0,
            HistorianRows::Samples(vec![sample(98_560_000, 1.0), sample(99_400_000, 0.0)]),
        );
        let points = state.series[0].between(0.0, 1e9);
        assert_eq!(points, vec![(99_100_000.0, 1.0), (99_400_000.0, 0.0)]);
    }

    #[test]
    fn local_times_parse_back() {
        let at = parse_local("2026-12-05 11:04", 0).expect("parse");
        assert_eq!(local_time(at, false), "2026-12-05 11:04");
        let later = parse_local("12:30", at).expect("time only");
        assert_eq!(local_time(later, false), "2026-12-05 12:30");
        assert_eq!(parse_local("soon", at), None);
        assert!(zone_label().starts_with("UTC"));
    }
}
