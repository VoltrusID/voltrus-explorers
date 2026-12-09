//! Reports of what the watch list or a session saw: a CSV of every value
//! with its time, and a self-contained HTML page that prints well to PDF.
//!
//! The HTML has no scripts, links, fonts or images from anywhere: its style
//! is inline and its charts are inline SVG, so it opens and prints the same
//! on a computer without a network, and can be mailed as one file.

use std::fmt::Write as _;

/// One value at one time.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    /// Milliseconds since the Unix epoch.
    pub at_ms: u64,
    pub value: f64,
    pub good: bool,
    /// The message behind it (an MQTT payload), when there is one.
    pub text: Option<String>,
}

/// One point's values over time.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Series {
    /// The connection's name.
    pub device: String,
    /// Where it is (`127.0.0.1:502`, `opc.tcp://…`).
    pub endpoint: String,
    pub protocol: String,
    pub point: String,
    pub address: String,
    pub unit: String,
    /// What the row says now: `Good`, `Bad`, `Stale since 10:42`.
    pub status: String,
    pub samples: Vec<Sample>,
}

impl Series {
    fn numbers(&self) -> impl Iterator<Item = f64> + '_ {
        self.samples
            .iter()
            .filter(|sample| sample.good && sample.value.is_finite())
            .map(|sample| sample.value)
    }

    pub fn min(&self) -> Option<f64> {
        self.numbers().reduce(f64::min)
    }

    pub fn max(&self) -> Option<f64> {
        self.numbers().reduce(f64::max)
    }

    pub fn last(&self) -> Option<&Sample> {
        self.samples.last()
    }
}

/// A report: a title, when it was made, and its series.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Report {
    pub title: String,
    /// What it covers, one line (`Watch list`, `Session capture of …`).
    pub subtitle: String,
    pub generated_ms: u64,
    /// This computer's offset from UTC when the report was made, in
    /// seconds: local times are shown with it.
    pub utc_offset_s: i32,
    /// Who made it, from which app (`Voltrus Tools 1.4.1`).
    pub generator: String,
    pub series: Vec<Series>,
}

/// Rows a series lists in the HTML report (the newest); the CSV has all.
pub const HTML_ROWS: usize = 500;

// ── Time ────────────────────────────────────────────────────────────────

/// Year, month, day of a day count since 1970-01-01 (proleptic Gregorian).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year,
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

/// `YYYY-MM-DD HH:MM:SS.mmm` of a Unix-epoch millisecond time shifted by
/// `offset_s`.
fn date_time(at_ms: u64, offset_s: i32) -> String {
    let ms = i64::try_from(at_ms).unwrap_or(i64::MAX) + i64::from(offset_s) * 1000;
    let (days, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (year, month, day) = civil(days);
    let (h, m, s, milli) = (
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000,
    );
    format!("{year:04}-{month:02}-{day:02} {h:02}:{m:02}:{s:02}.{milli:03}")
}

/// ISO 8601 in UTC: `2026-12-09T10:42:07.120Z`.
pub fn utc_iso(at_ms: u64) -> String {
    let mut text = date_time(at_ms, 0);
    text.replace_range(10..11, "T");
    text.push('Z');
    text
}

/// Local time with milliseconds: `2026-12-09 10:42:07.120`.
pub fn local(at_ms: u64, offset_s: i32) -> String {
    date_time(at_ms, offset_s)
}

/// `UTC+07:00`.
pub fn offset_label(offset_s: i32) -> String {
    let sign = if offset_s < 0 { '-' } else { '+' };
    let minutes = offset_s.unsigned_abs() / 60;
    format!("UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

/// A value as reports write it: integers plain, the rest to six significant
/// decimals without trailing zeros.
pub fn number(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{value:.0}");
    }
    let text = format!("{value:.6}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

// ── CSV ─────────────────────────────────────────────────────────────────

fn csv_field(text: &str) -> String {
    // A leading = + - @ would run as a formula in a spreadsheet.
    let guarded = if text.starts_with(['=', '+', '-', '@']) && text.parse::<f64>().is_err() {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

/// Every sample of every series, one row each, oldest first per series.
pub fn to_csv(report: &Report) -> String {
    let mut out = String::from(
        "device,endpoint,protocol,point,address,unit,time_utc,time_local,value,text,quality\n",
    );
    for series in &report.series {
        for sample in &series.samples {
            let fields = [
                csv_field(&series.device),
                csv_field(&series.endpoint),
                csv_field(&series.protocol),
                csv_field(&series.point),
                csv_field(&series.address),
                csv_field(&series.unit),
                utc_iso(sample.at_ms),
                local(sample.at_ms, report.utc_offset_s),
                number(sample.value),
                csv_field(sample.text.as_deref().unwrap_or_default()),
                if sample.good { "good" } else { "bad" }.to_owned(),
            ];
            out.push_str(&fields.join(","));
            out.push('\n');
        }
    }
    out
}

// ── HTML ────────────────────────────────────────────────────────────────

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const STYLE: &str = "\
:root{color-scheme:light}\
*{box-sizing:border-box}\
body{margin:0;padding:32px 40px;font:13px/1.45 -apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,'Helvetica Neue',Arial,sans-serif;color:#16181d;background:#fff}\
h1{font-size:22px;margin:0 0 4px}\
h2{font-size:15px;margin:28px 0 6px;break-after:avoid}\
.sub{color:#5b616e;margin:0 0 2px}\
.meta{color:#5b616e;font-size:12px;margin:0 0 20px}\
table{border-collapse:collapse;width:100%;margin:8px 0 4px}\
th,td{text-align:left;padding:5px 8px;border-bottom:1px solid #e3e5ea;vertical-align:top}\
th{font-size:11px;text-transform:uppercase;letter-spacing:.04em;color:#5b616e;background:#f5f6f8}\
td.n,th.n{text-align:right}\
.mono{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,'Liberation Mono',monospace;font-size:12px}\
.bad{color:#b42318;font-weight:600}\
.good{color:#067647;font-weight:600}\
tr.stale td{background:#fef3f2}\
.series{break-inside:auto}\
.chart{width:100%;height:90px;margin:6px 0 2px;border:1px solid #e3e5ea;border-radius:4px}\
.note{color:#5b616e;font-size:11px}\
footer{margin-top:28px;color:#8a909c;font-size:11px}\
@page{size:A4;margin:14mm}\
@media print{body{padding:0}h2{break-after:avoid}tr{break-inside:avoid}thead{display:table-header-group}}";

fn status_class(status: &str) -> &'static str {
    if status == "Good" {
        "good"
    } else if status.is_empty() {
        ""
    } else {
        "bad"
    }
}

/// An inline SVG line of a series' good values, 600 × 90 user units.
fn chart(series: &Series) -> String {
    let points: Vec<(u64, f64)> = series
        .samples
        .iter()
        .filter(|sample| sample.good && sample.value.is_finite())
        .map(|sample| (sample.at_ms, sample.value))
        .collect();
    if points.len() < 2 {
        return String::new();
    }
    let (t0, t1) = (points[0].0, points[points.len() - 1].0);
    let (low, high) = (series.min().unwrap_or(0.0), series.max().unwrap_or(0.0));
    let span_t = (t1.saturating_sub(t0)).max(1) as f64;
    let span_v = if high > low { high - low } else { 1.0 };
    let (w, h, pad) = (600.0, 90.0, 6.0);
    let mut path = String::new();
    for (index, (at, value)) in points.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let x = (at - t0) as f64 / span_t * w;
        let y = if high > low {
            pad + (high - value) / span_v * (h - 2.0 * pad)
        } else {
            h / 2.0
        };
        let _ = write!(path, "{}{x:.1},{y:.1}", if index == 0 { "M" } else { " L" });
    }
    format!(
        "<svg class=\"chart\" viewBox=\"0 0 600 90\" preserveAspectRatio=\"none\" role=\"img\" \
         aria-label=\"{label}\"><path d=\"{path}\" fill=\"none\" stroke=\"#0b8f5a\" \
         stroke-width=\"1.5\" vector-effect=\"non-scaling-stroke\"/></svg>",
        label = escape(&format!("{} over time", series.point)),
    )
}

/// The report as one self-contained HTML page.
pub fn to_html(report: &Report) -> String {
    let offset = offset_label(report.utc_offset_s);
    let mut out = String::new();
    let _ = write!(
        out,
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title><style>{STYLE}</style></head><body>\
         <h1>{title}</h1><p class=\"sub\">{subtitle}</p>\
         <p class=\"meta\">Generated {generated} ({offset}) · {generated_utc} · {count} points · \
         times are local ({offset}) unless marked UTC</p>",
        title = escape(&report.title),
        subtitle = escape(&report.subtitle),
        generated = local(report.generated_ms, report.utc_offset_s),
        generated_utc = utc_iso(report.generated_ms),
        count = report.series.len(),
    );

    out.push_str(
        "<h2>Summary</h2><table><thead><tr><th>Device</th><th>Point</th><th>Address</th>\
         <th class=\"n\">Last value</th><th>Status</th><th>Last change</th>\
         <th class=\"n\">Min</th><th class=\"n\">Max</th><th class=\"n\">Values</th></tr></thead><tbody>",
    );
    for series in &report.series {
        let last = series.last();
        let _ = write!(
            out,
            "<tr{stale}><td>{device}<div class=\"note mono\">{protocol} · {endpoint}</div></td>\
             <td>{point}</td><td class=\"mono\">{address}</td><td class=\"n mono\">{value}</td>\
             <td class=\"{class}\">{status}</td><td class=\"mono\">{changed}</td>\
             <td class=\"n mono\">{min}</td><td class=\"n mono\">{max}</td><td class=\"n\">{count}</td></tr>",
            stale = if series.status.starts_with("Stale") {
                " class=\"stale\""
            } else {
                ""
            },
            device = escape(&series.device),
            protocol = escape(&series.protocol),
            endpoint = escape(&series.endpoint),
            point = escape(&series.point),
            address = escape(&series.address),
            value = last.map_or_else(String::new, |sample| value_text(series, sample)),
            class = status_class(&series.status),
            status = escape(&series.status),
            changed = last.map_or_else(String::new, |sample| local(
                sample.at_ms,
                report.utc_offset_s
            )),
            min = series.min().map(number).unwrap_or_default(),
            max = series.max().map(number).unwrap_or_default(),
            count = series.samples.len(),
        );
    }
    out.push_str("</tbody></table>");

    for series in &report.series {
        let _ = write!(
            out,
            "<section class=\"series\"><h2>{device} · {point}</h2>\
             <p class=\"note mono\">{protocol} · {endpoint} · {address}{unit}</p>{chart}",
            device = escape(&series.device),
            point = escape(&series.point),
            protocol = escape(&series.protocol),
            endpoint = escape(&series.endpoint),
            address = escape(&series.address),
            unit = if series.unit.is_empty() {
                String::new()
            } else {
                format!(" · {}", escape(&series.unit))
            },
            chart = chart(series),
        );
        if series.samples.is_empty() {
            out.push_str("<p class=\"note\">No values were recorded.</p></section>");
            continue;
        }
        let skipped = series.samples.len().saturating_sub(HTML_ROWS);
        if skipped > 0 {
            let _ = write!(
                out,
                "<p class=\"note\">The newest {HTML_ROWS} of {} values; the CSV export has all of them.</p>",
                series.samples.len()
            );
        }
        let _ = write!(
            out,
            "<table><thead><tr><th>Time ({offset})</th><th>Time (UTC)</th>\
             <th class=\"n\">Value</th><th>Quality</th></tr></thead><tbody>"
        );
        for sample in &series.samples[skipped..] {
            let _ = write!(
                out,
                "<tr><td class=\"mono\">{local}</td><td class=\"mono\">{utc}</td>\
                 <td class=\"n mono\">{value}</td><td class=\"{class}\">{quality}</td></tr>",
                local = local(sample.at_ms, report.utc_offset_s),
                utc = utc_iso(sample.at_ms),
                value = value_text(series, sample),
                class = if sample.good { "" } else { "bad" },
                quality = if sample.good { "Good" } else { "Bad" },
            );
        }
        out.push_str("</tbody></table></section>");
    }
    let _ = writeln!(
        out,
        "<footer>{generator}. This file is self-contained: it needs no network to open or print.</footer>\
         </body></html>",
        generator = escape(&report.generator),
    );
    out
}

/// A sample's value as the report shows it: the number with its unit, or
/// its message when it is text, or a dash when the read failed.
fn value_text(series: &Series, sample: &Sample) -> String {
    if !sample.good {
        return "—".to_owned();
    }
    if !sample.value.is_finite() {
        return escape(sample.text.as_deref().unwrap_or("—"));
    }
    let number = number(sample.value);
    if series.unit.is_empty() {
        number
    } else {
        format!("{number} {}", escape(&series.unit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-09 10:42:07.120 UTC.
    const AT: u64 = 1_796_812_927_120;

    fn report() -> Report {
        Report {
            title: "Line 3 diagnostic".into(),
            subtitle: "Watch list".into(),
            generated_ms: AT + 480_000,
            utc_offset_s: 7 * 3600,
            generator: "Voltrus Tools 1.4.1".into(),
            series: vec![
                Series {
                    device: "Line 3 PLC".into(),
                    endpoint: "127.0.0.1:102".into(),
                    protocol: "S7".into(),
                    point: "Line 3 count".into(),
                    address: "DB1.DBD0".into(),
                    unit: "pcs".into(),
                    status: "Good".into(),
                    samples: vec![
                        Sample {
                            at_ms: AT,
                            value: 1041.0,
                            good: true,
                            text: None,
                        },
                        Sample {
                            at_ms: AT + 1000,
                            value: 1042.0,
                            good: true,
                            text: None,
                        },
                        Sample {
                            at_ms: AT + 2000,
                            value: f64::NAN,
                            good: false,
                            text: None,
                        },
                    ],
                },
                Series {
                    device: "Gateway, \"edge\"".into(),
                    endpoint: "127.0.0.1:1883".into(),
                    protocol: "MQTT".into(),
                    point: "line3/count".into(),
                    address: "line3/count".into(),
                    unit: String::new(),
                    status: "Stale since 17:42".into(),
                    samples: vec![Sample {
                        at_ms: AT,
                        value: f64::NAN,
                        good: true,
                        text: Some("{\"count\":1041}".into()),
                    }],
                },
            ],
        }
    }

    #[test]
    fn times_are_calendar_correct() {
        assert_eq!(utc_iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc_iso(AT), "2026-12-09T10:42:07.120Z");
        assert_eq!(local(AT, 7 * 3600), "2026-12-09 17:42:07.120");
        // Across midnight and a leap day.
        assert_eq!(local(AT, 14 * 3600), "2026-12-10 00:42:07.120");
        assert_eq!(utc_iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(offset_label(7 * 3600), "UTC+07:00");
        assert_eq!(offset_label(-(3 * 3600 + 1800)), "UTC-03:30");
    }

    #[test]
    fn numbers_drop_noise() {
        assert_eq!(number(1042.0), "1042");
        assert_eq!(number(-0.5), "-0.5");
        assert_eq!(number(2.718_281_99), "2.718282");
        assert_eq!(number(f64::NAN), "");
    }

    #[test]
    fn the_csv_lists_every_sample_with_device_address_and_times() {
        let csv = to_csv(&report());
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(
            lines[0],
            "device,endpoint,protocol,point,address,unit,time_utc,time_local,value,text,quality"
        );
        assert_eq!(lines.len(), 1 + 3 + 1);
        assert_eq!(
            lines[1],
            "Line 3 PLC,127.0.0.1:102,S7,Line 3 count,DB1.DBD0,pcs,\
             2026-12-09T10:42:07.120Z,2026-12-09 17:42:07.120,1041,,good"
        );
        assert!(lines[3].ends_with(",,,bad"), "{}", lines[3]);
        // Commas and quotes are quoted; the payload keeps its text.
        assert_eq!(
            lines[4],
            "\"Gateway, \"\"edge\"\"\",127.0.0.1:1883,MQTT,line3/count,line3/count,,\
             2026-12-09T10:42:07.120Z,2026-12-09 17:42:07.120,,\"{\"\"count\"\":1041}\",good"
        );
    }

    #[test]
    fn csv_cells_never_run_as_formulas() {
        assert_eq!(csv_field("=cmd()"), "'=cmd()");
        assert_eq!(csv_field("-12.5"), "-12.5");
        assert_eq!(csv_field("@x"), "'@x");
    }

    #[test]
    fn the_html_report_is_self_contained_and_complete() {
        let html = to_html(&report());
        // Nothing from a network: no links, scripts, imports, fonts or URLs.
        for forbidden in [
            "http://",
            "https://",
            "<link",
            "<script",
            "@import",
            "url(",
            "src=",
            "@font-face",
        ] {
            assert!(!html.contains(forbidden), "{forbidden}");
        }
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("@page{size:A4"));
        assert!(html.contains("@media print"));
        // Device, address, values over time and timestamps.
        for expected in [
            "Line 3 PLC",
            "DB1.DBD0",
            "S7 · 127.0.0.1:102",
            "1042 pcs",
            "2026-12-09 17:42:08.120",
            "2026-12-09T10:42:08.120Z",
            "Time (UTC+07:00)",
            "<svg class=\"chart\"",
            "Stale since 17:42",
            "class=\"stale\"",
            "Voltrus Tools 1.4.1",
        ] {
            assert!(html.contains(expected), "{expected}");
        }
        // Escaped, never markup.
        assert!(html.contains("Gateway, &quot;edge&quot;"));
        assert!(html.contains("{&quot;count&quot;:1041}"));
    }

    #[test]
    fn long_series_list_their_newest_rows() {
        let mut long = report();
        long.series[0].samples = (0..(HTML_ROWS as u64 + 20))
            .map(|step| Sample {
                at_ms: AT + step * 1000,
                #[allow(clippy::cast_precision_loss)]
                value: step as f64,
                good: true,
                text: None,
            })
            .collect();
        let html = to_html(&long);
        assert!(html.contains(&format!("The newest {HTML_ROWS} of {}", HTML_ROWS + 20)));
        assert!(!html.contains("2026-12-09 17:42:07.120</td><td class=\"mono\">2026-12-09T10:42:07.120Z</td><td class=\"n mono\">0 pcs"));
        assert_eq!(to_csv(&long).lines().count(), 1 + HTML_ROWS + 20 + 1);
    }
}
