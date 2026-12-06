//! The Ignition driver against a database a running Ignition gateway writes to: the checks in
//! `common/real.rs` (search, browse, latest, raw reads over every partition against the rows in the
//! database, buckets, seeds, CSV), up to five seconds ago.
//!
//! Skipped unless `HISTORIAN_IT_LIVE` names the database (a password with spaces as `%20`):
//!
//! ```sh
//! HISTORIAN_IT_LIVE='postgres://historian_ro:ro%20pass%20with%20spaces@127.0.0.1:55532/ignition' \
//!   cargo test -p mt-historian --test ignition_live -- --nocapture
//! HISTORIAN_IT_LIVE='mysql://historian_ro:ro%20pass%20with%20spaces@127.0.0.1:55533/ignition' \
//!   cargo test -p mt-historian --test ignition_live -- --nocapture
//! ```
//!
//! `HISTORIAN_IT_LIVE_PREFIX` limits the checked tags to paths starting with it (e.g. `hist/pg/`);
//! `HISTORIAN_IT_LIVE_CSV` saves the export. The lab setup that wrote these databases (Ignition
//! 8.3.11, SQL history to PostgreSQL 16 and MariaDB 11.4) is in `apps/voltrus-tools/docs/historian.md`.

#[macro_use]
mod common;

use mt_historian::db::mysql::MysqlDb;
use mt_historian::db::pg::PgDb;
use mt_historian::db::{Db, DbConfig, TlsMode};
use mt_historian::ignition::{Ignition, IgnitionOptions};

enum Kind {
    Postgres,
    Mysql,
}

/// `%xx` escapes.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).expect("utf-8")
}

/// `scheme://user:password@host:port/database`.
fn target() -> Option<(Kind, DbConfig)> {
    let url = std::env::var("HISTORIAN_IT_LIVE").ok()?;
    let (scheme, rest) = url.split_once("://").expect("scheme://");
    let kind = match scheme {
        "postgres" | "postgresql" => Kind::Postgres,
        "mysql" | "mariadb" => Kind::Mysql,
        other => panic!("unknown scheme {other}"),
    };
    let (login, place) = rest.rsplit_once('@').expect("user@host");
    let (user, password) = login.split_once(':').unwrap_or((login, ""));
    let (hostport, database) = place.split_once('/').expect("host:port/database");
    let (host, port) = hostport.rsplit_once(':').expect("host:port");
    let mut c = DbConfig::new(host, decode(database), decode(user));
    c.port = port.parse().expect("port");
    c.password = (!password.is_empty()).then(|| decode(password));
    c.tls = TlsMode::Off;
    Some((kind, c))
}

#[tokio::test]
async fn reads_what_a_running_gateway_stores() {
    let Some((kind, c)) = target() else {
        eprintln!("skipped: set HISTORIAN_IT_LIVE to a database an Ignition gateway writes to");
        return;
    };
    let options = IgnitionOptions::default();
    let (h, db): (Ignition, Box<dyn Db>) = match kind {
        Kind::Postgres => (
            Ignition::connect_pg(&c, options, None)
                .await
                .expect("connects"),
            Box::new(PgDb::connect(&c, None).await.expect("connects")),
        ),
        Kind::Mysql => (
            Ignition::connect_mysql(&c, options, None)
                .await
                .expect("connects"),
            Box::new(MysqlDb::connect(&c, None).await.expect("connects")),
        ),
    };
    let prefix = std::env::var("HISTORIAN_IT_LIVE_PREFIX").unwrap_or_default();
    let end = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as i64
        - 5_000;
    let report = common::real::check(&h, db.as_ref(), &prefix, end).await;
    if let Ok(path) = std::env::var("HISTORIAN_IT_LIVE_CSV") {
        std::fs::write(path, &report.csv).expect("write csv");
    }
}
