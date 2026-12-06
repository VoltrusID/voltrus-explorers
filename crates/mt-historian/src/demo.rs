//! The built-in demo historian: an Ignition SQL historian in a SQLite file, generated at runtime, for the
//! in-app demo and the screenshots. Thirty days of a few simulated tags on one gateway, in monthly
//! partitions as Ignition stores them, with what real systems have: a gap, a stretch of bad quality, a
//! tag renamed mid-way (its old id retired) and int, float and text tags.
//!
//! Values are functions of time plus deterministic noise, so the same end time always gives the same
//! database (the screenshots stay stable). [`pump_pressure`] and [`tank_level`] are public: a demo
//! simulator serving them live reads what this historian stores, so the two can be compared.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, TimeZone, Utc};
use rusqlite::{Connection, params};

use crate::{Error, Result};

/// Days of history.
pub const DEMO_DAYS: i64 = 30;
/// Bump when the generated content changes, so old files are not reused.
const VERSION: u32 = 1;
const FILE_PREFIX: &str = "historian-demo-";

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// One simulated tag: id, path, Ignition datatype (0 int, 1 float, 2 string), sample period.
struct DemoTag {
    id: i64,
    path: &'static str,
    datatype: i64,
    period: i64,
}

const TAGS: [DemoTag; 7] = [
    DemoTag {
        id: 1,
        path: "Line1/Pump1/Pressure",
        datatype: 1,
        period: 30_000,
    },
    DemoTag {
        id: 2,
        path: "Line1/Pump1/Running",
        datatype: 0,
        period: 10 * MINUTE,
    },
    DemoTag {
        id: 3,
        path: "Line1/Tank1/Level",
        datatype: 1,
        period: MINUTE,
    },
    DemoTag {
        id: 4,
        path: "Line1/Pump1/Mode",
        datatype: 2,
        period: HOUR,
    },
    DemoTag {
        id: 5,
        path: "Line1/Motor1/Temperature",
        datatype: 1,
        period: MINUTE,
    },
    // Renamed half-way: the old id is retired, the new one carries on under the same path.
    DemoTag {
        id: 6,
        path: "Line1/Flow/Rate",
        datatype: 0,
        period: MINUTE,
    },
    DemoTag {
        id: 7,
        path: "Line1/Flow/Rate",
        datatype: 1,
        period: MINUTE,
    },
];

/// The demo database for the 30 days ending at `end_ms` (rounded down to the hour), in `dir`. Reuses
/// the file when it exists; otherwise writes it (to a temporary name, then renamed) and removes older
/// demo files there.
pub fn create(dir: &Path, end_ms: i64) -> Result<PathBuf> {
    let end = end_ms.div_euclid(HOUR) * HOUR;
    let path = file_path(dir, end);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if path.is_file() {
        return Ok(path);
    }
    std::fs::create_dir_all(dir).map_err(|e| Error::Connect(format!("{}: {e}", dir.display())))?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let partial = dir.join(format!("{name}.{}-{n}.part", std::process::id()));
    let _ = std::fs::remove_file(&partial);
    let written = write(&partial, end)
        .and_then(|()| std::fs::rename(&partial, &path).map_err(|e| Error::Connect(e.to_string())));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            if file.starts_with(FILE_PREFIX) && file.ends_with(".sqlite") && file != name {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(path)
}

/// Where [`create`] keeps the demo database for `end_ms` in `dir`.
pub fn file_path(dir: &Path, end_ms: i64) -> PathBuf {
    let end = end_ms.div_euclid(HOUR) * HOUR;
    dir.join(format!("{FILE_PREFIX}v{VERSION}-{end}.sqlite"))
}

/// Stores what the demo tags did since their newest row, up to `until_ms`: the demo historian made
/// for `end_ms` (see [`create`]) goes on recording, like a running gateway. New months get their
/// partition. Returns the rows added.
pub fn extend(dir: &Path, end_ms: i64, until_ms: i64) -> Result<u64> {
    let path = file_path(dir, end_ms);
    let end = end_ms.div_euclid(HOUR) * HOUR;
    let start = end - DEMO_DAYS * DAY;
    let fail = |e: rusqlite::Error| Error::Connect(format!("demo historian: {e}"));
    let mut conn = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(fail)?;
    conn.busy_timeout(std::time::Duration::from_secs(2))
        .map_err(fail)?;
    let partitions: Vec<(String, i64, i64)> = {
        let mut stmt = conn
            .prepare("SELECT pname, start_time, end_time FROM sqlth_partitions ORDER BY start_time")
            .map_err(fail)?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(fail)?
            .collect::<std::result::Result<_, _>>()
            .map_err(fail)?
    };
    let tx = conn.transaction().map_err(fail)?;
    let mut added = 0;
    for (name, from, to) in months(start, until_ms) {
        if to <= end {
            continue;
        }
        if !partitions.iter().any(|(p, _, _)| *p == name) {
            tx.execute(
                "INSERT INTO sqlth_partitions VALUES (?1, 1, ?2, ?3, 0, 0)",
                params![name, from, to],
            )
            .map_err(fail)?;
            create_partition(&tx, &name).map_err(fail)?;
        }
    }
    let all: Vec<String> = months(start, until_ms).into_iter().map(|m| m.0).collect();
    for tag in TAGS.iter().filter(|t| t.id != 6) {
        // The newest row of this tag, from the newest partition that has one.
        let mut last = None;
        for name in all.iter().rev() {
            let newest: Option<i64> = tx
                .query_row(
                    &format!("SELECT MAX(t_stamp) FROM {name} WHERE tagid = ?1"),
                    params![tag.id],
                    |r| r.get(0),
                )
                .map_err(fail)?;
            if newest.is_some() {
                last = newest;
                break;
            }
        }
        let mut t = last.map_or(end, |l| l + tag.period);
        while t < until_ms {
            if let Some((i, f, s, q)) = sample(tag, t, start, end) {
                let Some((name, _, _)) = months(t, t + 1).into_iter().next() else {
                    break;
                };
                added += tx
                    .execute(
                        &format!(
                            "INSERT OR IGNORE INTO {name} (tagid, intvalue, floatvalue, stringvalue, dataintegrity, t_stamp)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
                        ),
                        params![tag.id, i, f, s, q, t],
                    )
                    .map_err(fail)? as u64;
            }
            t += tag.period;
        }
    }
    tx.commit().map_err(fail)?;
    Ok(added)
}

/// A monthly data table as Ignition creates it. `name` is built from numbers.
fn create_partition(conn: &Connection, name: &str) -> rusqlite::Result<()> {
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {name} (
             tagid INTEGER NOT NULL, intvalue INTEGER, floatvalue REAL, stringvalue TEXT,
             datevalue INTEGER, dataintegrity INTEGER, t_stamp INTEGER NOT NULL,
             PRIMARY KEY (tagid, t_stamp)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS {name}t_stampndx ON {name} (t_stamp);"
    ))
}

/// The partitions (`sqlt_data_1_<yyyy>_<mm>`) a range touches: (name, month start, month end).
fn months(start: i64, end: i64) -> Vec<(String, i64, i64)> {
    let mut out = Vec::new();
    let Some(first) = DateTime::<Utc>::from_timestamp_millis(start) else {
        return out;
    };
    let (mut y, mut m) = (first.year(), first.month());
    loop {
        let from = Utc
            .with_ymd_and_hms(y, m, 1, 0, 0, 0)
            .single()
            .map_or(0, |t| t.timestamp_millis());
        if from >= end {
            break;
        }
        let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
        let to = Utc
            .with_ymd_and_hms(ny, nm, 1, 0, 0, 0)
            .single()
            .map_or(i64::MAX, |t| t.timestamp_millis());
        out.push((format!("sqlt_data_1_{y}_{m:02}"), from, to));
        (y, m) = (ny, nm);
    }
    out
}

/// Deterministic noise in [-1, 1] (splitmix64 of the time and a salt).
fn noise(t: i64, salt: u64) -> f64 {
    let mut z = (t as u64).wrapping_add(salt.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

fn wave(t: i64, period: i64) -> f64 {
    (std::f64::consts::TAU * t.rem_euclid(period) as f64 / period as f64).sin()
}

/// Hour of the UTC day.
fn hour_of(t: i64) -> i64 {
    t.rem_euclid(DAY) / HOUR
}

/// Maintenance: the pump is stopped 02:00–04:00 UTC every day.
fn maintenance(t: i64) -> bool {
    (2..4).contains(&hour_of(t))
}

fn round(v: f64, digits: i32) -> f64 {
    (v * 10f64.powi(digits)).round() / 10f64.powi(digits)
}

/// The demo line's pump pressure at `t` (bar), as `Line1/Pump1/Pressure` stores it: about 4 bar
/// while the pump runs, 0.2 during its daily stop (02:00–04:00 UTC).
pub fn pump_pressure(t: i64) -> f64 {
    let v = if maintenance(t) {
        0.2 + 0.02 * noise(t, 1)
    } else {
        4.0 + 0.6 * wave(t, DAY) + 0.15 * wave(t, 7 * MINUTE) + 0.05 * noise(t, 1)
    };
    round(v, 3)
}

/// The demo line's tank level at `t` (%), as `Line1/Tank1/Level` stores it: fills over five hours,
/// drains in one.
pub fn tank_level(t: i64) -> f64 {
    let phase = t.rem_euclid(6 * HOUR) as f64 / HOUR as f64;
    let v = if phase < 5.0 {
        20.0 + 14.0 * phase
    } else {
        90.0 - 70.0 * (phase - 5.0)
    };
    round(v + 0.3 * noise(t, 3), 2)
}

/// One stored row: `intvalue`, `floatvalue`, `stringvalue`, `dataintegrity`.
type Row = (Option<i64>, Option<f64>, Option<String>, i64);

/// What a tag holds at `t`, or `None` for no row (the gap).
fn sample(tag: &DemoTag, t: i64, start: i64, end: i64) -> Option<Row> {
    let gap = start + 20 * DAY + 9 * HOUR;
    let bad = start + 12 * DAY + 14 * HOUR;
    let rename = start + 15 * DAY;
    let good = 192;
    Some(match tag.id {
        1 => {
            // Three hours with nothing stored (the gateway lost its database connection).
            if (gap..gap + 3 * HOUR).contains(&t) {
                return None;
            }
            // Forty minutes of a failing sensor: stored, but Bad.
            let q = if (bad..bad + 40 * MINUTE).contains(&t) {
                600
            } else {
                good
            };
            (None, Some(pump_pressure(t)), None, q)
        }
        2 => (Some(i64::from(!maintenance(t))), None, None, good),
        3 => (None, Some(tank_level(t)), None, good),
        4 => {
            let mode = if maintenance(t) {
                "MANUAL"
            } else if hour_of(t) == 13 && t.div_euclid(DAY) % 3 == 0 {
                "OFF"
            } else {
                "AUTO"
            };
            (None, None, Some(mode.to_string()), good)
        }
        5 => {
            let drift = 3.0 * (t - start) as f64 / (end - start).max(1) as f64;
            let v = if maintenance(t) {
                38.0
            } else {
                62.0 + 4.0 * wave(t, DAY) + drift
            };
            (None, Some(round(v + 0.4 * noise(t, 5), 2)), None, good)
        }
        6 | 7 => {
            if (tag.id == 6) != (t < rename) {
                return None;
            }
            let v = if maintenance(t) {
                0.0
            } else {
                120.0 + 15.0 * wave(t, 3 * HOUR) + 2.0 * noise(t, 6)
            };
            if tag.id == 6 {
                (Some(v.round() as i64), None, None, good)
            } else {
                (None, Some(round(v, 1)), None, good)
            }
        }
        _ => return None,
    })
}

fn write(path: &Path, end: i64) -> Result<()> {
    let start = end - DEMO_DAYS * DAY;
    let rename = start + 15 * DAY;
    let fail = |e: rusqlite::Error| Error::Connect(format!("demo historian: {e}"));
    let mut conn = Connection::open(path).map_err(fail)?;
    conn.execute_batch(
        "PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF;
         CREATE TABLE sqlth_drv (id INTEGER PRIMARY KEY, name TEXT, provider TEXT);
         CREATE TABLE sqlth_scinfo (id INTEGER PRIMARY KEY, scname TEXT, drvid INTEGER);
         CREATE TABLE sqlth_sce (scid INTEGER, rate INTEGER, start_time INTEGER, end_time INTEGER);
         CREATE TABLE sqlth_te (
             id INTEGER PRIMARY KEY, tagpath TEXT, scid INTEGER NOT NULL, datatype INTEGER NOT NULL,
             querymode INTEGER NOT NULL, created INTEGER NOT NULL, retired INTEGER
         );
         CREATE TABLE sqlth_partitions (
             pname TEXT, drvid INTEGER, start_time INTEGER, end_time INTEGER, blocksize INTEGER, flags INTEGER
         );
         INSERT INTO sqlth_drv VALUES (1, 'demo-gateway', 'default');
         INSERT INTO sqlth_scinfo VALUES (1, 'default', 1);",
    )
    .map_err(fail)?;
    let tx = conn.transaction().map_err(fail)?;
    {
        let mut te = tx
            .prepare("INSERT INTO sqlth_te VALUES (?1, ?2, 1, ?3, 3, ?4, ?5)")
            .map_err(fail)?;
        for tag in &TAGS {
            let (created, retired) = match tag.id {
                6 => (start, Some(rename)),
                7 => (rename, None),
                _ => (start, None),
            };
            te.execute(params![tag.id, tag.path, tag.datatype, created, retired])
                .map_err(fail)?;
        }
        for (name, from, to) in months(start, end) {
            tx.execute(
                "INSERT INTO sqlth_partitions VALUES (?1, 1, ?2, ?3, 0, 0)",
                params![name, from, to],
            )
            .map_err(fail)?;
            create_partition(&tx, &name).map_err(fail)?;
            let mut insert = tx
                .prepare(&format!(
                    "INSERT INTO {name} (tagid, intvalue, floatvalue, stringvalue, dataintegrity, t_stamp)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
                ))
                .map_err(fail)?;
            for tag in &TAGS {
                let first = from.max(start).div_euclid(tag.period) * tag.period;
                let mut t = if first < from.max(start) {
                    first + tag.period
                } else {
                    first
                };
                while t < to.min(end) {
                    if let Some((i, f, s, q)) = sample(tag, t, start, end) {
                        insert
                            .execute(params![tag.id, i, f, s, q, t])
                            .map_err(fail)?;
                    }
                    t += tag.period;
                }
            }
        }
    }
    tx.commit().map_err(fail)?;
    conn.execute_batch("PRAGMA journal_mode = DELETE; ANALYZE;")
        .map_err(fail)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_cover_the_range() {
        // 2026-11-10 .. 2026-12-10
        let m = months(1_794_268_800_000, 1_796_860_800_000);
        assert_eq!(
            m.iter().map(|(n, _, _)| n.as_str()).collect::<Vec<_>>(),
            ["sqlt_data_1_2026_11", "sqlt_data_1_2026_12"]
        );
        assert_eq!(m[0].1, 1_793_491_200_000);
        assert_eq!(m[0].2, 1_796_083_200_000);
        assert_eq!(m[1].2, 1_798_761_600_000);
    }

    #[test]
    fn noise_is_deterministic_and_bounded() {
        assert_eq!(noise(42, 1), noise(42, 1));
        assert_ne!(noise(42, 1), noise(43, 1));
        assert!((0..10_000).all(|t| noise(t * 7919, 3).abs() <= 1.0));
    }

    #[test]
    fn the_demo_goes_on_storing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let end = 1_796_428_800_000; // 2026-12-05 00:00
        let path = create(dir.path(), end).expect("create");
        let count = |table: &str| -> i64 {
            Connection::open(&path)
                .expect("open")
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE t_stamp >= {end}"),
                    [],
                    |r| r.get(0),
                )
                .expect("count")
        };
        assert_eq!(count("sqlt_data_1_2026_12"), 0);
        // Ten minutes later: 20 pressure rows, 10 each of level, temperature and flow, one running and
        // one mode row (both on the hour).
        let added = extend(dir.path(), end, end + 10 * MINUTE).expect("extend");
        assert_eq!(added, 20 + 10 + 10 + 10 + 1 + 1);
        assert_eq!(count("sqlt_data_1_2026_12") as u64, added);
        // Nothing new for the same time; later rows continue from the newest.
        assert_eq!(
            extend(dir.path(), end, end + 10 * MINUTE).expect("again"),
            0
        );
        assert_eq!(
            extend(dir.path(), end, end + 11 * MINUTE).expect("more"),
            2 + 1 + 1 + 1 + 1
        );
    }

    #[test]
    fn the_stored_pressure_is_the_live_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let end = 1_796_126_400_000; // 2026-12-01 12:00
        let path = create(dir.path(), end).expect("create");
        extend(dir.path(), end, end + 5 * MINUTE).expect("extend");
        let conn = Connection::open(&path).expect("open");
        let mut stmt = conn
            .prepare(
                "SELECT t_stamp, floatvalue FROM sqlt_data_1_2026_12 WHERE tagid = ?1
                 AND t_stamp >= ?2 ORDER BY t_stamp",
            )
            .expect("prepare");
        for (tag, value) in [(1, pump_pressure as fn(i64) -> f64), (3, tank_level)] {
            let rows: Vec<(i64, f64)> = stmt
                .query_map(params![tag, end - 10 * MINUTE], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .expect("query")
                .collect::<rusqlite::Result<_>>()
                .expect("rows");
            assert!(rows.len() >= 10, "tag {tag}: {} rows", rows.len());
            for (at, stored) in rows {
                assert_eq!(stored, value(at), "tag {tag} at {at}");
            }
        }
        // Running at noon: about 4 bar.
        assert!((pump_pressure(end) - 4.0).abs() < 0.3);
    }

    #[test]
    fn creates_once_and_replaces_old_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let end = 1_796_428_800_000; // 2026-12-05
        let path = create(dir.path(), end + 1234).expect("create");
        assert!(path.ends_with(format!("historian-demo-v1-{end}.sqlite")));
        let modified = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .expect("meta");
        assert_eq!(create(dir.path(), end).expect("again"), path);
        assert_eq!(
            std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .expect("meta"),
            modified,
            "reused"
        );
        let next = create(dir.path(), end + HOUR).expect("next hour");
        assert_ne!(next, path);
        assert!(!path.exists(), "the old file is removed");
        let files: Vec<_> = std::fs::read_dir(dir.path()).expect("dir").collect();
        assert_eq!(files.len(), 1);
    }
}
