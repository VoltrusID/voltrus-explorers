//! Readings as a table, JSON, NDJSON or CSV.

use std::io::{self, Write};

use clap::ValueEnum;
use serde::Serialize;
use serde_json::{Value, json};
use vt_protocol::{PointInfo, Quality, Reading};

use crate::driver::Snapshot;
use crate::time::rfc3339;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// Aligned columns for people (the default on a terminal).
    Table,
    /// One JSON document (an array of rows).
    Json,
    /// One JSON object per line, as rows arrive.
    Ndjson,
    /// Comma-separated, with a header.
    Csv,
}

/// One point's value at one time.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub time: String,
    pub name: String,
    pub address: String,
    #[serde(rename = "type")]
    pub data_type: String,
    /// A number, a boolean, or `null` when the reading is bad.
    pub value: Value,
    /// The state name of a multi-state point, or a message's text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unit: String,
    pub quality: &'static str,
    /// The words on the wire, as hex (`425C 0000`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub raw: String,
}

/// The rows of one snapshot.
pub fn rows(snapshot: &Snapshot) -> Vec<Row> {
    let time = rfc3339(snapshot.frame.at_ms);
    snapshot
        .points
        .iter()
        .zip(&snapshot.frame.readings)
        .map(|(point, reading)| row(&time, point, reading))
        .collect()
}

pub fn row(time: &str, point: &PointInfo, reading: &Reading) -> Row {
    let good = reading.quality == Quality::Good && !reading.value.is_nan();
    let value = if !good {
        Value::Null
    } else if point.boolean {
        Value::Bool(reading.value != 0.0)
    } else {
        number(reading.value, &point.data_type)
    };
    Row {
        time: time.to_owned(),
        name: point.name.clone(),
        address: point.address.clone(),
        data_type: point.data_type.clone(),
        value,
        text: point.state_name(reading.value).map(str::to_owned),
        unit: point.unit.clone(),
        quality: if reading.quality == Quality::Good {
            "good"
        } else {
            "bad"
        },
        raw: reading
            .raw_words()
            .iter()
            .map(|word| format!("{word:04X}"))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// A value as JSON, single-precision types printed as they were read
/// (23.4, not 23.399999618530273).
pub fn number(value: f64, data_type: &str) -> Value {
    if !value.is_finite() {
        return Value::Null;
    }
    let single = matches!(data_type, "Float32" | "Real" | "Float");
    let text = if single {
        #[allow(clippy::cast_possible_truncation)]
        let narrow = value as f32;
        narrow.to_string()
    } else {
        value.to_string()
    };
    text.parse::<serde_json::Number>()
        .map(Value::Number)
        .unwrap_or_else(|_| json!(value))
}

fn value_text(row: &Row) -> String {
    match (&row.value, &row.text) {
        (Value::Null, _) => "—".into(),
        (Value::Bool(on), _) => (if *on { "ON" } else { "OFF" }).into(),
        (value, Some(text)) => format!("{value} ({text})"),
        (value, None) => value.to_string(),
    }
}

/// Writes rows in one format; CSV and NDJSON stream, JSON collects.
pub struct Printer<W: Write> {
    out: W,
    format: Format,
    header_done: bool,
    collected: Vec<Row>,
    blocks: usize,
}

impl<W: Write> Printer<W> {
    pub fn new(out: W, format: Format) -> Self {
        Self {
            out,
            format,
            header_done: false,
            collected: Vec::new(),
            blocks: 0,
        }
    }

    /// One snapshot's rows.
    pub fn rows(&mut self, rows: &[Row]) -> io::Result<()> {
        match self.format {
            Format::Json => {
                self.collected.extend_from_slice(rows);
                Ok(())
            }
            Format::Ndjson => {
                for row in rows {
                    serde_json::to_writer(&mut self.out, row)?;
                    writeln!(self.out)?;
                }
                self.out.flush()
            }
            Format::Csv => {
                if !self.header_done {
                    writeln!(
                        self.out,
                        "time,name,address,type,value,text,unit,quality,raw"
                    )?;
                    self.header_done = true;
                }
                for row in rows {
                    let value = match &row.value {
                        Value::Null => String::new(),
                        value => value.to_string(),
                    };
                    let fields = [
                        row.time.as_str(),
                        &row.name,
                        &row.address,
                        &row.data_type,
                        &value,
                        row.text.as_deref().unwrap_or(""),
                        &row.unit,
                        row.quality,
                        &row.raw,
                    ];
                    let line = fields.iter().map(|f| csv_field(f)).collect::<Vec<_>>();
                    writeln!(self.out, "{}", line.join(","))?;
                }
                self.out.flush()
            }
            Format::Table => {
                if self.blocks > 0 {
                    writeln!(self.out)?;
                }
                self.blocks += 1;
                if let Some(first) = rows.first() {
                    writeln!(self.out, "{}", first.time)?;
                }
                let cells: Vec<[String; 6]> = rows
                    .iter()
                    .map(|row| {
                        [
                            row.name.clone(),
                            row.address.clone(),
                            row.data_type.clone(),
                            value_text(row),
                            row.unit.clone(),
                            if row.quality == "good" {
                                row.raw.clone()
                            } else {
                                format!("bad {}", row.raw).trim_end().to_owned()
                            },
                        ]
                    })
                    .collect();
                table(
                    &mut self.out,
                    &["NAME", "ADDRESS", "TYPE", "VALUE", "UNIT", "RAW"],
                    &cells,
                )?;
                self.out.flush()
            }
        }
    }

    /// End of output: JSON writes its array now.
    pub fn finish(mut self) -> io::Result<W> {
        if self.format == Format::Json {
            serde_json::to_writer_pretty(&mut self.out, &self.collected)?;
            writeln!(self.out)?;
        }
        self.out.flush()?;
        Ok(self.out)
    }
}

/// Aligned columns; empty trailing columns are dropped from the header too.
pub fn table<W: Write, const N: usize>(
    out: &mut W,
    header: &[&str; N],
    rows: &[[String; N]],
) -> io::Result<()> {
    let mut widths = header.map(|title| title.chars().count());
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |cells: Vec<&str>| -> String {
        let mut text = String::new();
        for (index, (cell, width)) in cells.iter().zip(widths).enumerate() {
            if index > 0 {
                text.push_str("  ");
            }
            text.push_str(cell);
            if index + 1 < N {
                text.push_str(&" ".repeat(width - cell.chars().count()));
            }
        }
        text.trim_end().to_owned()
    };
    writeln!(out, "{}", line(header.to_vec()))?;
    for row in rows {
        writeln!(out, "{}", line(row.iter().map(String::as_str).collect()))?;
    }
    Ok(())
}

/// A CSV field, quoted when it must be.
pub fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vt_protocol::ValueFrame;

    fn snapshot() -> Snapshot {
        let point = |id: u32, name: &str, data_type: &str, boolean: bool| PointInfo {
            id,
            name: name.into(),
            address: format!("HR {}", 3000 + id * 2),
            data_type: data_type.into(),
            unit: if boolean { String::new() } else { "°C".into() },
            writable: true,
            boolean,
            states: Vec::new(),
        };
        Snapshot {
            points: vec![
                point(0, "Temp, inlet", "Float32", false),
                point(1, "Pump", "Coil", true),
                point(2, "Missing", "Float32", false),
            ],
            frame: ValueFrame {
                at_ms: 1_796_544_930_250,
                latency_us: 900,
                readings: vec![
                    Reading {
                        value: f64::from(23.4f32),
                        raw: [0x41BB, 0x3333, 0, 0],
                        raw_len: 2,
                        quality: Quality::Good,
                    },
                    Reading {
                        value: 1.0,
                        raw: [1, 0, 0, 0],
                        raw_len: 1,
                        quality: Quality::Good,
                    },
                    Reading::bad(),
                ],
            },
        }
    }

    fn print(format: Format) -> String {
        let mut printer = Printer::new(Vec::new(), format);
        printer.rows(&rows(&snapshot())).unwrap();
        String::from_utf8(printer.finish().unwrap()).unwrap()
    }

    #[test]
    fn json_prints_single_precision_values_as_read() {
        let parsed: Value = serde_json::from_str(&print(Format::Json)).unwrap();
        assert_eq!(parsed[0]["value"], json!(23.4));
        assert_eq!(parsed[0]["raw"], "41BB 3333");
        assert_eq!(parsed[0]["time"], "2026-12-06T08:15:30.250Z");
        assert_eq!(parsed[1]["value"], json!(true));
        assert_eq!(parsed[2]["value"], Value::Null);
        assert_eq!(parsed[2]["quality"], "bad");
    }

    #[test]
    fn ndjson_writes_one_object_per_line() {
        let text = print(Format::Ndjson);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        for line in lines {
            serde_json::from_str::<Value>(line).unwrap();
        }
    }

    #[test]
    fn csv_quotes_fields_with_commas() {
        let text = print(Format::Csv);
        let mut lines = text.lines();
        assert_eq!(
            lines.next().unwrap(),
            "time,name,address,type,value,text,unit,quality,raw"
        );
        assert_eq!(
            lines.next().unwrap(),
            "2026-12-06T08:15:30.250Z,\"Temp, inlet\",HR 3000,Float32,23.4,,°C,good,41BB 3333"
        );
        assert!(lines.nth(1).unwrap().contains(",,°C,bad,"));
    }

    #[test]
    fn tables_align_their_columns() {
        let text = print(Format::Table);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "2026-12-06T08:15:30.250Z");
        assert!(lines[1].starts_with("NAME         ADDRESS  TYPE     VALUE"));
        assert!(lines[2].contains("23.4"));
        assert!(lines[3].contains("ON"));
        assert!(lines[4].contains("—"));
        assert!(lines[4].contains("bad"));
    }
}
