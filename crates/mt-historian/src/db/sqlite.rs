//! SQLite through `rusqlite` (SQLite bundled), for the built-in demo historian ([`crate::demo`]) and
//! tests. Not a backend for real historians.
//!
//! The file is opened read-only with `query_only` on. Statements run on a blocking thread and hand
//! rows back in batches, so a slow statement never blocks the async runtime. Cancel and the query
//! timeout interrupt the running statement (`sqlite3_interrupt`).
//!
//! The `ValueRef` mapping follows the retired Sqltui (`dzulfikar08/sqltui`, GPL-3.0, same author).

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, InterruptHandle, OpenFlags};
use tokio::sync::mpsc;

use super::{
    Cancel, CancelHandle, Cell, Db, Dialect, Param, Statement, StatementObserver, StatementReport,
};
use crate::{Error, Result};

/// Rows per batch from the blocking thread.
const BATCH: usize = 512;

/// One SQLite database file, read-only.
pub struct SqliteDb {
    conn: Arc<Mutex<Connection>>,
    interrupt: Arc<InterruptHandle>,
    statement_timeout: Duration,
    path: PathBuf,
    observer: Option<StatementObserver>,
}

impl SqliteDb {
    /// Opens `path` read-only.
    pub fn open(
        path: &Path,
        statement_timeout: Duration,
        observer: Option<StatementObserver>,
    ) -> Result<SqliteDb> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| Error::Connect(format!("{}: {e}", path.display())))?;
        conn.pragma_update(None, "query_only", true)
            .map_err(|e| Error::Connect(e.to_string()))?;
        // The live demo stores new samples while sessions read.
        conn.busy_timeout(Duration::from_secs(2))
            .map_err(|e| Error::Connect(e.to_string()))?;
        Ok(SqliteDb {
            interrupt: Arc::new(conn.get_interrupt_handle()),
            conn: Arc::new(Mutex::new(conn)),
            statement_timeout,
            path: path.to_path_buf(),
            observer,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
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

/// What the blocking thread sends.
enum Batch {
    Rows(Vec<Vec<Cell>>, u64),
    Done(std::result::Result<(), Error>),
}

#[async_trait]
impl Db for SqliteDb {
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }

    async fn query(
        &self,
        stmt: &Statement,
        on_row: &mut (dyn FnMut(Vec<Cell>) -> ControlFlow<()> + Send),
    ) -> Result<u64> {
        super::check_read_only(&stmt.sql)?;
        let started = Instant::now();
        let (tx, mut rx) = mpsc::channel::<Batch>(4);
        let stop = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let worker = {
            let conn = self.conn.clone();
            let sql = stmt.sql.clone();
            let params = stmt.params.clone();
            let stop = stop.clone();
            let timed_out = timed_out.clone();
            tokio::task::spawn_blocking(move || {
                let conn = conn.lock().unwrap_or_else(|p| p.into_inner());
                let done = run(&conn, &sql, &params, &stop, &timed_out, &tx);
                let _ = tx.blocking_send(Batch::Done(done));
            })
        };
        let timer = {
            let interrupt = self.interrupt.clone();
            let timeout = self.statement_timeout;
            let timed_out = timed_out.clone();
            tokio::spawn(async move {
                tokio::time::sleep(timeout).await;
                timed_out.store(true, Ordering::Relaxed);
                interrupt.interrupt();
            })
        };
        let mut rows = 0u64;
        let mut bytes = 0u64;
        let mut outcome: std::result::Result<(), Error> = Ok(());
        'recv: while let Some(batch) = rx.recv().await {
            match batch {
                Batch::Rows(list, size) => {
                    bytes += size;
                    for row in list {
                        rows += 1;
                        if on_row(row).is_break() {
                            stop.store(true, Ordering::Relaxed);
                            self.interrupt.interrupt();
                            break 'recv;
                        }
                    }
                }
                Batch::Done(result) => {
                    outcome = result;
                    break;
                }
            }
        }
        drop(rx);
        let _ = worker.await;
        timer.abort();
        match outcome {
            Ok(()) => {
                self.report(stmt, rows, bytes, started, None);
                Ok(rows)
            }
            Err(e) => {
                self.report(stmt, rows, bytes, started, Some(e.to_string()));
                Err(e)
            }
        }
    }

    async fn server_version(&self) -> Result<String> {
        Ok(format!("SQLite {}", rusqlite::version()))
    }

    fn cancel_handle(&self) -> CancelHandle {
        CancelHandle::new(Arc::new(SqliteCancel(self.interrupt.clone())))
    }
}

/// Runs one statement on the blocking thread, sending rows in batches until done, stopped or the
/// receiver is gone.
fn run(
    conn: &Connection,
    sql: &str,
    params: &[Param],
    stop: &AtomicBool,
    timed_out: &AtomicBool,
    tx: &mpsc::Sender<Batch>,
) -> std::result::Result<(), Error> {
    (|| {
        let mut prepared = conn.prepare(sql).map_err(|e| query_error(&e, false))?;
        let values: Vec<rusqlite::types::Value> =
            params.iter().map(value_of).collect::<Result<_>>()?;
        let mut rows = prepared
            .query(rusqlite::params_from_iter(values))
            .map_err(|e| query_error(&e, false))?;
        let columns = rows.as_ref().map_or(0, |s| s.column_count());
        let mut batch = Vec::with_capacity(BATCH);
        let mut size = 0u64;
        loop {
            let row = match rows.next() {
                Ok(Some(row)) => row,
                Ok(None) => break,
                Err(_) if stop.load(Ordering::Relaxed) => return Ok(()),
                Err(e) => return Err(query_error(&e, timed_out.load(Ordering::Relaxed))),
            };
            let mut cells = Vec::with_capacity(columns);
            for i in 0..columns {
                let (cell, len) = decode(row.get_ref(i).map_err(|e| query_error(&e, false))?);
                size += len as u64;
                cells.push(cell);
            }
            batch.push(cells);
            if batch.len() >= BATCH {
                if tx
                    .blocking_send(Batch::Rows(std::mem::take(&mut batch), size))
                    .is_err()
                    || stop.load(Ordering::Relaxed)
                {
                    return Ok(());
                }
                size = 0;
            }
        }
        if !batch.is_empty() {
            let _ = tx.blocking_send(Batch::Rows(batch, size));
        }
        Ok(())
    })()
}

struct SqliteCancel(Arc<InterruptHandle>);

#[async_trait]
impl Cancel for SqliteCancel {
    async fn cancel(&self) -> Result<()> {
        self.0.interrupt();
        Ok(())
    }
}

fn value_of(param: &Param) -> Result<rusqlite::types::Value> {
    use rusqlite::types::Value as V;
    Ok(match param {
        Param::Int(v) | Param::Time(v) => V::Integer(*v),
        Param::Text(s) => V::Text(s.clone()),
        Param::IntList(_) | Param::TextList(_) => {
            return Err(Error::Invalid(
                "SQLite has no array parameters; list each value".into(),
            ));
        }
    })
}

/// From Sqltui's `ValueRef` mapping.
fn decode(v: ValueRef<'_>) -> (Cell, usize) {
    match v {
        ValueRef::Null => (Cell::Null, 0),
        ValueRef::Integer(i) => (Cell::Int(i), 8),
        ValueRef::Real(f) => (Cell::Float(f), 8),
        ValueRef::Text(t) => (Cell::Text(String::from_utf8_lossy(t).into_owned()), t.len()),
        ValueRef::Blob(b) => (Cell::Other("blob".into()), b.len()),
    }
}

fn query_error(e: &rusqlite::Error, timed_out: bool) -> Error {
    if let rusqlite::Error::SqliteFailure(f, _) = e
        && f.code == rusqlite::ErrorCode::OperationInterrupted
    {
        return if timed_out {
            Error::Query("the statement ran past the query timeout".into())
        } else {
            Error::Cancelled
        };
    }
    Error::Query(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::query_all;

    fn db_with(sql: &str) -> (tempfile::TempDir, SqliteDb) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("t.sqlite");
        Connection::open(&path)
            .expect("create")
            .execute_batch(sql)
            .expect("fill");
        let db = SqliteDb::open(&path, Duration::from_secs(5), None).expect("open");
        (dir, db)
    }

    #[tokio::test]
    async fn reads_rows_in_batches_and_stops_early() {
        let (_dir, db) = db_with(
            "CREATE TABLE t (n INTEGER, x REAL, s TEXT);
             WITH RECURSIVE c(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM c WHERE n < 1999)
             INSERT INTO t SELECT n, n / 2.0, 'r' || n FROM c;",
        );
        let all = query_all(
            &db,
            &Statement::new(
                "t",
                "SELECT n, x, s FROM t WHERE n >= ?1 AND n < ?2 ORDER BY n",
                vec![Param::Int(10), Param::Int(1500)],
            ),
        )
        .await
        .expect("query");
        assert_eq!(all.len(), 1490);
        assert_eq!(
            all[1],
            vec![Cell::Int(11), Cell::Float(5.5), Cell::Text("r11".into())]
        );
        let mut seen = 0;
        let n = db
            .query(&Statement::new("t", "SELECT n FROM t", vec![]), &mut |_| {
                seen += 1;
                if seen == 700 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            })
            .await
            .expect("query");
        assert_eq!((n, seen), (700, 700));
        // Still usable.
        assert_eq!(
            query_all(&db, &Statement::new("one", "SELECT 1", vec![]))
                .await
                .expect("query")[0][0],
            Cell::Int(1)
        );
    }

    #[tokio::test]
    async fn read_only_cancel_and_timeout() {
        let (_dir, db) = db_with("CREATE TABLE t (n INTEGER);");
        // The guard refuses it; a SELECT can't write either (query_only).
        assert!(matches!(
            query_all(&db, &Statement::new("x", "DELETE FROM t", vec![])).await,
            Err(Error::Refused(_))
        ));
        let slow =
            "WITH RECURSIVE c(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM c) SELECT max(n) FROM c";
        let db = Arc::new(db);
        let running = {
            let db = db.clone();
            tokio::spawn(async move {
                query_all(db.as_ref(), &Statement::new("slow", slow, vec![])).await
            })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        db.cancel_handle().cancel().await.expect("cancel");
        let r = tokio::time::timeout(Duration::from_secs(5), running)
            .await
            .expect("in time")
            .expect("joins");
        assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");

        let quick = SqliteDb::open(db.path(), Duration::from_millis(200), None).expect("open");
        let r = query_all(&quick, &Statement::new("slow", slow, vec![])).await;
        assert!(
            matches!(&r, Err(Error::Query(m)) if m.contains("timeout")),
            "{r:?}"
        );
        assert!(
            quick
                .server_version()
                .await
                .expect("version")
                .starts_with("SQLite 3.")
        );
    }
}
