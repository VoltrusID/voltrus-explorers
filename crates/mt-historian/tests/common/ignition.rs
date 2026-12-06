//! The Ignition driver's behaviour against the fixture database
//! (`apps/voltrus-tools/tests/historian/ignition/*-fixture.sql`), the same on every database. Each
//! backend's test file runs these through [`ignition_cases!`](crate::ignition_cases).

#![allow(dead_code)]

use std::ops::ControlFlow;

use futures_util::future::BoxFuture;
use mt_historian::ignition::{Ignition, IgnitionOptions};
use mt_historian::*;

/// Connects to the backend's fixture database.
pub type Connect = fn(IgnitionOptions) -> BoxFuture<'static, Ignition>;

pub const OCT_1: i64 = 1_790_812_800_000;
pub const NOV_1: i64 = 1_793_491_200_000;
pub const NOV_10: i64 = 1_794_268_800_000;
pub const NOV_15: i64 = 1_794_700_800_000;
pub const DEC_1: i64 = 1_796_083_200_000;
pub const DEC_5: i64 = 1_796_428_800_000;
pub const MIN: i64 = 60_000;
pub const HOUR: i64 = 3_600_000;
pub const DAY: i64 = 86_400_000;

pub async fn tag(h: &Ignition, path: &str) -> TagRef {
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
pub fn pressure(t: i64) -> f64 {
    ((t / MIN) % 100) as f64 / 10.0
}

pub fn collect(chunks: &[Chunk], tag: usize) -> Vec<Sample> {
    chunks
        .iter()
        .filter(|c| c.tag == tag)
        .flat_map(|c| match &c.data {
            ChunkData::Samples(s) => s.clone(),
            ChunkData::Buckets(_) => panic!("buckets in a raw read"),
        })
        .collect()
}

pub async fn raw(h: &Ignition, req: &ReadRequest) -> (Vec<Chunk>, ReadSummary) {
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

pub async fn info_finds_the_schema(connect: Connect, server: &str) {
    let info = connect(IgnitionOptions::default())
        .await
        .info()
        .await
        .expect("info");
    assert!(info.server.starts_with(server), "{}", info.server);
    assert_eq!(info.schema, "Ignition SQL historian");
    assert_eq!(info.tag_count, 6, "active ids: 1, 3, 4, 5, 7, 8");
    // To the newest row, not the newest partition's end (2027-01-01).
    assert_eq!(info.span_ms, Some((OCT_1, DEC_5 - MIN)));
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

pub async fn search_and_browse(connect: Connect) {
    let h = connect(IgnitionOptions::default()).await;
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

    let edge = connect(IgnitionOptions {
        provider: Some("edge".into()),
    })
    .await;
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

pub async fn raw_read_with_gap_quality_and_seed(connect: Connect) {
    let h = connect(IgnitionOptions::default()).await;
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

pub async fn raw_read_across_partitions_ids_and_chunks(connect: Connect) {
    let h = connect(IgnitionOptions::default()).await;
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

pub async fn row_cap_and_stopping_truncate(connect: Connect) {
    let h = connect(IgnitionOptions::default()).await;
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

pub async fn bucket_read_matches_the_raw_rows(connect: Connect) {
    let h = connect(IgnitionOptions::default()).await;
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

pub async fn latest_values(connect: Connect) {
    let h = connect(IgnitionOptions::default()).await;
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
