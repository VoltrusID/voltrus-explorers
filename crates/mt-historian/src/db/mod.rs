//! The SQL layer under the drivers: one [`Db`] per database client, rows as [`Cell`]s.
//!
//! A driver (Ignition, Timescale) is written once against [`Db`] and [`Dialect`]; PostgreSQL is
//! [`pg::PgDb`]. MySQL/MariaDB (`mysql_async`), SQL Server (`tiberius`) and the SQLite demo historian
//! (`rusqlite`) slot in as further implementations.

pub mod pg;

use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::{Error, Result};

/// One value of a result row, mapped from the database's own type.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Null,
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    /// A timestamp, as epoch milliseconds (UTC).
    Time(i64),
    /// A type this layer does not map, by name.
    Other(String),
}

impl Cell {
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Cell::Int(v) => Some(*v),
            Cell::Float(v) if v.fract() == 0.0 && v.is_finite() => Some(*v as i64),
            Cell::Bool(v) => Some(i64::from(*v)),
            Cell::Text(t) => t.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Cell::Int(v) => Some(*v as f64),
            Cell::Float(v) => Some(*v),
            Cell::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
            Cell::Text(t) => t.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Cell::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Cell::Null)
    }
}

/// A bind parameter.
#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    Int(i64),
    Text(String),
    /// A timestamp (UTC epoch milliseconds) for a `timestamptz` comparison.
    Time(i64),
    IntList(Vec<i64>),
    TextList(Vec<String>),
}

/// One statement a driver runs, with what Traffic shows for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<Param>,
    /// One line for Traffic, e.g. `SELECT sqlt_data_1_2026_12 · 3 tags`.
    pub summary: String,
}

impl Statement {
    pub fn new(summary: impl Into<String>, sql: impl Into<String>, params: Vec<Param>) -> Self {
        Statement {
            sql: sql.into(),
            params,
            summary: summary.into(),
        }
    }
}

/// What happened to one statement, for Traffic.
#[derive(Debug, Clone, PartialEq)]
pub struct StatementReport {
    pub summary: String,
    pub sql: String,
    pub rows: u64,
    /// Bytes of the values received (the wire size without protocol framing).
    pub bytes: u64,
    pub duration: Duration,
    pub error: Option<String>,
}

/// Called after every statement, successful or not.
pub type StatementObserver = Arc<dyn Fn(StatementReport) + Send + Sync>;

/// The SQL dialect of a [`Db`], for the templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Postgres,
}

impl Dialect {
    /// Quotes an identifier that [`valid_ident`] accepted.
    pub fn quote(self, ident: &str) -> String {
        match self {
            Dialect::Postgres => format!("\"{}\"", ident.replace('"', "\"\"")),
        }
    }

    /// The placeholder of the `n`th (1-based) bind parameter.
    pub fn param(self, n: usize) -> String {
        match self {
            Dialect::Postgres => format!("${n}"),
        }
    }
}

/// Stops the statement running on a connection, from another task.
#[derive(Clone)]
pub struct CancelHandle(Arc<dyn Cancel>);

#[async_trait]
pub trait Cancel: Send + Sync {
    async fn cancel(&self) -> Result<()>;
}

impl CancelHandle {
    pub fn new(inner: Arc<dyn Cancel>) -> Self {
        CancelHandle(inner)
    }

    pub async fn cancel(&self) -> Result<()> {
        self.0.cancel().await
    }
}

impl std::fmt::Debug for CancelHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CancelHandle")
    }
}

/// A read-only database connection.
#[async_trait]
pub trait Db: Send + Sync {
    fn dialect(&self) -> Dialect;

    /// Runs one `SELECT` / `WITH` statement, handing each row to `on_row` as it arrives. `on_row` returns
    /// `Break` to stop early (the rest of the result is discarded). Returns the rows handed over.
    async fn query(
        &self,
        stmt: &Statement,
        on_row: &mut (dyn FnMut(Vec<Cell>) -> ControlFlow<()> + Send),
    ) -> Result<u64>;

    /// The server's name and version, e.g. `PostgreSQL 16.4`.
    async fn server_version(&self) -> Result<String>;

    fn cancel_handle(&self) -> CancelHandle;
}

/// Runs `stmt` and collects every row.
pub async fn query_all(db: &dyn Db, stmt: &Statement) -> Result<Vec<Vec<Cell>>> {
    let mut rows = Vec::new();
    db.query(stmt, &mut |row| {
        rows.push(row);
        ControlFlow::Continue(())
    })
    .await?;
    Ok(rows)
}

/// The read-only rule every statement passes before it is sent: one statement, starting with `SELECT`
/// or `WITH`, with no data-changing keyword outside string literals.
pub fn check_read_only(sql: &str) -> Result<()> {
    let code = strip_literals(sql);
    let lower = code.to_ascii_lowercase();
    let first = lower.split_whitespace().next().unwrap_or("");
    if first != "select" && first != "with" {
        return Err(Error::Refused(format!(
            "only SELECT statements are sent, not `{first}`"
        )));
    }
    if lower.trim_end().trim_end_matches(';').contains(';') {
        return Err(Error::Refused("one statement at a time".into()));
    }
    const WRITES: [&str; 14] = [
        "insert", "update", "delete", "merge", "drop", "alter", "create", "truncate", "grant",
        "revoke", "copy", "call", "exec", "into",
    ];
    for word in lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if WRITES.contains(&word) {
            return Err(Error::Refused(format!(
                "`{word}` is not allowed in a historian query"
            )));
        }
    }
    Ok(())
}

/// `sql` with the contents of '…' literals and "…" identifiers blanked out.
fn strip_literals(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut quote: Option<char> = None;
    for c in sql.chars() {
        match quote {
            Some(q) if c == q => {
                quote = None;
                out.push(c);
            }
            Some(_) => out.push(' '),
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                }
                out.push(c);
            }
        }
    }
    out
}

/// A table or column name the engine may put into a statement: ASCII letters, digits and `_`, at most
/// 63 characters, not starting with a digit.
pub fn valid_ident(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.as_bytes()[0].is_ascii_digit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_rule() {
        assert!(check_read_only("SELECT 1").is_ok());
        assert!(check_read_only("  with x AS (SELECT 1) SELECT * FROM x;").is_ok());
        assert!(check_read_only("SELECT * FROM t WHERE name = 'drop table; insert'").is_ok());
        assert!(check_read_only("SELECT \"update\" FROM t").is_ok());
        assert!(check_read_only("SELECT created, retired, updated_at FROM t").is_ok());
        assert!(check_read_only("INSERT INTO t VALUES (1)").is_err());
        assert!(check_read_only("SELECT 1; DELETE FROM t").is_err());
        assert!(check_read_only("SELECT * INTO copy_t FROM t").is_err());
        assert!(check_read_only("WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d").is_err());
        assert!(check_read_only("").is_err());
    }

    #[test]
    fn identifiers() {
        assert!(valid_ident("sqlt_data_1_2026_12"));
        assert!(valid_ident("Readings"));
        assert!(!valid_ident(""));
        assert!(!valid_ident("1abc"));
        assert!(!valid_ident("a;b"));
        assert!(!valid_ident("a\"b"));
        assert!(!valid_ident("plant.readings"));
        assert!(!valid_ident(&"a".repeat(64)));
        assert_eq!(Dialect::Postgres.quote("Weird\"Name"), "\"Weird\"\"Name\"");
        assert_eq!(Dialect::Postgres.param(3), "$3");
    }

    #[test]
    fn cell_conversions() {
        assert_eq!(Cell::Int(4).as_f64(), Some(4.0));
        assert_eq!(Cell::Float(4.0).as_i64(), Some(4));
        assert_eq!(Cell::Float(4.5).as_i64(), None);
        assert_eq!(Cell::Text(" 12 ".into()).as_i64(), Some(12));
        assert_eq!(Cell::Bool(true).as_i64(), Some(1));
        assert_eq!(Cell::Null.as_f64(), None);
        assert_eq!(Cell::Time(5).as_i64(), None);
    }
}
