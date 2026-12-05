//! The Ignition driver against PostgreSQL with Ignition's tables
//! (`apps/voltrus-tools/tests/historian/ignition/pg-fixture.sql`): the shared cases in
//! `common/ignition.rs`, then what is PostgreSQL's own (read-only session, cancel, timeout, TLS).
//!
//! Skipped unless `HISTORIAN_IT=1`; start the database first:
//!
//! ```sh
//! docker compose -f apps/voltrus-tools/tests/historian/docker-compose.yml up -d --wait
//! HISTORIAN_IT=1 cargo test -p mt-historian
//! ```
//!
//! `HISTORIAN_IGNITION_PG` overrides `host:port` (default `127.0.0.1:55432`).

#[macro_use]
mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use mt_historian::db::pg::{PgConfig, PgDb, TlsMode};
use mt_historian::db::{Db, Statement, query_all};
use mt_historian::ignition::{Ignition, IgnitionOptions};
use mt_historian::*;

fn config() -> PgConfig {
    let addr = std::env::var("HISTORIAN_IGNITION_PG").unwrap_or_else(|_| "127.0.0.1:55432".into());
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let mut c = PgConfig::new(host, "ignition", "historian_ro");
    c.port = port.parse().expect("port");
    c.password = Some("ro pass with spaces".into());
    c.tls = TlsMode::Off;
    c
}

fn connect(options: IgnitionOptions) -> BoxFuture<'static, Ignition> {
    Box::pin(async move {
        Ignition::connect_pg(&config(), options, None)
            .await
            .expect("connects")
    })
}

ignition_cases!(connect, "PostgreSQL 16");

#[tokio::test]
async fn info_refuses_a_database_without_ignition_tables() {
    require_db!();
    let mut c = config();
    c.database = "postgres".into();
    c.user = "postgres".into();
    c.password = Some("test".into());
    let h = Ignition::connect_pg(&c, IgnitionOptions::default(), None)
        .await
        .expect("connects");
    assert!(matches!(h.info().await, Err(Error::Schema(_))));
}

#[tokio::test]
async fn sessions_are_read_only_and_observed() {
    require_db!();
    let reports = Arc::new(Mutex::new(Vec::new()));
    let sink = reports.clone();
    let observer: StatementObserver = Arc::new(move |r| sink.lock().expect("lock").push(r));
    let db = PgDb::connect(&config(), Some(observer))
        .await
        .expect("connects");
    let ro = query_all(
        &db,
        &Statement::new(
            "setting",
            "SELECT current_setting('default_transaction_read_only')",
            vec![],
        ),
    )
    .await
    .expect("query");
    assert_eq!(ro[0][0].as_text(), Some("on"));
    // Refused before it reaches the server.
    let refused = query_all(&db, &Statement::new("x", "DELETE FROM sqlth_te", vec![])).await;
    assert!(matches!(refused, Err(Error::Refused(_))));
    // Even a SELECT that writes fails on the read-only session.
    let r = query_all(
        &db,
        &Statement::new("x", "SELECT nextval('sqlth_te_id_seq')", vec![]),
    )
    .await;
    assert!(matches!(r, Err(Error::Query(_))), "{r:?}");
    let reports = reports.lock().expect("lock");
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].summary, "setting");
    assert_eq!((reports[0].rows, reports[0].bytes), (1, 2));
    assert!(reports[0].error.is_none());
    assert!(reports[1].error.is_some());
}

#[tokio::test]
async fn cancel_stops_a_running_statement() {
    require_db!();
    let db = Arc::new(PgDb::connect(&config(), None).await.expect("connects"));
    let handle = db.cancel_handle();
    let running = {
        let db = db.clone();
        tokio::spawn(async move {
            query_all(
                db.as_ref(),
                &Statement::new("sleep", "SELECT pg_sleep(10)", vec![]),
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    handle.cancel().await.expect("cancel");
    let r = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("stops in time")
        .expect("joins");
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    // The connection still works.
    assert!(
        query_all(db.as_ref(), &Statement::new("one", "SELECT 1", vec![]))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn statement_timeout_applies() {
    require_db!();
    let mut c = config();
    c.statement_timeout = Duration::from_millis(200);
    let db = PgDb::connect(&c, None).await.expect("connects");
    let r = query_all(&db, &Statement::new("sleep", "SELECT pg_sleep(3)", vec![])).await;
    assert!(
        matches!(&r, Err(Error::Query(m)) if m.contains("timeout")),
        "{r:?}"
    );
}

#[tokio::test]
async fn tls_modes() {
    require_db!();
    // The fixture server has a self-signed certificate.
    let mut c = config();
    c.tls = TlsMode::Required;
    let db = PgDb::connect(&c, None)
        .await
        .expect("TLS without verification connects");
    let ssl = query_all(
        &db,
        &Statement::new(
            "ssl",
            "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
            vec![],
        ),
    )
    .await
    .expect("query");
    assert_eq!(ssl[0][0], mt_historian::db::Cell::Bool(true));

    c.tls = TlsMode::Verify;
    assert!(matches!(
        PgDb::connect(&c, None).await,
        Err(Error::Connect(_) | Error::Tls(_))
    ));
    c.trust_server_certificate = true;
    assert!(PgDb::connect(&c, None).await.is_ok());

    let mut wrong = config();
    wrong.password = Some("nope".into());
    assert!(matches!(
        PgDb::connect(&wrong, None).await,
        Err(Error::Connect(_))
    ));
}
