//! Writing trace files in the formats other tools read.

use std::io::{self, Write};

use serde::Deserialize;

use crate::frame::{Direction, TimedFrame};
use crate::log::{CSV_HEADER, LogRecord, candump_line, csv_row};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SaveFormat {
    Candump,
    /// This app's CSV.
    Csv,
    /// GVRET CSV version 2, as SavvyCAN writes it.
    Gvret,
    /// Vector ASC.
    Asc,
    /// PCAN TRC 2.1.
    Trc,
}

/// Writes `recs` (in order) to `out`.
pub fn save<'a>(out: &mut impl Write, format: SaveFormat, recs: impl Iterator<Item = &'a LogRecord>) -> io::Result<u64> {
    let mut recs = recs.peekable();
    let t0 = recs.peek().map(|r| r.ts_us).unwrap_or(0);
    match format {
        SaveFormat::Candump => {}
        SaveFormat::Csv => writeln!(out, "{CSV_HEADER}")?,
        SaveFormat::Gvret => writeln!(out, "Time Stamp,ID,Extended,Dir,Bus,LEN,D1,D2,D3,D4,D5,D6,D7,D8")?,
        SaveFormat::Asc => writeln!(out, "date {}\nbase hex  timestamps absolute\nno internal events logged\nBegin TriggerBlock", asc_date(t0))?,
        // $STARTTIME counts days since 30 December 1899.
        SaveFormat::Trc => writeln!(out, ";$FILEVERSION=2.1\n;$STARTTIME={:.10}\n;$COLUMNS=N,O,T,B,I,d,l,D\n;", t0 as f64 / 86_400e6 + 25_569.0)?,
    }
    let mut n = 0;
    for r in recs {
        n += 1;
        let f = &r.frame;
        let secs = r.ts_us.saturating_sub(t0) as f64 / 1e6;
        let bus: u32 = r.iface.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(0);
        let hex: Vec<String> = f.data.iter().map(|b| format!("{b:02X}")).collect();
        let tx = r.dir == Direction::Tx;
        let dir = if tx { "Tx" } else { "Rx" };
        if f.flexray.is_some() && matches!(format, SaveFormat::Csv | SaveFormat::Asc | SaveFormat::Trc) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "FlexRay frames can only be saved as candump or GVRET CSV"));
        }
        let timed = || TimedFrame { ts_us: r.ts_us, dir: r.dir, frame: f.clone() };
        match format {
            SaveFormat::Candump => writeln!(out, "{}", candump_line(&timed(), if r.iface.is_empty() { "can0" } else { &r.iface }))?,
            SaveFormat::Csv => writeln!(out, "{}", csv_row(&timed(), t0))?,
            SaveFormat::Gvret => {
                let mut cells = hex;
                if let Some(x) = f.flexray {
                    // The cycle count goes before the data, as SavvyCAN writes it.
                    cells.insert(0, format!("{:02X}", x.cycle));
                    let (len, flags) = (cells.len(), ["", "+NULL"][x.null as usize].to_string() + ["", "+CRCERR"][x.crc_error as usize]);
                    cells.resize(len.max(8), "00".into());
                    writeln!(out, "{},{:08X},false,{dir},{bus},{len},{},FR{flags}", r.ts_us, f.id, cells.join(","))?;
                    continue;
                }
                cells.resize(cells.len().max(8), "00".into());
                let flags = match (f.fd, f.brs, f.esi) {
                    (false, ..) => "",
                    (_, false, false) => "FD",
                    (_, true, false) => "FD+BRS",
                    (_, false, true) => "FD+ESI",
                    _ => "FD+BRS+ESI",
                };
                writeln!(out, "{},{:08X},{},{dir},{bus},{},{},{flags}", r.ts_us, f.id, f.extended, f.data.len(), cells.join(","))?;
            }
            SaveFormat::Asc => {
                let id = format!("{:X}{}", f.id, if f.extended { "x" } else { "" });
                let bus = bus.max(1);
                if f.rtr {
                    writeln!(out, "{secs:>11.6} {bus}  {id:<15} {dir}   r {:X}", f.rtr_len)?;
                } else if f.fd {
                    let flags = 0x1000 | (f.brs as u32) << 13 | (f.esi as u32) << 14;
                    writeln!(
                        out,
                        "{secs:>11.6} CANFD {bus:>3} {dir} {id:>10} {:>32} {} {} {:x} {:>2} {} 0 0 {flags:>8x} 0 0 0 0 0",
                        "", f.brs as u8, f.esi as u8, f.dlc(), f.data.len(), hex.join(" ")
                    )?;
                } else {
                    writeln!(out, "{secs:>11.6} {bus}  {id:<15} {dir}   d {:X} {}", f.data.len(), hex.join(" "))?;
                }
            }
            SaveFormat::Trc => {
                let kind = match (f.rtr, f.fd, f.brs, f.esi) {
                    (true, ..) => "RR",
                    (_, false, ..) => "DT",
                    (_, _, false, false) => "FD",
                    (_, _, true, false) => "FB",
                    (_, _, false, true) => "FE",
                    _ => "BI",
                };
                let id = if f.extended { format!("{:08X}", f.id) } else { format!("{:04X}", f.id) };
                let len = if f.rtr { f.rtr_len as usize } else { f.data.len() };
                writeln!(out, "{n:>7} {:>13.3} {kind} {} {id:>8} {dir} {len:>2} {}", secs * 1000.0, bus.max(1), hex.join(" "))?;
            }
        }
    }
    if format == SaveFormat::Asc {
        writeln!(out, "End TriggerBlock")?;
    }
    Ok(n)
}

/// `Wed Dec 30 10:00:01.500 2026` (UTC).
fn asc_date(us: u64) -> String {
    let days = (us / 86_400_000_000) as i64;
    let s = us / 1_000_000 % 86_400;
    // Civil date from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    let week = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m as usize - 1];
    format!("{week} {month} {d} {:02}:{:02}:{:02}.{:03} {y}", s / 3600, s / 60 % 60, s % 60, us / 1000 % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::CanFrame;
    use crate::log::parse_log;

    #[test]
    fn every_format_reads_back() {
        let t0 = 1_798_624_801_500_000;
        let mut esi = CanFrame::fd(0x55, false, true, &[9; 16]).unwrap();
        esi.esi = true;
        let frames = [
            (0, Direction::Rx, CanFrame::new(0x123, &[1, 2, 0xAB]).unwrap()),
            (1500, Direction::Tx, CanFrame::new(0x18FEF100, &[0; 8]).unwrap()),
            (2000, Direction::Rx, CanFrame::with_ext(0x12, true, &[]).unwrap()),
            (3000, Direction::Rx, CanFrame::fd(0x201, false, true, &[7; 64]).unwrap()),
            (4000, Direction::Rx, CanFrame::fd(0x202, false, false, &[7; 3]).unwrap()),
            (5000, Direction::Rx, esi),
            (6000, Direction::Rx, CanFrame::remote(0x7DF, false, 8).unwrap()),
        ];
        let recs: Vec<LogRecord> = frames.into_iter().map(|(t, dir, frame)| LogRecord { ts_us: t0 + t, iface: "can1".into(), dir, frame }).collect();
        for (format, name) in [(SaveFormat::Candump, "candump"), (SaveFormat::Csv, "CSV"), (SaveFormat::Gvret, "GVRET CSV"), (SaveFormat::Asc, "Vector ASC"), (SaveFormat::Trc, "PCAN TRC")] {
            // GVRET CSV has no remote frames.
            let input = if format == SaveFormat::Gvret { &recs[..6] } else { &recs[..] };
            let mut out = Vec::new();
            assert_eq!(save(&mut out, format, input.iter()).unwrap(), input.len() as u64);
            let text = String::from_utf8(out).unwrap();
            let p = parse_log(&text).unwrap();
            assert_eq!((p.format.name(), p.bad_lines), (name, 0), "{text}\n{:?}", p.bad_examples);
            assert_eq!(p.records.len(), input.len(), "{text}");
            for (a, b) in input.iter().zip(&p.records) {
                let mut want = a.frame.clone();
                // This app's CSV has no column for the error state indicator.
                want.esi &= format != SaveFormat::Csv;
                assert_eq!(want, b.frame, "{name}\n{text}");
                let same_time = (a.ts_us - t0) as i64 - (b.ts_us - p.records[0].ts_us) as i64;
                assert!(same_time.abs() <= 1, "{name}: {same_time}");
                // candump -l files carry no direction.
                assert!(a.dir == b.dir || format == SaveFormat::Candump, "{name}");
            }
        }
        assert_eq!(asc_date(t0), "Wed Dec 30 10:00:01.500 2026");
    }
}
