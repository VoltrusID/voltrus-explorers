//! The Ignition driver on the generated demo historian (SQLite), and CSV export of its reads. No
//! database server needed: runs on every CI run.

use std::ops::ControlFlow;
use std::time::Duration;

use mt_historian::export::{CsvWriter, CsvZone};
use mt_historian::ignition::Ignition;
use mt_historian::*;

/// 2026-12-05T00:00:00Z
const END: i64 = 1_796_428_800_000;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
const START: i64 = END - 30 * DAY;

async fn demo(dir: &std::path::Path) -> Ignition {
    Ignition::open_demo(dir, END, Duration::from_secs(10), None)
        .await
        .expect("opens")
}

fn samples(chunks: &[Chunk], tag: usize) -> Vec<Sample> {
    chunks
        .iter()
        .filter(|c| c.tag == tag)
        .flat_map(|c| match &c.data {
            ChunkData::Samples(s) => s.clone(),
            ChunkData::Buckets(_) => Vec::new(),
        })
        .collect()
}

async fn tag(h: &Ignition, path: &str) -> TagRef {
    let mut q = SearchQuery::contains(path);
    q.include_retired = true;
    h.search(&q)
        .await
        .expect("search")
        .into_iter()
        .find(|t| t.path == path)
        .unwrap_or_else(|| panic!("{path}"))
}

#[tokio::test]
async fn the_demo_is_an_ignition_historian() {
    let dir = tempfile::tempdir().expect("tempdir");
    let h = demo(dir.path()).await;
    let info = h.info().await.expect("info");
    assert!(info.server.starts_with("SQLite 3."), "{}", info.server);
    assert_eq!(info.schema, "Ignition SQL historian");
    assert_eq!(info.tag_count, 6, "the renamed tag's old id is retired");
    match h.browse(false).await.expect("browse") {
        Browse::All(tags) => {
            let paths: Vec<&str> = tags.iter().map(|t| t.path.as_str()).collect();
            assert_eq!(
                paths,
                [
                    "Line1/Flow/Rate",
                    "Line1/Motor1/Temperature",
                    "Line1/Pump1/Mode",
                    "Line1/Pump1/Pressure",
                    "Line1/Pump1/Running",
                    "Line1/Tank1/Level"
                ]
            );
        }
        other => panic!("{other:?}"),
    }
    // Case-insensitive search, `_` literal.
    assert_eq!(
        h.search(&SearchQuery::contains("pump1/"))
            .await
            .expect("search")
            .len(),
        3
    );
    assert!(
        h.search(&SearchQuery::contains("pump_"))
            .await
            .expect("search")
            .is_empty()
    );
}

#[tokio::test]
async fn reads_seeds_gaps_quality_and_the_renamed_tag() {
    let dir = tempfile::tempdir().expect("tempdir");
    let h = demo(dir.path()).await;
    let pressure = tag(&h, "Line1/Pump1/Pressure").await;
    let flow = tag(&h, "Line1/Flow/Rate").await;
    let mode = tag(&h, "Line1/Pump1/Mode").await;

    // The whole 30 days raw: pressure every 30 s minus the 3-hour gap; across both partitions.
    let req = ReadRequest {
        tags: vec![pressure.clone(), flow.clone(), mode],
        start_ms: START,
        end_ms: END,
        seed: false,
        row_cap: None,
    };
    let mut chunks = Vec::new();
    let summary = h
        .read_raw(&req, &mut |c: Chunk| {
            chunks.push(c);
            ControlFlow::Continue(())
        })
        .await
        .expect("read");
    let p = samples(&chunks, 0);
    assert_eq!(p.len() as i64, 30 * DAY / 30_000 - 3 * HOUR / 30_000);
    assert!(p.windows(2).all(|w| w[0].at_ms < w[1].at_ms));
    assert!(
        p.windows(2)
            .any(|w| w[1].at_ms - w[0].at_ms == 3 * HOUR + 30_000),
        "the gap"
    );
    assert_eq!(
        p.iter().filter(|s| !s.quality.good).count() as i64,
        40 * MIN / 30_000
    );
    // The renamed tag is one series: ints from the old id, floats from the new one.
    let f = samples(&chunks, 1);
    assert_eq!(f.len() as i64, 30 * DAY / MIN);
    assert!(matches!(f[0].value, Value::Int(_)));
    assert!(matches!(f.last().map(|s| &s.value), Some(Value::Float(_))));
    let m = samples(&chunks, 2);
    assert_eq!(m.len(), 30 * 24);
    assert!(m.iter().all(
        |s| matches!(&s.value, Value::Text(t) if ["AUTO", "MANUAL", "OFF"].contains(&t.as_str()))
    ));
    assert_eq!(summary.rows as usize, p.len() + f.len() + m.len());

    // Buckets match the raw rows.
    let mut buckets = Vec::new();
    h.read_buckets(
        &ReadRequest {
            tags: vec![pressure.clone()],
            ..req.clone()
        },
        DAY,
        &mut |c: Chunk| {
            if let ChunkData::Buckets(b) = c.data {
                buckets.extend(b);
            }
            ControlFlow::Continue(())
        },
    )
    .await
    .expect("buckets");
    assert_eq!(buckets.len(), 30);
    assert_eq!(buckets.iter().map(|b| b.count).sum::<u64>(), p.len() as u64);

    // A seed from before the range, and latest values.
    let req = ReadRequest {
        tags: vec![pressure.clone()],
        start_ms: START + 5 * DAY + 15_000,
        end_ms: START + 5 * DAY + 60_000,
        seed: true,
        row_cap: None,
    };
    let mut seeded = Vec::new();
    h.read_raw(&req, &mut |c: Chunk| {
        seeded.push(c);
        ControlFlow::Continue(())
    })
    .await
    .expect("read");
    let at: Vec<i64> = samples(&seeded, 0).iter().map(|s| s.at_ms).collect();
    assert_eq!(at, [START + 5 * DAY, START + 5 * DAY + 30_000]);
    let latest = h.latest(&[pressure, flow]).await.expect("latest");
    assert_eq!(latest[0].1.as_ref().map(|s| s.at_ms), Some(END - 30_000));
    assert_eq!(latest[1].1.as_ref().map(|s| s.at_ms), Some(END - MIN));
}

#[tokio::test]
async fn a_read_exports_as_csv() {
    let dir = tempfile::tempdir().expect("tempdir");
    let h = demo(dir.path()).await;
    let mode = tag(&h, "Line1/Pump1/Mode").await;
    let req = ReadRequest {
        tags: vec![mode.clone()],
        start_ms: START,
        end_ms: START + 3 * HOUR,
        seed: false,
        row_cap: None,
    };
    let mut csv = CsvWriter::new(Vec::new(), req.tags.clone(), CsvZone::parse("Asia/Jakarta"));
    csv.start(false).expect("header");
    h.read_raw(&req, &mut |c: Chunk| {
        csv.chunk(&c).expect("write");
        ControlFlow::Continue(())
    })
    .await
    .expect("read");
    assert_eq!(csv.rows(), 3);
    let text = String::from_utf8(csv.finish().expect("flush")).expect("utf-8");
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert_eq!(
        lines[0],
        "tag,time_utc,time_Asia/Jakarta,value,good,quality"
    );
    assert_eq!(
        lines[1],
        "Line1/Pump1/Mode,2026-11-05T00:00:00.000Z,2026-11-05T07:00:00.000+07:00,AUTO,1,192"
    );
    assert_eq!(lines.len(), 5, "three rows and the final CRLF");
}
