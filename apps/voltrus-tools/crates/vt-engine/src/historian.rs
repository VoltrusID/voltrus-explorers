//! Historian sessions on `mt-historian`: tag search and browse, history reads streamed in chunks,
//! cancel, and the picked tags' latest values polled as the session's points. Read-only.
//!
//! Two connections: one for reads, one for everything else, so a long read never blocks the tag
//! picker. One read runs at a time; a new read cancels the one still running (in the task and on the
//! server). Every SQL statement goes to Traffic.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mt_historian::db::StatementReport;
use mt_historian::db::{DbConfig, TlsMode};
use mt_historian::ignition::{Ignition, IgnitionOptions};
use mt_historian::timeseries::{
    EpochUnit, Mapping, QualityMapping, Shape, TableRef, TagTable, TimeSeries,
};
use mt_historian::{Historian, StatementObserver};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use vt_protocol::{
    Direction, HistorianBackend, HistorianBucket, HistorianDbKind, HistorianEvent, HistorianInfo,
    HistorianReadMode, HistorianRequest, HistorianRows, HistorianSample, HistorianShape,
    HistorianSpec, HistorianTag, HistorianTags, HistorianTls, HistorianType, HistorianValue,
    LogLevel, PointInfo, PointText, Quality, Reading, SessionState, TrafficFrame, ValueFrame,
};

use crate::Control;
use crate::emit::{Emitter, now_ms};

/// What a write to a historian point gets.
pub(crate) const READ_ONLY: &str = "A historian connection is read-only";
/// Added to the query timeout for the client-side deadline (the server's `statement_timeout` should
/// fire first).
const CLIENT_GRACE: Duration = Duration::from_secs(5);

/// The two connections of a session.
pub(crate) struct Connections {
    pub(crate) reads: Arc<dyn Historian>,
    pub(crate) meta: Arc<dyn Historian>,
    /// The demo's storing task, while the session runs.
    pub(crate) _tail: Option<AbortOnDrop>,
}

pub(crate) async fn run(
    spec: HistorianSpec,
    mut control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    out.points(Vec::new());
    out.state(SessionState::Connecting);
    let observer = traffic_observer(out.clone());
    let connected = tokio::select! {
        result = connect(&spec, observer) => result,
        () = closed(&mut control) => {
            out.state(SessionState::Closed { error: None });
            return;
        }
    };
    match connected {
        Ok(connections) => serve(&spec, connections, control, out).await,
        Err(error) => {
            out.log(LogLevel::Error, format!("{}: {error}", spec.describe()));
            out.state(SessionState::Closed { error: Some(error) });
        }
    }
}

/// Answers a request for a session that is not running.
pub(crate) fn refuse(request: HistorianRequest, out: &Emitter) {
    let error = "Not connected".to_string();
    match request {
        HistorianRequest::Info => out.historian(HistorianEvent::Info(Err(error))),
        HistorianRequest::Probe { spec } => {
            let out = out.clone();
            tokio::spawn(async move { probe(*spec, &out).await });
        }
        HistorianRequest::Search { .. } | HistorianRequest::Browse { .. } => {
            out.historian(HistorianEvent::Tags(Err(error)));
        }
        HistorianRequest::Read { id, .. } | HistorianRequest::Export { id, .. } => {
            out.historian(HistorianEvent::Failed { id, error });
        }
        HistorianRequest::Pick { .. }
        | HistorianRequest::Latest
        | HistorianRequest::Cancel { .. } => {}
    }
}

/// Waits for `Close` (or the engine dropping the channel), refusing writes meanwhile.
async fn closed(control: &mut mpsc::UnboundedReceiver<Control>) {
    while let Some(message) = control.recv().await {
        if matches!(message, Control::Close) {
            return;
        }
    }
}

fn db_config(spec: &HistorianSpec) -> DbConfig {
    let db = &spec.db;
    let mut c = DbConfig::new(db.host.trim(), db.database.trim(), db.user.trim());
    c.port = db.port;
    c.password = (!db.password.is_empty()).then(|| db.password.clone());
    c.tls = match db.tls {
        HistorianTls::Off => TlsMode::Off,
        HistorianTls::Required => TlsMode::Required,
        HistorianTls::Verify => TlsMode::Verify,
    };
    c.trust_server_certificate = db.trust_server_certificate;
    c.statement_timeout = Duration::from_millis(spec.query_timeout_ms.max(1));
    c
}

fn mapping(m: &vt_protocol::HistorianMapping) -> Mapping {
    let shape = match &m.shape {
        HistorianShape::Narrow {
            tag,
            value,
            quality,
            tag_table,
        } => Shape::Narrow {
            tag: tag.clone(),
            value: value.clone(),
            quality: quality.as_ref().map(|q| QualityMapping {
                column: q.column.clone(),
                good: q.good.clone(),
            }),
            tag_table: tag_table.as_ref().map(|t| TagTable {
                table: TableRef::new(t.schema.clone(), t.table.clone()),
                id: t.id.clone(),
                name: t.name.clone(),
                unit: t.unit.clone(),
            }),
        },
        HistorianShape::Wide { columns } => Shape::Wide {
            columns: columns.clone(),
        },
    };
    let mut out = Mapping::new(
        TableRef::new(m.schema.clone(), m.table.clone()),
        m.time.clone(),
        shape,
    );
    out.zone = m.zone.clone();
    out.epoch = if m.epoch_seconds {
        EpochUnit::Seconds
    } else {
        EpochUnit::Millis
    };
    out
}

async fn open(
    spec: &HistorianSpec,
    observer: StatementObserver,
) -> Result<Arc<dyn Historian>, String> {
    let config = db_config(spec);
    if spec.db.kind == HistorianDbKind::Demo {
        let dir = demo_dir(spec);
        let end = spec
            .demo_end_ms
            .unwrap_or_else(|| i64::try_from(now_ms()).unwrap_or(i64::MAX));
        let demo = Ignition::open_demo(&dir, end, config.statement_timeout, Some(observer))
            .await
            .map_err(|e| e.to_string())?;
        return Ok(Arc::new(demo));
    }
    let historian: Arc<dyn Historian> = match &spec.backend {
        HistorianBackend::Ignition { provider } => {
            let options = IgnitionOptions {
                provider: provider.clone().filter(|p| !p.trim().is_empty()),
            };
            let ignition = match spec.db.kind {
                HistorianDbKind::Postgres => {
                    Ignition::connect_pg(&config, options, Some(observer)).await
                }
                HistorianDbKind::Mysql => {
                    Ignition::connect_mysql(&config, options, Some(observer)).await
                }
                HistorianDbKind::Mssql => {
                    Ignition::connect_mssql(&config, options, Some(observer)).await
                }
                HistorianDbKind::Demo => unreachable!("opened above"),
            };
            Arc::new(ignition.map_err(|e| e.to_string())?)
        }
        HistorianBackend::TimeSeries { mapping: m } => {
            if spec.db.kind != HistorianDbKind::Postgres {
                return Err(format!(
                    "Mapped tables need TimescaleDB or PostgreSQL, not {}",
                    spec.db.kind.label()
                ));
            }
            Arc::new(
                TimeSeries::connect_pg(&config, mapping(m), Some(observer))
                    .await
                    .map_err(|e| e.to_string())?,
            )
        }
    };
    Ok(historian)
}

async fn connect(spec: &HistorianSpec, observer: StatementObserver) -> Result<Connections, String> {
    // A demo without a fixed end goes on storing samples, like a running gateway.
    let live_demo = spec.db.kind == HistorianDbKind::Demo && spec.demo_end_ms.is_none();
    let mut spec = spec.clone();
    if live_demo {
        spec.demo_end_ms = Some(i64::try_from(now_ms()).unwrap_or(i64::MAX));
    }
    let meta = open(&spec, observer.clone()).await?;
    let reads = open(&spec, observer).await?;
    let tail = spec
        .demo_end_ms
        .filter(|_| live_demo)
        .map(|end| AbortOnDrop(tokio::spawn(demo_tail(demo_dir(&spec), end))));
    Ok(Connections {
        reads,
        meta,
        _tail: tail,
    })
}

/// The demo historian's folder.
fn demo_dir(spec: &HistorianSpec) -> std::path::PathBuf {
    match spec.db.database.trim() {
        "" => std::env::temp_dir().join("voltrus-tools-historian-demo"),
        folder => std::path::PathBuf::from(folder),
    }
}

/// How often the demo historian stores what happened since.
const DEMO_TAIL: Duration = Duration::from_secs(5);

async fn demo_tail(dir: std::path::PathBuf, end: i64) {
    let mut tick = tokio::time::interval(DEMO_TAIL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let dir = dir.clone();
        let now = i64::try_from(now_ms()).unwrap_or(i64::MAX);
        let stored =
            tokio::task::spawn_blocking(move || mt_historian::demo::extend(&dir, end, now)).await;
        if let Ok(Err(error)) = stored {
            tracing::debug!("demo historian: {error}");
        }
    }
}

/// Aborts a task when dropped.
pub(crate) struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// "Test connection": one connection, `Info`, closed again. Answered under the request's id.
async fn probe(spec: HistorianSpec, out: &Emitter) {
    let timeout = Duration::from_millis(spec.query_timeout_ms.max(1)) + CLIENT_GRACE;
    let observer: StatementObserver = Arc::new(|_| {});
    let result = tokio::time::timeout(timeout, async {
        let historian = open(&spec, observer).await?;
        historian.info().await.map_err(|e| e.to_string())
    })
    .await
    .unwrap_or_else(|_| Err("The historian did not answer in time".into()));
    out.historian(HistorianEvent::Info(result.map(info_of)));
}

/// Every statement as a Tx frame (the SQL) and an Rx frame (rows, bytes and time, or the error).
fn traffic_observer(out: Emitter) -> StatementObserver {
    Arc::new(move |report: StatementReport| {
        let at_ms = now_ms();
        let sent_at = at_ms.saturating_sub(u64::try_from(report.duration.as_millis()).unwrap_or(0));
        let ms = report.duration.as_secs_f64() * 1000.0;
        let rx = match &report.error {
            None => format!("{} rows · {ms:.0} ms", report.rows),
            Some(error) => format!("error after {ms:.0} ms: {error}"),
        };
        out.traffic(vec![
            TrafficFrame {
                at_ms: sent_at,
                direction: Direction::Tx,
                summary: report.summary.clone(),
                detail: report.sql.clone(),
                bytes: u32::try_from(report.sql.len()).unwrap_or(u32::MAX),
            },
            TrafficFrame {
                at_ms,
                direction: Direction::Rx,
                summary: rx,
                detail: report.summary,
                bytes: u32::try_from(report.bytes).unwrap_or(u32::MAX),
            },
        ]);
    })
}

/// A running read.
struct ReadTask {
    id: u64,
    task: JoinHandle<()>,
}

/// Runs a connected session until it is closed.
pub(crate) async fn serve(
    spec: &HistorianSpec,
    connections: Connections,
    mut control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    let timeout = Duration::from_millis(spec.query_timeout_ms.max(1)) + CLIENT_GRACE;
    out.state(SessionState::Connected);
    let meta = connections.meta.clone();
    match tokio::time::timeout(timeout, meta.info()).await {
        Ok(Ok(info)) => {
            out.log(
                LogLevel::Info,
                format!(
                    "{} · {} · {} tags",
                    info.server, info.schema, info.tag_count
                ),
            );
            out.historian(HistorianEvent::Info(Ok(info_of(info))));
        }
        Ok(Err(error)) => {
            out.log(LogLevel::Error, error.to_string());
            out.historian(HistorianEvent::Info(Err(error.to_string())));
        }
        Err(_) => out.log(
            LogLevel::Warn,
            "The historian took too long to describe itself",
        ),
    }

    let mut picked: Vec<HistorianTag> = Vec::new();
    let mut read: Option<ReadTask> = None;
    let mut background: Vec<JoinHandle<()>> = Vec::new();
    let mut polling: Option<JoinHandle<()>> = None;
    // Without a poll period, values are read only when picked or asked for.
    let mut poll_now = false;
    let period = spec
        .latest_poll_ms
        .map(|ms| Duration::from_millis(ms.max(250)));
    let mut tick = tokio::time::interval(period.unwrap_or(Duration::from_secs(3600)));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            message = control.recv() => {
                let Some(message) = message else { break };
                match message {
                    Control::Close => break,
                    Control::Write { point, .. } => out.written(point, Err(READ_ONLY.into())),
                    Control::Historian(request) => match request {
                        HistorianRequest::Pick { tags } => {
                            out.points(points_of(&tags));
                            picked = tags;
                            poll_now = true;
                            tick.reset_immediately();
                        }
                        HistorianRequest::Read { id, tags, start_ms, end_ms, mode } => {
                            if let Some(running) = read.take() {
                                stop_read(running, &connections, out);
                            }
                            let task = tokio::spawn(read_task(
                                connections.reads.clone(),
                                id,
                                tags,
                                start_ms,
                                end_ms,
                                mode,
                                out.clone(),
                            ));
                            read = Some(ReadTask { id, task });
                        }
                        HistorianRequest::Export { id, tags, start_ms, end_ms, mode, path, zone } => {
                            if let Some(running) = read.take() {
                                stop_read(running, &connections, out);
                            }
                            let task = tokio::spawn(export_task(
                                connections.reads.clone(),
                                Export { id, tags, start_ms, end_ms, mode, path, zone },
                                out.clone(),
                            ));
                            read = Some(ReadTask { id, task });
                        }
                        HistorianRequest::Cancel { id } => {
                            if let Some(running) = read.take_if(|r| r.id == id) {
                                stop_read(running, &connections, out);
                            }
                        }
                        HistorianRequest::Latest => {
                            poll_now = true;
                            tick.reset_immediately();
                        }
                        request => {
                            background.retain(|t| !t.is_finished());
                            background.push(tokio::spawn(meta_task(meta.clone(), request, timeout, out.clone())));
                        }
                    },
                    _ => {}
                }
            }
            _ = tick.tick(), if !picked.is_empty() && (period.is_some() || poll_now) => {
                poll_now = false;
                if polling.as_ref().is_none_or(JoinHandle::is_finished) {
                    polling = Some(tokio::spawn(poll_latest(meta.clone(), picked.clone(), timeout, out.clone())));
                }
            }
        }
        if read.as_ref().is_some_and(|r| r.task.is_finished()) {
            read = None;
        }
    }

    if let Some(running) = read.take() {
        stop_read(running, &connections, out);
    }
    for task in background.into_iter().chain(polling) {
        task.abort();
    }
    out.state(SessionState::Closed { error: None });
}

/// Aborts a read and stops its statement on the server.
fn stop_read(running: ReadTask, connections: &Connections, out: &Emitter) {
    if running.task.is_finished() {
        return;
    }
    running.task.abort();
    out.historian(HistorianEvent::Failed {
        id: running.id,
        error: "Cancelled".into(),
    });
    let handle = connections.reads.cancel_handle();
    let log = out.clone();
    tokio::spawn(async move {
        if let Err(error) = handle.cancel().await {
            log.log(LogLevel::Warn, format!("Cancelling the read: {error}"));
        }
    });
}

async fn read_task(
    historian: Arc<dyn Historian>,
    id: u64,
    tags: Vec<HistorianTag>,
    start_ms: i64,
    end_ms: i64,
    mode: HistorianReadMode,
    out: Emitter,
) {
    let (seed, row_cap) = match mode {
        HistorianReadMode::Raw { seed, row_cap } => (seed, row_cap),
        HistorianReadMode::Buckets { .. } => (false, None),
    };
    let req = mt_historian::ReadRequest {
        tags: tags.iter().map(tag_ref).collect(),
        start_ms,
        end_ms,
        seed,
        row_cap,
    };
    let started = Instant::now();
    let mut sink = |chunk: mt_historian::Chunk| {
        let rows = match chunk.data {
            mt_historian::ChunkData::Samples(s) => {
                HistorianRows::Samples(s.into_iter().map(sample_of).collect())
            }
            mt_historian::ChunkData::Buckets(b) => {
                HistorianRows::Buckets(b.into_iter().map(bucket_of).collect())
            }
        };
        out.historian(HistorianEvent::Chunk {
            id,
            tag: u32::try_from(chunk.tag).unwrap_or(u32::MAX),
            rows,
            done: chunk.progress.done,
            total: chunk.progress.total,
        });
        ControlFlow::Continue(())
    };
    let result = match mode {
        HistorianReadMode::Raw { .. } => historian.read_raw(&req, &mut sink).await,
        HistorianReadMode::Buckets { max } => {
            let width = mt_historian::pick_bucket(end_ms.saturating_sub(start_ms), max);
            historian.read_buckets(&req, width, &mut sink).await
        }
    };
    match result {
        Ok(summary) => {
            out.historian(HistorianEvent::Done {
                id,
                rows: summary.rows,
                truncated: summary.truncated,
            });
            out.log(
                LogLevel::Info,
                format!(
                    "Read {id}: {} rows in {:.1} s{}",
                    summary.rows,
                    started.elapsed().as_secs_f64(),
                    if summary.truncated {
                        ", stopped at the row limit"
                    } else {
                        ""
                    }
                ),
            );
        }
        Err(error) => {
            out.log(LogLevel::Error, format!("Read {id}: {error}"));
            out.historian(HistorianEvent::Failed {
                id,
                error: error.to_string(),
            });
        }
    }
}

/// An export request.
struct Export {
    id: u64,
    tags: Vec<HistorianTag>,
    start_ms: i64,
    end_ms: i64,
    mode: HistorianReadMode,
    path: String,
    zone: Option<String>,
}

/// The partly written file of an export: removed unless the export completes (also when its task is
/// aborted).
struct PartFile {
    path: std::path::PathBuf,
    keep: bool,
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// How often an export reports progress.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// Streams a read to a CSV file: rows go from the database to the file without collecting.
async fn export_task(historian: Arc<dyn Historian>, export: Export, out: Emitter) {
    let id = export.id;
    match write_export(historian.as_ref(), &export, &out).await {
        Ok((rows, truncated)) => {
            out.log(
                LogLevel::Info,
                format!("Exported {rows} rows to {}", export.path),
            );
            out.historian(HistorianEvent::Exported {
                id,
                path: export.path,
                rows,
                truncated,
            });
        }
        Err(error) => {
            out.log(LogLevel::Error, format!("Export {id}: {error}"));
            out.historian(HistorianEvent::Failed { id, error });
        }
    }
}

async fn write_export(
    historian: &dyn Historian,
    export: &Export,
    out: &Emitter,
) -> Result<(u64, bool), String> {
    use mt_historian::export::{CsvWriter, CsvZone};
    use std::io::Write as _;

    let zone = match export.zone.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(name) => {
            Some(CsvZone::parse(name).ok_or_else(|| format!("Unknown time zone {name}"))?)
        }
    };
    let target = std::path::PathBuf::from(export.path.trim());
    let file_name = target
        .file_name()
        .ok_or_else(|| format!("Not a file path: {}", export.path))?
        .to_string_lossy()
        .into_owned();
    let mut part = PartFile {
        path: target.with_file_name(format!(".{file_name}.part")),
        keep: false,
    };
    let file =
        std::fs::File::create(&part.path).map_err(|e| format!("{}: {e}", part.path.display()))?;
    let tags: Vec<mt_historian::TagRef> = export.tags.iter().map(tag_ref).collect();
    let mut csv = CsvWriter::new(
        std::io::BufWriter::with_capacity(1 << 16, file),
        tags.clone(),
        zone,
    );
    let buckets = matches!(export.mode, HistorianReadMode::Buckets { .. });
    csv.start(buckets).map_err(|e| e.to_string())?;
    let (seed, row_cap) = match export.mode {
        HistorianReadMode::Raw { seed, row_cap } => (seed, row_cap),
        HistorianReadMode::Buckets { .. } => (false, None),
    };
    let req = mt_historian::ReadRequest {
        tags,
        start_ms: export.start_ms,
        end_ms: export.end_ms,
        seed,
        row_cap,
    };
    let mut failed: Option<String> = None;
    let mut reported = Instant::now();
    let mut sink = |chunk: mt_historian::Chunk| {
        if let Err(e) = csv.chunk(&chunk) {
            failed = Some(e.to_string());
            return ControlFlow::Break(());
        }
        if reported.elapsed() >= PROGRESS_EVERY {
            reported = Instant::now();
            out.historian(HistorianEvent::Progress {
                id: export.id,
                rows: csv.rows(),
                done: chunk.progress.done,
                total: chunk.progress.total,
            });
        }
        ControlFlow::Continue(())
    };
    let summary = match export.mode {
        HistorianReadMode::Raw { .. } => historian.read_raw(&req, &mut sink).await,
        HistorianReadMode::Buckets { max } => {
            let width =
                mt_historian::pick_bucket(export.end_ms.saturating_sub(export.start_ms), max);
            historian.read_buckets(&req, width, &mut sink).await
        }
    }
    .map_err(|e| e.to_string())?;
    if let Some(error) = failed {
        return Err(error);
    }
    let rows = csv.rows();
    let mut file = csv
        .finish()
        .map_err(|e| e.to_string())?
        .into_inner()
        .map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(&part.path, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    part.keep = true;
    Ok((rows, summary.truncated))
}

async fn meta_task(
    historian: Arc<dyn Historian>,
    request: HistorianRequest,
    timeout: Duration,
    out: Emitter,
) {
    let late = || "The historian did not answer in time".to_string();
    match request {
        HistorianRequest::Info => {
            let result = tokio::time::timeout(timeout, historian.info()).await;
            let result = result
                .map_err(|_| late())
                .and_then(|r| r.map(info_of).map_err(|e| e.to_string()));
            out.historian(HistorianEvent::Info(result));
        }
        HistorianRequest::Search {
            text,
            include_retired,
        } => {
            let mut query = mt_historian::SearchQuery::contains(text.trim());
            query.include_retired = include_retired;
            let result = tokio::time::timeout(timeout, historian.search(&query)).await;
            let result = result
                .map_err(|_| late())
                .and_then(|r| r.map_err(|e| e.to_string()));
            out.historian(HistorianEvent::Tags(result.map(|tags| {
                HistorianTags::Tags {
                    tags: tags.into_iter().map(tag_of).collect(),
                }
            })));
        }
        HistorianRequest::Browse { include_retired } => {
            let result = tokio::time::timeout(timeout, historian.browse(include_retired)).await;
            let result = result
                .map_err(|_| late())
                .and_then(|r| r.map_err(|e| e.to_string()));
            out.historian(HistorianEvent::Tags(result.map(|b| match b {
                mt_historian::Browse::All(tags) => HistorianTags::Tags {
                    tags: tags.into_iter().map(tag_of).collect(),
                },
                mt_historian::Browse::TooMany(count) => HistorianTags::TooMany { count },
            })));
        }
        // Handled by the session loop, or without a session.
        HistorianRequest::Probe { .. }
        | HistorianRequest::Pick { .. }
        | HistorianRequest::Read { .. }
        | HistorianRequest::Export { .. }
        | HistorianRequest::Latest
        | HistorianRequest::Cancel { .. } => {}
    }
}

/// Reads the picked tags' latest values and reports them as one `Values` frame (text values as
/// `Payloads`).
async fn poll_latest(
    historian: Arc<dyn Historian>,
    picked: Vec<HistorianTag>,
    timeout: Duration,
    out: Emitter,
) {
    let tags: Vec<mt_historian::TagRef> = picked.iter().map(tag_ref).collect();
    let started = Instant::now();
    let latest = match tokio::time::timeout(timeout, historian.latest(&tags)).await {
        Ok(Ok(latest)) => latest,
        Ok(Err(error)) => {
            out.log(LogLevel::Error, format!("Latest values: {error}"));
            return;
        }
        Err(_) => {
            out.log(
                LogLevel::Warn,
                "Latest values: the historian did not answer in time",
            );
            return;
        }
    };
    let mut texts = Vec::new();
    let readings = latest
        .iter()
        .enumerate()
        .map(|(i, (_, sample))| match sample {
            Some(s) => {
                if let mt_historian::Value::Text(text) = &s.value {
                    texts.push(PointText {
                        point: u32::try_from(i).unwrap_or(u32::MAX),
                        text: text.clone(),
                    });
                }
                Reading {
                    value: s.value.as_f64().unwrap_or(f64::NAN),
                    raw: [0; 4],
                    raw_len: 0,
                    quality: if s.quality.good {
                        Quality::Good
                    } else {
                        Quality::Bad
                    },
                }
            }
            None => Reading::bad(),
        })
        .collect();
    out.values(ValueFrame {
        at_ms: now_ms(),
        latency_us: u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX),
        readings,
    });
    if !texts.is_empty() {
        out.payloads(texts);
    }
}

fn points_of(tags: &[HistorianTag]) -> Vec<PointInfo> {
    tags.iter()
        .enumerate()
        .map(|(i, t)| PointInfo {
            id: u32::try_from(i).unwrap_or(u32::MAX),
            name: t.path.clone(),
            address: t.source.clone().unwrap_or_default(),
            data_type: match t.data_type {
                HistorianType::Int => "Int",
                HistorianType::Float => "Float",
                HistorianType::Bool => "Bool",
                HistorianType::Text => "Text",
                HistorianType::Time => "Date",
            }
            .into(),
            unit: t.unit.clone().unwrap_or_default(),
            writable: false,
            boolean: t.data_type == HistorianType::Bool,
            states: Vec::new(),
        })
        .collect()
}

fn type_of(t: mt_historian::DataType) -> HistorianType {
    match t {
        mt_historian::DataType::Int => HistorianType::Int,
        mt_historian::DataType::Float => HistorianType::Float,
        mt_historian::DataType::Bool => HistorianType::Bool,
        mt_historian::DataType::Text => HistorianType::Text,
        mt_historian::DataType::Time => HistorianType::Time,
    }
}

fn tag_of(t: mt_historian::TagRef) -> HistorianTag {
    HistorianTag {
        key: t.key,
        path: t.path,
        data_type: type_of(t.data_type),
        unit: t.unit,
        source: t.source,
        retired: t.retired,
    }
}

fn tag_ref(t: &HistorianTag) -> mt_historian::TagRef {
    mt_historian::TagRef {
        key: t.key.clone(),
        path: t.path.clone(),
        data_type: match t.data_type {
            HistorianType::Int => mt_historian::DataType::Int,
            HistorianType::Float => mt_historian::DataType::Float,
            HistorianType::Bool => mt_historian::DataType::Bool,
            HistorianType::Text => mt_historian::DataType::Text,
            HistorianType::Time => mt_historian::DataType::Time,
        },
        unit: t.unit.clone(),
        source: t.source.clone(),
        retired: t.retired,
    }
}

fn sample_of(s: mt_historian::Sample) -> HistorianSample {
    let value = match s.value {
        mt_historian::Value::Null => HistorianValue::Null,
        mt_historian::Value::Text(t) => HistorianValue::Text(t),
        mt_historian::Value::Time(t) => HistorianValue::Time(t),
        other => other
            .as_f64()
            .map_or(HistorianValue::Null, HistorianValue::Number),
    };
    let quality = match s.quality.raw {
        mt_historian::RawQuality::None => None,
        mt_historian::RawQuality::Code(c) => Some(c.to_string()),
        mt_historian::RawQuality::Text(t) => Some(t),
    };
    HistorianSample {
        at_ms: s.at_ms,
        value,
        good: s.quality.good,
        quality,
    }
}

fn bucket_of(b: mt_historian::Bucket) -> HistorianBucket {
    HistorianBucket {
        start_ms: b.start_ms,
        lo: b.lo,
        hi: b.hi,
        mean: b.mean,
        count: b.count,
        not_good: b.not_good,
        first_at: b.first_at,
        last_at: b.last_at,
    }
}

fn info_of(i: mt_historian::HistorianInfo) -> HistorianInfo {
    HistorianInfo {
        server: i.server,
        schema: i.schema,
        tag_count: i.tag_count,
        span_ms: i.span_ms,
        details: i.details,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use mt_historian::db::{Cancel, CancelHandle};
    use mt_historian::{
        Browse, ChunkSink, DataType, RawQuality, ReadRequest, ReadSummary, Sample, SearchQuery,
        TagRef, Value,
    };
    use vt_protocol::{Event, EventKind, SessionId};

    use super::*;

    /// A historian in memory: every tag holds one sample per second; a read waits `delay` per chunk.
    struct Fake {
        delay: Duration,
        cancels: Arc<Mutex<u32>>,
    }

    struct FakeCancel(Arc<Mutex<u32>>);

    #[async_trait]
    impl Cancel for FakeCancel {
        async fn cancel(&self) -> mt_historian::Result<()> {
            *self.0.lock().expect("lock") += 1;
            Ok(())
        }
    }

    fn fake_tag(path: &str, data_type: DataType) -> TagRef {
        TagRef {
            key: format!("k:{path}"),
            path: path.into(),
            data_type,
            unit: None,
            source: None,
            retired: false,
        }
    }

    #[async_trait]
    impl Historian for Fake {
        async fn info(&self) -> mt_historian::Result<mt_historian::HistorianInfo> {
            Ok(mt_historian::HistorianInfo {
                server: "Fake 1".into(),
                schema: "fake".into(),
                tag_count: 2,
                ..Default::default()
            })
        }
        async fn search(&self, q: &SearchQuery) -> mt_historian::Result<Vec<TagRef>> {
            Ok([
                fake_tag("pump/pressure", DataType::Float),
                fake_tag("pump/mode", DataType::Text),
            ]
            .into_iter()
            .filter(|_| q.pattern.contains("pump"))
            .collect())
        }
        async fn browse(&self, _: bool) -> mt_historian::Result<Browse> {
            Ok(Browse::TooMany(300_000))
        }
        async fn read_raw(
            &self,
            req: &ReadRequest,
            sink: &mut dyn ChunkSink,
        ) -> mt_historian::Result<ReadSummary> {
            let mut rows = 0;
            for (i, _) in req.tags.iter().enumerate() {
                tokio::time::sleep(self.delay).await;
                let samples: Vec<Sample> = (req.start_ms..req.end_ms)
                    .step_by(1000)
                    .map(|at_ms| Sample {
                        at_ms,
                        value: Value::Float(at_ms as f64),
                        quality: mt_historian::Quality::GOOD_NO_CODE,
                    })
                    .collect();
                rows += samples.len() as u64;
                let _ = sink.chunk(mt_historian::Chunk {
                    tag: i,
                    data: mt_historian::ChunkData::Samples(samples),
                    progress: mt_historian::Progress { done: 1, total: 1 },
                });
            }
            Ok(ReadSummary {
                rows,
                truncated: false,
            })
        }
        async fn read_buckets(
            &self,
            _: &ReadRequest,
            _: i64,
            _: &mut dyn ChunkSink,
        ) -> mt_historian::Result<ReadSummary> {
            Err(mt_historian::Error::Invalid("no buckets here".into()))
        }
        async fn latest(
            &self,
            tags: &[TagRef],
        ) -> mt_historian::Result<Vec<(TagRef, Option<Sample>)>> {
            Ok(tags
                .iter()
                .map(|t| {
                    let value = if t.data_type == DataType::Text {
                        Value::Text("AUTO".into())
                    } else {
                        Value::Float(4.5)
                    };
                    let quality = mt_historian::Quality {
                        good: true,
                        raw: RawQuality::Code(192),
                    };
                    (
                        t.clone(),
                        Some(Sample {
                            at_ms: 1,
                            value,
                            quality,
                        }),
                    )
                })
                .collect())
        }
        fn cancel_handle(&self) -> CancelHandle {
            CancelHandle::new(Arc::new(FakeCancel(self.cancels.clone())))
        }
    }

    struct Harness {
        control: mpsc::UnboundedSender<Control>,
        events: async_channel::Receiver<Event>,
        cancels: Arc<Mutex<u32>>,
        task: JoinHandle<()>,
    }

    fn start(delay: Duration) -> Harness {
        let (control, control_rx) = mpsc::unbounded_channel();
        let (tx, events) = async_channel::unbounded();
        let cancels = Arc::new(Mutex::new(0));
        let fake: Arc<dyn Historian> = Arc::new(Fake {
            delay,
            cancels: cancels.clone(),
        });
        let connections = Connections {
            reads: fake.clone(),
            meta: fake,
            _tail: None,
        };
        let mut spec = HistorianSpec::ignition("h", "d", "u");
        spec.latest_poll_ms = Some(60_000);
        let out = Emitter::new(SessionId(1), tx);
        let task = tokio::spawn(async move { serve(&spec, connections, control_rx, &out).await });
        Harness {
            control,
            events,
            cancels,
            task,
        }
    }

    impl Harness {
        async fn next(&self, want: impl Fn(&EventKind) -> bool) -> EventKind {
            loop {
                let event = tokio::time::timeout(Duration::from_secs(5), self.events.recv())
                    .await
                    .expect("an event in time")
                    .expect("open channel");
                if want(&event.kind) {
                    return event.kind;
                }
            }
        }

        fn send(&self, request: HistorianRequest) {
            self.control
                .send(Control::Historian(request))
                .expect("session running");
        }
    }

    /// "Test connection" connects once and answers under the request's id; a bad mapping or an
    /// unreachable server is an error, not a hang.
    #[tokio::test]
    async fn probes_answer_without_a_session() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut spec = HistorianSpec::demo();
        spec.db.database = dir.path().display().to_string();
        spec.demo_end_ms = Some(1_796_126_400_000);
        let (tx, events) = async_channel::unbounded();
        refuse(
            HistorianRequest::Probe {
                spec: Box::new(spec),
            },
            &Emitter::new(SessionId(42), tx.clone()),
        );
        let event = tokio::time::timeout(Duration::from_secs(20), events.recv())
            .await
            .expect("in time")
            .expect("event");
        assert_eq!(event.session, SessionId(42));
        assert!(
            matches!(&event.kind, EventKind::Historian(HistorianEvent::Info(Ok(i))) if i.tag_count == 6),
            "{event:?}"
        );
        let mut unreachable = HistorianSpec::ignition("127.0.0.1", "ignition", "ro");
        unreachable.db.port = 1;
        unreachable.query_timeout_ms = 2_000;
        probe(unreachable, &Emitter::new(SessionId(43), tx)).await;
        let event = events.recv().await.expect("event");
        assert!(
            matches!(
                &event.kind,
                EventKind::Historian(HistorianEvent::Info(Err(_)))
            ),
            "{event:?}"
        );
    }

    #[tokio::test]
    async fn the_demo_session_reads_and_exports_csv() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut spec = HistorianSpec::ignition("", dir.path().display().to_string(), "");
        spec.db.kind = HistorianDbKind::Demo;
        spec.latest_poll_ms = None;
        // A fixed end: no storing task writing beside the export.
        spec.demo_end_ms = Some(i64::try_from(now_ms()).expect("now"));
        let (control, control_rx) = mpsc::unbounded_channel();
        let (tx, events) = async_channel::unbounded();
        let out = Emitter::new(SessionId(1), tx);
        let task = tokio::spawn(async move { run(spec, control_rx, &out).await });
        let next = async |want: &dyn Fn(&EventKind) -> bool| loop {
            let event = tokio::time::timeout(Duration::from_secs(20), events.recv())
                .await
                .expect("an event in time")
                .expect("open channel");
            if want(&event.kind) {
                return event.kind;
            }
        };
        let info = next(&|k| matches!(k, EventKind::Historian(HistorianEvent::Info(_)))).await;
        assert!(
            matches!(&info, EventKind::Historian(HistorianEvent::Info(Ok(i))) if i.tag_count == 6),
            "{info:?}"
        );
        let send = |r| control.send(Control::Historian(r)).expect("running");
        send(HistorianRequest::Search {
            text: "pressure".into(),
            include_retired: false,
        });
        let EventKind::Historian(HistorianEvent::Tags(Ok(HistorianTags::Tags { tags }))) =
            next(&|k| matches!(k, EventKind::Historian(HistorianEvent::Tags(_)))).await
        else {
            panic!("tags")
        };
        assert_eq!(tags.len(), 1);
        // Whole hours inside the demo's data (it ends at the hour the session opened in).
        let end = i64::try_from(now_ms()).expect("now") / 3_600_000 * 3_600_000 - 3_600_000;
        let csv = dir.path().join("pressure.csv");
        send(HistorianRequest::Export {
            id: 3,
            tags: tags.clone(),
            start_ms: end - 86_400_000,
            end_ms: end,
            mode: HistorianReadMode::Buckets { max: 24 },
            path: csv.display().to_string(),
            zone: Some("UTC".into()),
        });
        let done = next(&|k| {
            matches!(
                k,
                EventKind::Historian(
                    HistorianEvent::Exported { .. } | HistorianEvent::Failed { .. }
                )
            )
        })
        .await;
        let EventKind::Historian(HistorianEvent::Exported {
            id: 3,
            rows,
            truncated: false,
            ..
        }) = done
        else {
            panic!("{done:?}")
        };
        assert_eq!(rows, 24, "hourly buckets");
        let text = std::fs::read_to_string(&csv).expect("written");
        assert!(text.starts_with(
            "tag,time_utc,time_UTC,min,max,mean,count,not_good,first_utc,last_utc\r\n"
        ));
        assert_eq!(text.matches("\r\n").count() as u64, rows + 1);
        // Nothing but the demo database and the export is left in the folder.
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .expect("dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");

        // A bad zone fails before anything is written.
        send(HistorianRequest::Export {
            id: 4,
            tags,
            start_ms: end - 60_000,
            end_ms: end,
            mode: HistorianReadMode::Raw {
                seed: false,
                row_cap: None,
            },
            path: dir.path().join("x.csv").display().to_string(),
            zone: Some("Nowhere/Land".into()),
        });
        let failed =
            next(&|k| matches!(k, EventKind::Historian(HistorianEvent::Failed { .. }))).await;
        assert!(
            matches!(&failed, EventKind::Historian(HistorianEvent::Failed { id: 4, error }) if error.contains("zone"))
        );
        assert!(!dir.path().join("x.csv").exists());
        drop(control);
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }

    fn pressure() -> HistorianTag {
        tag_of(fake_tag("pump/pressure", DataType::Float))
    }

    #[tokio::test]
    async fn connects_describes_and_refuses_writes() {
        let h = start(Duration::ZERO);
        assert_eq!(
            h.next(|k| matches!(k, EventKind::State(_))).await,
            EventKind::State(SessionState::Connected)
        );
        let info = h
            .next(|k| matches!(k, EventKind::Historian(HistorianEvent::Info(_))))
            .await;
        assert!(
            matches!(info, EventKind::Historian(HistorianEvent::Info(Ok(i))) if i.server == "Fake 1")
        );
        h.control
            .send(Control::Write {
                point: 0,
                value: 1.0,
            })
            .expect("send");
        let written = h.next(|k| matches!(k, EventKind::Written { .. })).await;
        assert_eq!(
            written,
            EventKind::Written {
                point: 0,
                result: Err(READ_ONLY.into())
            }
        );
        h.control.send(Control::Close).expect("send");
        h.next(|k| matches!(k, EventKind::State(SessionState::Closed { .. })))
            .await;
        h.task.await.expect("session ends");
    }

    #[tokio::test]
    async fn search_browse_and_pick() {
        let h = start(Duration::ZERO);
        h.send(HistorianRequest::Search {
            text: "pump".into(),
            include_retired: false,
        });
        let tags = h
            .next(|k| matches!(k, EventKind::Historian(HistorianEvent::Tags(_))))
            .await;
        let EventKind::Historian(HistorianEvent::Tags(Ok(HistorianTags::Tags { tags }))) = tags
        else {
            panic!("{tags:?}")
        };
        assert_eq!(tags.len(), 2);
        h.send(HistorianRequest::Browse {
            include_retired: false,
        });
        let browse = h
            .next(|k| matches!(k, EventKind::Historian(HistorianEvent::Tags(_))))
            .await;
        assert_eq!(
            browse,
            EventKind::Historian(HistorianEvent::Tags(Ok(HistorianTags::TooMany {
                count: 300_000
            })))
        );

        h.send(HistorianRequest::Pick { tags: tags.clone() });
        let points = h
            .next(|k| matches!(k, EventKind::Points(p) if !p.is_empty()))
            .await;
        let EventKind::Points(points) = points else {
            unreachable!()
        };
        assert_eq!(points.len(), 2);
        assert!(points.iter().all(|p| !p.writable));
        let values = h.next(|k| matches!(k, EventKind::Values(_))).await;
        let EventKind::Values(frame) = values else {
            unreachable!()
        };
        assert_eq!(frame.readings[0].value, 4.5);
        assert_eq!(frame.readings[0].quality, Quality::Good);
        assert!(frame.readings[1].value.is_nan());
        let texts = h.next(|k| matches!(k, EventKind::Payloads(_))).await;
        assert_eq!(
            texts,
            EventKind::Payloads(vec![PointText {
                point: 1,
                text: "AUTO".into()
            }])
        );
    }

    #[tokio::test]
    async fn reads_stream_chunks_then_done() {
        let h = start(Duration::ZERO);
        h.send(HistorianRequest::Read {
            id: 3,
            tags: vec![pressure(), pressure()],
            start_ms: 0,
            end_ms: 10_000,
            mode: HistorianReadMode::Raw {
                seed: false,
                row_cap: None,
            },
        });
        let mut chunks = 0;
        loop {
            match h
                .next(|k| {
                    matches!(
                        k,
                        EventKind::Historian(
                            HistorianEvent::Chunk { .. } | HistorianEvent::Done { .. }
                        )
                    )
                })
                .await
            {
                EventKind::Historian(HistorianEvent::Chunk {
                    id: 3,
                    rows: HistorianRows::Samples(s),
                    ..
                }) => {
                    assert_eq!(s.len(), 10);
                    assert_eq!(s[1].value, HistorianValue::Number(1000.0));
                    chunks += 1;
                }
                EventKind::Historian(HistorianEvent::Done {
                    id,
                    rows,
                    truncated,
                }) => {
                    assert_eq!((id, rows, truncated), (3, 20, false));
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(chunks, 2);

        // A bucket read the historian refuses fails under its id.
        h.send(HistorianRequest::Read {
            id: 4,
            tags: vec![pressure()],
            start_ms: 0,
            end_ms: 1,
            mode: HistorianReadMode::Buckets { max: 10 },
        });
        let failed = h
            .next(|k| matches!(k, EventKind::Historian(HistorianEvent::Failed { .. })))
            .await;
        assert!(matches!(
            failed,
            EventKind::Historian(HistorianEvent::Failed { id: 4, .. })
        ));
    }

    #[tokio::test]
    async fn a_new_read_or_cancel_stops_the_running_one() {
        let h = start(Duration::from_secs(30));
        let read = |id| HistorianRequest::Read {
            id,
            tags: vec![pressure()],
            start_ms: 0,
            end_ms: 1_000,
            mode: HistorianReadMode::Raw {
                seed: true,
                row_cap: Some(10),
            },
        };
        h.send(read(1));
        h.send(read(2));
        let failed = h
            .next(|k| matches!(k, EventKind::Historian(HistorianEvent::Failed { .. })))
            .await;
        assert_eq!(
            failed,
            EventKind::Historian(HistorianEvent::Failed {
                id: 1,
                error: "Cancelled".into()
            })
        );
        h.send(HistorianRequest::Cancel { id: 9 });
        h.send(HistorianRequest::Cancel { id: 2 });
        let failed = h
            .next(|k| matches!(k, EventKind::Historian(HistorianEvent::Failed { .. })))
            .await;
        assert_eq!(
            failed,
            EventKind::Historian(HistorianEvent::Failed {
                id: 2,
                error: "Cancelled".into()
            })
        );
        // Both stopped on the server too.
        for _ in 0..50 {
            if *h.cancels.lock().expect("lock") == 2 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("cancels: {}", h.cancels.lock().expect("lock"));
    }

    #[test]
    fn conversions() {
        let s = sample_of(Sample {
            at_ms: 5,
            value: Value::Int(3),
            quality: mt_historian::Quality {
                good: false,
                raw: RawQuality::Code(600),
            },
        });
        assert_eq!(
            s,
            HistorianSample {
                at_ms: 5,
                value: HistorianValue::Number(3.0),
                good: false,
                quality: Some("600".into())
            }
        );
        let tag = pressure();
        assert_eq!(tag_of(tag_ref(&tag)), tag);
        let spec = HistorianSpec::ignition("db", "ignition", "ro");
        let c = db_config(&spec);
        assert_eq!(
            (c.port, c.tls, c.statement_timeout),
            (5432, TlsMode::Verify, Duration::from_secs(30))
        );
    }
}
