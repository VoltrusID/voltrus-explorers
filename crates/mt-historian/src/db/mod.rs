//! The SQL layer under the drivers: one [`Db`] per database client, rows as [`Cell`]s.
//!
//! A driver (Ignition, Timescale) is written once against [`Db`] and [`Dialect`]. PostgreSQL is
//! [`pg::PgDb`], MySQL/MariaDB [`mysql::MysqlDb`], SQL Server [`mssql::MssqlDb`] and the SQLite of the
//! demo historian [`sqlite::SqliteDb`].

pub mod mssql;
pub mod mysql;
pub mod pg;
pub mod sqlite;

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::{Error, Result};

/// Transport security.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TlsMode {
    /// Plain TCP.
    Off,
    /// Encrypted; the server certificate is not checked (libpq's `sslmode=require`).
    Required,
    /// Encrypted, with the certificate chain and host name checked against the system's trust store
    /// (plus [`DbConfig::ca_file`]).
    #[default]
    Verify,
}

/// Where and how to connect: the same for every database client ([`pg`], [`mysql`]).
#[derive(Clone)]
pub struct DbConfig {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: Option<String>,
    pub tls: TlsMode,
    /// Accept any server certificate even with [`TlsMode::Verify`].
    pub trust_server_certificate: bool,
    /// Extra CA certificates (PEM) for [`TlsMode::Verify`], e.g. a plant's own CA.
    pub ca_file: Option<PathBuf>,
    pub connect_timeout: Duration,
    /// The server stops any statement that runs longer (PostgreSQL `statement_timeout`, MySQL
    /// `max_execution_time`, MariaDB `max_statement_time`).
    pub statement_timeout: Duration,
    pub application_name: String,
}

impl std::fmt::Debug for DbConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "…"))
            .field("tls", &self.tls)
            .field("trust_server_certificate", &self.trust_server_certificate)
            .field("ca_file", &self.ca_file)
            .finish_non_exhaustive()
    }
}

impl DbConfig {
    /// A connection on PostgreSQL's port; set [`DbConfig::port`] for other databases.
    pub fn new(
        host: impl Into<String>,
        database: impl Into<String>,
        user: impl Into<String>,
    ) -> Self {
        DbConfig {
            host: host.into(),
            port: 5432,
            database: database.into(),
            user: user.into(),
            password: None,
            tls: TlsMode::default(),
            trust_server_certificate: false,
            ca_file: None,
            connect_timeout: Duration::from_secs(10),
            statement_timeout: Duration::from_secs(30),
            application_name: "Voltrus Tools".into(),
        }
    }
}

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

    /// A boolean result: `true`, or a non-zero integer (MySQL and SQL Server have no boolean column).
    pub fn truthy(&self) -> bool {
        match self {
            Cell::Bool(b) => *b,
            Cell::Int(n) => *n != 0,
            _ => false,
        }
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
    /// MySQL 8 and MariaDB 10.2+ (window functions).
    Mysql,
    /// SQL Server 2012+ (`OFFSET … FETCH`).
    Mssql,
    /// SQLite 3.25+ (window functions): the demo historian.
    Sqlite,
}

impl Dialect {
    /// Quotes an identifier that [`valid_ident`] accepted.
    pub fn quote(self, ident: &str) -> String {
        match self {
            Dialect::Postgres | Dialect::Sqlite => {
                format!("\"{}\"", ident.replace('"', "\"\""))
            }
            Dialect::Mysql => format!("`{}`", ident.replace('`', "``")),
            Dialect::Mssql => format!("[{}]", ident.replace(']', "]]")),
        }
    }

    /// The placeholder of the `n`th (1-based) bind parameter. Templates may use one placeholder more
    /// than once. MySQL has only positional `?`, so [`mysql::MysqlDb`] rewrites `$n` to `?` and repeats
    /// the parameter as needed.
    pub fn param(self, n: usize) -> String {
        match self {
            Dialect::Postgres | Dialect::Mysql => format!("${n}"),
            Dialect::Mssql => format!("@P{n}"),
            Dialect::Sqlite => format!("?{n}"),
        }
    }

    /// `LIKE` with `\` as the escape character (what [`crate::SearchQuery::contains`] writes). PostgreSQL
    /// and MySQL escape with `\` by default; SQL Server has no default.
    pub fn like(self, left: &str, right: &str) -> String {
        match self {
            Dialect::Postgres | Dialect::Mysql => format!("{left} LIKE {right}"),
            Dialect::Mssql | Dialect::Sqlite => format!("{left} LIKE {right} ESCAPE '\\'"),
        }
    }

    /// Integer division of two integer expressions.
    pub fn int_div(self, left: &str, right: &str) -> String {
        match self {
            Dialect::Postgres | Dialect::Mssql | Dialect::Sqlite => format!("{left} / {right}"),
            Dialect::Mysql => format!("{left} DIV {right}"),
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

/// Installs ring as the process's default rustls provider unless one is installed. Database clients
/// that build their TLS config with `ClientConfig::builder()` (mysql_async, tiberius) need a default,
/// and rustls refuses to pick one when the build has both ring and aws-lc-rs.
pub(crate) fn ensure_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // ring, as db/pg.rs uses. Losing a race to another installer is fine.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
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
        assert_eq!(Dialect::Mysql.quote("odd`name"), "`odd``name`");
        assert_eq!(
            Dialect::Mysql.int_div("t_stamp", "60000"),
            "t_stamp DIV 60000"
        );
        assert_eq!(Dialect::Mssql.quote("odd]name"), "[odd]]name]");
        assert_eq!(Dialect::Mssql.param(2), "@P2");
        assert_eq!(Dialect::Mssql.like("a", "b"), "a LIKE b ESCAPE '\\'");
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
        assert!(Cell::Bool(true).truthy() && Cell::Int(1).truthy());
        assert!(!Cell::Int(0).truthy() && !Cell::Null.truthy() && !Cell::Text("1".into()).truthy());
    }
}
