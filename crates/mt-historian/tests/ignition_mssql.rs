//! The Ignition driver against SQL Server 2022 with Ignition's tables
//! (`apps/voltrus-tools/tests/historian/ignition/mssql-fixture.sql`): the shared cases in
//! `common/ignition.rs`, then what is SQL Server's own (session settings, cancel, timeout, TLS).
//!
//! Skipped unless `HISTORIAN_IT=1`; start the database first:
//!
//! ```sh
//! docker compose -f apps/voltrus-tools/tests/historian/docker-compose.yml up -d --wait
//! HISTORIAN_IT=1 cargo test -p mt-historian
//! ```
//!
//! `HISTORIAN_IGNITION_MSSQL` overrides `host:port` (default `127.0.0.1:51433`).

#[macro_use]
mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::future::BoxFuture;
use mt_historian::db::mssql::MssqlDb;
use mt_historian::db::{Cell, Db, DbConfig, Param, Statement, TlsMode, query_all};
use mt_historian::ignition::{Ignition, IgnitionOptions};
use mt_historian::*;

/// A recursive CTE runs row by row: tens of seconds of work, for cancel and timeout. (A big cross join
/// is no good: SQL Server counts billions of rows in well under a second.)
const SLOW: &str = "WITH n AS (SELECT CAST(1 AS BIGINT) AS i UNION ALL SELECT i + 1 FROM n WHERE i < 100000000) \
                    SELECT COUNT_BIG(*) FROM n OPTION (MAXRECURSION 0)";

fn config() -> DbConfig {
    let addr =
        std::env::var("HISTORIAN_IGNITION_MSSQL").unwrap_or_else(|_| "127.0.0.1:51433".into());
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let mut c = DbConfig::new(host, "ignition", "historian_ro");
    c.port = port.parse().expect("port");
    c.password = Some("ro pass with spaces 1A".into());
    c.tls = TlsMode::Off;
    c
}

fn connect(options: IgnitionOptions) -> BoxFuture<'static, Ignition> {
    Box::pin(async move {
        Ignition::connect_mssql(&config(), options, None)
            .await
            .expect("connects")
    })
}

ignition_cases!(connect, "SQL Server 2022");

async fn one(db: &dyn Db, sql: &str) -> Result<Vec<Vec<Cell>>> {
    query_all(db, &Statement::new("test", sql, vec![])).await
}

#[tokio::test]
async fn info_refuses_a_database_without_ignition_tables() {
    require_db!();
    let mut c = config();
    c.database = "master".into();
    c.user = "sa".into();
    c.password = Some("Test-pass-1".into());
    let h = Ignition::connect_mssql(&c, IgnitionOptions::default(), None)
        .await
        .expect("connects");
    assert!(matches!(h.info().await, Err(Error::Schema(_))));
}

#[tokio::test]
async fn session_settings_parameters_and_types() {
    require_db!();
    let reports = Arc::new(Mutex::new(Vec::new()));
    let sink = reports.clone();
    let observer: StatementObserver = Arc::new(move |r| sink.lock().expect("lock").push(r));
    let db = MssqlDb::connect(&config(), Some(observer))
        .await
        .expect("connects");
    // 2 = READ COMMITTED.
    let rows = one(
        &db,
        "SELECT transaction_isolation_level FROM sys.dm_exec_sessions WHERE session_id = @@SPID",
    )
    .await
    .expect("query");
    assert_eq!(rows[0][0], Cell::Int(2));
    let refused = one(&db, "DELETE FROM sqlth_te").await;
    assert!(matches!(refused, Err(Error::Refused(_))));
    // A parameter used twice, text, a DATETIME and a decimal.
    let rows = query_all(
        &db,
        &Statement::new(
            "params",
            "SELECT tagpath, @P2 + 0, @P2 * 2, created, CAST(1.25 AS DECIMAL(9, 2)) FROM sqlth_te WHERE tagpath = @P1",
            vec![Param::Text("edge/temp".into()), Param::Int(21)],
        ),
    )
    .await
    .expect("query");
    assert_eq!(rows[0][0].as_text(), Some("edge/temp"));
    assert_eq!(
        (rows[0][1].as_i64(), rows[0][2].as_i64()),
        (Some(21), Some(42))
    );
    assert_eq!(rows[0][3], Cell::Int(1_796_083_200_000));
    assert_eq!(rows[0][4], Cell::Float(1.25));
    let rows = one(
        &db,
        "SELECT datevalue FROM sqlt_data_1_2026_12 WHERE tagid = 7 AND t_stamp = 1796083200000",
    )
    .await
    .expect("query");
    assert_eq!(rows[0][0], Cell::Time(1_796_083_200_000));
    let reports = reports.lock().expect("lock");
    assert_eq!(reports.len(), 3, "the refused statement never ran");
    assert!(reports.iter().all(|r| r.error.is_none()));
}

#[tokio::test]
async fn cancel_stops_a_running_statement() {
    require_db!();
    let db = Arc::new(MssqlDb::connect(&config(), None).await.expect("connects"));
    let handle = db.cancel_handle();
    let running = {
        let db = db.clone();
        tokio::spawn(async move { one(db.as_ref(), SLOW).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let started = Instant::now();
    handle.cancel().await.expect("cancel");
    let r = tokio::time::timeout(Duration::from_secs(10), running)
        .await
        .expect("stops in time")
        .expect("joins");
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "{:?}",
        started.elapsed()
    );
    // The connection still works.
    assert_eq!(
        one(db.as_ref(), "SELECT 1").await.expect("query")[0][0],
        Cell::Int(1)
    );
}

#[tokio::test]
async fn an_aborted_read_is_stopped_by_the_cancel_handle() {
    require_db!();
    // What the engine does: abort the read's task, then cancel.
    let db = Arc::new(MssqlDb::connect(&config(), None).await.expect("connects"));
    let handle = db.cancel_handle();
    let running = {
        let db = db.clone();
        tokio::spawn(async move { one(db.as_ref(), SLOW).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    running.abort();
    let _ = running.await;
    tokio::time::timeout(Duration::from_secs(10), handle.cancel())
        .await
        .expect("cancels in time")
        .expect("cancel");
    let t = Instant::now();
    assert_eq!(
        one(db.as_ref(), "SELECT 2").await.expect("query")[0][0],
        Cell::Int(2)
    );
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
}

#[tokio::test]
async fn an_aborted_read_is_cleaned_up_by_the_next_statement() {
    require_db!();
    let db = Arc::new(MssqlDb::connect(&config(), None).await.expect("connects"));
    let running = {
        let db = db.clone();
        tokio::spawn(async move { one(db.as_ref(), SLOW).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    running.abort();
    let _ = running.await;
    let r = tokio::time::timeout(Duration::from_secs(10), one(db.as_ref(), "SELECT 3"))
        .await
        .expect("in time");
    assert_eq!(r.expect("query")[0][0], Cell::Int(3));
}

#[tokio::test]
async fn statement_timeout_applies() {
    require_db!();
    let mut c = config();
    c.statement_timeout = Duration::from_millis(500);
    let db = MssqlDb::connect(&c, None).await.expect("connects");
    let r = one(&db, SLOW).await;
    assert!(
        matches!(&r, Err(Error::Query(m)) if m.contains("timeout")),
        "{r:?}"
    );
    assert!(one(&db, "SELECT 1").await.is_ok());
}

#[tokio::test]
async fn tls_modes() {
    require_db!();
    let mut c = config();
    c.tls = TlsMode::Required;
    let db = MssqlDb::connect(&c, None)
        .await
        .expect("TLS without verification connects");
    let rows = one(
        &db,
        "SELECT encrypt_option FROM sys.dm_exec_connections WHERE session_id = @@SPID",
    )
    .await;
    // historian_ro may lack VIEW SERVER STATE on some versions; as sa below it always works.
    if let Ok(rows) = rows {
        assert_eq!(rows[0][0].as_text(), Some("TRUE"));
    }

    c.tls = TlsMode::Verify;
    assert!(matches!(
        MssqlDb::connect(&c, None).await,
        Err(Error::Connect(_) | Error::Tls(_))
    ));
    c.trust_server_certificate = true;
    assert!(MssqlDb::connect(&c, None).await.is_ok());

    let mut sa = config();
    sa.user = "sa".into();
    sa.password = Some("Test-pass-1".into());
    sa.tls = TlsMode::Required;
    let db = MssqlDb::connect(&sa, None).await.expect("connects");
    let rows = one(
        &db,
        "SELECT encrypt_option FROM sys.dm_exec_connections WHERE session_id = @@SPID",
    )
    .await
    .expect("query");
    assert_eq!(rows[0][0].as_text(), Some("TRUE"));

    let mut wrong = config();
    wrong.password = Some("nope".into());
    assert!(matches!(
        MssqlDb::connect(&wrong, None).await,
        Err(Error::Connect(_))
    ));
}
