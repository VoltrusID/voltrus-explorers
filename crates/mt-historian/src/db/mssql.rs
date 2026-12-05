//! SQL Server through `tiberius`, with rustls for TLS. SQL logins only for now.
//!
//! The connect code and the type mapping follow the retired MSSQLTui (`dzulfikar08/mssqltui`, GPL-3.0,
//! same author): `build_client`, `cell_from` and `decimal_text`, changed for TLS, cancellation and
//! parameters. SQL Server has no session-wide read-only switch: the session asks for read-only
//! application intent (honoured by availability-group listeners with read-only routing), runs at
//! `READ COMMITTED`, and the statement guard sends nothing but `SELECT`. The docs recommend a login with
//! only `db_datareader`.
//!
//! Cancel sends a TDS Attention (tiberius 0.13's `cancel_query`), which stops the batch on the server.
//! If the server does not acknowledge it in time, the connection is dropped and the next statement
//! reconnects. The query timeout is enforced the same way, client-side.
//!
//! Windows (NTLM) and Kerberos logins are not supported yet: tiberius has them (`winauth` on Windows,
//! `sspi-rs` on Unix, `integrated-auth-gssapi`), but there is no domain-joined SQL Server to test them
//! against.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::TryStreamExt;
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, FromSql, Query};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, Notify};
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use super::{
    Cancel, CancelHandle, Cell, Db, DbConfig, Dialect, Param, Statement, StatementObserver,
    StatementReport, TlsMode,
};
use crate::{Error, Result};

/// SQL Server's port.
pub const MSSQL_PORT: u16 = 1433;

/// How long a cancelled statement's Attention may take to be acknowledged before the connection is
/// dropped instead.
const ATTENTION_GRACE: Duration = Duration::from_secs(5);

type Conn = Client<Compat<TcpStream>>;

/// The connection, and whether a statement may still be running on it: a statement whose future was
/// dropped (the engine aborts a read's task, timeouts drop futures) leaves the connection mid-response.
struct Slot {
    conn: Conn,
    dirty: bool,
}

type Shared = Arc<Mutex<Option<Slot>>>;

/// One SQL Server connection (reopened after a cancel the server did not acknowledge).
pub struct MssqlDb {
    config: Config,
    connect_timeout: Duration,
    statement_timeout: Duration,
    conn: Shared,
    cancel: Arc<Notify>,
    version: String,
    observer: Option<StatementObserver>,
}

impl MssqlDb {
    /// Connects with a SQL login, read-only application intent and `READ COMMITTED`.
    pub async fn connect(
        config: &DbConfig,
        observer: Option<StatementObserver>,
    ) -> Result<MssqlDb> {
        super::ensure_crypto_provider();
        let tiberius_config = tiberius_config(config)?;
        let mut conn = open(&tiberius_config, config.connect_timeout).await?;
        let version = text_of(
            &mut conn,
            "SELECT CAST(SERVERPROPERTY('ProductVersion') AS nvarchar(128))",
        )
        .await
        .map_err(|e| Error::Connect(describe(&e)))?;
        Ok(MssqlDb {
            config: tiberius_config,
            connect_timeout: config.connect_timeout,
            statement_timeout: config.statement_timeout,
            conn: Arc::new(Mutex::new(Some(Slot { conn, dirty: false }))),
            cancel: Arc::new(Notify::new()),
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

/// Why a statement stopped before its end.
enum Stopped {
    Cancelled,
    TimedOut,
}

#[async_trait]
impl Db for MssqlDb {
    fn dialect(&self) -> Dialect {
        Dialect::Mssql
    }

    async fn query(
        &self,
        stmt: &Statement,
        on_row: &mut (dyn FnMut(Vec<Cell>) -> ControlFlow<()> + Send),
    ) -> Result<u64> {
        super::check_read_only(&stmt.sql)?;
        let mut query = Query::new(stmt.sql.as_str());
        for p in &stmt.params {
            match p {
                Param::Int(v) => query.bind(*v),
                Param::Text(s) => query.bind(s.clone()),
                Param::Time(ms) => query.bind(datetime_of(*ms)),
                Param::IntList(_) | Param::TextList(_) => {
                    return Err(Error::Invalid(
                        "SQL Server has no array parameters; list each value".into(),
                    ));
                }
            }
        }
        let mut guard = self.conn.lock().await;
        if guard.as_ref().is_some_and(|s| s.dirty) {
            stop(&mut guard).await;
        }
        if guard.is_none() {
            let conn = open(&self.config, self.connect_timeout).await?;
            *guard = Some(Slot { conn, dirty: false });
        }
        let started = Instant::now();
        let mut rows = 0u64;
        let mut bytes = 0u64;
        let outcome = {
            let Some(slot) = guard.as_mut() else {
                return Err(Error::Connect("no connection".into()));
            };
            slot.dirty = true;
            let conn = &mut slot.conn;
            let work = async {
                let mut stream = query.query(conn).await?.into_row_stream();
                while let Some(row) = stream.try_next().await? {
                    let mut cells = Vec::with_capacity(row.len());
                    for data in row {
                        let (cell, len) = decode(&data);
                        bytes += len as u64;
                        cells.push(cell);
                    }
                    rows += 1;
                    if on_row(cells).is_break() {
                        return Ok(false);
                    }
                }
                Ok::<bool, tiberius::error::Error>(true)
            };
            tokio::select! {
                r = work => Ok(r),
                () = self.cancel.notified() => Err(Stopped::Cancelled),
                () = tokio::time::sleep(self.statement_timeout) => Err(Stopped::TimedOut),
            }
        };
        let result = match outcome {
            // Read to the end.
            Ok(Ok(true)) => {
                if let Some(slot) = guard.as_mut() {
                    slot.dirty = false;
                }
                Ok(rows)
            }
            // The caller stopped early: the rest of the result is still coming, so tell the server.
            Ok(Ok(false)) => {
                stop(&mut guard).await;
                Ok(rows)
            }
            Ok(Err(e)) => {
                match (&e, guard.as_mut()) {
                    // A server error ends the request: the connection is in step again.
                    (tiberius::error::Error::Server(_), Some(slot)) => slot.dirty = false,
                    _ => *guard = None,
                }
                Err(query_error(&e))
            }
            Err(why) => {
                stop(&mut guard).await;
                Err(match why {
                    Stopped::Cancelled => Error::Cancelled,
                    Stopped::TimedOut => {
                        Error::Query("the statement ran past the query timeout".into())
                    }
                })
            }
        };
        match &result {
            Ok(_) => self.report(stmt, rows, bytes, started, None),
            Err(e) => self.report(stmt, rows, bytes, started, Some(e.to_string())),
        }
        result
    }

    async fn server_version(&self) -> Result<String> {
        // "16.0.4165.4" → SQL Server 2022 (16.0.4165.4)
        let major: u32 = self
            .version
            .split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap_or(0);
        let name = match major {
            17 => "SQL Server 2025",
            16 => "SQL Server 2022",
            15 => "SQL Server 2019",
            14 => "SQL Server 2017",
            13 => "SQL Server 2016",
            12 => "SQL Server 2014",
            11 => "SQL Server 2012",
            _ => "SQL Server",
        };
        Ok(format!("{name} ({})", self.version))
    }

    fn cancel_handle(&self) -> CancelHandle {
        CancelHandle::new(Arc::new(MssqlCancel {
            running: self.cancel.clone(),
            conn: self.conn.clone(),
        }))
    }
}

/// Stops what is still running on the connection: an Attention, or dropping the connection when the
/// server does not acknowledge it in time.
async fn stop(guard: &mut Option<Slot>) {
    let Some(slot) = guard.as_mut() else {
        return;
    };
    match tokio::time::timeout(ATTENTION_GRACE, slot.conn.cancel_query()).await {
        Ok(Ok(())) => slot.dirty = false,
        _ => *guard = None,
    }
}

struct MssqlCancel {
    running: Arc<Notify>,
    conn: Shared,
}

#[async_trait]
impl Cancel for MssqlCancel {
    async fn cancel(&self) -> Result<()> {
        // A statement still being read stops itself (and sends the Attention).
        self.running.notify_waiters();
        // One whose reader is gone (its task aborted) left the connection dirty: stop it now rather
        // than at the next statement. Busy means a new statement already took over and cleaned up.
        if let Ok(mut guard) = self.conn.try_lock()
            && guard.as_ref().is_some_and(|s| s.dirty)
        {
            stop(&mut guard).await;
        }
        Ok(())
    }
}

fn tiberius_config(config: &DbConfig) -> Result<Config> {
    let mut c = Config::new();
    c.host(&config.host);
    c.port(config.port);
    c.database(&config.database);
    c.application_name(&config.application_name);
    c.authentication(AuthMethod::sql_server(
        &config.user,
        config.password.as_deref().unwrap_or(""),
    ));
    c.readonly(true);
    // The engine enforces the query timeout itself (and cancels); this only catches a dead server.
    c.command_timeout(None);
    match config.tls {
        // SQL Server encrypts the login even then; its certificate is not checked for that.
        TlsMode::Off => {
            c.encryption(EncryptionLevel::Off);
            c.trust_cert();
        }
        TlsMode::Required => {
            c.encryption(EncryptionLevel::Required);
            c.trust_cert();
        }
        TlsMode::Verify => {
            c.encryption(EncryptionLevel::Required);
            if config.trust_server_certificate {
                c.trust_cert();
            } else if let Some(path) = &config.ca_file {
                if !path.is_file() {
                    return Err(Error::Tls(format!("{}: no such file", path.display())));
                }
                c.trust_cert_ca(path.display());
            }
        }
    }
    Ok(c)
}

async fn open(config: &Config, timeout: Duration) -> Result<Conn> {
    let connecting = async {
        let mut config = config.clone();
        // An availability group listener may route a read-only session to a secondary: once.
        for _ in 0..2 {
            let tcp = TcpStream::connect(config.get_addr())
                .await
                .map_err(|e| Error::Connect(e.to_string()))?;
            tcp.set_nodelay(true).ok();
            match Client::connect(config.clone(), tcp.compat_write()).await {
                Ok(mut conn) => {
                    conn.simple_query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                        .await
                        .map_err(|e| Error::Connect(describe(&e)))?
                        .into_results()
                        .await
                        .map_err(|e| Error::Connect(describe(&e)))?;
                    return Ok(conn);
                }
                Err(tiberius::error::Error::Routing { host, port }) => {
                    config.host(&host);
                    config.port(port);
                }
                Err(e) => return Err(connect_error(&e)),
            }
        }
        Err(Error::Connect("routed more than once".into()))
    };
    tokio::time::timeout(timeout, connecting)
        .await
        .map_err(|_| Error::Connect("timed out".into()))?
}

async fn text_of(conn: &mut Conn, sql: &str) -> tiberius::Result<String> {
    let rows = conn.simple_query(sql).await?.into_first_result().await?;
    Ok(rows
        .first()
        .and_then(|r| r.get::<&str, _>(0))
        .unwrap_or_default()
        .to_string())
}

/// A value of a result row plus its size. From MSSQLTui's `cell_from`.
fn decode(data: &ColumnData<'static>) -> (Cell, usize) {
    match data {
        ColumnData::U8(Some(v)) => (Cell::Int(i64::from(*v)), 1),
        ColumnData::I16(Some(v)) => (Cell::Int(i64::from(*v)), 2),
        ColumnData::I32(Some(v)) => (Cell::Int(i64::from(*v)), 4),
        ColumnData::I64(Some(v)) => (Cell::Int(*v), 8),
        ColumnData::F32(Some(v)) => (Cell::Float(f64::from(*v)), 4),
        ColumnData::F64(Some(v)) => (Cell::Float(*v), 8),
        ColumnData::Bit(Some(v)) => (Cell::Bool(*v), 1),
        ColumnData::String(Some(s)) => (Cell::Text(s.to_string()), s.len()),
        ColumnData::Guid(Some(g)) => (Cell::Text(g.to_string()), 16),
        ColumnData::Numeric(Some(n)) => (
            Cell::Float(n.value() as f64 / 10f64.powi(i32::from(n.scale()))),
            17,
        ),
        ColumnData::Binary(Some(b)) => (Cell::Other("binary".into()), b.len()),
        ColumnData::Xml(Some(_)) => (Cell::Other("xml".into()), 0),
        ColumnData::DateTime(Some(_))
        | ColumnData::SmallDateTime(Some(_))
        | ColumnData::DateTime2(Some(_))
        | ColumnData::Date(Some(_)) => {
            // Stored without a zone: read as UTC, as Ignition writes it.
            match chrono::NaiveDateTime::from_sql(data) {
                Ok(Some(t)) => (Cell::Time(t.and_utc().timestamp_millis()), 8),
                _ => (Cell::Other("datetime".into()), 8),
            }
        }
        ColumnData::DateTimeOffset(Some(_)) => {
            match chrono::DateTime::<chrono::Utc>::from_sql(data) {
                Ok(Some(t)) => (Cell::Time(t.timestamp_millis()), 10),
                _ => (Cell::Other("datetimeoffset".into()), 10),
            }
        }
        ColumnData::Time(Some(_)) => (Cell::Other("time".into()), 5),
        _ => (Cell::Null, 0),
    }
}

fn datetime_of(ms: i64) -> chrono::NaiveDateTime {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .naive_utc()
}

fn describe(e: &tiberius::error::Error) -> String {
    match e {
        tiberius::error::Error::Server(t) => t.message().to_string(),
        other => other.to_string(),
    }
}

fn connect_error(e: &tiberius::error::Error) -> Error {
    match e {
        tiberius::error::Error::Tls(_) => Error::Tls(describe(e)),
        _ => Error::Connect(describe(e)),
    }
}

fn query_error(e: &tiberius::error::Error) -> Error {
    Error::Query(describe(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_column_data() {
        assert_eq!(decode(&ColumnData::I32(Some(-7))).0, Cell::Int(-7));
        assert_eq!(
            decode(&ColumnData::I64(Some(1 << 40))).0,
            Cell::Int(1 << 40)
        );
        assert_eq!(decode(&ColumnData::F64(Some(1.5))).0, Cell::Float(1.5));
        assert_eq!(decode(&ColumnData::Bit(Some(true))).0, Cell::Bool(true));
        assert_eq!(
            decode(&ColumnData::String(Some("AUTO".into()))),
            (Cell::Text("AUTO".into()), 4)
        );
        assert_eq!(decode(&ColumnData::I32(None)), (Cell::Null, 0));
        // MSSQLTui's decimal_text bug: negative decimals. -12.50 = -1250, scale 2.
        let n = tiberius::numeric::Numeric::new_with_scale(-1250, 2);
        assert_eq!(decode(&ColumnData::Numeric(Some(n))).0, Cell::Float(-12.5));
    }

    #[test]
    fn datetimes_are_utc_epoch_ms() {
        let t = datetime_of(1_796_083_200_123);
        assert_eq!(t.and_utc().timestamp_millis(), 1_796_083_200_123);
        let cd = ColumnData::DateTime2(Some(tiberius::time::DateTime2::new(
            tiberius::time::Date::new(
                // Days from 0001-01-01 to 2026-12-01.
                (chrono::NaiveDate::from_ymd_opt(2026, 12, 1).expect("date")
                    - chrono::NaiveDate::from_ymd_opt(1, 1, 1).expect("date"))
                .num_days() as u32,
            ),
            tiberius::time::Time::new(0, 7),
        )));
        assert_eq!(decode(&cd).0, Cell::Time(1_796_083_200_000));
    }

    #[test]
    fn configs() {
        let mut c = DbConfig::new("db", "ignition", "ro");
        c.port = MSSQL_PORT;
        assert!(tiberius_config(&c).is_ok());
        c.ca_file = Some("/no/such/ca.pem".into());
        assert!(matches!(tiberius_config(&c), Err(Error::Tls(_))));
        c.trust_server_certificate = true;
        assert!(tiberius_config(&c).is_ok(), "trusting skips the CA file");
    }
}
