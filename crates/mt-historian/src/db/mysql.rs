//! MySQL 8 and MariaDB 10.2+ through `mysql_async`, with rustls for TLS.
//!
//! New: the retired TUIs had no MySQL. One connection per [`MysqlDb`], made read-only with
//! `SET SESSION TRANSACTION READ ONLY`, the server's statement timeout set (`max_execution_time` on
//! MySQL, `max_statement_time` on MariaDB) and the session time zone UTC. A running statement is
//! cancelled with `KILL QUERY <connection id>` from a second, short-lived connection.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use futures_util::TryStreamExt;
use mysql_async::consts::ColumnType;
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Opts, OptsBuilder, Params, Row, SslOpts, Value};
use tokio::sync::Mutex;

use super::{
    Cancel, CancelHandle, Cell, Db, DbConfig, Dialect, Param, Statement, StatementObserver,
    StatementReport, TlsMode,
};
use crate::{Error, Result};

/// MySQL's port.
pub const MYSQL_PORT: u16 = 3306;

/// `ER_QUERY_INTERRUPTED`: `KILL QUERY` stopped the statement.
const QUERY_INTERRUPTED: u16 = 1317;
/// `ER_QUERY_TIMEOUT` (MySQL, `max_execution_time`).
const MYSQL_TIMEOUT: u16 = 3024;
/// `ER_STATEMENT_TIMEOUT` (MariaDB, `max_statement_time`).
const MARIADB_TIMEOUT: u16 = 1969;

/// One MySQL or MariaDB connection, read-only.
pub struct MysqlDb {
    conn: Mutex<Conn>,
    /// For the cancel connection.
    opts: Opts,
    id: u32,
    version: String,
    observer: Option<StatementObserver>,
}

impl MysqlDb {
    /// Connects and makes the session read-only, with the statement timeout and UTC set.
    pub async fn connect(
        config: &DbConfig,
        observer: Option<StatementObserver>,
    ) -> Result<MysqlDb> {
        super::ensure_crypto_provider();
        let opts = opts(config)?;
        let mut conn = tokio::time::timeout(config.connect_timeout, Conn::new(opts.clone()))
            .await
            .map_err(|_| Error::Connect("timed out".into()))?
            .map_err(connect_error)?;
        let version: String = conn
            .query_first("SELECT VERSION()")
            .await
            .map_err(connect_error)?
            .unwrap_or_default();
        let timeout_ms = config
            .statement_timeout
            .as_millis()
            .clamp(1, u128::from(u32::MAX));
        let timeout = if is_mariadb(&version) {
            // Seconds, fractions allowed.
            format!(
                "SET SESSION max_statement_time = {:.3}",
                timeout_ms as f64 / 1000.0
            )
        } else {
            format!("SET SESSION max_execution_time = {timeout_ms}")
        };
        for setup in [
            "SET SESSION TRANSACTION READ ONLY",
            timeout.as_str(),
            "SET time_zone = '+00:00'",
        ] {
            conn.query_drop(setup).await.map_err(connect_error)?;
        }
        Ok(MysqlDb {
            id: conn.id(),
            conn: Mutex::new(conn),
            opts,
            version,
            observer,
        })
    }

    fn report(
        &self,
        stmt: &Statement,
        rows: u64,
        bytes: u64,
        started: Instant,
        error: Option<String>,
    ) {
        if let Some(observer) = &self.observer {
            observer(StatementReport {
                summary: stmt.summary.clone(),
                sql: stmt.sql.clone(),
                rows,
                bytes,
                duration: started.elapsed(),
                error,
            });
        }
    }
}

#[async_trait]
impl Db for MysqlDb {
    fn dialect(&self) -> Dialect {
        Dialect::Mysql
    }

    async fn query(
        &self,
        stmt: &Statement,
        on_row: &mut (dyn FnMut(Vec<Cell>) -> ControlFlow<()> + Send),
    ) -> Result<u64> {
        super::check_read_only(&stmt.sql)?;
        let (sql, params) = positional(&stmt.sql, &stmt.params)?;
        let started = Instant::now();
        let mut rows = 0u64;
        let mut bytes = 0u64;
        let mut conn = self.conn.lock().await;
        let result: std::result::Result<(), mysql_async::Error> = async {
            let params = if params.is_empty() {
                Params::Empty
            } else {
                Params::Positional(params)
            };
            let mut result = conn.exec_iter(sql.as_str(), params).await?;
            if let Some(mut stream) = result.stream::<Row>().await? {
                while let Some(row) = stream.try_next().await? {
                    let columns = row.columns();
                    let values = row.unwrap();
                    let mut cells = Vec::with_capacity(values.len());
                    for (value, column) in values.into_iter().zip(columns.iter()) {
                        let (cell, len) = decode(value, column.column_type());
                        bytes += len as u64;
                        cells.push(cell);
                    }
                    rows += 1;
                    if on_row(cells).is_break() {
                        break;
                    }
                }
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => {
                self.report(stmt, rows, bytes, started, None);
                Ok(rows)
            }
            Err(e) => {
                let err = query_error(e);
                self.report(stmt, rows, bytes, started, Some(err.to_string()));
                Err(err)
            }
        }
    }

    async fn server_version(&self) -> Result<String> {
        // "8.4.3" / "11.4.4-MariaDB-ubu2404"
        let number = self.version.split('-').next().unwrap_or("");
        Ok(if is_mariadb(&self.version) {
            format!("MariaDB {number}")
        } else {
            format!("MySQL {number}")
        })
    }

    fn cancel_handle(&self) -> CancelHandle {
        CancelHandle::new(Arc::new(MysqlCancel {
            opts: self.opts.clone(),
            id: self.id,
        }))
    }
}

struct MysqlCancel {
    opts: Opts,
    id: u32,
}

#[async_trait]
impl Cancel for MysqlCancel {
    async fn cancel(&self) -> Result<()> {
        // Not through `Db::query`: `KILL` is not a SELECT, and it changes nothing stored.
        let mut conn = Conn::new(self.opts.clone())
            .await
            .map_err(|e| Error::Query(format!("cancel: {}", describe(&e))))?;
        let killed = conn.query_drop(format!("KILL QUERY {}", self.id)).await;
        let _ = conn.disconnect().await;
        killed.map_err(|e| Error::Query(format!("cancel: {}", describe(&e))))
    }
}

fn is_mariadb(version: &str) -> bool {
    version.to_ascii_lowercase().contains("mariadb")
}

fn opts(config: &DbConfig) -> Result<Opts> {
    let mut b = OptsBuilder::default()
        .ip_or_hostname(config.host.clone())
        .tcp_port(config.port)
        .user(Some(config.user.clone()))
        .pass(config.password.clone())
        .db_name(Some(config.database.clone()))
        .prefer_socket(false)
        .tcp_keepalive(Some(std::time::Duration::from_secs(30)))
        .stmt_cache_size(32);
    b = match config.tls {
        TlsMode::Off => b,
        mode => b.ssl_opts(ssl_opts(
            mode == TlsMode::Required || config.trust_server_certificate,
            config,
        )?),
    };
    Ok(Opts::from(b))
}

fn ssl_opts(skip_verify: bool, config: &DbConfig) -> Result<SslOpts> {
    let ssl = SslOpts::default();
    if skip_verify {
        return Ok(ssl
            .with_danger_accept_invalid_certs(true)
            .with_danger_skip_domain_validation(true));
    }
    // The system's trust store plus the CA file, as for PostgreSQL. mysql_async adds the webpki roots.
    let mut roots: Vec<_> = rustls_native_certs::load_native_certs()
        .certs
        .into_iter()
        .map(|c| c.to_vec().into())
        .collect();
    if let Some(path) = &config.ca_file {
        if !path.is_file() {
            return Err(Error::Tls(format!("{}: no such file", path.display())));
        }
        roots.push(path.clone().into());
    }
    Ok(ssl.with_root_certs(roots))
}

/// Rewrites `$n` placeholders (outside literals and quoted names) to `?`, with the parameters in the
/// order they appear: MySQL has only positional parameters, and a template may use one twice.
fn positional(sql: &str, params: &[Param]) -> Result<(String, Vec<Value>)> {
    let mut out = String::with_capacity(sql.len());
    let mut values = Vec::new();
    let mut quote: Option<char> = None;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                out.push(c);
            }
            None if c == '\'' || c == '"' || c == '`' => {
                quote = Some(c);
                out.push(c);
            }
            None if c == '$' && chars.peek().is_some_and(char::is_ascii_digit) => {
                let mut n = 0usize;
                while let Some(d) = chars.peek().and_then(|d| d.to_digit(10)) {
                    n = n * 10 + d as usize;
                    chars.next();
                }
                let param = n
                    .checked_sub(1)
                    .and_then(|i| params.get(i))
                    .ok_or_else(|| Error::Invalid(format!("no parameter ${n}")))?;
                values.push(value_of(param)?);
                out.push('?');
            }
            None => out.push(c),
        }
    }
    Ok((out, values))
}

fn value_of(param: &Param) -> Result<Value> {
    Ok(match param {
        Param::Int(v) => Value::Int(*v),
        Param::Text(s) => Value::Bytes(s.as_bytes().to_vec()),
        Param::Time(ms) => {
            let (y, mo, d, h, mi, s, us) = civil(*ms);
            Value::Date(y, mo, d, h, mi, s, us)
        }
        Param::IntList(_) | Param::TextList(_) => {
            return Err(Error::Invalid(
                "MySQL has no array parameters; list each value".into(),
            ));
        }
    })
}

/// A value of a result row, by its column type, plus its size.
fn decode(value: Value, ty: ColumnType) -> (Cell, usize) {
    use ColumnType as T;
    match value {
        Value::NULL => (Cell::Null, 0),
        Value::Int(v) => (Cell::Int(v), 8),
        Value::UInt(v) => (Cell::Int(i64::try_from(v).unwrap_or(i64::MAX)), 8),
        Value::Float(v) => (Cell::Float(f64::from(v)), 4),
        Value::Double(v) => (Cell::Float(v), 8),
        Value::Date(y, mo, d, h, mi, s, us) => (Cell::Time(epoch_ms(y, mo, d, h, mi, s, us)), 8),
        Value::Time(..) => (Cell::Other("time".into()), 8),
        Value::Bytes(b) => {
            let len = b.len();
            let cell = match ty {
                T::MYSQL_TYPE_DECIMAL | T::MYSQL_TYPE_NEWDECIMAL => {
                    match std::str::from_utf8(&b)
                        .ok()
                        .and_then(|t| t.trim().parse().ok())
                    {
                        Some(v) => Cell::Float(v),
                        None => Cell::Other("decimal".into()),
                    }
                }
                T::MYSQL_TYPE_LONGLONG
                | T::MYSQL_TYPE_LONG
                | T::MYSQL_TYPE_INT24
                | T::MYSQL_TYPE_SHORT
                | T::MYSQL_TYPE_TINY
                | T::MYSQL_TYPE_YEAR => {
                    match std::str::from_utf8(&b)
                        .ok()
                        .and_then(|t| t.trim().parse().ok())
                    {
                        Some(v) => Cell::Int(v),
                        None => Cell::Other("integer".into()),
                    }
                }
                T::MYSQL_TYPE_FLOAT | T::MYSQL_TYPE_DOUBLE => {
                    match std::str::from_utf8(&b)
                        .ok()
                        .and_then(|t| t.trim().parse().ok())
                    {
                        Some(v) => Cell::Float(v),
                        None => Cell::Other("float".into()),
                    }
                }
                T::MYSQL_TYPE_BIT => {
                    Cell::Int(b.iter().fold(0i64, |acc, x| (acc << 8) | i64::from(*x)))
                }
                T::MYSQL_TYPE_GEOMETRY => Cell::Other("geometry".into()),
                T::MYSQL_TYPE_JSON => Cell::Text(String::from_utf8_lossy(&b).into_owned()),
                _ => match String::from_utf8(b) {
                    Ok(t) => Cell::Text(t),
                    Err(_) => Cell::Other("binary".into()),
                },
            };
            (cell, len)
        }
    }
}

/// Days from 1970-01-01 to a civil date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A DATETIME / TIMESTAMP (read in the session's UTC) as epoch milliseconds.
fn epoch_ms(y: u16, mo: u8, d: u8, h: u8, mi: u8, s: u8, us: u32) -> i64 {
    let days = days_from_civil(i64::from(y), i64::from(mo.max(1)), i64::from(d.max(1)));
    ((days * 24 + i64::from(h)) * 60 + i64::from(mi)) * 60_000
        + i64::from(s) * 1000
        + i64::from(us / 1000)
}

/// Epoch milliseconds as a UTC civil date and time.
fn civil(ms: i64) -> (u16, u8, u8, u8, u8, u8, u32) {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    // civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        u16::try_from(y.clamp(0, 9999)).unwrap_or(0),
        m as u8,
        d as u8,
        (rest / 3_600_000) as u8,
        (rest / 60_000 % 60) as u8,
        (rest / 1000 % 60) as u8,
        (rest % 1000) as u32 * 1000,
    )
}

fn describe(e: &mysql_async::Error) -> String {
    match e {
        mysql_async::Error::Server(s) => s.message.clone(),
        other => {
            let mut text = other.to_string();
            let mut source = std::error::Error::source(other);
            while let Some(s) = source {
                let next = s.to_string();
                if !text.contains(&next) {
                    text.push_str(": ");
                    text.push_str(&next);
                }
                source = s.source();
            }
            text
        }
    }
}

fn connect_error(e: mysql_async::Error) -> Error {
    if let mysql_async::Error::Io(mysql_async::IoError::Tls(_)) = &e {
        return Error::Tls(describe(&e));
    }
    Error::Connect(describe(&e))
}

fn query_error(e: mysql_async::Error) -> Error {
    if let mysql_async::Error::Server(s) = &e {
        match s.code {
            QUERY_INTERRUPTED => return Error::Cancelled,
            MYSQL_TIMEOUT | MARIADB_TIMEOUT => {
                return Error::Query("the statement ran past the query timeout".into());
            }
            _ => {}
        }
    }
    Error::Query(describe(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_become_positional() {
        let params = vec![Param::Int(1), Param::Text("a".into()), Param::Int(3)];
        let (sql, values) = positional(
            "SELECT '$1', `$2` FROM t WHERE a = $1 AND b IN ($2, $3) AND c < $1",
            &params,
        )
        .expect("rewrites");
        assert_eq!(
            sql,
            "SELECT '$1', `$2` FROM t WHERE a = ? AND b IN (?, ?) AND c < ?"
        );
        assert_eq!(
            values,
            vec![
                Value::Int(1),
                Value::Bytes(b"a".to_vec()),
                Value::Int(3),
                Value::Int(1)
            ]
        );
        assert!(positional("SELECT $4", &params).is_err());
        assert!(positional("SELECT $0", &params).is_err());
        assert!(positional("SELECT $1", &[Param::IntList(vec![1])]).is_err());
        let (sql, values) = positional("SELECT 1", &[]).expect("rewrites");
        assert_eq!((sql.as_str(), values.len()), ("SELECT 1", 0));
    }

    #[test]
    fn decodes_by_column_type() {
        use ColumnType as T;
        assert_eq!(
            decode(Value::Int(-4), T::MYSQL_TYPE_LONGLONG).0,
            Cell::Int(-4)
        );
        assert_eq!(
            decode(Value::UInt(u64::MAX), T::MYSQL_TYPE_LONGLONG).0,
            Cell::Int(i64::MAX)
        );
        assert_eq!(
            decode(Value::Double(1.5), T::MYSQL_TYPE_DOUBLE).0,
            Cell::Float(1.5)
        );
        assert_eq!(
            decode(Value::Bytes(b"12.50".to_vec()), T::MYSQL_TYPE_NEWDECIMAL).0,
            Cell::Float(12.5)
        );
        assert_eq!(
            decode(Value::Bytes(b"AUTO".to_vec()), T::MYSQL_TYPE_VAR_STRING),
            (Cell::Text("AUTO".into()), 4)
        );
        assert_eq!(
            decode(Value::Bytes(b"42".to_vec()), T::MYSQL_TYPE_LONG).0,
            Cell::Int(42)
        );
        assert_eq!(decode(Value::NULL, T::MYSQL_TYPE_LONG), (Cell::Null, 0));
        assert_eq!(
            decode(Value::Bytes(vec![0xff, 0xfe]), T::MYSQL_TYPE_BLOB).0,
            Cell::Other("binary".into())
        );
        // 2026-12-01T00:00:00.123Z
        assert_eq!(
            decode(
                Value::Date(2026, 12, 1, 0, 0, 0, 123_456),
                T::MYSQL_TYPE_DATETIME
            )
            .0,
            Cell::Time(1_796_083_200_123)
        );
    }

    #[test]
    fn civil_dates_round_trip() {
        for ms in [
            0,
            1_796_083_200_123,
            951_782_400_000, // 2000-02-29
            -86_400_000,
            1_798_761_599_999,
        ] {
            let (y, mo, d, h, mi, s, us) = civil(ms);
            assert_eq!(epoch_ms(y, mo, d, h, mi, s, us), ms, "{ms}");
        }
        assert_eq!(civil(951_782_400_000), (2000, 2, 29, 0, 0, 0, 0));
        assert_eq!(epoch_ms(1970, 1, 1, 0, 0, 1, 0), 1000);
    }

    #[test]
    fn mariadb_is_told_apart() {
        assert!(is_mariadb("11.4.4-MariaDB-ubu2404"));
        assert!(!is_mariadb("8.4.3"));
    }
}
