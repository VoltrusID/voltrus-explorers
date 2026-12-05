//! Wire types shared by every driver. Plain data, no app types.

/// What a tag stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataType {
    Int,
    Float,
    Bool,
    Text,
    /// A date/time value, as epoch milliseconds.
    Time,
}

impl DataType {
    /// Whether buckets (min / max / mean) make sense for it.
    pub fn numeric(self) -> bool {
        matches!(self, DataType::Int | DataType::Float | DataType::Bool)
    }
}

/// One tag as a driver identifies it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TagRef {
    /// The driver's own key for reads (for Ignition `<drvid>:<tagpath>`). Opaque to callers.
    pub key: String,
    /// The path shown to people.
    pub path: String,
    pub data_type: DataType,
    pub unit: Option<String>,
    /// Where it comes from (for Ignition `gateway/provider`).
    pub source: Option<String>,
    /// No longer stored (Ignition: every id of the path is retired).
    pub retired: bool,
}

/// A stored value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    /// Epoch milliseconds (UTC).
    Time(i64),
}

impl Value {
    /// The value as a number for charts (`None` for text, time and null).
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(v) => Some(*v as f64),
            Value::Float(v) => Some(*v),
            Value::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
            Value::Null | Value::Text(_) | Value::Time(_) => None,
        }
    }
}

/// The quality code as the historian stored it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawQuality {
    /// The source has no quality column.
    None,
    Code(i64),
    Text(String),
}

/// A sample's quality: the driver's Good/Bad verdict plus the raw code, which the table shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quality {
    pub good: bool,
    pub raw: RawQuality,
}

impl Quality {
    pub const GOOD_NO_CODE: Quality = Quality {
        good: true,
        raw: RawQuality::None,
    };
}

/// One stored sample.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub at_ms: i64,
    pub value: Value,
    pub quality: Quality,
}

/// One time bucket of a numeric tag.
#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    /// Bucket start (a multiple of the bucket size since the epoch).
    pub start_ms: i64,
    pub lo: f64,
    pub hi: f64,
    /// Plain mean of the stored samples (not time-weighted).
    pub mean: f64,
    pub count: u64,
    /// Samples whose quality is not Good (`None` when the source has no quality).
    pub not_good: Option<u64>,
    pub first_at: i64,
    pub last_at: i64,
}

/// What a chunk carries.
#[derive(Debug, Clone, PartialEq)]
pub enum ChunkData {
    Samples(Vec<Sample>),
    Buckets(Vec<Bucket>),
}

impl ChunkData {
    pub fn len(&self) -> usize {
        match self {
            ChunkData::Samples(s) => s.len(),
            ChunkData::Buckets(b) => b.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// How far a read is: `done` of `total` steps (Ignition: partitions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub done: u32,
    pub total: u32,
}

/// Part of one tag's result.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    /// Index into [`ReadRequest::tags`].
    pub tag: usize,
    pub data: ChunkData,
    pub progress: Progress,
}

/// A history read.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadRequest {
    pub tags: Vec<TagRef>,
    /// Inclusive.
    pub start_ms: i64,
    /// Exclusive.
    pub end_ms: i64,
    /// Also return each tag's value in force at `start_ms` (its last sample before the range), so a
    /// line doesn't begin with a gap. Raw reads only.
    pub seed: bool,
    /// Stop after this many rows in total and report the read as truncated.
    pub row_cap: Option<u64>,
}

/// How a read ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReadSummary {
    /// Samples (or buckets) delivered, seeds included.
    pub rows: u64,
    /// The row cap was reached, or the sink stopped the read.
    pub truncated: bool,
}

/// A tag search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    /// `LIKE` pattern, case-insensitive (`%pump%`).
    pub pattern: String,
    pub include_retired: bool,
    pub limit: u32,
}

impl SearchQuery {
    /// Tags whose path contains `text`, with `%`, `_` and `\` in it taken literally.
    pub fn contains(text: &str) -> Self {
        let mut pattern = String::from("%");
        for c in text.chars() {
            if matches!(c, '%' | '_' | '\\') {
                pattern.push('\\');
            }
            pattern.push(c);
        }
        pattern.push('%');
        SearchQuery {
            pattern,
            include_retired: false,
            limit: crate::SEARCH_LIMIT,
        }
    }
}

/// The result of a browse.
#[derive(Debug, Clone, PartialEq)]
pub enum Browse {
    All(Vec<TagRef>),
    /// More active tags than [`crate::BROWSE_LIMIT`]: search only.
    TooMany(u64),
}

/// What "Test connection" shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HistorianInfo {
    /// The database server, e.g. `PostgreSQL 16.4`.
    pub server: String,
    /// The schema found, e.g. `Ignition SQL historian`.
    pub schema: String,
    pub tag_count: u64,
    /// Oldest and newest stored time, when known.
    pub span_ms: Option<(i64, i64)>,
    /// Further findings as label/value pairs (drivers and providers, partition count, ...).
    pub details: Vec<(String, String)>,
}
