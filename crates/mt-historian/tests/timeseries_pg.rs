//! The Timescale / PostgreSQL mapping driver against
//! `apps/voltrus-tools/tests/historian/timescale/init.sql`.
//!
//! Skipped unless `HISTORIAN_IT=1`; start the database first:
//!
//! ```sh
//! docker compose -f apps/voltrus-tools/tests/historian/docker-compose.yml up -d --wait
//! HISTORIAN_IT=1 cargo test -p mt-historian
//! ```
//!
//! `HISTORIAN_TIMESCALE` overrides `host:port` (default `127.0.0.1:55433`).

use std::ops::ControlFlow;

use mt_historian::db::pg::{PgConfig, TlsMode};
use mt_historian::timeseries::sql::BucketFn;
use mt_historian::timeseries::{
    EpochUnit, Mapping, QualityMapping, Shape, TableRef, TagTable, TimeSeries,
};
use mt_historian::*;

const DEC_1: i64 = 1_796_083_200_000;
const SEC: i64 = 1_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 86_400_000;
/// Wide enough that the fixture's fixed dates count as recent whenever the tests run.
const FOREVER: i64 = 100 * 365 * DAY;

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
    let addr = std::env::var("HISTORIAN_TIMESCALE").unwrap_or_else(|_| "127.0.0.1:55433".into());
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let mut c = PgConfig::new(host, "metrics", "ts_ro");
    c.port = port.parse().expect("port");
    c.password = Some("ts-ro".into());
    c.tls = TlsMode::Off;
    c
}

fn readings() -> Mapping {
    let mut m = Mapping::new(
        TableRef::new("plant", "readings"),
        "time",
        Shape::Narrow {
            tag: "tag".into(),
            value: "value".into(),
            quality: Some(QualityMapping {
                column: "quality".into(),
                good: vec!["192".into()],
            }),
            tag_table: None,
        },
    );
    m.recent_ms = FOREVER;
    m
}

fn samples_table() -> Mapping {
    let mut m = Mapping::new(
        TableRef::new("plant", "samples"),
        "ts",
        Shape::Narrow {
            tag: "tag_id".into(),
            value: "value".into(),
            quality: None,
            tag_table: Some(TagTable {
                table: TableRef::new("plant", "tags"),
                id: "id".into(),
                name: "name".into(),
                unit: Some("unit".into()),
            }),
        },
    );
    m.zone = "Asia/Jakarta".into();
    m.recent_ms = FOREVER;
    m
}

fn wide() -> Mapping {
    let mut m = Mapping::new(
        TableRef::new("plant", "wide"),
        "t",
        Shape::Wide {
            columns: Vec::new(),
        },
    );
    m.epoch = EpochUnit::Seconds;
    m.recent_ms = FOREVER;
    m
}

async fn open(m: Mapping) -> TimeSeries {
    TimeSeries::connect_pg(&config(), m, None)
        .await
        .expect("connects")
}

async fn find(h: &TimeSeries, path: &str) -> TagRef {
    let tags = h
        .search(&SearchQuery::contains(path))
        .await
        .expect("search");
    tags.into_iter()
        .find(|t| t.path == path)
        .unwrap_or_else(|| panic!("{path} not found"))
}

fn req(tags: Vec<TagRef>, start_ms: i64, end_ms: i64) -> ReadRequest {
    ReadRequest {
        tags,
        start_ms,
        end_ms,
        seed: false,
        row_cap: None,
    }
}

async fn raw(h: &TimeSeries, r: &ReadRequest) -> (Vec<Vec<Sample>>, ReadSummary) {
    let mut per_tag = vec![Vec::new(); r.tags.len()];
    let summary = h
        .read_raw(r, &mut |c: Chunk| {
            assert!(c.data.len() <= CHUNK_SAMPLES);
            if let ChunkData::Samples(s) = c.data {
                per_tag[c.tag].extend(s);
            }
            ControlFlow::Continue(())
        })
        .await
        .expect("read_raw");
    (per_tag, summary)
}

async fn buckets(h: &TimeSeries, r: &ReadRequest, width: i64) -> Vec<Vec<Bucket>> {
    let mut per_tag = vec![Vec::new(); r.tags.len()];
    h.read_buckets(r, width, &mut |c: Chunk| {
        if let ChunkData::Buckets(b) = c.data {
            per_tag[c.tag].extend(b);
        }
        ControlFlow::Continue(())
    })
    .await
    .expect("read_buckets");
    per_tag
}

/// Checks buckets against the raw samples they summarise.
fn check_buckets(buckets: &[Bucket], samples: &[Sample], width: i64, quality: bool) {
    let mut starts: Vec<i64> = samples
        .iter()
        .map(|s| s.at_ms.div_euclid(width) * width)
        .collect();
    starts.dedup();
    assert_eq!(
        buckets.iter().map(|b| b.start_ms).collect::<Vec<_>>(),
        starts
    );
    for b in buckets {
        let inside: Vec<&Sample> = samples
            .iter()
            .filter(|s| s.at_ms.div_euclid(width) * width == b.start_ms)
            .collect();
        let values: Vec<f64> = inside.iter().filter_map(|s| s.value.as_f64()).collect();
        assert_eq!(b.count, values.len() as u64, "bucket {}", b.start_ms);
        assert_eq!(b.lo, values.iter().copied().fold(f64::INFINITY, f64::min));
        assert_eq!(
            b.hi,
            values.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        );
        assert!((b.mean - values.iter().sum::<f64>() / values.len() as f64).abs() < 1e-6);
        assert_eq!(
            (b.first_at, b.last_at),
            (inside[0].at_ms, inside[inside.len() - 1].at_ms)
        );
        let not_good = inside.iter().filter(|s| !s.quality.good).count() as u64;
        assert_eq!(b.not_good, quality.then_some(not_good));
    }
}

#[tokio::test]
async fn narrow_hypertable() {
    require_db!();
    let h = open(readings()).await;
    assert!(h.timescale().is_some());
    assert_eq!(h.bucket_fn(), BucketFn::TimeBucket);
    let info = h.info().await.expect("info");
    assert_eq!(
        info.schema,
        "TimescaleDB hypertable plant.readings (narrow)"
    );
    assert_eq!(info.tag_count, 3);
    assert_eq!(info.span_ms, Some((DEC_1, DEC_1 + 2 * DAY - MIN)));

    let pump = h
        .search(&SearchQuery::contains("PUMP1"))
        .await
        .expect("search");
    assert_eq!(
        pump.iter().map(|t| t.path.as_str()).collect::<Vec<_>>(),
        ["pump1.pressure", "pump1.temp"]
    );
    assert!(pump.iter().all(|t| t.data_type == DataType::Float));

    let p = find(&h, "pump1.pressure").await;
    let level = find(&h, "tank.level").await;
    let mut r = req(vec![p.clone(), level], DEC_1 + 10 * HOUR, DEC_1 + 11 * HOUR);
    let (got, summary) = raw(&h, &r).await;
    assert_eq!((got[0].len(), got[1].len()), (60, 60));
    assert_eq!(
        summary,
        ReadSummary {
            rows: 120,
            truncated: false
        }
    );
    for s in &got[0] {
        let m = s.at_ms / MIN;
        assert_eq!(s.value, Value::Float((m % 100) as f64 / 10.0));
        assert_eq!(s.quality.good, m % 50 != 0);
        assert_eq!(
            s.quality.raw,
            RawQuality::Code(if m % 50 == 0 { 0 } else { 192 })
        );
    }

    r.seed = true;
    let (got, summary) = raw(&h, &r).await;
    assert_eq!(got[0][0].at_ms, r.start_ms - MIN);
    assert_eq!(summary.rows, 122);

    r.row_cap = Some(70);
    let (_, summary) = raw(&h, &r).await;
    assert_eq!(
        summary,
        ReadSummary {
            rows: 70,
            truncated: true
        }
    );

    // The same tag twice gets the samples twice.
    let twice = req(vec![p.clone(), p.clone()], r.start_ms, r.end_ms);
    let (got, _) = raw(&h, &twice).await;
    assert_eq!(got[0], got[1]);

    let latest = h.latest(std::slice::from_ref(&p)).await.expect("latest");
    assert_eq!(
        latest[0].1.as_ref().map(|s| s.at_ms),
        Some(DEC_1 + 2 * DAY - MIN)
    );
    let mut short = readings();
    short.recent_ms = 1;
    let latest = open(short).await.latest(&[p]).await.expect("latest");
    assert_eq!(latest[0].1, None, "nothing in the recent window");
}

#[tokio::test]
async fn bucket_functions_agree() {
    require_db!();
    let mut h = open(readings()).await;
    let r = req(
        vec![
            find(&h, "pump1.pressure").await,
            find(&h, "pump1.temp").await,
        ],
        DEC_1 + 30 * MIN,
        DEC_1 + 5 * HOUR,
    );
    let (samples, _) = raw(&h, &r).await;
    for width in [MIN, 5 * MIN, 7 * MIN, HOUR] {
        let mut results = Vec::new();
        for f in [BucketFn::TimeBucket, BucketFn::DateBin, BucketFn::DateTrunc] {
            h.set_bucket_fn(f);
            let got = buckets(&h, &r, width).await;
            for (tag, b) in got.iter().enumerate() {
                check_buckets(b, &samples[tag], width, true);
            }
            results.push(got);
        }
        assert_eq!(results[0], results[1]);
        assert_eq!(results[0], results[2]);
    }
}

#[tokio::test]
async fn plain_table_with_tag_table_and_local_timestamps() {
    require_db!();
    let mut h = open(samples_table()).await;
    let info = h.info().await.expect("info");
    assert_eq!(info.schema, "PostgreSQL table plant.samples (narrow)");
    assert_eq!(info.tag_count, 3);
    assert_eq!(info.span_ms, Some((DEC_1, DEC_1 + DAY - MIN)));

    let line_a = h
        .search(&SearchQuery::contains("line a"))
        .await
        .expect("search");
    assert_eq!(line_a.len(), 2);
    assert_eq!(line_a[0].path, "Line A/Flow");
    assert_eq!(line_a[0].unit.as_deref(), Some("m3/h"));
    assert_eq!(line_a[0].key, "1");

    let flow = line_a[0].clone();
    let running = line_a[1].clone();
    let r = req(vec![flow, running], DEC_1, DEC_1 + HOUR);
    let (got, _) = raw(&h, &r).await;
    assert_eq!((got[0].len(), got[1].len()), (60, 6));
    assert_eq!(
        got[0][0].at_ms, DEC_1,
        "Asia/Jakarta local time read back as UTC"
    );
    for s in &got[0] {
        assert_eq!(s.value, Value::Float(((s.at_ms / MIN) % 60) as f64 / 4.0));
        assert_eq!(s.quality, Quality::GOOD_NO_CODE);
    }
    for f in [BucketFn::TimeBucket, BucketFn::DateBin, BucketFn::DateTrunc] {
        h.set_bucket_fn(f);
        let got_b = buckets(&h, &r, 15 * MIN).await;
        check_buckets(&got_b[0], &got[0], 15 * MIN, false);
        check_buckets(&got_b[1], &got[1], 15 * MIN, false);
    }
    let latest = h.latest(&r.tags).await.expect("latest");
    assert_eq!(
        latest[0].1.as_ref().map(|s| s.at_ms),
        Some(DEC_1 + DAY - MIN)
    );
}

#[tokio::test]
async fn wide_table_with_epoch_seconds() {
    require_db!();
    let h = open(wide()).await;
    let Browse::All(tags) = h.browse(false).await.expect("browse") else {
        panic!("browse")
    };
    let names: Vec<(&str, DataType)> = tags
        .iter()
        .map(|t| (t.path.as_str(), t.data_type))
        .collect();
    assert_eq!(
        names,
        [
            ("pump1_pressure", DataType::Float),
            ("pump1_temp", DataType::Float),
            ("running", DataType::Bool)
        ]
    );
    // Starting between seconds: the first row is the next whole 10 s.
    let r = req(tags.clone(), DEC_1 + 5 * SEC + 500, DEC_1 + HOUR);
    let (got, summary) = raw(&h, &r).await;
    assert_eq!(got[0][0].at_ms, DEC_1 + 10 * SEC);
    assert_eq!(got[0].len(), 359);
    let temp_rows = (1..360).filter(|i| (DEC_1 / SEC / 10 + i) % 7 != 0).count();
    assert_eq!(got[1].len(), temp_rows, "NULLs are not samples");
    assert_eq!(got[2][0].value, Value::Float(1.0), "booleans read as 0/1");
    assert_eq!(summary.rows, (359 * 2 + temp_rows) as u64);

    let got_b = buckets(&h, &r, MIN).await;
    for tag in 0..3 {
        check_buckets(&got_b[tag], &got[tag], MIN, false);
    }

    let latest = h.latest(&tags[..1]).await.expect("latest");
    assert_eq!(
        latest[0].1.as_ref().map(|s| s.at_ms),
        Some(DEC_1 + 2 * HOUR - 10 * SEC)
    );

    let mut picked = wide();
    picked.shape = Shape::Wide {
        columns: vec!["note".into()],
    };
    assert!(matches!(
        TimeSeries::connect_pg(&config(), picked, None).await,
        Err(Error::Schema(_))
    ));
    let bad = req(
        vec![TagRef {
            key: "note".into(),
            ..tags[0].clone()
        }],
        DEC_1,
        DEC_1 + HOUR,
    );
    assert!(matches!(
        h.read_raw(&bad, &mut |_c: Chunk| ControlFlow::Continue(()))
            .await,
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn continuous_aggregate_and_epoch_millis() {
    require_db!();
    let mut m = Mapping::new(
        TableRef::new("plant", "readings_1h"),
        "bucket",
        Shape::Narrow {
            tag: "tag".into(),
            value: "avg_value".into(),
            quality: None,
            tag_table: None,
        },
    );
    m.recent_ms = FOREVER;
    let h = open(m).await;
    let p = find(&h, "pump1.pressure").await;
    let (got, _) = raw(&h, &req(vec![p], DEC_1, DEC_1 + DAY)).await;
    assert_eq!(got[0].len(), 24);
    for s in &got[0] {
        let first = s.at_ms / MIN;
        let mean = (first..first + 60)
            .map(|m| (m % 100) as f64 / 10.0)
            .sum::<f64>()
            / 60.0;
        assert!((s.value.as_f64().expect("number") - mean).abs() < 1e-9);
    }

    let mut m = Mapping::new(
        TableRef::new("plant", "events_ms"),
        "t",
        Shape::Narrow {
            tag: "tag".into(),
            value: "value".into(),
            quality: None,
            tag_table: None,
        },
    );
    m.recent_ms = FOREVER;
    let h = open(m).await;
    let door = find(&h, "door").await;
    assert_eq!(door.data_type, DataType::Int);
    let (got, _) = raw(&h, &req(vec![door], DEC_1 + 1, DEC_1 + SEC + 1)).await;
    assert_eq!(
        got[0]
            .iter()
            .map(|s| (s.at_ms, s.value.clone()))
            .collect::<Vec<_>>(),
        [(DEC_1 + 500, Value::Int(0)), (DEC_1 + SEC, Value::Int(1))]
    );
}

#[tokio::test]
async fn bad_mappings() {
    require_db!();
    let missing_table = Mapping::new(TableRef::new("plant", "nope"), "time", readings().shape);
    assert!(matches!(
        TimeSeries::connect_pg(&config(), missing_table, None).await,
        Err(Error::Schema(_))
    ));
    let mut missing_column = readings();
    missing_column.time = "when".into();
    assert!(matches!(
        TimeSeries::connect_pg(&config(), missing_column, None).await,
        Err(Error::Schema(_))
    ));
    let mut text_time = readings();
    text_time.time = "tag".into();
    assert!(matches!(
        TimeSeries::connect_pg(&config(), text_time, None).await,
        Err(Error::Schema(_))
    ));
    let mut odd_name = readings();
    odd_name.table = TableRef::new("plant", "readings; drop");
    assert!(
        TimeSeries::connect_pg(&config(), odd_name, None)
            .await
            .is_err()
    );
    let mut bad_zone = samples_table();
    bad_zone.zone = "UTC'; --".into();
    assert!(matches!(
        TimeSeries::connect_pg(&config(), bad_zone, None).await,
        Err(Error::Invalid(_))
    ));
}
