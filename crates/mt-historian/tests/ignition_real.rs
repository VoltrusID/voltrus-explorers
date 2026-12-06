//! The Ignition driver against rows recorded from a real gateway: Ignition 8.3.11 logging SQL tag
//! history from a Modbus simulator for 21 minutes, to PostgreSQL 16 (10-minute partitions) and to
//! MariaDB 11.4 (15-minute partitions), recorded by
//! `apps/voltrus-tools/tests/historian/ignition/record-real.py` into `real-pg.sql` and
//! `real-mysql.sql` (database `ignition_real`, loaded after the hand-written fixtures).
//!
//! What a real 8.3 gateway does that the hand-written fixtures did not:
//! - `sqlth_partitions` belongs to a `sqlth_drv` row of the gateway with no provider (`''` on
//!   PostgreSQL, `NULL` on MariaDB), while the tags' tag group points at `<gateway>/default`;
//! - partitions shorter than a month are named `sqlt_data_<drvid>_<start in epoch seconds>`, and
//!   the next one starts where the first row after the previous one's end arrived, not at its end;
//! - `flags` is `NULL`; booleans are stored as integers (`datatype` 0); a lost device connection is
//!   one row with `dataintegrity` 0; a renamed tag retires its id and gets a new path and id.
//!
//! On top of the checks in `common/real.rs` (every read compared with the rows in the database),
//! these tests pin what was recorded. Skipped unless `HISTORIAN_IT=1`; same databases as the other
//! Ignition tests.

#[macro_use]
mod common;

use std::collections::BTreeSet;

use mt_historian::db::mysql::MysqlDb;
use mt_historian::db::pg::PgDb;
use mt_historian::db::{Db, DbConfig, TlsMode};
use mt_historian::ignition::{Ignition, IgnitionOptions};
use mt_historian::*;

/// After the last recorded row on both databases (2026-12-06 11:06:40 UTC).
const END: i64 = 1_796_555_200_000;
/// The Modbus simulator was stopped from 10:48:23 to 10:49:34 UTC; the gateway stored one Bad row
/// per OPC tag when it noticed.
const OUTAGE_ROW: i64 = 1_796_554_113_813;
/// `power_kw` was renamed `power_total_kw` at 10:50:01.970 UTC (sqlth_te.created of the new id).
const RENAMED: i64 = 1_796_554_201_970;

fn config(var: &str, default: &str) -> DbConfig {
    let addr = std::env::var(var).unwrap_or_else(|_| default.into());
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let mut c = DbConfig::new(host, "ignition_real", "historian_ro");
    c.port = port.parse().expect("port");
    c.password = Some("ro pass with spaces".into());
    c.tls = TlsMode::Off;
    c
}

struct Expect {
    folder: &'static str,
    partitions: usize,
    /// Raw rows per tag (path below the folder) up to [`END`].
    rows: &'static [(&'static str, usize)],
}

async fn recorded(h: Ignition, db: Box<dyn Db>, e: Expect) {
    let r = common::real::check(&h, db.as_ref(), e.folder, END).await;
    let detail = |k: &str| {
        r.info
            .details
            .iter()
            .find(|(label, _)| label == k)
            .map(|(_, v)| v.clone())
    };
    // The gateway's own provider-less row is not listed as a source.
    assert_eq!(
        detail("Gateways and providers").as_deref(),
        Some("scmp-ignition/default")
    );
    assert_eq!(r.info.tag_count, 8);
    assert_eq!(r.partitions.len(), e.partitions);
    assert!(r.partitions.iter().all(|p| p.0.starts_with("sqlt_data_1_")));

    // Paths as Ignition writes them: lower case, folder by folder, each from gateway/default.
    let paths: Vec<(String, DataType, bool)> = r
        .tags
        .iter()
        .map(|t| {
            (
                t.path.trim_start_matches(e.folder).to_string(),
                t.data_type,
                t.retired,
            )
        })
        .collect();
    let want: Vec<(String, DataType, bool)> = [
        ("energy_kwh", DataType::Int, false),
        ("intake_flow", DataType::Float, false),
        ("mode", DataType::Text, false),
        ("p101a_run", DataType::Int, false),
        ("p101b_fault", DataType::Int, false),
        ("power_kw", DataType::Float, true),
        ("power_total_kw", DataType::Float, false),
        ("raw_turbidity", DataType::Float, false),
        ("setpoint", DataType::Float, false),
    ]
    .into_iter()
    .map(|(p, d, retired)| (p.to_string(), d, retired))
    .collect();
    assert_eq!(paths, want);
    assert!(
        r.tags
            .iter()
            .all(|t| t.source.as_deref() == Some("scmp-ignition/default"))
    );

    for (path, n) in e.rows {
        let samples = &r.samples[&format!("{}{path}", e.folder)];
        assert_eq!(samples.len(), *n, "{path}");
    }
    // The fast tags were read from every partition.
    for path in ["intake_flow", "raw_turbidity", "energy_kwh"] {
        assert_eq!(
            r.spans[&format!("{}{path}", e.folder)],
            e.partitions,
            "{path}"
        );
    }

    // Quality: Good is 192, the lost connection 0 (Bad), one row per OPC tag at the same time.
    assert_eq!(r.codes, BTreeSet::from([0, 192]));
    let flow = &r.samples[&format!("{}intake_flow", e.folder)];
    let bad: Vec<&Sample> = flow.iter().filter(|s| !s.quality.good).collect();
    assert_eq!(bad.len(), 1);
    assert_eq!(bad[0].at_ms, OUTAGE_ROW);
    assert_eq!(bad[0].quality.raw, RawQuality::Code(0));
    // Nothing stored while the device was gone.
    let after = flow.iter().find(|s| s.at_ms > OUTAGE_ROW).expect("after");
    assert!(after.at_ms - OUTAGE_ROW > 60_000);

    // The renamed tag: the old path ends where the new one starts.
    let old = &r.samples[&format!("{}power_kw", e.folder)];
    let new = &r.samples[&format!("{}power_total_kw", e.folder)];
    assert!(old.last().expect("old").at_ms < RENAMED + 1_000);
    assert!(new.first().expect("new").at_ms >= RENAMED);

    // Booleans stored as integers 0 / 1.
    let run = &r.samples[&format!("{}p101a_run", e.folder)];
    assert!(
        run.iter()
            .all(|s| matches!(s.value, Value::Int(0) | Value::Int(1)))
    );
    assert!(run.iter().any(|s| s.value == Value::Int(0)));

    // A read starting in the second partition is seeded from the first for the slow tags.
    let setpoint = &r.seeds[&format!("{}setpoint", e.folder)];
    assert_eq!(setpoint.value, Value::Float(1.5));
    assert!(setpoint.at_ms < r.partitions[0].2);
    assert!(
        r.csv
            .starts_with("tag,time_utc,time_Asia/Jakarta,value,good,quality\r\n")
    );
}

/// A read starting in the last PostgreSQL partition still gets the pump state stored in the first:
/// on-change history can leave a slow tag's value in force several partitions back.
#[tokio::test]
async fn seeds_reach_back_over_several_partitions() {
    require_db!();
    let c = config("HISTORIAN_IGNITION_PG", "127.0.0.1:55432");
    let h = Ignition::connect_pg(&c, IgnitionOptions::default(), None)
        .await
        .expect("connects");
    let run = common::ignition::tag(&h, "hist/pg/p101a_run").await;
    // The third partition starts at 11:05:14.072 UTC; p101a_run last changed at 10:49:38.614.
    let start = 1_796_555_114_100;
    let (chunks, _) = common::ignition::raw(
        &h,
        &ReadRequest {
            tags: vec![run],
            start_ms: start,
            end_ms: END,
            seed: true,
            row_cap: None,
        },
    )
    .await;
    let samples = common::ignition::collect(&chunks, 0);
    assert_eq!(samples.len(), 1, "{samples:?}");
    assert_eq!(samples[0].at_ms, 1_796_554_178_614);
    assert_eq!(samples[0].value, Value::Int(1));
}

#[tokio::test]
async fn postgres_rows_from_a_real_gateway() {
    require_db!();
    let c = config("HISTORIAN_IGNITION_PG", "127.0.0.1:55432");
    let h = Ignition::connect_pg(&c, IgnitionOptions::default(), None)
        .await
        .expect("connects");
    let db = Box::new(PgDb::connect(&c, None).await.expect("connects"));
    recorded(
        h,
        db,
        Expect {
            folder: "hist/pg/",
            partitions: 3,
            rows: &[
                ("energy_kwh", 1219),
                ("intake_flow", 1211),
                ("mode", 1),
                ("p101a_run", 5),
                ("p101b_fault", 11),
                ("power_kw", 222),
                ("power_total_kw", 995),
                ("raw_turbidity", 1219),
                ("setpoint", 1),
            ],
        },
    )
    .await;
}

async fn mysql_like(var: &str, default: &str) {
    let c = config(var, default);
    let h = Ignition::connect_mysql(&c, IgnitionOptions::default(), None)
        .await
        .expect("connects");
    let db = Box::new(MysqlDb::connect(&c, None).await.expect("connects"));
    recorded(
        h,
        db,
        Expect {
            folder: "hist/maria/",
            partitions: 2,
            rows: &[
                ("energy_kwh", 1220),
                ("intake_flow", 1212),
                ("mode", 1),
                ("p101a_run", 5),
                ("p101b_fault", 11),
                ("power_kw", 222),
                ("power_total_kw", 996),
                ("raw_turbidity", 1220),
                ("setpoint", 1),
            ],
        },
    )
    .await;
}

#[tokio::test]
async fn mysql_rows_from_a_real_gateway() {
    require_db!();
    mysql_like("HISTORIAN_IGNITION_MYSQL", "127.0.0.1:53306").await;
}

#[tokio::test]
async fn mariadb_rows_from_a_real_gateway() {
    require_db!();
    mysql_like("HISTORIAN_IGNITION_MARIADB", "127.0.0.1:53307").await;
}
