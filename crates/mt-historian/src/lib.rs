//! Read-only clients for SQL-backed process historians.
//!
//! One async trait, [`Historian`], with a driver per historian:
//!
//! - [`ignition`]: the Ignition SQL historian (8.1 and 8.3), on PostgreSQL for now. MySQL/MariaDB and
//!   SQL Server plug in as further [`db::Db`] implementations and [`db::Dialect`] variants.
//! - [`timeseries`]: TimescaleDB or plain PostgreSQL tables the user maps (narrow or wide).
//! - [`demo`]: a generated Ignition historian in SQLite for the in-app demo.
//!
//! [`export`] writes a read's rows as CSV.
//!
//! Every driver talks SQL through [`db::Db`], which refuses anything but `SELECT` / `WITH` and runs on a
//! read-only session where the database has one. Times are UTC epoch milliseconds throughout.
//!
//! Design: `apps/voltrus-tools/docs/historian.md`.

pub mod bucket;
pub mod db;
pub mod demo;
pub mod export;
pub mod ignition;
pub mod timeseries;
pub mod types;

pub use bucket::{BUCKET_LADDER_MS, BucketMerger, pick_bucket};
pub use db::{CancelHandle, Statement, StatementObserver, StatementReport};
pub use types::*;

use async_trait::async_trait;

/// Errors from a historian driver.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("connection failed: {0}")]
    Connect(String),
    #[error("TLS: {0}")]
    Tls(String),
    #[error("query failed: {0}")]
    Query(String),
    #[error("the query was cancelled")]
    Cancelled,
    #[error("not a historian database: {0}")]
    Schema(String),
    #[error("refused: {0}")]
    Refused(String),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Receives a read's results as they arrive. Returning [`std::ops::ControlFlow::Break`] stops the read.
pub trait ChunkSink: Send {
    fn chunk(&mut self, chunk: Chunk) -> std::ops::ControlFlow<()>;
}

impl<F: FnMut(Chunk) -> std::ops::ControlFlow<()> + Send> ChunkSink for F {
    fn chunk(&mut self, chunk: Chunk) -> std::ops::ControlFlow<()> {
        self(chunk)
    }
}

/// A historian: tag search and browse, raw and bucketed reads, latest values.
///
/// Implementations are read-only by construction: they hold no statement that writes.
#[async_trait]
pub trait Historian: Send + Sync {
    /// Server version, the schema found, tag count and the stored time span.
    async fn info(&self) -> Result<HistorianInfo>;

    /// Tags whose path matches `query.pattern` (case-insensitive `LIKE`, `%` and `_` wildcards).
    async fn search(&self, query: &SearchQuery) -> Result<Vec<TagRef>>;

    /// Every tag, when there are at most [`BROWSE_LIMIT`]; otherwise only the count (search instead).
    async fn browse(&self, include_retired: bool) -> Result<Browse>;

    /// Every stored sample of `req.tags` in `[start_ms, end_ms)`, in chunks of at most
    /// [`CHUNK_SAMPLES`] per tag, oldest first per tag.
    async fn read_raw(&self, req: &ReadRequest, sink: &mut dyn ChunkSink) -> Result<ReadSummary>;

    /// Min / max / mean / count per `bucket_ms` interval. Numeric tags only: the engine reads text and
    /// date tags raw.
    async fn read_buckets(
        &self,
        req: &ReadRequest,
        bucket_ms: i64,
        sink: &mut dyn ChunkSink,
    ) -> Result<ReadSummary>;

    /// The newest stored sample of each tag (`None` when there is none).
    async fn latest(&self, tags: &[TagRef]) -> Result<Vec<(TagRef, Option<Sample>)>>;

    /// Stops the statement running on this historian's connection, from another task.
    fn cancel_handle(&self) -> CancelHandle;
}

/// Browse loads every tag up to this many active tags; larger systems get search only.
pub const BROWSE_LIMIT: u64 = 200_000;
/// Samples per tag in one [`Chunk`].
pub const CHUNK_SAMPLES: usize = 5_000;
/// Default cap on search results.
pub const SEARCH_LIMIT: u32 = 200;
