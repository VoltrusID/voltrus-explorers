//! The Ignition SQL historian (8.1 and 8.3), on any [`Db`]: PostgreSQL, MySQL/MariaDB and SQL Server.
//!
//! Tags are keyed `<drvid>:<tagpath>`: one path on one gateway/provider, whatever ids it had over time.
//! A read resolves the ids alive in the range, finds the raw partitions, and reads up to three partitions
//! per statement, oldest first, so a long range arrives in natural pages with a cancel point between
//! statements.

pub mod sql;

use std::collections::HashMap;
use std::ops::ControlFlow;

use async_trait::async_trait;

use crate::bucket::BucketMerger;
use crate::db::DbConfig;
use crate::db::mssql::MssqlDb;
use crate::db::mysql::MysqlDb;
use crate::db::pg::{PgConfig, PgDb};
use crate::db::sqlite::SqliteDb;
use crate::db::{Cell, Db, Statement, StatementObserver, query_all};
use crate::types::*;
use crate::{BROWSE_LIMIT, CHUNK_SAMPLES, CancelHandle, ChunkSink, Error, Historian, Result};

/// Partitions per statement.
const PARTITIONS_PER_STATEMENT: usize = 3;
/// How far back the latest value looks, in partitions.
const LATEST_PARTITIONS: u32 = 24;
/// How far back a read's seed looks, in partitions. Ignition stores on change, and a gateway's
/// partitions can be minutes long, so a slow tag's value in force can be many partitions back; the
/// lookup stops at the first partition that has every tag's seed.
const SEED_PARTITIONS: u32 = 24;
/// The data table of a provider without partitioning (from the docs; not yet seen on a real system).
const UNPARTITIONED_TABLE: &str = "sqlth_1_data";
/// `sqlth_partitions.flags` bit: the partition holds no seed values.
const FLAG_NO_SEED: i64 = 1;

/// Connection-level choices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IgnitionOptions {
    /// Only this tag provider (`sqlth_drv.provider`); `None` for all.
    pub provider: Option<String>,
}

/// An Ignition SQL historian.
pub struct Ignition {
    db: Box<dyn Db>,
    options: IgnitionOptions,
}

impl Ignition {
    pub fn new(db: Box<dyn Db>, options: IgnitionOptions) -> Self {
        Ignition { db, options }
    }

    /// Ignition on PostgreSQL.
    pub async fn connect_pg(
        config: &PgConfig,
        options: IgnitionOptions,
        observer: Option<StatementObserver>,
    ) -> Result<Self> {
        Ok(Ignition::new(
            Box::new(PgDb::connect(config, observer).await?),
            options,
        ))
    }

    /// Ignition on MySQL 8 or MariaDB 10.2+.
    pub async fn connect_mysql(
        config: &DbConfig,
        options: IgnitionOptions,
        observer: Option<StatementObserver>,
    ) -> Result<Self> {
        Ok(Ignition::new(
            Box::new(MysqlDb::connect(config, observer).await?),
            options,
        ))
    }

    /// Ignition on SQL Server 2012+ (SQL logins).
    pub async fn connect_mssql(
        config: &DbConfig,
        options: IgnitionOptions,
        observer: Option<StatementObserver>,
    ) -> Result<Self> {
        Ok(Ignition::new(
            Box::new(MssqlDb::connect(config, observer).await?),
            options,
        ))
    }

    /// The demo historian ([`crate::demo`]) in `dir`, for the 30 days ending at `end_ms`; generated on
    /// first use.
    pub async fn open_demo(
        dir: &std::path::Path,
        end_ms: i64,
        statement_timeout: std::time::Duration,
        observer: Option<StatementObserver>,
    ) -> Result<Self> {
        let dir = dir.to_path_buf();
        let path = tokio::task::spawn_blocking(move || crate::demo::create(&dir, end_ms))
            .await
            .map_err(|e| Error::Connect(e.to_string()))??;
        Ok(Ignition::new(
            Box::new(SqliteDb::open(&path, statement_timeout, observer)?),
            IgnitionOptions::default(),
        ))
    }

    fn provider(&self) -> Option<&str> {
        self.options.provider.as_deref()
    }

    async fn rows(&self, stmt: &Statement) -> Result<Vec<Vec<Cell>>> {
        query_all(self.db.as_ref(), stmt).await
    }

    async fn tags(&self, stmt: &Statement) -> Result<Vec<TagRef>> {
        Ok(fold_tag_rows(&self.rows(stmt).await?))
    }

    /// For each driver: the ids of the requested tags alive in `[start, end)`.
    async fn plan(&self, tags: &[TagRef], start_ms: i64, end_ms: i64) -> Result<Vec<Group>> {
        let d = self.db.dialect();
        let mut by_driver: Vec<(i64, Vec<(String, usize)>)> = Vec::new();
        for (i, tag) in tags.iter().enumerate() {
            let (drvid, path) = parse_key(&tag.key)?;
            match by_driver.iter_mut().find(|(id, _)| *id == drvid) {
                Some((_, paths)) => paths.push((path.to_string(), i)),
                None => by_driver.push((drvid, vec![(path.to_string(), i)])),
            }
        }
        let mut groups = Vec::new();
        for (drvid, paths) in by_driver {
            let mut names: Vec<String> = paths.iter().map(|(p, _)| p.clone()).collect();
            names.sort();
            names.dedup();
            let mut group = Group {
                drvid,
                ids: Vec::new(),
                types: HashMap::new(),
            };
            for row in self
                .rows(&sql::ids(d, drvid, &names, start_ms, end_ms))
                .await?
            {
                let (Some(id), Some(path)) = (row[0].as_i64(), row[1].as_text()) else {
                    continue;
                };
                group.types.insert(id, row[2].as_i64().unwrap_or(1));
                for (_, tag) in paths.iter().filter(|(p, _)| p == path) {
                    group.ids.push((id, *tag));
                }
            }
            if !group.ids.is_empty() {
                groups.push(group);
            }
        }
        Ok(groups)
    }

    /// The raw data tables of a driver overlapping `[start, end)`, oldest first.
    async fn tables(&self, drvid: i64, start_ms: i64, end_ms: i64) -> Result<Vec<String>> {
        let d = self.db.dialect();
        let rows = self
            .rows(&sql::partitions(d, drvid, start_ms, end_ms))
            .await?;
        if rows.is_empty() {
            return self.unpartitioned(drvid).await;
        }
        rows.iter().map(|r| partition_name(&r[0])).collect()
    }

    /// Raw tables starting before `before_ms`, newest first, at most `max`.
    async fn tables_before(
        &self,
        drvid: i64,
        before_ms: i64,
        max: u32,
        seeds: bool,
    ) -> Result<Vec<String>> {
        let d = self.db.dialect();
        let rows = self
            .rows(&sql::partitions_before(d, drvid, before_ms, max))
            .await?;
        if rows.is_empty() {
            return self.unpartitioned(drvid).await;
        }
        rows.iter()
            .filter(|r| !seeds || r[3].as_i64().unwrap_or(0) & FLAG_NO_SEED == 0)
            .map(|r| partition_name(&r[0]))
            .collect()
    }

    async fn unpartitioned(&self, drvid: i64) -> Result<Vec<String>> {
        let d = self.db.dialect();
        let count = self.rows(&sql::partition_count(d, drvid)).await?;
        if count.first().and_then(|r| r[0].as_i64()).unwrap_or(0) > 0 {
            return Ok(Vec::new());
        }
        let exists = self
            .rows(&sql::tables_exist(d, &[UNPARTITIONED_TABLE]))
            .await?;
        Ok(match exists.first().map(|r| &r[0]) {
            Some(c) if c.truthy() => vec![UNPARTITIONED_TABLE.to_string()],
            _ => Vec::new(),
        })
    }

    /// The newest `t_stamp` in the newest raw partition (`None` when it is empty or unreadable).
    async fn newest_stamp(&self) -> Option<i64> {
        let d = self.db.dialect();
        let newest = self.rows(&sql::newest_partition(d)).await.ok()?;
        let table = partition_name(newest.first()?.first()?).ok()?;
        let rows = self.rows(&sql::max_stamp(d, &table)).await.ok()?;
        rows.first()?.first()?.as_i64()
    }

    /// Each tag's newest sample in the given tables (newest table first), for the ids still missing.
    async fn last_samples(
        &self,
        group: &Group,
        tables: &[String],
        before_ms: Option<i64>,
    ) -> Result<HashMap<usize, Sample>> {
        let d = self.db.dialect();
        let mut found: HashMap<usize, Sample> = HashMap::new();
        for table in tables {
            let missing: Vec<(i64, usize)> = group
                .ids
                .iter()
                .copied()
                .filter(|(_, tag)| !found.contains_key(tag))
                .collect();
            if missing.is_empty() {
                break;
            }
            for row in self
                .rows(&sql::last_before(d, table, &missing, before_ms))
                .await?
            {
                if let Some((tag, sample)) = sample_row(&row, &group.types) {
                    found.entry(tag).or_insert(sample);
                }
            }
        }
        Ok(found)
    }
}

/// The ids of one driver's tags in a read.
struct Group {
    drvid: i64,
    /// (tag id, index of its tag in the read)
    ids: Vec<(i64, usize)>,
    /// tag id → `datatype`
    types: HashMap<i64, i64>,
}

#[async_trait]
impl Historian for Ignition {
    async fn info(&self) -> Result<HistorianInfo> {
        let d = self.db.dialect();
        let server = self.db.server_version().await?;
        const TABLES: [&str; 4] = ["sqlth_te", "sqlth_scinfo", "sqlth_drv", "sqlth_partitions"];
        let exists = self.rows(&sql::tables_exist(d, &TABLES)).await?;
        let missing: Vec<&str> = TABLES
            .iter()
            .zip(exists.first().map(Vec::as_slice).unwrap_or(&[]))
            .filter(|(_, c)| !c.truthy())
            .map(|(t, _)| *t)
            .collect();
        if !missing.is_empty() || exists.is_empty() {
            return Err(Error::Schema(format!(
                "no Ignition SQL historian tables here ({} missing)",
                if missing.is_empty() {
                    TABLES.join(", ")
                } else {
                    missing.join(", ")
                }
            )));
        }
        let tag_count = self
            .rows(&sql::count_tags(d, self.provider(), false))
            .await?
            .first()
            .and_then(|r| r[0].as_i64())
            .unwrap_or(0)
            .max(0) as u64;
        let drivers: Vec<String> = self
            .rows(&sql::drivers(d))
            .await?
            .iter()
            // A gateway's own row (no provider) only owns its partitions: not a tag source.
            .filter_map(|r| {
                let name = r[1].as_text().unwrap_or("?");
                let provider = r[2].as_text().filter(|p| !p.is_empty())?;
                Some(format!("{name}/{provider}"))
            })
            .collect();
        let span = self.rows(&sql::partition_span(d)).await?;
        let (partitions, mut span_ms) = match span.first() {
            Some(r) => (r[0].as_i64().unwrap_or(0), r[1].as_i64().zip(r[2].as_i64())),
            None => (0, None),
        };
        // A partition's end is where it will end, so the newest one ends in the future (a month
        // ahead with monthly partitions): show its newest row instead.
        if let Some((first, last)) = span_ms
            && let Some(stamp) = self.newest_stamp().await
        {
            span_ms = Some((first, stamp.clamp(first, last)));
        }
        let mut details = vec![
            ("Gateways and providers".to_string(), drivers.join(", ")),
            ("Raw partitions".to_string(), partitions.to_string()),
        ];
        if let Some(p) = self.provider() {
            details.push(("Provider filter".to_string(), p.to_string()));
        }
        Ok(HistorianInfo {
            server,
            schema: "Ignition SQL historian".into(),
            tag_count,
            span_ms,
            details,
        })
    }

    async fn search(&self, query: &SearchQuery) -> Result<Vec<TagRef>> {
        let d = self.db.dialect();
        self.tags(&sql::search(
            d,
            &query.pattern,
            self.provider(),
            query.include_retired,
            query.limit,
        ))
        .await
    }

    async fn browse(&self, include_retired: bool) -> Result<Browse> {
        let d = self.db.dialect();
        let count = self
            .rows(&sql::count_tags(d, self.provider(), false))
            .await?
            .first()
            .and_then(|r| r[0].as_i64())
            .unwrap_or(0)
            .max(0) as u64;
        if count > BROWSE_LIMIT {
            return Ok(Browse::TooMany(count));
        }
        Ok(Browse::All(
            self.tags(&sql::browse(d, self.provider(), include_retired))
                .await?,
        ))
    }

    async fn read_raw(&self, req: &ReadRequest, sink: &mut dyn ChunkSink) -> Result<ReadSummary> {
        check_range(req)?;
        let d = self.db.dialect();
        let groups = self.plan(&req.tags, req.start_ms, req.end_ms).await?;
        let mut work = Vec::new();
        for g in &groups {
            work.push((g, self.tables(g.drvid, req.start_ms, req.end_ms).await?));
        }
        let total: usize = work
            .iter()
            .map(|(_, t)| t.len().div_ceil(PARTITIONS_PER_STATEMENT))
            .sum();
        let total = u32::try_from(total).unwrap_or(u32::MAX);
        let mut summary = ReadSummary::default();
        let mut done = 0u32;

        for (group, tables) in &work {
            if req.seed {
                let seed_tables = self
                    .tables_before(
                        group.drvid,
                        req.start_ms.saturating_add(1),
                        SEED_PARTITIONS,
                        true,
                    )
                    .await?;
                let mut seeds: Vec<(usize, Sample)> = self
                    .last_samples(group, &seed_tables, Some(req.start_ms))
                    .await?
                    .into_iter()
                    .collect();
                seeds.sort_by_key(|(tag, _)| *tag);
                for (tag, sample) in seeds {
                    summary.rows += 1;
                    let chunk = Chunk {
                        tag,
                        data: ChunkData::Samples(vec![sample]),
                        progress: Progress { done, total },
                    };
                    if sink.chunk(chunk).is_break() {
                        summary.truncated = true;
                        return Ok(summary);
                    }
                }
            }
            for batch in tables.chunks(PARTITIONS_PER_STATEMENT) {
                let remaining = req.row_cap.map(|cap| cap.saturating_sub(summary.rows));
                if remaining == Some(0) {
                    summary.truncated = true;
                    return Ok(summary);
                }
                let names: Vec<&str> = batch.iter().map(String::as_str).collect();
                let stmt = sql::raw(
                    d,
                    &names,
                    &group.ids,
                    req.start_ms,
                    req.end_ms,
                    remaining.map(|r| r + 1),
                );
                let progress = Progress {
                    done: done + 1,
                    total,
                };
                let mut taken = 0u64;
                let mut stop = false;
                let mut buf: Option<(usize, Vec<Sample>)> = None;
                self.db
                    .query(&stmt, &mut |row| {
                        if remaining.is_some_and(|r| taken >= r) {
                            summary.truncated = true;
                            return ControlFlow::Break(());
                        }
                        let Some((tag, sample)) = sample_row(&row, &group.types) else {
                            return ControlFlow::Continue(());
                        };
                        taken += 1;
                        let flush = match &buf {
                            Some((t, s)) => *t != tag || s.len() >= CHUNK_SAMPLES,
                            None => false,
                        };
                        if flush && let Some((t, samples)) = buf.take() {
                            let chunk = Chunk {
                                tag: t,
                                data: ChunkData::Samples(samples),
                                progress,
                            };
                            if sink.chunk(chunk).is_break() {
                                stop = true;
                                return ControlFlow::Break(());
                            }
                        }
                        buf.get_or_insert_with(|| (tag, Vec::new())).1.push(sample);
                        ControlFlow::Continue(())
                    })
                    .await?;
                summary.rows += taken;
                if !stop && let Some((t, samples)) = buf.take() {
                    let chunk = Chunk {
                        tag: t,
                        data: ChunkData::Samples(samples),
                        progress,
                    };
                    stop = sink.chunk(chunk).is_break();
                }
                done += 1;
                if stop || summary.truncated {
                    summary.truncated = true;
                    return Ok(summary);
                }
            }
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
        let groups = self.plan(&req.tags, req.start_ms, req.end_ms).await?;
        let mut work = Vec::new();
        for g in &groups {
            work.push((g, self.tables(g.drvid, req.start_ms, req.end_ms).await?));
        }
        let total: usize = work
            .iter()
            .map(|(_, t)| t.len().div_ceil(PARTITIONS_PER_STATEMENT))
            .sum();
        let total = u32::try_from(total).unwrap_or(u32::MAX);
        let mut summary = ReadSummary::default();
        let mut done = 0u32;
        let mut mergers: HashMap<usize, BucketMerger> = HashMap::new();

        let mut emit =
            |tag: usize, buckets: Vec<Bucket>, progress: Progress, summary: &mut ReadSummary| {
                if buckets.is_empty() {
                    return ControlFlow::Continue(());
                }
                summary.rows += buckets.len() as u64;
                sink.chunk(Chunk {
                    tag,
                    data: ChunkData::Buckets(buckets),
                    progress,
                })
            };

        for (group, tables) in &work {
            for batch in tables.chunks(PARTITIONS_PER_STATEMENT) {
                let names: Vec<&str> = batch.iter().map(String::as_str).collect();
                let stmt = sql::buckets(d, &names, &group.ids, req.start_ms, req.end_ms, bucket_ms);
                let mut per_tag: Vec<(usize, Vec<Bucket>)> = Vec::new();
                for row in self.rows(&stmt).await? {
                    let Some((tag, bucket)) = bucket_row(&row) else {
                        continue;
                    };
                    match per_tag.last_mut() {
                        Some((t, list)) if *t == tag => list.push(bucket),
                        _ => per_tag.push((tag, vec![bucket])),
                    }
                }
                done += 1;
                let progress = Progress { done, total };
                for (tag, list) in per_tag {
                    let complete = mergers.entry(tag).or_default().push(list);
                    if emit(tag, complete, progress, &mut summary).is_break() {
                        summary.truncated = true;
                        return Ok(summary);
                    }
                }
            }
        }
        let mut rest: Vec<(usize, Bucket)> = mergers
            .iter_mut()
            .filter_map(|(tag, m)| m.finish().map(|b| (*tag, b)))
            .collect();
        rest.sort_by_key(|(tag, _)| *tag);
        for (tag, bucket) in rest {
            if emit(tag, vec![bucket], Progress { done, total }, &mut summary).is_break() {
                summary.truncated = true;
                break;
            }
        }
        Ok(summary)
    }

    async fn latest(&self, tags: &[TagRef]) -> Result<Vec<(TagRef, Option<Sample>)>> {
        let mut out: Vec<(TagRef, Option<Sample>)> =
            tags.iter().map(|t| (t.clone(), None)).collect();
        for group in self.plan(tags, i64::MIN, i64::MAX).await? {
            let tables = self
                .tables_before(group.drvid, i64::MAX, LATEST_PARTITIONS, false)
                .await?;
            for (tag, sample) in self.last_samples(&group, &tables, None).await? {
                out[tag].1 = Some(sample);
            }
        }
        Ok(out)
    }

    fn cancel_handle(&self) -> CancelHandle {
        self.db.cancel_handle()
    }
}

fn check_range(req: &ReadRequest) -> Result<()> {
    if req.end_ms <= req.start_ms {
        return Err(Error::Invalid("the range ends before it starts".into()));
    }
    Ok(())
}

/// Splits a `<drvid>:<tagpath>` key.
pub fn parse_key(key: &str) -> Result<(i64, &str)> {
    key.split_once(':')
        .and_then(|(id, path)| Some((id.parse().ok()?, path)))
        .filter(|(_, path)| !path.is_empty())
        .ok_or_else(|| Error::Invalid(format!("not an Ignition tag key: {key}")))
}

fn partition_name(cell: &Cell) -> Result<String> {
    let name = cell.as_text().unwrap_or("");
    sql::checked_table(name).map(str::to_string).ok_or_else(|| {
        Error::Schema(format!(
            "unexpected partition name {name:?} in sqlth_partitions"
        ))
    })
}

/// `sqlth_te.datatype` → [`DataType`]: 0 int, 1 float, 2 string, 3 date.
pub fn data_type(code: i64) -> DataType {
    match code {
        0 => DataType::Int,
        2 => DataType::Text,
        3 => DataType::Time,
        _ => DataType::Float,
    }
}

/// The value of a data row: `datatype` picks the column, falling back to whichever is set.
/// `cells` are `intvalue, floatvalue, stringvalue, datevalue`.
pub fn value_of(datatype: i64, cells: &[Cell]) -> Value {
    let pick = |i: usize| -> Option<Value> {
        match cells.get(i)? {
            Cell::Null => None,
            c => Some(match i {
                0 => Value::Int(c.as_i64()?),
                1 => Value::Float(c.as_f64()?),
                2 => Value::Text(match c {
                    Cell::Text(t) => t.clone(),
                    other => format!("{other:?}"),
                }),
                _ => match c {
                    Cell::Time(ms) => Value::Time(*ms),
                    other => Value::Time(other.as_i64()?),
                },
            }),
        }
    };
    let first = match datatype {
        0 => 0,
        2 => 2,
        3 => 3,
        _ => 1,
    };
    pick(first)
        .or_else(|| [1, 0, 2, 3].into_iter().find_map(pick))
        .unwrap_or(Value::Null)
}

/// `dataintegrity` → [`Quality`]: 192 is Good, any other code Bad.
pub fn quality_of(cell: &Cell) -> Quality {
    match cell.as_i64() {
        Some(code) => Quality {
            good: code == sql::GOOD,
            raw: RawQuality::Code(code),
        },
        None => Quality::GOOD_NO_CODE,
    }
}

/// A row of [`sql::raw`] / [`sql::last_before`]: `tag, tagid, t_stamp, intvalue, floatvalue,
/// stringvalue, datevalue, dataintegrity`.
fn sample_row(row: &[Cell], types: &HashMap<i64, i64>) -> Option<(usize, Sample)> {
    if row.len() < 8 {
        return None;
    }
    let tag = usize::try_from(row[0].as_i64()?).ok()?;
    let id = row[1].as_i64()?;
    let at_ms = row[2].as_i64()?;
    let datatype = types.get(&id).copied().unwrap_or(1);
    Some((
        tag,
        Sample {
            at_ms,
            value: value_of(datatype, &row[3..7]),
            quality: quality_of(&row[7]),
        },
    ))
}

/// A row of [`sql::buckets`].
fn bucket_row(row: &[Cell]) -> Option<(usize, Bucket)> {
    if row.len() < 9 {
        return None;
    }
    let tag = usize::try_from(row[0].as_i64()?).ok()?;
    Some((
        tag,
        Bucket {
            start_ms: row[1].as_i64()?,
            lo: row[2].as_f64()?,
            hi: row[3].as_f64()?,
            mean: row[4].as_f64()?,
            count: u64::try_from(row[5].as_i64()?).ok()?,
            not_good: row[6].as_i64().and_then(|n| u64::try_from(n).ok()),
            first_at: row[7].as_i64()?,
            last_at: row[8].as_i64()?,
        },
    ))
}

/// Rows of `id, tagpath, datatype, gateway, provider, drvid, retired` (newest id first per path) to one
/// [`TagRef`] per driver and path. A path is retired when every id of it is.
fn fold_tag_rows(rows: &[Vec<Cell>]) -> Vec<TagRef> {
    let mut out: Vec<TagRef> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for row in rows {
        if row.len() < 7 {
            continue;
        }
        let (Some(path), Some(drvid)) = (row[1].as_text(), row[5].as_i64()) else {
            continue;
        };
        let retired = !row[6].is_null();
        let key = format!("{drvid}:{path}");
        if let Some(&i) = index.get(&key) {
            if !retired && out[i].retired {
                out[i].retired = false;
                out[i].data_type = data_type(row[2].as_i64().unwrap_or(1));
            }
            continue;
        }
        let gateway = row[3].as_text().unwrap_or("");
        let provider = row[4].as_text().unwrap_or("");
        index.insert(key.clone(), out.len());
        out.push(TagRef {
            key,
            path: path.to_string(),
            data_type: data_type(row[2].as_i64().unwrap_or(1)),
            unit: None,
            source: Some(format!("{gateway}/{provider}")),
            retired,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(
            parse_key("1:line1/pump3/pressure").ok(),
            Some((1, "line1/pump3/pressure"))
        );
        assert_eq!(parse_key("12:a:b").ok(), Some((12, "a:b")));
        assert!(parse_key("x:a").is_err());
        assert!(parse_key("1:").is_err());
        assert!(parse_key("nokey").is_err());
    }

    #[test]
    fn values_follow_the_datatype() {
        let row = [
            Cell::Int(3),
            Cell::Float(4.5),
            Cell::Text("on".into()),
            Cell::Time(1_000),
        ];
        assert_eq!(value_of(0, &row), Value::Int(3));
        assert_eq!(value_of(1, &row), Value::Float(4.5));
        assert_eq!(value_of(2, &row), Value::Text("on".into()));
        assert_eq!(value_of(3, &row), Value::Time(1_000));
        // The datatype's column is empty: whichever is set.
        let only_int = [Cell::Int(7), Cell::Null, Cell::Null, Cell::Null];
        assert_eq!(value_of(1, &only_int), Value::Int(7));
        let none = [Cell::Null, Cell::Null, Cell::Null, Cell::Null];
        assert_eq!(value_of(0, &none), Value::Null);
        // A float column read as int when the tag is an int tag (some drivers widen).
        assert_eq!(
            value_of(0, &[Cell::Float(2.0), Cell::Null, Cell::Null, Cell::Null]),
            Value::Int(2)
        );
        assert_eq!(data_type(0), DataType::Int);
        assert_eq!(data_type(9), DataType::Float);
    }

    #[test]
    fn quality_192_is_good() {
        assert_eq!(
            quality_of(&Cell::Int(192)),
            Quality {
                good: true,
                raw: RawQuality::Code(192)
            }
        );
        assert_eq!(
            quality_of(&Cell::Int(0)),
            Quality {
                good: false,
                raw: RawQuality::Code(0)
            }
        );
        assert!(!quality_of(&Cell::Int(600)).good);
        assert_eq!(quality_of(&Cell::Null), Quality::GOOD_NO_CODE);
    }

    #[test]
    fn sample_rows_use_the_ids_datatype() {
        let types = HashMap::from([(12, 1), (13, 0)]);
        let row = |id: i64| {
            vec![
                Cell::Int(0),
                Cell::Int(id),
                Cell::Int(5_000),
                Cell::Int(1),
                Cell::Float(1.25),
                Cell::Null,
                Cell::Null,
                Cell::Int(192),
            ]
        };
        assert_eq!(
            sample_row(&row(12), &types).map(|(_, s)| s.value),
            Some(Value::Float(1.25))
        );
        assert_eq!(
            sample_row(&row(13), &types).map(|(_, s)| s.value),
            Some(Value::Int(1))
        );
        assert_eq!(
            sample_row(&row(13), &types).map(|(t, s)| (t, s.at_ms)),
            Some((0, 5_000))
        );
        assert!(sample_row(&row(12)[..5], &types).is_none());
    }

    #[test]
    fn tag_rows_fold_per_path() {
        let row = |id: i64, path: &str, retired: bool| {
            vec![
                Cell::Int(id),
                Cell::Text(path.into()),
                Cell::Int(1),
                Cell::Text("gw".into()),
                Cell::Text("default".into()),
                Cell::Int(1),
                if retired { Cell::Int(5) } else { Cell::Null },
            ]
        };
        let tags = fold_tag_rows(&[row(13, "a", true), row(12, "a", false), row(20, "b", true)]);
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].key, "1:a");
        assert!(!tags[0].retired);
        assert_eq!(tags[0].source.as_deref(), Some("gw/default"));
        assert!(tags[1].retired);
    }

    #[test]
    fn bucket_rows() {
        let row = vec![
            Cell::Int(1),
            Cell::Int(60_000),
            Cell::Float(1.0),
            Cell::Float(3.0),
            Cell::Float(2.0),
            Cell::Int(4),
            Cell::Int(1),
            Cell::Int(60_010),
            Cell::Int(119_000),
        ];
        let (tag, b) = bucket_row(&row).expect("bucket");
        assert_eq!(tag, 1);
        assert_eq!(
            (b.start_ms, b.count, b.not_good, b.first_at),
            (60_000, 4, Some(1), 60_010)
        );
    }
}
