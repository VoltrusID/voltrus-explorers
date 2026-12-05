//! TimescaleDB and plain PostgreSQL tables the user maps: narrow (one row per sample) or wide (one
//! numeric column per tag).
//!
//! On connect the driver reads the table's columns from `information_schema`, checks the mapping
//! against them, works out how the time column stores time, and whether TimescaleDB is installed.
//! Buckets use `time_bucket` with TimescaleDB, `date_bin` on PostgreSQL 14+, and `date_trunc` (or
//! epoch arithmetic for odd sizes) before that. Integer epoch columns use integer division.

pub mod sql;

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;

use crate::db::pg::{PgConfig, PgDb};
use crate::db::{Cell, Db, Dialect, StatementObserver, query_all, valid_ident};
use crate::types::*;
use crate::{BROWSE_LIMIT, CHUNK_SAMPLES, CancelHandle, ChunkSink, Error, Historian, Result};
use sql::{BucketFn, Ident, Layout, Source, TagKind, Tags, TimeKind};

/// How far back latest values and tag discovery look by default: 7 days.
pub const RECENT_MS: i64 = 7 * 86_400_000;
/// Tag discovery without a tag table stops after this many distinct tags.
pub const DISTINCT_TAG_CAP: u32 = 10_000;

/// A table, by schema and name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRef {
    pub schema: String,
    pub name: String,
}

impl TableRef {
    pub fn new(schema: impl Into<String>, name: impl Into<String>) -> Self {
        TableRef {
            schema: schema.into(),
            name: name.into(),
        }
    }
}

/// Quality column of a narrow table: values listed in `good` (compared as text) are Good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityMapping {
    pub column: String,
    pub good: Vec<String>,
}

/// A table naming the tag ids of a narrow table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagTable {
    pub table: TableRef,
    pub id: String,
    pub name: String,
    pub unit: Option<String>,
}

/// The shape of the mapped table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    Narrow {
        tag: String,
        value: String,
        quality: Option<QualityMapping>,
        tag_table: Option<TagTable>,
    },
    /// The tags are numeric columns: these, or every numeric column but the time when empty.
    Wide { columns: Vec<String> },
}

/// Unit of an integer time column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EpochUnit {
    Seconds,
    #[default]
    Millis,
}

/// What the user mapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    pub table: TableRef,
    pub time: String,
    pub shape: Shape,
    /// The zone of a `timestamp without time zone` column (an IANA name, default UTC).
    pub zone: String,
    /// For an integer time column.
    pub epoch: EpochUnit,
    /// How far back latest values and tag discovery look (default [`RECENT_MS`]).
    pub recent_ms: i64,
}

impl Mapping {
    pub fn new(table: TableRef, time: impl Into<String>, shape: Shape) -> Self {
        Mapping {
            table,
            time: time.into(),
            shape,
            zone: "UTC".into(),
            epoch: EpochUnit::default(),
            recent_ms: RECENT_MS,
        }
    }
}

const NUMERIC_TYPES: [&str; 7] = [
    "smallint",
    "integer",
    "bigint",
    "real",
    "double precision",
    "numeric",
    "boolean",
];

fn ident(d: Dialect, name: &str, what: &str) -> Result<Ident> {
    if !valid_ident(name) {
        return Err(Error::Invalid(format!(
            "{what} {name:?}: only names of ASCII letters, digits and _ are supported"
        )));
    }
    Ok(Ident(d.quote(name)))
}

fn table_sql(d: Dialect, t: &TableRef) -> Result<String> {
    Ok(format!(
        "{}.{}",
        ident(d, &t.schema, "schema")?.0,
        ident(d, &t.name, "table")?.0
    ))
}

type Prepared = (Vec<String>, Vec<(Ident, bool)>, HashMap<String, Vec<usize>>);

/// A mapped time-series table.
pub struct TimeSeries {
    db: Box<dyn Db>,
    mapping: Mapping,
    source: Source,
    /// Wide: the tag columns (name, data type).
    wide_columns: Vec<(String, DataType)>,
    value_type: DataType,
    tag_table: Option<(String, Ident, Ident, Option<Ident>)>,
    timescale: Option<String>,
    hypertable: bool,
}

impl TimeSeries {
    /// Checks the mapping against the database and resolves it.
    pub async fn new(db: Box<dyn Db>, mapping: Mapping) -> Result<Self> {
        let d = db.dialect();
        let columns = column_types(db.as_ref(), &mapping.table).await?;
        if columns.is_empty() {
            return Err(Error::Schema(format!(
                "table {}.{} not found, or this login can't read it",
                mapping.table.schema, mapping.table.name
            )));
        }
        let type_of = |name: &str| -> Result<&str> {
            columns
                .iter()
                .find(|(c, _)| c == name)
                .map(|(_, t)| t.as_str())
                .ok_or_else(|| {
                    Error::Schema(format!("column {name:?} not in {}", mapping.table.name))
                })
        };
        let time_kind = match type_of(&mapping.time)? {
            "timestamp with time zone" => TimeKind::TimestampTz,
            "timestamp without time zone" => TimeKind::Timestamp,
            "bigint" | "integer" | "numeric" | "double precision" => match mapping.epoch {
                EpochUnit::Seconds => TimeKind::EpochSeconds,
                EpochUnit::Millis => TimeKind::EpochMillis,
            },
            other => {
                return Err(Error::Schema(format!(
                    "the time column {:?} is {other}",
                    mapping.time
                )));
            }
        };
        if time_kind == TimeKind::Timestamp
            && !mapping
                .zone
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_/+-:".contains(c))
        {
            return Err(Error::Invalid(format!(
                "not a time zone: {:?}",
                mapping.zone
            )));
        }
        let mut wide_columns = Vec::new();
        let mut value_type = DataType::Float;
        let mut tag_table = None;
        let layout = match &mapping.shape {
            Shape::Narrow {
                tag,
                value,
                quality,
                tag_table: tt,
            } => {
                let tag_kind = match type_of(tag)? {
                    "smallint" | "integer" | "bigint" => TagKind::Int,
                    "text" | "character varying" | "character" | "name" => TagKind::Text,
                    other => {
                        return Err(Error::Schema(format!("the tag column {tag:?} is {other}")));
                    }
                };
                let vt = type_of(value)?;
                value_type = data_type(vt);
                let quality = match quality {
                    Some(q) => {
                        type_of(&q.column)?;
                        Some((ident(d, &q.column, "column")?, q.good.clone()))
                    }
                    None => None,
                };
                if let Some(t) = tt {
                    if tag_kind != TagKind::Int {
                        return Err(Error::Invalid(
                            "a tag table needs an integer tag id column".into(),
                        ));
                    }
                    let cols = column_types(db.as_ref(), &t.table).await?;
                    for c in [Some(&t.id), Some(&t.name), t.unit.as_ref()]
                        .into_iter()
                        .flatten()
                    {
                        if !cols.iter().any(|(n, _)| n == c) {
                            return Err(Error::Schema(format!(
                                "column {c:?} not in {}",
                                t.table.name
                            )));
                        }
                    }
                    tag_table = Some((
                        table_sql(d, &t.table)?,
                        ident(d, &t.id, "column")?,
                        ident(d, &t.name, "column")?,
                        t.unit
                            .as_deref()
                            .map(|u| ident(d, u, "column"))
                            .transpose()?,
                    ));
                }
                Layout::Narrow {
                    tag: ident(d, tag, "column")?,
                    tag_kind,
                    value: ident(d, value, "column")?,
                    value_bool: vt == "boolean",
                    quality,
                }
            }
            Shape::Wide { columns: picked } => {
                for (name, ty) in &columns {
                    let numeric = NUMERIC_TYPES.contains(&ty.as_str());
                    let wanted = if picked.is_empty() {
                        numeric
                    } else {
                        picked.contains(name)
                    };
                    if wanted && name != &mapping.time {
                        if !numeric {
                            return Err(Error::Schema(format!(
                                "column {name:?} is {ty}, not a number"
                            )));
                        }
                        if valid_ident(name) {
                            wide_columns.push((name.clone(), data_type(ty)));
                        }
                    }
                }
                if let Some(missing) = picked
                    .iter()
                    .find(|p| !columns.iter().any(|(c, _)| c == *p))
                {
                    return Err(Error::Schema(format!(
                        "column {missing:?} not in {}",
                        mapping.table.name
                    )));
                }
                if wide_columns.is_empty() {
                    return Err(Error::Schema(format!(
                        "no numeric columns in {}",
                        mapping.table.name
                    )));
                }
                Layout::Wide
            }
        };
        let timescale = query_all(db.as_ref(), &sql::timescale_version())
            .await?
            .first()
            .and_then(|r| r[0].as_text().map(str::to_string));
        let hypertable = match &timescale {
            Some(_) => {
                let rows = query_all(
                    db.as_ref(),
                    &sql::is_hypertable(d, &mapping.table.schema, &mapping.table.name),
                )
                .await?;
                rows.first().and_then(|r| r[0].as_i64()).unwrap_or(0) > 0
            }
            None => false,
        };
        let bucket_fn = if timescale.is_some() {
            BucketFn::TimeBucket
        } else {
            let major = query_all(db.as_ref(), &sql::server_major()).await?;
            if major.first().and_then(|r| r[0].as_i64()).unwrap_or(0) >= 14 {
                BucketFn::DateBin
            } else {
                BucketFn::DateTrunc
            }
        };
        let source = Source {
            table: table_sql(d, &mapping.table)?,
            label: format!("{}.{}", mapping.table.schema, mapping.table.name),
            time: ident(d, &mapping.time, "column")?,
            time_kind,
            zone: mapping.zone.clone(),
            layout,
            bucket_fn,
        };
        Ok(TimeSeries {
            db,
            mapping,
            source,
            wide_columns,
            value_type,
            tag_table,
            timescale,
            hypertable,
        })
    }

    /// A mapped table on PostgreSQL / TimescaleDB.
    pub async fn connect_pg(
        config: &PgConfig,
        mapping: Mapping,
        observer: Option<StatementObserver>,
    ) -> Result<Self> {
        TimeSeries::new(Box::new(PgDb::connect(config, observer).await?), mapping).await
    }

    /// Overrides the bucket function (tests compare them on one server).
    pub fn set_bucket_fn(&mut self, f: BucketFn) {
        self.source.bucket_fn = f;
    }

    pub fn bucket_fn(&self) -> BucketFn {
        self.source.bucket_fn
    }

    /// The TimescaleDB version, when installed.
    pub fn timescale(&self) -> Option<&str> {
        self.timescale.as_deref()
    }

    fn since(&self) -> i64 {
        now_ms().saturating_sub(self.mapping.recent_ms)
    }

    fn wide_tag(&self, name: &str) -> TagRef {
        let data_type = self
            .wide_columns
            .iter()
            .find(|(c, _)| c == name)
            .map(|(_, t)| *t)
            .unwrap_or(DataType::Float);
        TagRef {
            key: name.to_string(),
            path: name.to_string(),
            data_type,
            unit: None,
            source: None,
            retired: false,
        }
    }

    fn narrow_tag(&self, key: String, path: String, unit: Option<String>) -> TagRef {
        TagRef {
            key,
            path,
            data_type: self.value_type,
            unit,
            source: None,
            retired: false,
        }
    }

    async fn find(&self, pattern: &str, max: u32) -> Result<Vec<TagRef>> {
        let d = self.db.dialect();
        if let Some((table, id, name, unit)) = &self.tag_table {
            let rows = query_all(
                self.db.as_ref(),
                &sql::tag_table_search(d, table, id, name, unit.as_ref(), pattern, max),
            )
            .await?;
            return Ok(rows
                .into_iter()
                .filter_map(|r| {
                    let key = r[0].as_text()?.to_string();
                    let path = r[1].as_text()?.to_string();
                    Some(self.narrow_tag(key, path, r[2].as_text().map(str::to_string)))
                })
                .collect());
        }
        match self
            .source
            .distinct_tags(d, pattern, self.since(), DISTINCT_TAG_CAP, max)
        {
            Some(stmt) => Ok(query_all(self.db.as_ref(), &stmt)
                .await?
                .into_iter()
                .filter_map(|r| {
                    r[0].as_text()
                        .map(|t| self.narrow_tag(t.to_string(), t.to_string(), None))
                })
                .collect()),
            None => Ok(self
                .wide_columns
                .iter()
                .filter(|(c, _)| like(pattern, c))
                .take(max as usize)
                .map(|(c, _)| self.wide_tag(c))
                .collect()),
        }
    }

    fn tags_arg<'a>(&self, keys: &'a [String], cols: &'a [(Ident, bool)]) -> Tags<'a> {
        match self.source.layout {
            Layout::Narrow { .. } => Tags::Keys(keys),
            Layout::Wide => Tags::Columns(cols, keys),
        }
    }

    /// The distinct keys of a read, their quoted columns (wide), and key → indexes into `tags`.
    fn prepare(&self, tags: &[TagRef]) -> Result<Prepared> {
        let d = self.db.dialect();
        let mut keys: Vec<String> = Vec::new();
        let mut index: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, t) in tags.iter().enumerate() {
            if matches!(self.source.layout, Layout::Wide)
                && !self.wide_columns.iter().any(|(c, _)| c == &t.key)
            {
                return Err(Error::Invalid(format!(
                    "{} is not a column of {}",
                    t.key, self.source.label
                )));
            }
            if !index.contains_key(&t.key) {
                keys.push(t.key.clone());
            }
            index.entry(t.key.clone()).or_default().push(i);
        }
        let cols = match self.source.layout {
            Layout::Wide => keys
                .iter()
                .map(|k| {
                    let boolean = self
                        .wide_columns
                        .iter()
                        .any(|(c, t)| c == k && *t == DataType::Bool);
                    Ok((ident(d, k, "column")?, boolean))
                })
                .collect::<Result<Vec<_>>>()?,
            Layout::Narrow { .. } => Vec::new(),
        };
        Ok((keys, cols, index))
    }

    fn quality(&self, cell: &Cell) -> Quality {
        let Layout::Narrow {
            quality: Some((_, good)),
            ..
        } = &self.source.layout
        else {
            return Quality::GOOD_NO_CODE;
        };
        match cell.as_text() {
            Some(text) => Quality {
                good: good.iter().any(|g| g == text),
                raw: text
                    .parse()
                    .map(RawQuality::Code)
                    .unwrap_or_else(|_| RawQuality::Text(text.to_string())),
            },
            None => Quality {
                good: false,
                raw: RawQuality::None,
            },
        }
    }

    /// Each tag's last sample before `before_ms`, looking back [`Mapping::recent_ms`].
    async fn seeds(&self, tags: &Tags<'_>, before_ms: i64) -> Result<Vec<(String, Sample)>> {
        let since = before_ms.saturating_sub(self.mapping.recent_ms);
        let stmt = self
            .source
            .latest(self.db.dialect(), tags, since, Some(before_ms));
        Ok(query_all(self.db.as_ref(), &stmt)
            .await?
            .iter()
            .filter_map(|r| self.sample(r))
            .collect())
    }

    /// A row of `tag, at, v, q`.
    fn sample(&self, row: &[Cell]) -> Option<(String, Sample)> {
        let tag = row.first()?.as_text()?.to_string();
        let at_ms = row.get(1)?.as_i64()?;
        let value = match row.get(2)? {
            Cell::Null => Value::Null,
            Cell::Int(v) => Value::Int(*v),
            Cell::Float(v) => Value::Float(*v),
            Cell::Bool(v) => Value::Bool(*v),
            Cell::Text(t) => Value::Text(t.clone()),
            Cell::Time(t) => Value::Time(*t),
            Cell::Other(t) => Value::Text(format!("({t})")),
        };
        Some((
            tag,
            Sample {
                at_ms,
                value,
                quality: self.quality(row.get(3)?),
            },
        ))
    }
}

fn data_type(pg: &str) -> DataType {
    match pg {
        "smallint" | "integer" | "bigint" => DataType::Int,
        "boolean" => DataType::Bool,
        "real" | "double precision" | "numeric" => DataType::Float,
        "timestamp with time zone" | "timestamp without time zone" | "date" => DataType::Time,
        _ => DataType::Text,
    }
}

async fn column_types(db: &dyn Db, table: &TableRef) -> Result<Vec<(String, String)>> {
    Ok(
        query_all(db, &sql::columns(db.dialect(), &table.schema, &table.name))
            .await?
            .into_iter()
            .filter_map(|r| Some((r[0].as_text()?.to_string(), r[1].as_text()?.to_string())))
            .collect(),
    )
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// SQL `LIKE`, case-insensitive, with `\` escaping, for wide column names.
pub fn like(pattern: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some(('%', rest)) => (0..=t.len()).any(|i| go(rest, &t[i..])),
            Some(('_', rest)) => !t.is_empty() && go(rest, &t[1..]),
            Some(('\\', rest)) if !rest.is_empty() => {
                !t.is_empty() && t[0] == rest[0] && go(&rest[1..], &t[1..])
            }
            Some((c, rest)) => !t.is_empty() && t[0] == *c && go(rest, &t[1..]),
        }
    }
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    go(&p, &t)
}

fn check_range(req: &ReadRequest) -> Result<()> {
    if req.end_ms <= req.start_ms {
        return Err(Error::Invalid("the range ends before it starts".into()));
    }
    Ok(())
}

#[async_trait]
impl Historian for TimeSeries {
    async fn info(&self) -> Result<HistorianInfo> {
        let d = self.db.dialect();
        let server = self.db.server_version().await?;
        let span = query_all(self.db.as_ref(), &self.source.span(d)).await?;
        let span_ms = span.first().and_then(|r| r[0].as_i64().zip(r[1].as_i64()));
        let tag_count = match self.browse(false).await? {
            Browse::All(t) => t.len() as u64,
            Browse::TooMany(n) => n,
        };
        let shape = match &self.mapping.shape {
            Shape::Narrow { .. } => "narrow",
            Shape::Wide { .. } => "wide",
        };
        let schema = match (&self.timescale, self.hypertable) {
            (Some(_), true) => format!("TimescaleDB hypertable {} ({shape})", self.source.label),
            _ => format!("PostgreSQL table {} ({shape})", self.source.label),
        };
        let mut details = Vec::new();
        if let Some(v) = &self.timescale {
            details.push(("TimescaleDB".to_string(), v.clone()));
        }
        details.push((
            "Buckets".to_string(),
            match self.source.bucket_fn {
                BucketFn::TimeBucket => "time_bucket",
                BucketFn::DateBin => "date_bin",
                BucketFn::DateTrunc => "date_trunc",
            }
            .to_string(),
        ));
        if matches!(
            self.mapping.shape,
            Shape::Narrow {
                tag_table: None,
                ..
            }
        ) {
            details.push((
                "Tags".to_string(),
                format!(
                    "found in the last {} days (no tag table)",
                    self.mapping.recent_ms / 86_400_000
                ),
            ));
        }
        Ok(HistorianInfo {
            server,
            schema,
            tag_count,
            span_ms,
            details,
        })
    }

    async fn search(&self, query: &SearchQuery) -> Result<Vec<TagRef>> {
        self.find(&query.pattern, query.limit).await
    }

    async fn browse(&self, _include_retired: bool) -> Result<Browse> {
        let max = u32::try_from(BROWSE_LIMIT).unwrap_or(u32::MAX);
        Ok(Browse::All(self.find("%", max).await?))
    }

    async fn read_raw(&self, req: &ReadRequest, sink: &mut dyn ChunkSink) -> Result<ReadSummary> {
        check_range(req)?;
        let d = self.db.dialect();
        let (keys, cols, index) = self.prepare(&req.tags)?;
        let mut summary = ReadSummary::default();
        if keys.is_empty() {
            return Ok(summary);
        }
        let progress = Progress { done: 1, total: 1 };
        let tags = self.tags_arg(&keys, &cols);
        let mut emitted_seed = 0u64;
        if req.seed {
            for (key, sample) in self.seeds(&tags, req.start_ms).await? {
                for &tag in index.get(&key).into_iter().flatten() {
                    emitted_seed += 1;
                    let chunk = Chunk {
                        tag,
                        data: ChunkData::Samples(vec![sample.clone()]),
                        progress: Progress { done: 0, total: 1 },
                    };
                    if sink.chunk(chunk).is_break() {
                        return Ok(ReadSummary {
                            rows: emitted_seed,
                            truncated: true,
                        });
                    }
                }
            }
        }
        summary.rows = emitted_seed;
        let remaining = req.row_cap.map(|cap| cap.saturating_sub(summary.rows));
        if remaining == Some(0) {
            summary.truncated = true;
            return Ok(summary);
        }
        let stmt = self
            .source
            .raw(d, &tags, req.start_ms, req.end_ms, remaining.map(|r| r + 1));
        let mut taken = 0u64;
        let mut stop = false;
        let mut buf: Option<(String, Vec<Sample>)> = None;
        let flush =
            |key: String, samples: Vec<Sample>, sink: &mut dyn ChunkSink| -> ControlFlow<()> {
                let targets = index.get(&key).cloned().unwrap_or_default();
                for tag in targets {
                    sink.chunk(Chunk {
                        tag,
                        data: ChunkData::Samples(samples.clone()),
                        progress,
                    })?;
                }
                ControlFlow::Continue(())
            };
        self.db
            .query(&stmt, &mut |row| {
                if remaining.is_some_and(|r| taken >= r) {
                    summary.truncated = true;
                    return ControlFlow::Break(());
                }
                let Some((key, sample)) = self.sample(&row) else {
                    return ControlFlow::Continue(());
                };
                taken += 1;
                let full = buf
                    .as_ref()
                    .is_some_and(|(k, s)| *k != key || s.len() >= CHUNK_SAMPLES);
                if full
                    && let Some((k, s)) = buf.take()
                    && flush(k, s, sink).is_break()
                {
                    stop = true;
                    return ControlFlow::Break(());
                }
                buf.get_or_insert_with(|| (key, Vec::new())).1.push(sample);
                ControlFlow::Continue(())
            })
            .await?;
        summary.rows += taken;
        if !stop && let Some((k, s)) = buf.take() {
            stop = flush(k, s, sink).is_break();
        }
        if stop {
            summary.truncated = true;
        }
        Ok(summary)
    }

    async fn read_buckets(
        &self,
        req: &ReadRequest,
        bucket_ms: i64,
        sink: &mut dyn ChunkSink,
    ) -> Result<ReadSummary> {
        check_range(req)?;
        if bucket_ms <= 0 {
            return Err(Error::Invalid("the bucket size must be positive".into()));
        }
        if let Some(tag) = req.tags.iter().find(|t| !t.data_type.numeric()) {
            return Err(Error::Invalid(format!(
                "{} holds text or dates: read it raw",
                tag.path
            )));
        }
        let d = self.db.dialect();
        let (keys, cols, index) = self.prepare(&req.tags)?;
        let mut summary = ReadSummary::default();
        if keys.is_empty() {
            return Ok(summary);
        }
        let stmt = self.source.buckets(
            d,
            &self.tags_arg(&keys, &cols),
            req.start_ms,
            req.end_ms,
            bucket_ms,
        );
        let mut per_key: Vec<(String, Vec<Bucket>)> = Vec::new();
        for row in query_all(self.db.as_ref(), &stmt).await? {
            let Some(key) = row[0].as_text().map(str::to_string) else {
                continue;
            };
            let bucket = Bucket {
                start_ms: row[1].as_i64().unwrap_or(0),
                lo: row[2].as_f64().unwrap_or(f64::NAN),
                hi: row[3].as_f64().unwrap_or(f64::NAN),
                mean: row[4].as_f64().unwrap_or(f64::NAN),
                count: row[5]
                    .as_i64()
                    .and_then(|n| u64::try_from(n).ok())
                    .unwrap_or(0),
                not_good: row[6].as_i64().and_then(|n| u64::try_from(n).ok()),
                first_at: row[7].as_i64().unwrap_or(0),
                last_at: row[8].as_i64().unwrap_or(0),
            };
            match per_key.last_mut() {
                Some((k, list)) if *k == key => list.push(bucket),
                _ => per_key.push((key, vec![bucket])),
            }
        }
        let progress = Progress { done: 1, total: 1 };
        for (key, buckets) in per_key {
            for &tag in index.get(&key).into_iter().flatten() {
                for part in buckets.chunks(CHUNK_SAMPLES) {
                    summary.rows += part.len() as u64;
                    if sink
                        .chunk(Chunk {
                            tag,
                            data: ChunkData::Buckets(part.to_vec()),
                            progress,
                        })
                        .is_break()
                    {
                        summary.truncated = true;
                        return Ok(summary);
                    }
                }
            }
        }
        Ok(summary)
    }

    async fn latest(&self, tags: &[TagRef]) -> Result<Vec<(TagRef, Option<Sample>)>> {
        let d = self.db.dialect();
        let mut out: Vec<(TagRef, Option<Sample>)> =
            tags.iter().map(|t| (t.clone(), None)).collect();
        let (keys, cols, index) = self.prepare(tags)?;
        if keys.is_empty() {
            return Ok(out);
        }
        let stmt = self
            .source
            .latest(d, &self.tags_arg(&keys, &cols), self.since(), None);
        for row in query_all(self.db.as_ref(), &stmt).await? {
            if let Some((key, sample)) = self.sample(&row) {
                for &i in index.get(&key).into_iter().flatten() {
                    out[i].1 = Some(sample.clone());
                }
            }
        }
        Ok(out)
    }

    fn cancel_handle(&self) -> CancelHandle {
        self.db.cancel_handle()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_matches_as_sql_does() {
        assert!(like("%pump%", "Line1_PUMP3"));
        assert!(like("pump_", "pump1"));
        assert!(!like("pump_", "pump"));
        assert!(like("a\\_b", "a_b"));
        assert!(!like("a\\_b", "axb"));
        assert!(like("%", ""));
        assert!(!like("", "x"));
    }

    #[test]
    fn column_types_map() {
        assert_eq!(data_type("double precision"), DataType::Float);
        assert_eq!(data_type("bigint"), DataType::Int);
        assert_eq!(data_type("boolean"), DataType::Bool);
        assert_eq!(data_type("character varying"), DataType::Text);
    }
}
