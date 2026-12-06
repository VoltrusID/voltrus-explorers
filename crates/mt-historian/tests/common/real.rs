//! Checks of the Ignition driver against a database a real gateway wrote, compared with the database
//! itself: search, browse, latest, raw reads over every partition, buckets, seeds and CSV. Used by
//! `ignition_live.rs` (a running gateway) and `ignition_real.rs` (rows recorded from one).

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;

use mt_historian::db::{Db, Statement, query_all};
use mt_historian::export::CsvWriter;
use mt_historian::ignition::{Ignition, parse_key};
use mt_historian::*;

/// What [`check`] found, for assertions on fixed data.
#[derive(Debug, Default)]
pub struct Report {
    pub info: HistorianInfo,
    /// Every tag under the prefix, retired ones included.
    pub tags: Vec<TagRef>,
    pub partitions: Vec<(String, i64, i64)>,
    /// Raw samples per path over `[first partition start, end)`.
    pub samples: BTreeMap<String, Vec<Sample>>,
    /// Partitions the samples of each path fell in.
    pub spans: BTreeMap<String, usize>,
    /// `dataintegrity` codes stored for the tags.
    pub codes: BTreeSet<i64>,
    /// The first sample of each active path in a seeded read starting just inside the second partition.
    pub seeds: BTreeMap<String, Sample>,
    pub csv: String,
}

async fn raw(h: &Ignition, req: &ReadRequest) -> (BTreeMap<usize, Vec<Sample>>, ReadSummary) {
    let mut out: BTreeMap<usize, Vec<Sample>> = BTreeMap::new();
    let summary = h
        .read_raw(req, &mut |c: Chunk| {
            if let ChunkData::Samples(s) = c.data {
                out.entry(c.tag).or_default().extend(s);
            }
            ControlFlow::Continue(())
        })
        .await
        .expect("read_raw");
    (out, summary)
}

/// Every partition name, oldest first, straight from the database.
async fn partitions(db: &dyn Db) -> Vec<(String, i64, i64)> {
    query_all(
        db,
        &Statement::new(
            "partitions",
            "SELECT pname, start_time, end_time FROM sqlth_partitions ORDER BY start_time",
            vec![],
        ),
    )
    .await
    .expect("partitions")
    .into_iter()
    .map(|r| {
        (
            r[0].as_text().expect("pname").to_string(),
            r[1].as_i64().expect("start"),
            r[2].as_i64().expect("end"),
        )
    })
    .collect()
}

/// Rows of a path in `[start, end)` over every partition, and their distinct quality codes.
async fn stored(
    db: &dyn Db,
    ids: &[i64],
    tables: &[String],
    start: i64,
    end: i64,
) -> (u64, BTreeSet<i64>) {
    let list = ids
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let mut n = 0;
    let mut codes = BTreeSet::new();
    for t in tables {
        let rows = query_all(
            db,
            &Statement::new(
                "count",
                format!(
                    "SELECT dataintegrity, count(*) FROM {t} WHERE tagid IN ({list}) AND t_stamp >= {start} AND t_stamp < {end} GROUP BY dataintegrity"
                ),
                vec![],
            ),
        )
        .await
        .expect("count");
        for r in rows {
            codes.insert(r[0].as_i64().unwrap_or(-1));
            n += r[1].as_i64().unwrap_or(0) as u64;
        }
    }
    (n, codes)
}

async fn ids_of(db: &dyn Db, tag: &TagRef) -> Vec<i64> {
    let (drvid, path) = parse_key(&tag.key).expect("key");
    query_all(
        db,
        &Statement::new(
            "ids",
            format!(
                "SELECT te.id FROM sqlth_te te JOIN sqlth_scinfo sc ON sc.id = te.scid WHERE sc.drvid = {drvid} AND te.tagpath = '{}'",
                path.replace('\'', "''")
            ),
            vec![],
        ),
    )
    .await
    .expect("ids")
    .into_iter()
    .filter_map(|r| r[0].as_i64())
    .collect()
}

/// Runs every check on the tags under `prefix`, reading up to `end` (exclusive).
pub async fn check(h: &Ignition, db: &dyn Db, prefix: &str, end: i64) -> Report {
    let mut report = Report::default();
    let info = h.info().await.expect("info");
    println!(
        "info: {} · {} · {} tags · span {:?}",
        info.server, info.schema, info.tag_count, info.span_ms
    );
    for (k, v) in &info.details {
        println!("  {k}: {v}");
        if k == "Gateways and providers" {
            assert!(
                !v.is_empty() && !v.contains("/?") && !v.ends_with('/'),
                "providers: {v}"
            );
        }
    }
    assert_eq!(info.schema, "Ignition SQL historian");
    assert!(info.tag_count > 0);

    // Browse: every path once per provider, with the gateway/provider Ignition wrote.
    let Browse::All(all) = h.browse(true).await.expect("browse") else {
        panic!("too many tags to browse");
    };
    let tags: Vec<TagRef> = all
        .into_iter()
        .filter(|t| t.path.starts_with(prefix))
        .collect();
    assert!(!tags.is_empty(), "no tag under {prefix:?}");
    for t in &tags {
        println!(
            "  tag {:<28} {:?} source {:?}{}",
            t.path,
            t.data_type,
            t.source,
            if t.retired { " (retired)" } else { "" }
        );
        let source = t.source.as_deref().unwrap_or("");
        assert!(
            source.contains('/') && !source.ends_with('/'),
            "source {source:?}"
        );
    }
    // Search finds a path by a part of it, case-insensitively.
    let probe = &tags[0];
    let part = probe
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&probe.path)
        .to_uppercase();
    let found = h
        .search(&SearchQuery::contains(&part))
        .await
        .expect("search");
    assert!(
        found.iter().any(|t| t.key == probe.key),
        "search {part} misses {}",
        probe.path
    );

    // Latest: every active tag has one.
    let active: Vec<TagRef> = tags.iter().filter(|t| !t.retired).cloned().collect();
    for (t, s) in h.latest(&active).await.expect("latest") {
        let s = s.unwrap_or_else(|| panic!("no latest value for {}", t.path));
        println!(
            "  latest {:<28} {:?} at {} quality {:?}",
            t.path,
            s.value,
            export::utc_text(s.at_ms),
            s.quality.raw
        );
    }

    // Raw over everything stored so far, against the rows in the database, partition by partition.
    let parts = partitions(db).await;
    println!("partitions: {}", parts.len());
    for (p, s, e) in &parts {
        println!("  {p} {} .. {}", export::utc_text(*s), export::utc_text(*e));
    }
    let names: Vec<String> = parts.iter().map(|p| p.0.clone()).collect();
    let start = parts.first().map(|p| p.1).expect("a partition");
    let req = ReadRequest {
        tags: tags.clone(),
        start_ms: start,
        end_ms: end,
        seed: false,
        row_cap: None,
    };
    let (read, summary) = raw(h, &req).await;
    assert!(!summary.truncated);
    let mut all_codes = BTreeSet::new();
    for (i, t) in tags.iter().enumerate() {
        let ids = ids_of(db, t).await;
        let (expected, codes) = stored(db, &ids, &names, start, end).await;
        all_codes.extend(codes.iter().copied());
        let got = read.get(&i).map(Vec::len).unwrap_or(0) as u64;
        let samples = read.get(&i).cloned().unwrap_or_default();
        let spans: BTreeSet<&str> = samples
            .iter()
            .filter_map(|s| {
                parts
                    .iter()
                    .find(|p| s.at_ms >= p.1 && s.at_ms < p.2)
                    .map(|p| p.0.as_str())
            })
            .collect();
        println!(
            "  raw {:<28} ids {ids:?} {got} samples (database {expected}) over {} partitions, codes {codes:?}",
            t.path,
            spans.len()
        );
        report.spans.insert(t.path.clone(), spans.len());
        assert_eq!(got, expected, "{}", t.path);
        assert!(
            samples.windows(2).all(|w| w[0].at_ms <= w[1].at_ms),
            "{} out of order",
            t.path
        );
        for s in &samples {
            assert_eq!(
                s.quality.good,
                matches!(s.quality.raw, RawQuality::Code(192)),
                "{s:?}"
            );
        }
    }
    println!("quality codes stored: {all_codes:?}");

    // Buckets of numeric tags add up to the raw samples, and agree on min / max.
    let numeric: Vec<(usize, TagRef)> = tags
        .iter()
        .cloned()
        .enumerate()
        .filter(|(_, t)| t.data_type.numeric())
        .collect();
    let breq = ReadRequest {
        tags: numeric.iter().map(|(_, t)| t.clone()).collect(),
        ..req.clone()
    };
    let mut buckets: BTreeMap<usize, Vec<Bucket>> = BTreeMap::new();
    h.read_buckets(&breq, 60_000, &mut |c: Chunk| {
        if let ChunkData::Buckets(b) = c.data {
            buckets.entry(c.tag).or_default().extend(b);
        }
        ControlFlow::Continue(())
    })
    .await
    .expect("buckets");
    for (j, (i, t)) in numeric.iter().enumerate() {
        let b = buckets.get(&j).cloned().unwrap_or_default();
        let samples = read.get(i).cloned().unwrap_or_default();
        let count: u64 = b.iter().map(|b| b.count).sum();
        assert_eq!(count, samples.len() as u64, "{} bucket counts", t.path);
        let values: Vec<f64> = samples.iter().filter_map(|s| s.value.as_f64()).collect();
        if let (Some(lo), Some(hi)) = (
            values.iter().copied().reduce(f64::min),
            values.iter().copied().reduce(f64::max),
        ) {
            let blo = b.iter().map(|b| b.lo).fold(f64::INFINITY, f64::min);
            let bhi = b.iter().map(|b| b.hi).fold(f64::NEG_INFINITY, f64::max);
            assert!(
                (blo - lo).abs() < 1e-9 && (bhi - hi).abs() < 1e-9,
                "{} min/max",
                t.path
            );
        }
        println!(
            "  buckets {:<24} {} one-minute buckets, {count} samples",
            t.path,
            b.len()
        );
    }

    // A read that starts inside the second partition gets the value in force from the first.
    if parts.len() >= 2 {
        let mid = parts[1].1 + 1;
        let (seeded, _) = raw(
            h,
            &ReadRequest {
                tags: active.clone(),
                start_ms: mid,
                end_ms: end,
                seed: true,
                row_cap: None,
            },
        )
        .await;
        for (i, t) in active.iter().enumerate() {
            if let Some(first) = seeded.get(&i).and_then(|s| s.first()) {
                println!(
                    "  seed {:<28} {:?} at {}",
                    t.path,
                    first.value,
                    export::utc_text(first.at_ms)
                );
                report.seeds.insert(t.path.clone(), first.clone());
                assert!(first.at_ms <= mid, "{}", t.path);
            }
        }
    }

    // CSV: one line per sample plus the header.
    let mut csv = CsvWriter::new(
        Vec::new(),
        tags.clone(),
        export::CsvZone::parse("Asia/Jakarta"),
    );
    csv.start(false).expect("csv");
    for (i, samples) in &read {
        csv.chunk(&Chunk {
            tag: *i,
            data: ChunkData::Samples(samples.clone()),
            progress: Progress::default(),
        })
        .expect("csv");
    }
    let total: usize = read.values().map(Vec::len).sum();
    assert_eq!(csv.rows(), total as u64);
    let text = String::from_utf8(csv.finish().expect("csv")).expect("utf-8");
    let lines: Vec<&str> = text.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), total + 1);
    println!("csv: {} lines, header {}", lines.len(), lines[0]);
    for l in lines.iter().skip(1).take(3) {
        println!("  {l}");
    }
    report.info = info;
    report.tags = tags.clone();
    report.partitions = parts.clone();
    report.codes = all_codes;
    report.csv = text;
    for (i, t) in tags.iter().enumerate() {
        report
            .samples
            .insert(t.path.clone(), read.get(&i).cloned().unwrap_or_default());
    }
    report
}
