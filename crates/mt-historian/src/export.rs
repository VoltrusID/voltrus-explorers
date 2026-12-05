//! CSV export: RFC 4180 (comma separated, CRLF line ends, fields with a comma, quote or line break
//! quoted, quotes doubled), UTF-8, one row per sample or bucket. Times are ISO-8601 in UTC, plus an
//! optional column in a display zone (this computer's, or a named IANA zone for the site).
//!
//! The writer takes [`Chunk`]s as a read delivers them, so an export of any size streams from the
//! database to the file in constant memory.

use std::io::{self, Write};

use chrono::{DateTime, Local, TimeZone, Utc};

use crate::types::{Chunk, ChunkData, RawQuality, TagRef, Value};

/// The zone of the optional local-time column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvZone {
    /// This computer's zone.
    Local,
    /// An IANA zone, e.g. `Asia/Jakarta`.
    Named(chrono_tz::Tz),
}

impl CsvZone {
    /// `local`, or an IANA zone name.
    pub fn parse(name: &str) -> Option<CsvZone> {
        let name = name.trim();
        if name.eq_ignore_ascii_case("local") {
            return Some(CsvZone::Local);
        }
        name.parse::<chrono_tz::Tz>().ok().map(CsvZone::Named)
    }

    fn label(&self) -> String {
        match self {
            CsvZone::Local => "local".into(),
            CsvZone::Named(tz) => tz.name().to_string(),
        }
    }

    fn format(&self, ms: i64) -> String {
        match self {
            CsvZone::Local => match Local.timestamp_millis_opt(ms).single() {
                Some(t) => t.format("%Y-%m-%dT%H:%M:%S%.3f%:z").to_string(),
                None => String::new(),
            },
            CsvZone::Named(tz) => match tz.timestamp_millis_opt(ms).single() {
                Some(t) => t.format("%Y-%m-%dT%H:%M:%S%.3f%:z").to_string(),
                None => String::new(),
            },
        }
    }
}

/// `2026-12-01T00:00:00.000Z`.
pub fn utc_text(ms: i64) -> String {
    match DateTime::<Utc>::from_timestamp_millis(ms) {
        Some(t) => t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        None => String::new(),
    }
}

/// Writes a read's chunks as CSV.
pub struct CsvWriter<W: Write> {
    out: W,
    tags: Vec<TagRef>,
    zone: Option<CsvZone>,
    header_for: Option<Kind>,
    rows: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Samples,
    Buckets,
}

impl<W: Write> CsvWriter<W> {
    /// `tags` are the read's tags, in order (a chunk's `tag` indexes them).
    pub fn new(out: W, tags: Vec<TagRef>, zone: Option<CsvZone>) -> Self {
        CsvWriter {
            out,
            tags,
            zone,
            header_for: None,
            rows: 0,
        }
    }

    /// Data rows written so far.
    pub fn rows(&self) -> u64 {
        self.rows
    }

    fn header(&mut self, kind: Kind) -> io::Result<()> {
        if self.header_for.is_some() {
            return Ok(());
        }
        self.header_for = Some(kind);
        let mut cols: Vec<String> = vec!["tag".into(), "time_utc".into()];
        if let Some(zone) = &self.zone {
            cols.push(format!("time_{}", zone.label()));
        }
        match kind {
            Kind::Samples => cols.extend(["value", "good", "quality"].map(String::from)),
            Kind::Buckets => cols.extend(
                [
                    "min",
                    "max",
                    "mean",
                    "count",
                    "not_good",
                    "first_utc",
                    "last_utc",
                ]
                .map(String::from),
            ),
        }
        self.line(&cols)
    }

    fn line(&mut self, fields: &[String]) -> io::Result<()> {
        for (i, f) in fields.iter().enumerate() {
            if i > 0 {
                self.out.write_all(b",")?;
            }
            self.out.write_all(field(f).as_bytes())?;
        }
        self.out.write_all(b"\r\n")
    }

    /// Writes the header when none is written yet (an export with no rows still gets one).
    pub fn start(&mut self, buckets: bool) -> io::Result<()> {
        self.header(if buckets {
            Kind::Buckets
        } else {
            Kind::Samples
        })
    }

    /// Writes one chunk.
    pub fn chunk(&mut self, chunk: &Chunk) -> io::Result<()> {
        let path = self
            .tags
            .get(chunk.tag)
            .map(|t| t.path.clone())
            .unwrap_or_default();
        match &chunk.data {
            ChunkData::Samples(samples) => {
                self.header(Kind::Samples)?;
                for s in samples {
                    let mut f = vec![path.clone(), utc_text(s.at_ms)];
                    if let Some(zone) = &self.zone {
                        f.push(zone.format(s.at_ms));
                    }
                    f.push(value_text(&s.value));
                    f.push(if s.quality.good { "1" } else { "0" }.into());
                    f.push(match &s.quality.raw {
                        RawQuality::None => String::new(),
                        RawQuality::Code(c) => c.to_string(),
                        RawQuality::Text(t) => t.clone(),
                    });
                    self.line(&f)?;
                    self.rows += 1;
                }
            }
            ChunkData::Buckets(buckets) => {
                self.header(Kind::Buckets)?;
                for b in buckets {
                    let mut f = vec![path.clone(), utc_text(b.start_ms)];
                    if let Some(zone) = &self.zone {
                        f.push(zone.format(b.start_ms));
                    }
                    f.extend([
                        number(b.lo),
                        number(b.hi),
                        number(b.mean),
                        b.count.to_string(),
                        b.not_good.map(|n| n.to_string()).unwrap_or_default(),
                        utc_text(b.first_at),
                        utc_text(b.last_at),
                    ]);
                    self.line(&f)?;
                    self.rows += 1;
                }
            }
        }
        Ok(())
    }

    /// Flushes and hands back the output.
    pub fn finish(mut self) -> io::Result<W> {
        self.out.flush()?;
        Ok(self.out)
    }
}

/// The shortest text that reads back as the same number.
fn number(v: f64) -> String {
    if v.is_finite() {
        format!("{v}")
    } else if v.is_nan() {
        "NaN".into()
    } else if v > 0.0 {
        "Infinity".into()
    } else {
        "-Infinity".into()
    }
}

fn value_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => number(*f),
        Value::Bool(b) => if *b { "1" } else { "0" }.into(),
        Value::Text(t) => t.clone(),
        Value::Time(ms) => utc_text(*ms),
    }
}

/// One field, quoted when RFC 4180 needs it. A leading `=`, `+`, `-` or `@` on text is left alone: the
/// export is data, and quoting does not stop spreadsheet formulas anyway.
fn field(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\"")).into()
    } else {
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Bucket, DataType, Progress, Quality, Sample};

    fn tag(path: &str) -> TagRef {
        TagRef {
            key: format!("1:{path}"),
            path: path.into(),
            data_type: DataType::Float,
            unit: None,
            source: None,
            retired: false,
        }
    }

    fn text(w: CsvWriter<Vec<u8>>) -> String {
        String::from_utf8(w.finish().expect("flush")).expect("utf-8")
    }

    #[test]
    fn samples_as_rfc4180() {
        let mut w = CsvWriter::new(
            Vec::new(),
            vec![tag("line1/pump3/pressure"), tag("odd,\"name\"")],
            None,
        );
        w.chunk(&Chunk {
            tag: 0,
            data: ChunkData::Samples(vec![
                Sample {
                    at_ms: 1_796_083_200_123,
                    value: Value::Float(0.1),
                    quality: Quality {
                        good: true,
                        raw: RawQuality::Code(192),
                    },
                },
                Sample {
                    at_ms: 1_796_083_260_000,
                    value: Value::Null,
                    quality: Quality {
                        good: false,
                        raw: RawQuality::Code(600),
                    },
                },
            ]),
            progress: Progress::default(),
        })
        .expect("write");
        w.chunk(&Chunk {
            tag: 1,
            data: ChunkData::Samples(vec![Sample {
                at_ms: 0,
                value: Value::Text("a\r\nb".into()),
                quality: Quality::GOOD_NO_CODE,
            }]),
            progress: Progress::default(),
        })
        .expect("write");
        assert_eq!(w.rows(), 3);
        assert_eq!(
            text(w),
            "tag,time_utc,value,good,quality\r\n\
             line1/pump3/pressure,2026-12-01T00:00:00.123Z,0.1,1,192\r\n\
             line1/pump3/pressure,2026-12-01T00:01:00.000Z,,0,600\r\n\
             \"odd,\"\"name\"\"\",1970-01-01T00:00:00.000Z,\"a\r\nb\",1,\r\n"
        );
    }

    #[test]
    fn buckets_and_a_named_zone() {
        let zone = CsvZone::parse("Asia/Jakarta").expect("zone");
        let mut w = CsvWriter::new(Vec::new(), vec![tag("t")], Some(zone));
        w.chunk(&Chunk {
            tag: 0,
            data: ChunkData::Buckets(vec![Bucket {
                start_ms: 1_796_083_200_000,
                lo: 1.0,
                hi: 2.5,
                mean: 1.75,
                count: 4,
                not_good: None,
                first_at: 1_796_083_201_000,
                last_at: 1_796_083_259_000,
            }]),
            progress: Progress::default(),
        })
        .expect("write");
        assert_eq!(
            text(w),
            "tag,time_utc,time_Asia/Jakarta,min,max,mean,count,not_good,first_utc,last_utc\r\n\
             t,2026-12-01T00:00:00.000Z,2026-12-01T07:00:00.000+07:00,1,2.5,1.75,4,,\
             2026-12-01T00:00:01.000Z,2026-12-01T00:00:59.000Z\r\n"
        );
    }

    #[test]
    fn an_empty_export_has_a_header() {
        let mut w = CsvWriter::new(Vec::new(), vec![tag("t")], Some(CsvZone::Local));
        w.start(false).expect("write");
        assert_eq!(text(w), "tag,time_utc,time_local,value,good,quality\r\n");
    }

    #[test]
    fn zones_and_numbers() {
        assert_eq!(CsvZone::parse(" LOCAL "), Some(CsvZone::Local));
        assert!(CsvZone::parse("Mars/Olympus").is_none());
        assert_eq!(number(1e21), "1000000000000000000000");
        assert_eq!(number(f64::NAN), "NaN");
        assert_eq!(value_text(&Value::Time(0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(value_text(&Value::Bool(true)), "1");
    }
}
