//! The Ignition driver against MySQL 8.4 and MariaDB 11.4 with Ignition's tables
//! (`apps/voltrus-tools/tests/historian/ignition/mysql-fixture.sql`): the shared cases in
//! `common/ignition.rs` on both, then what is MySQL's own (read-only session, cancel, timeout, TLS).
//!
//! Skipped unless `HISTORIAN_IT=1`; start the databases first:
//!
//! ```sh
//! docker compose -f apps/voltrus-tools/tests/historian/docker-compose.yml up -d --wait
//! HISTORIAN_IT=1 cargo test -p mt-historian
//! ```
//!
//! `HISTORIAN_IGNITION_MYSQL` and `HISTORIAN_IGNITION_MARIADB` override `host:port` (defaults
//! `127.0.0.1:53306` and `127.0.0.1:53307`).

#[macro_use]
mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use mt_historian::db::mysql::MysqlDb;
use mt_historian::db::{Cell, Db, DbConfig, Statement, TlsMode, query_all};
use mt_historian::ignition::{Ignition, IgnitionOptions};
use mt_historian::*;

fn config_at(var: &str, default: &str) -> DbConfig {
    let addr = std::env::var(var).unwrap_or_else(|_| default.into());
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let mut c = DbConfig::new(host, "ignition", "historian_ro");
    c.port = port.parse().expect("port");
    c.password = Some("ro pass with spaces".into());
    c.tls = TlsMode::Off;
    c
}

fn mysql() -> DbConfig {
    config_at("HISTORIAN_IGNITION_MYSQL", "127.0.0.1:53306")
}

fn mariadb() -> DbConfig {
    config_at("HISTORIAN_IGNITION_MARIADB", "127.0.0.1:53307")
}

fn connect_mysql(options: IgnitionOptions) -> BoxFuture<'static, Ignition> {
    Box::pin(async move {
        Ignition::connect_mysql(&mysql(), options, None)
            .await
            .expect("connects")
    })
}

fn connect_mariadb(options: IgnitionOptions) -> BoxFuture<'static, Ignition> {
    Box::pin(async move {
        Ignition::connect_mysql(&mariadb(), options, None)
            .await
            .expect("connects")
    })
}

mod on_mysql {
    use super::*;
    ignition_cases!(connect_mysql, "MySQL 8.4");
}

mod on_mariadb {
    use super::*;
    ignition_cases!(connect_mariadb, "MariaDB 11.4");
}

async fn one(db: &dyn Db, sql: &str) -> Result<Vec<Vec<Cell>>> {
    query_all(db, &Statement::new("test", sql, vec![])).await
}

#[tokio::test]
async fn info_refuses_a_database_without_ignition_tables() {
    require_db!();
    let mut c = mysql();
    c.database = "mysql".into();
    c.user = "root".into();
    c.password = Some("test".into());
    let h = Ignition::connect_mysql(&c, IgnitionOptions::default(), None)
        .await
        .expect("connects");
    assert!(matches!(h.info().await, Err(Error::Schema(_))));
}

#[tokio::test]
async fn sessions_are_read_only_utc_and_observed() {
    require_db!();
    for config in [mysql(), mariadb()] {
        let reports = Arc::new(Mutex::new(Vec::new()));
        let sink = reports.clone();
        let observer: StatementObserver = Arc::new(move |r| sink.lock().expect("lock").push(r));
        // As root, so only the session setting stops a write.
        let mut c = config.clone();
        c.user = "root".into();
        c.password = Some("test".into());
        let db = MysqlDb::connect(&c, Some(observer))
            .await
            .expect("connects");
        let rows = one(&db, "SELECT @@transaction_read_only, @@session.time_zone")
            .await
            .expect("query");
        assert_eq!(rows[0][0], Cell::Int(1));
        assert_eq!(rows[0][1].as_text(), Some("+00:00"));
        let refused = one(&db, "DELETE FROM sqlth_te").await;
        assert!(matches!(refused, Err(Error::Refused(_))));
        let reports = reports.lock().expect("lock");
        assert_eq!(reports.len(), 1, "the refused statement never ran");
        assert_eq!((reports[0].summary.as_str(), reports[0].rows), ("test", 1));
        assert!(reports[0].error.is_none());
    }
}

#[tokio::test]
async fn parameters_types_and_dates() {
    require_db!();
    for config in [mysql(), mariadb()] {
        let db = MysqlDb::connect(&config, None).await.expect("connects");
        // `$2` twice, as the templates do.
        let rows = query_all(
            &db,
            &Statement::new(
                "params",
                "SELECT tagpath, $2 + 0, $2 * 2, created FROM sqlth_te WHERE tagpath = $1",
                vec![db::Param::Text("edge/temp".into()), db::Param::Int(21)],
            ),
        )
        .await
        .expect("query");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0].as_text(), Some("edge/temp"));
        assert_eq!(rows[0][1].as_i64(), Some(21));
        assert_eq!(rows[0][2].as_i64(), Some(42));
        assert_eq!(rows[0][3], Cell::Int(1_796_083_200_000));
        // DATETIME comes back as epoch ms in UTC; AVG / SUM are decimals.
        let rows = one(
            &db,
            "SELECT datevalue, AVG(dataintegrity), SUM(1) FROM sqlt_data_1_2026_12 \
             WHERE tagid = 7 AND t_stamp = 1796083200000 GROUP BY datevalue",
        )
        .await
        .expect("query");
        assert_eq!(rows[0][0], Cell::Time(1_796_083_200_000));
        assert_eq!(rows[0][1].as_f64(), Some(192.0));
        assert_eq!(rows[0][2].as_i64(), Some(1));
        assert!(db.server_version().await.expect("version").contains(' '));
    }
}

#[tokio::test]
async fn cancel_stops_a_running_statement() {
    require_db!();
    for config in [mysql(), mariadb()] {
        let db = Arc::new(MysqlDb::connect(&config, None).await.expect("connects"));
        let handle = db.cancel_handle();
        let running = {
            let db = db.clone();
            // SLEEP alone would just return 1 when killed; as part of a query it fails.
            tokio::spawn(
                async move { one(db.as_ref(), "SELECT SLEEP(5), id FROM sqlth_drv").await },
            )
        };
        tokio::time::sleep(Duration::from_millis(500)).await;
        handle.cancel().await.expect("cancel");
        let r = tokio::time::timeout(Duration::from_secs(5), running)
            .await
            .expect("stops in time")
            .expect("joins");
        assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
        // The connection still works.
        assert!(one(db.as_ref(), "SELECT 1").await.is_ok());
    }
}

#[tokio::test]
async fn statement_timeout_applies() {
    require_db!();
    for mut c in [mysql(), mariadb()] {
        c.statement_timeout = Duration::from_millis(300);
        let db = MysqlDb::connect(&c, None).await.expect("connects");
        let r = one(&db, "SELECT SLEEP(2), id FROM sqlth_drv").await;
        assert!(
            matches!(&r, Err(Error::Query(m)) if m.contains("timeout")),
            "{r:?}"
        );
    }
}

#[tokio::test]
async fn tls_modes() {
    require_db!();
    // MySQL generates a self-signed certificate on first start.
    let mut c = mysql();
    c.tls = TlsMode::Required;
    let db = MysqlDb::connect(&c, None)
        .await
        .expect("TLS without verification connects");
    let rows = one(&db, "SHOW SESSION STATUS LIKE 'Ssl_version'").await;
    // SHOW is not a SELECT: refused. Ask performance_schema instead.
    assert!(matches!(rows, Err(Error::Refused(_))));
    let rows = one(
        &db,
        "SELECT VARIABLE_VALUE FROM performance_schema.session_status WHERE VARIABLE_NAME = 'Ssl_version'",
    )
    .await;
    if let Ok(rows) = rows {
        assert!(
            rows.first()
                .and_then(|r| r[0].as_text())
                .is_some_and(|v| v.starts_with("TLS")),
            "{rows:?}"
        );
    }

    c.tls = TlsMode::Verify;
    assert!(matches!(
        MysqlDb::connect(&c, None).await,
        Err(Error::Connect(_) | Error::Tls(_))
    ));
    c.trust_server_certificate = true;
    assert!(MysqlDb::connect(&c, None).await.is_ok());

    let mut wrong = mysql();
    wrong.password = Some("nope".into());
    assert!(matches!(
        MysqlDb::connect(&wrong, None).await,
        Err(Error::Connect(_))
    ));
}
