//! The Ignition driver against PostgreSQL with Ignition's tables
//! (`apps/voltrus-tools/tests/historian/ignition/pg-fixture.sql`).
//!
//! Skipped unless `HISTORIAN_IT=1`; start the database first:
//!
//! ```sh
//! docker compose -f apps/voltrus-tools/tests/historian/docker-compose.yml up -d --wait
//! HISTORIAN_IT=1 cargo test -p mt-historian
//! ```
//!
//! `HISTORIAN_IGNITION_PG` overrides `host:port` (default `127.0.0.1:55432`).

use std::ops::ControlFlow;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mt_historian::db::pg::{PgConfig, PgDb, TlsMode};
use mt_historian::db::{Db, Statement, query_all};
use mt_historian::ignition::{Ignition, IgnitionOptions};
use mt_historian::*;

const OCT_1: i64 = 1_790_812_800_000;
const NOV_1: i64 = 1_793_491_200_000;
const NOV_10: i64 = 1_794_268_800_000;
const NOV_15: i64 = 1_794_700_800_000;
const DEC_1: i64 = 1_796_083_200_000;
const DEC_5: i64 = 1_796_428_800_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 86_400_000;

fn enabled() -> bool {
    std::env::var("HISTORIAN_IT").is_ok_and(|v| v == "1")
}

macro_rules! require_db {
    () => {
        if !enabled() {
            eprintln!("skipped: set HISTORIAN_IT=1 and start tests/historian/docker-compose.yml");
            return;
        }
    };
}

fn config() -> PgConfig {
    let addr = std::env::var("HISTORIAN_IGNITION_PG").unwrap_or_else(|_| "127.0.0.1:55432".into());
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let mut c = PgConfig::new(host, "ignition", "historian_ro");
    c.port = port.parse().expect("port");
    c.password = Some("ro pass with spaces".into());
    c.tls = TlsMode::Off;
    c
}

async fn ignition() -> Ignition {
    Ignition::connect_pg(&config(), IgnitionOptions::default(), None)
        .await
        .expect("connects")
}

async fn tag(h: &Ignition, path: &str) -> TagRef {
    let found = h
        .search(&SearchQuery {
            pattern: path.into(),
            include_retired: true,
            limit: 10,
        })
        .await
        .expect("search");
    found
        .into_iter()
        .find(|t| t.path == path)
        .unwrap_or_else(|| panic!("{path} not found"))
}

/// The fixture's pressure value at `t`.
fn pressure(t: i64) -> f64 {
    ((t / MIN) % 100) as f64 / 10.0
}

fn collect(chunks: &[Chunk], tag: usize) -> Vec<Sample> {
    chunks
        .iter()
        .filter(|c| c.tag == tag)
        .flat_map(|c| match &c.data {
            ChunkData::Samples(s) => s.clone(),
            ChunkData::Buckets(_) => panic!("buckets in a raw read"),
        })
        .collect()
}

async fn raw(h: &Ignition, req: &ReadRequest) -> (Vec<Chunk>, ReadSummary) {
    let mut chunks = Vec::new();
    let summary = h
        .read_raw(req, &mut |c: Chunk| {
            chunks.push(c);
            ControlFlow::Continue(())
        })
        .await
        .expect("read_raw");
    (chunks, summary)
}

#[tokio::test]
async fn info_finds_the_schema() {
    require_db!();
    let info = ignition().await.info().await.expect("info");
    assert!(info.server.starts_with("PostgreSQL 16"), "{}", info.server);
    assert_eq!(info.schema, "Ignition SQL historian");
    assert_eq!(info.tag_count, 6, "active ids: 1, 3, 4, 5, 7, 8");
    assert_eq!(info.span_ms, Some((OCT_1, 1_798_761_600_000)));
    let details: Vec<String> = info
        .details
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect();
    assert!(
        details
            .contains(&"Gateways and providers: ignition-gw/default, ignition-gw/edge".to_string()),
        "{details:?}"
    );
    assert!(
        details.contains(&"Raw partitions: 4".to_string()),
        "{details:?}"
    );
}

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
async fn search_and_browse() {
    require_db!();
    let h = ignition().await;
    let pump = h
        .search(&SearchQuery::contains("PUMP3"))
        .await
        .expect("search");
    let paths: Vec<&str> = pump.iter().map(|t| t.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "line1/pump3/lastservice",
            "line1/pump3/mode",
            "line1/pump3/pressure",
            "line1/pump3/running"
        ]
    );
    assert!(pump.iter().all(|t| !t.retired && t.key.starts_with("1:")));
    let types: Vec<DataType> = pump.iter().map(|t| t.data_type).collect();
    assert_eq!(
        types,
        [
            DataType::Time,
            DataType::Text,
            DataType::Float,
            DataType::Int
        ]
    );

    assert!(
        h.search(&SearchQuery::contains("old"))
            .await
            .expect("search")
            .is_empty()
    );
    let mut retired = SearchQuery::contains("old");
    retired.include_retired = true;
    let old = h.search(&retired).await.expect("search");
    assert_eq!(old.len(), 1);
    assert!(old[0].retired);

    // `_` is literal in SearchQuery::contains.
    assert!(
        h.search(&SearchQuery::contains("pump_"))
            .await
            .expect("search")
            .is_empty()
    );

    match h.browse(false).await.expect("browse") {
        Browse::All(tags) => assert_eq!(tags.len(), 6),
        other => panic!("{other:?}"),
    }
    match h.browse(true).await.expect("browse") {
        Browse::All(tags) => assert_eq!(tags.len(), 7, "running's two ids are one tag"),
        other => panic!("{other:?}"),
    }

    let edge = Ignition::connect_pg(
        &config(),
        IgnitionOptions {
            provider: Some("edge".into()),
        },
        None,
    )
    .await
    .expect("connects");
    let tags = edge
        .search(&SearchQuery::contains(""))
        .await
        .expect("search");
    assert_eq!(
        tags.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(),
        ["2:edge/temp"]
    );
    assert_eq!(tags[0].source.as_deref(), Some("ignition-gw/edge"));
}

#[tokio::test]
async fn raw_read_with_gap_quality_and_seed() {
    require_db!();
    let h = ignition().await;
    let p = tag(&h, "line1/pump3/pressure").await;
    let start = NOV_10 - HOUR;
    let end = NOV_10 + 7 * HOUR;
    let mut req = ReadRequest {
        tags: vec![p],
        start_ms: start,
        end_ms: end,
        seed: false,
        row_cap: None,
    };
    let (chunks, summary) = raw(&h, &req).await;
    let samples = collect(&chunks, 0);
    // 23:00–24:00 and 06:00–07:00: the six hours between are the gap.
    assert_eq!(samples.len(), 120);
    assert_eq!(
        summary,
        ReadSummary {
            rows: 120,
            truncated: false
        }
    );
    for s in &samples {
        assert_eq!(s.value, Value::Float(pressure(s.at_ms)), "at {}", s.at_ms);
        let bad = (s.at_ms / MIN) % 97 == 0;
        assert_eq!(s.quality.good, !bad);
        assert_eq!(s.quality.raw, RawQuality::Code(if bad { 600 } else { 192 }));
    }
    assert!(samples.windows(2).all(|w| w[0].at_ms < w[1].at_ms));
    assert_eq!(samples[59].at_ms, NOV_10 - MIN);
    assert_eq!(samples[60].at_ms, NOV_10 + 6 * HOUR);

    // Seed: the last value before the start, here from the same partition.
    req.seed = true;
    let (chunks, summary) = raw(&h, &req).await;
    let samples = collect(&chunks, 0);
    assert_eq!(samples.len(), 121);
    assert_eq!(summary.rows, 121);
    assert_eq!(samples[0].at_ms, start - MIN);

    // A range starting in the gap seeds from before it.
    req.start_ms = NOV_10 + HOUR;
    let (chunks, _) = raw(&h, &req).await;
    assert_eq!(collect(&chunks, 0)[0].at_ms, NOV_10 - MIN);

    // A seed across a partition boundary: the start is the first minute of November.
    req.start_ms = NOV_1;
    req.end_ms = NOV_1 + MIN;
    let (chunks, _) = raw(&h, &req).await;
    let at: Vec<i64> = collect(&chunks, 0).iter().map(|s| s.at_ms).collect();
    assert_eq!(at, [NOV_1 - MIN, NOV_1]);
}

#[tokio::test]
async fn raw_read_across_partitions_ids_and_chunks() {
    require_db!();
    let h = ignition().await;
    let running = tag(&h, "line1/pump3/running").await;
    let pressure_tag = tag(&h, "line1/pump3/pressure").await;
    let mode = tag(&h, "line1/pump3/mode").await;
    let service = tag(&h, "line1/pump3/lastservice").await;
    let edge = tag(&h, "edge/temp").await;

    // Running's id changes on Nov 15: one series, in order.
    let req = ReadRequest {
        tags: vec![running.clone()],
        start_ms: NOV_15 - HOUR,
        end_ms: NOV_15 + HOUR,
        seed: false,
        row_cap: None,
    };
    let (chunks, _) = raw(&h, &req).await;
    let s = collect(&chunks, 0);
    assert_eq!(s.len(), 12);
    assert!(s.windows(2).all(|w| w[1].at_ms - w[0].at_ms == 10 * MIN));
    assert!(
        s.iter()
            .all(|x| x.value == Value::Int((x.at_ms / (10 * MIN)) % 2))
    );

    // Five tags, two drivers, Oct 31 → Dec 2: pressure splits into chunks of at most 5000.
    let tags = vec![pressure_tag, mode, service, edge, running];
    let req = ReadRequest {
        tags,
        start_ms: NOV_1 - DAY,
        end_ms: DEC_1 + DAY,
        seed: false,
        row_cap: None,
    };
    let (chunks, summary) = raw(&h, &req).await;
    let minutes = (req.end_ms - req.start_ms) / MIN;
    let p = collect(&chunks, 0);
    assert_eq!(p.len() as i64, minutes - 360);
    assert!(p.windows(2).all(|w| w[0].at_ms < w[1].at_ms));
    assert!(chunks.iter().all(|c| c.data.len() <= CHUNK_SAMPLES));
    assert!(chunks.iter().filter(|c| c.tag == 0).count() >= 10);
    let m = collect(&chunks, 1);
    assert_eq!(m.len() as i64, minutes / 60);
    assert!(matches!(&m[0].value, Value::Text(t) if t == "AUTO" || t == "MANUAL"));
    let d = collect(&chunks, 2);
    assert_eq!(d.len(), 32);
    assert!(d.iter().all(|x| x.value == Value::Time(x.at_ms)));
    let e = collect(&chunks, 3);
    assert_eq!(e.len() as i64, DAY / MIN);
    assert!(e.iter().all(|x| x.value == Value::Float(20.0)));
    assert_eq!(collect(&chunks, 4).len() as i64, minutes / 10);
    let total: usize = (0..5).map(|t| collect(&chunks, t).len()).sum();
    assert_eq!(
        summary,
        ReadSummary {
            rows: total as u64,
            truncated: false
        }
    );
    // Driver 1: three partitions in one statement; driver 2: one.
    assert!(chunks.iter().all(|c| c.progress.total == 2));
    assert_eq!(chunks.last().map(|c| c.progress.done), Some(2));
}

#[tokio::test]
async fn row_cap_and_stopping_truncate() {
    require_db!();
    let h = ignition().await;
    let p = tag(&h, "line1/pump3/pressure").await;
    let req = ReadRequest {
        tags: vec![p],
        start_ms: OCT_1,
        end_ms: DEC_5,
        seed: true,
        row_cap: Some(100),
    };
    let (chunks, summary) = raw(&h, &req).await;
    assert_eq!(
        summary,
        ReadSummary {
            rows: 100,
            truncated: true
        }
    );
    assert_eq!(collect(&chunks, 0).len(), 100);

    // The sink stops after the first chunk.
    let req = ReadRequest {
        row_cap: None,
        seed: false,
        ..req
    };
    let mut n = 0;
    let summary = h
        .read_raw(&req, &mut |_c: Chunk| {
            n += 1;
            ControlFlow::Break(())
        })
        .await
        .expect("read");
    assert_eq!(n, 1);
    assert!(summary.truncated);

    // A range nothing is stored in.
    let req = ReadRequest {
        start_ms: 0,
        end_ms: 1_000,
        ..req
    };
    let (chunks, summary) = raw(&h, &req).await;
    assert!(chunks.is_empty());
    assert_eq!(summary, ReadSummary::default());
}

#[tokio::test]
async fn bucket_read_matches_the_raw_rows() {
    require_db!();
    let h = ignition().await;
    let p = tag(&h, "line1/pump3/pressure").await;
    let req = ReadRequest {
        tags: vec![p.clone()],
        start_ms: NOV_10 - 2 * HOUR,
        end_ms: NOV_10 + 8 * HOUR,
        seed: false,
        row_cap: None,
    };
    let mut buckets = Vec::new();
    let summary = h
        .read_buckets(&req, HOUR, &mut |c: Chunk| {
            if let ChunkData::Buckets(b) = c.data {
                buckets.extend(b);
            }
            ControlFlow::Continue(())
        })
        .await
        .expect("buckets");
    // 10 hours minus the 6-hour gap.
    assert_eq!(buckets.len(), 4);
    assert_eq!(summary.rows, 4);
    let (raw_chunks, _) = raw(&h, &req).await;
    let samples = collect(&raw_chunks, 0);
    for b in &buckets {
        let inside: Vec<&Sample> = samples
            .iter()
            .filter(|s| s.at_ms / HOUR * HOUR == b.start_ms)
            .collect();
        let values: Vec<f64> = inside.iter().filter_map(|s| s.value.as_f64()).collect();
        assert_eq!(b.count, values.len() as u64);
        assert_eq!(b.lo, values.iter().copied().fold(f64::INFINITY, f64::min));
        assert_eq!(
            b.hi,
            values.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        );
        assert!((b.mean - values.iter().sum::<f64>() / values.len() as f64).abs() < 1e-9);
        assert_eq!(
            b.not_good,
            Some(inside.iter().filter(|s| !s.quality.good).count() as u64)
        );
        assert_eq!(b.first_at, inside[0].at_ms);
        assert_eq!(b.last_at, inside[inside.len() - 1].at_ms);
    }

    // Daily buckets across the October/November boundary, two tags.
    let level = tag(&h, "line1/tank2/level").await;
    let req = ReadRequest {
        tags: vec![p, level],
        start_ms: NOV_1 - 2 * DAY,
        end_ms: NOV_1 + 2 * DAY,
        seed: false,
        row_cap: None,
    };
    let mut per_tag = [Vec::new(), Vec::new()];
    h.read_buckets(&req, DAY, &mut |c: Chunk| {
        if let ChunkData::Buckets(b) = c.data {
            per_tag[c.tag].extend(b);
        }
        ControlFlow::Continue(())
    })
    .await
    .expect("buckets");
    assert_eq!(
        per_tag[0].iter().map(|b| b.start_ms).collect::<Vec<_>>(),
        [NOV_1 - 2 * DAY, NOV_1 - DAY, NOV_1, NOV_1 + DAY]
    );
    assert!(per_tag[0].iter().all(|b| b.count == 1440));
    assert!(
        per_tag[1]
            .iter()
            .all(|b| b.count == 288 && b.lo == 0.5 && b.hi == 49.5)
    );

    // Text tags are read raw.
    let mode = tag(&h, "line1/pump3/mode").await;
    let req = ReadRequest {
        tags: vec![mode],
        ..req
    };
    let r = h
        .read_buckets(&req, DAY, &mut |_c: Chunk| ControlFlow::Continue(()))
        .await;
    assert!(matches!(r, Err(Error::Invalid(_))));
}

#[tokio::test]
async fn latest_values() {
    require_db!();
    let h = ignition().await;
    let tags = vec![
        tag(&h, "line1/pump3/pressure").await,
        tag(&h, "line1/pump3/running").await,
        tag(&h, "line1/old/flow").await,
        tag(&h, "edge/temp").await,
        TagRef {
            key: "1:no/such/tag".into(),
            path: "no/such/tag".into(),
            data_type: DataType::Float,
            unit: None,
            source: None,
            retired: false,
        },
    ];
    let latest = h.latest(&tags).await.expect("latest");
    let at: Vec<Option<i64>> = latest
        .iter()
        .map(|(_, s)| s.as_ref().map(|s| s.at_ms))
        .collect();
    assert_eq!(
        at,
        [
            Some(DEC_5 - MIN),
            Some(DEC_5 - 10 * MIN),
            Some(NOV_1 - 10 * MIN),
            Some(DEC_5 - MIN),
            None
        ]
    );
    assert_eq!(
        latest[0].1.as_ref().map(|s| s.value.clone()),
        Some(Value::Float(pressure(DEC_5 - MIN)))
    );
    assert_eq!(
        latest[3].1.as_ref().map(|s| s.value.clone()),
        Some(Value::Float(20.0))
    );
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
