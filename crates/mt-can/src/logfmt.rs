//! Text logs of other CAN tools, for [`crate::log::parse_log`]: GVRET (SavvyCAN's own CSV), plain `ID,Data` CSV,
//! BUSMASTER, CANWise, CRTD (OVMS), CARBUS Analyzer, Microchip CAN BUS Analyzer, IXXAT canAnalyser CSV and Cabana CSV.

use crate::frame::{CanFrame, Direction, FD_LENGTHS, MAX_STD_ID};
use crate::log::{Entry, LogFormat, csv_fields, days_from_civil, parse_id, secs_to_us};

/// What the reader has to remember between the lines of a file.
#[derive(Default)]
pub(crate) struct State {
    /// GVRET CSV version 2: a `Dir` column before the bus.
    gvret_dir: bool,
    /// BUSMASTER in decimal mode.
    decimal: bool,
    /// Midnight of the day a BUSMASTER log was started, µs since the epoch.
    day_us: u64,
    /// CARBUS trace version (2: milliseconds, 3: microseconds).
    carbus: u8,
    /// Added when a clock that wraps (every minute in CARBUS, at midnight in others) starts over.
    wrapped_us: u64,
    last_us: u64,
}

/// The format a line gives away, when it is one of the formats read here.
pub(crate) fn detect(line: &str) -> Option<LogFormat> {
    let l = line.to_ascii_lowercase();
    let flat: String = l.chars().filter(|c| !c.is_whitespace() && *c != '"').collect();
    if flat.starts_with("timestamp,id,extended,") {
        return Some(LogFormat::Gvret);
    }
    if flat == "id,databytes" {
        return Some(LogFormat::IdData);
    }
    if flat.starts_with("bus,no,time,state,id(hex),") {
        return Some(LogFormat::Ixxat);
    }
    if flat == "time,addr,bus,data" {
        return Some(LogFormat::Cabana);
    }
    if l.starts_with("***busmaster") {
        return Some(LogFormat::BusMaster);
    }
    if l.starts_with("ev num/err") {
        return Some(LogFormat::CanWise);
    }
    if l.starts_with("@ text @") {
        return Some(LogFormat::CarBus);
    }
    if l.starts_with("can bus analyzer") || microchip_line(line) {
        return Some(LogFormat::Microchip);
    }
    let mut t = line.split_whitespace();
    if let (Some(time), Some(kind)) = (t.next(), t.next())
        && time.contains('.')
        && secs_to_us(time).is_some()
        && (crtd_kind(kind).is_some() || kind.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with('C') && kind.len() == 3)
    {
        return Some(LogFormat::Crtd);
    }
    None
}

fn microchip_line(line: &str) -> bool {
    let mut f = line.split(';');
    f.next().is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())) && matches!(f.next(), Some("RX" | "TX"))
}

/// `R11`, `1T29`: bus (1-based when given), direction and 29-bit flag.
fn crtd_kind(s: &str) -> Option<(Option<u32>, Direction, bool)> {
    let at = s.find(|c: char| !c.is_ascii_digit())?;
    let bus = s[..at].parse().ok();
    match &s[at..] {
        "R11" => Some((bus, Direction::Rx, false)),
        "R29" => Some((bus, Direction::Rx, true)),
        "T11" => Some((bus, Direction::Tx, false)),
        "T29" => Some((bus, Direction::Tx, true)),
        _ => None,
    }
}

fn hex_list<'a>(toks: impl Iterator<Item = &'a str>, len: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(len);
    for t in toks.take(len) {
        let t = t.trim();
        let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
        out.push(u8::from_str_radix(t, 16).map_err(|_| format!("bad data byte \"{t}\""))?);
    }
    if out.len() < len {
        return Err(format!("{len} data bytes expected, {} found", out.len()));
    }
    Ok(out)
}

/// A data frame; more than 8 bytes can only be CAN FD.
fn data_frame(id: u32, extended: bool, data: &[u8]) -> Result<CanFrame, String> {
    if data.len() > 8 { CanFrame::fd(id, extended, false, data) } else { CanFrame::with_ext(id, extended, data) }.map_err(|e| e.to_string())
}

fn frame(ts: Option<u64>, bus: Option<u32>, dir: Direction, frame: CanFrame) -> Result<Entry, String> {
    Ok(Entry::Frame { ts, iface: bus.map(|b| format!("can{b}")), dir, frame })
}

fn number(s: &str, what: &str) -> Result<usize, String> {
    s.trim().parse().map_err(|_| format!("bad {what} \"{}\"", s.trim()))
}

/// `22:20:14.992` to µs.
fn clock(s: &str) -> Option<u64> {
    let mut t = s.trim().splitn(3, ':');
    let (h, m) = (t.next()?.parse::<u64>().ok()?, t.next()?.parse::<u64>().ok()?);
    Some((h * 3600 + m * 60) * 1_000_000 + secs_to_us(t.next()?)?)
}

impl State {
    /// A time of day (or of the minute) as a time that keeps rising: adds `period` when the clock starts over.
    fn unwrap(&mut self, t: u64, period: u64) -> u64 {
        // Frames of different channels may be a little out of order; only a big step back is a new period.
        if t + self.wrapped_us + period / 2 < self.last_us {
            self.wrapped_us += period;
        }
        self.last_us = t + self.wrapped_us;
        self.last_us
    }

    pub(crate) fn entry(&mut self, format: LogFormat, line: &str) -> Result<Entry, String> {
        if line.is_empty() {
            return Ok(Entry::Skip);
        }
        match format {
            LogFormat::Gvret => self.gvret(line),
            LogFormat::IdData => {
                let (id, data) = line.split_once(',').ok_or("expected id,data")?;
                if id.trim().eq_ignore_ascii_case("id") {
                    return Ok(Entry::Skip);
                }
                let (id, _) = parse_id(id, 16)?;
                let toks: Vec<&str> = data.split(|c: char| c == ',' || c.is_whitespace()).filter(|t| !t.is_empty()).collect();
                let data = hex_list(toks.iter().copied(), toks.len())?;
                frame(None, None, Direction::Rx, data_frame(id, id > MAX_STD_ID, &data)?)
            }
            LogFormat::BusMaster => self.busmaster(line),
            LogFormat::CanWise => canwise(line),
            LogFormat::Crtd => {
                let toks: Vec<&str> = line.split_whitespace().collect();
                let [time, kind, rest @ ..] = &toks[..] else { return Err("expected time, type and frame".into()) };
                let Some((bus, dir, extended)) = crtd_kind(kind) else { return Ok(Entry::Skip) };
                let ts = secs_to_us(time).ok_or_else(|| format!("bad time \"{time}\""))?;
                let (id, _) = parse_id(rest.first().ok_or("no identifier")?, 16)?;
                let data = hex_list(rest[1..].iter().copied(), rest.len() - 1)?;
                frame(Some(ts), bus, dir, data_frame(id, extended || id > MAX_STD_ID, &data)?)
            }
            LogFormat::CarBus => self.carbus(line),
            LogFormat::Microchip => {
                if !microchip_line(line) {
                    return Ok(Entry::Skip);
                }
                let f: Vec<&str> = line.split(';').collect();
                if f.len() < 4 {
                    return Err("too few columns".into());
                }
                let ts = number(f[0], "time")? as u64 * 1000;
                let dir = if f[1] == "TX" { Direction::Tx } else { Direction::Rx };
                let (id, _) = parse_id(f[2], 16)?;
                let len = number(f[3], "length")?;
                frame(Some(ts), None, dir, data_frame(id, id > MAX_STD_ID, &hex_list(f[4..].iter().copied(), len)?)?)
            }
            LogFormat::Ixxat => self.ixxat(line),
            LogFormat::Cabana => {
                let f: Vec<&str> = line.split(',').map(str::trim).collect();
                if f[0].eq_ignore_ascii_case("time") {
                    return Ok(Entry::Skip);
                }
                if f.len() < 4 {
                    return Err("too few columns".into());
                }
                let ts = secs_to_us(f[0]).ok_or_else(|| format!("bad time \"{}\"", f[0]))?;
                let id = if f[1].starts_with("0x") { parse_id(f[1], 16)?.0 } else { parse_id(f[1], 10)?.0 };
                let data = crate::frame::parse_hex_bytes(f[3]).map_err(|e| e.to_string())?;
                frame(Some(ts), f[2].parse().ok(), Direction::Rx, data_frame(id, id > MAX_STD_ID, &data)?)
            }
            _ => Err("not a format read here".into()),
        }
    }

    /// `Time Stamp,ID,Extended,Bus,LEN,D1,...` or, version 2, `Time Stamp,ID,Extended,Dir,Bus,LEN,D1,...[,flags]`.
    fn gvret(&mut self, line: &str) -> Result<Entry, String> {
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        if f[0].to_ascii_lowercase().starts_with("time") {
            self.gvret_dir = f.get(3).is_some_and(|c| c.eq_ignore_ascii_case("dir"));
            return Ok(Entry::Skip);
        }
        if f[0].starts_with('#') || f[0].starts_with(';') {
            return Ok(Entry::Skip); // notes at the end of the file
        }
        let at = if self.gvret_dir { 4 } else { 3 };
        if f.len() < at + 2 {
            return Err("too few columns".into());
        }
        let ts = f[0].parse::<u64>().ok();
        let (id, _) = parse_id(f[1], 16)?;
        // Some GVRET files forget the flag on 29-bit identifiers.
        let extended = f[2].eq_ignore_ascii_case("true") || f[2] == "1" || id > MAX_STD_ID;
        let dir = if self.gvret_dir && f[3].to_ascii_lowercase().starts_with('t') { Direction::Tx } else { Direction::Rx };
        let bus = f[at].parse().ok();
        let len = number(f[at + 1], "length")?;
        let flags = if self.gvret_dir { f.get(at + 2 + len.max(8)).map(|s| s.to_ascii_uppercase()).unwrap_or_default() } else { String::new() };
        if flags.starts_with("FR") {
            return Ok(Entry::Skip); // FlexRay
        }
        let data = hex_list(f[at + 2..].iter().copied(), len)?;
        let mut fr = data_frame(id, extended, &data)?;
        if flags.starts_with("FD") {
            fr.fd = true;
            fr.brs = flags.contains("BRS");
            fr.esi = flags.contains("ESI");
        }
        frame(ts, bus, dir, fr)
    }

    /// `22:20:14:9920 Rx 1 0x21A s 8 FE 36 ...`
    fn busmaster(&mut self, line: &str) -> Result<Entry, String> {
        if let Some(h) = line.strip_prefix("***") {
            let h = h.trim_end_matches('*');
            if h == "DEC" {
                self.decimal = true;
            } else if let Some(d) = h.strip_prefix("START DATE AND TIME ") {
                let v: Vec<i64> = d.split([' ', ':']).filter_map(|x| x.parse().ok()).collect();
                if let [d, m, y, ..] = v[..] {
                    self.day_us = days_from_civil(y, m as u32, d as u32).and_then(|n| u64::try_from(n).ok()).unwrap_or(0) * 86_400_000_000;
                }
            }
            return Ok(Entry::Skip);
        }
        let toks: Vec<&str> = line.split_whitespace().collect();
        if toks.len() < 6 {
            return Err("too few columns".into());
        }
        let (hms, frac) = toks[0].rsplit_once(':').ok_or("bad time")?;
        // BUSMASTER writes four digits (tenths of a millisecond); exports of other tools write three.
        let ts = clock(hms).and_then(|t| secs_to_us(&format!("0.{frac}")).map(|f| t + f)).ok_or_else(|| format!("bad time \"{}\"", toks[0]))?;
        let ts = self.day_us + self.unwrap(ts, 86_400_000_000);
        let dir = if toks[1].eq_ignore_ascii_case("tx") { Direction::Tx } else { Direction::Rx };
        let radix = if self.decimal { 10 } else { 16 };
        let (id, _) = parse_id(toks[3], radix)?;
        let kind = toks[4].to_ascii_lowercase();
        let extended = kind.starts_with('x');
        let len = number(toks[5], "length")?;
        let bus = toks[2].parse().ok();
        if kind.ends_with('r') {
            return frame(Some(ts), bus, dir, CanFrame::remote(id, extended, len.min(8) as u8).map_err(|e| e.to_string())?);
        }
        let data = if self.decimal {
            toks[6..].iter().take(len).map(|t| t.parse::<u8>().map_err(|_| format!("bad data byte \"{t}\""))).collect::<Result<Vec<_>, _>>()?
        } else {
            hex_list(toks[6..].iter().copied(), len)?
        };
        if data.len() < len {
            return Err(format!("{len} data bytes expected, {} found", data.len()));
        }
        frame(Some(ts), bus, dir, data_frame(id, extended, &data)?)
    }

    /// `46,016 <tab> 1 <tab> 0004 <tab> 45A <tab> 8 <tab> 5A 04 ... <tab> 00000000 <tab> ASCII`; the clock is seconds
    /// and a fraction, and starts over every minute.
    fn carbus(&mut self, line: &str) -> Result<Entry, String> {
        if let Some(h) = line.strip_prefix('@') {
            self.carbus = h.split('@').nth(1).and_then(|v| v.trim().parse().ok()).unwrap_or(3);
            return Ok(Entry::Skip);
        }
        if line.starts_with('#') {
            return Ok(Entry::Skip);
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 6 {
            return Err("too few columns".into());
        }
        let bad = || format!("bad time \"{}\"", f[0]);
        let (s, frac) = f[0].split_once(',').ok_or_else(bad)?;
        let (s, frac): (u64, u64) = (s.trim().parse().map_err(|_| bad())?, frac.trim().parse().map_err(|_| bad())?);
        let ts = self.unwrap(s * 1_000_000 + if self.carbus == 2 { frac * 1000 } else { frac }, 60_000_000);
        let (id, _) = parse_id(f[3], 16)?;
        let len = number(f[4], "length")?;
        let data = hex_list(f[5].split_whitespace(), len)?;
        frame(Some(ts), f[1].trim().parse().ok(), Direction::Rx, data_frame(id, id > MAX_STD_ID, &data)?)
    }

    /// `"USB-to-CAN V2 compact  CAN-1","1","00:00:00.083","","19D","8","40 00 ...","ascii"`
    fn ixxat(&mut self, line: &str) -> Result<Entry, String> {
        let f = csv_fields(line);
        if f.len() < 7 || f[0].eq_ignore_ascii_case("bus") {
            return Ok(Entry::Skip); // the lines above the table
        }
        if f[4].trim().eq_ignore_ascii_case("error") {
            return Ok(Entry::ErrorFrame);
        }
        let ts = clock(&f[2]).ok_or_else(|| format!("bad time \"{}\"", f[2]))?;
        let ts = self.unwrap(ts, 86_400_000_000);
        let (id, _) = parse_id(&f[4], 16)?;
        let extended = f[4].trim().len() > 3 || id > MAX_STD_ID;
        let len = number(&f[5], "length")?;
        let bus = f[0].rsplit("CAN-").next().and_then(|n| n.trim().parse().ok());
        let data = f[6].trim();
        if data.is_empty() && len > 0 || data.to_ascii_lowercase().starts_with("r") {
            return frame(Some(ts), bus, Direction::Rx, CanFrame::remote(id, extended, len.min(8) as u8).map_err(|e| e.to_string())?);
        }
        frame(Some(ts), bus, Direction::Rx, data_frame(id, extended, &hex_list(data.split_whitespace(), len)?)?)
    }
}

/// `RX 0000318 EFF 14FF1605 8 HEX 7D 7D ... 0033299735 07.05.2022 14:10:08.135 ...`: the counter after the data is µs.
fn canwise(line: &str) -> Result<Entry, String> {
    let toks: Vec<&str> = line.split_whitespace().collect();
    let dir = match toks[0] {
        "RX" => Direction::Rx,
        "TX" => Direction::Tx,
        _ => return Ok(Entry::Skip),
    };
    if toks.len() < 7 {
        return Err("too few columns".into());
    }
    let extended = toks[2] == "EFF";
    let (id, _) = parse_id(toks[3], 16)?;
    let len = number(toks[4], "length")?;
    if !FD_LENGTHS.contains(&len) {
        return Err(format!("bad length {len}"));
    }
    let (f, next) = if toks[5].starts_with('R') {
        (CanFrame::remote(id, extended, len.min(8) as u8).map_err(|e| e.to_string())?, 6)
    } else {
        (data_frame(id, extended, &hex_list(toks[6..].iter().copied(), len)?)?, 6 + len)
    };
    frame(toks.get(next).and_then(|t| t.parse().ok()), None, dir, f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::parse_log;

    fn read(text: &str, format: LogFormat, n: usize) -> crate::log::ParsedLog {
        let p = parse_log(text).unwrap();
        assert_eq!((p.format, p.records.len(), p.bad_lines), (format, n, 0), "{:?}", p.bad_examples);
        p
    }

    #[test]
    fn gvret_both_versions() {
        let p = read(
            "Time Stamp,ID,Extended,Bus,LEN,D1,D2,D3,D4,D5,D6,D7,D8\n166064000,0000021A,false,0,8,FE,36,12,FE,69,05,07,AD,\n166065000,18FEF100,false,1,2,30,31,00,00,00,00,00,00,\n",
            LogFormat::Gvret,
            2,
        );
        assert_eq!((p.records[0].ts_us, p.records[0].frame.id, p.records[0].frame.extended), (166_064_000, 0x21A, false));
        assert!(p.records[1].frame.extended && p.records[1].frame.data == [0x30, 0x31] && p.records[1].iface == "can1");
        let v2 = "Time Stamp,ID,Extended,Dir,Bus,LEN,D1,D2,D3,D4,D5,D6,D7,D8\n1000000,7DF,false,Tx,0,3,02,01,0C,,,,,,\n1000500,123,false,Rx,0,2,AA,BB,00,00,00,00,00,00,FD+BRS\n1000600,124,false,Rx,0,12,1,2,3,4,5,6,7,8,9,A,B,C,FD\n1000700,3,false,Rx,0,2,AA,BB,00,00,00,00,00,00,FR\n";
        let p = read(v2, LogFormat::Gvret, 3);
        assert_eq!(p.records[0].dir, Direction::Tx);
        assert!(p.records[1].frame.fd && p.records[1].frame.brs && !p.records[1].frame.esi);
        assert!(p.records[2].frame.fd && !p.records[2].frame.brs && p.records[2].frame.data[11] == 0x0C);
    }

    #[test]
    fn plain_and_cabana_csv() {
        let p = read("ID,Data Bytes\n0000021A,FE 36 12 \n00000402,\n", LogFormat::IdData, 2);
        assert_eq!((p.records[0].frame.data.len(), p.records[1].frame.data.len(), p.synthesized_times), (3, 0, 2));
        let p = read("time,addr,bus,data\n0.010,0x1a4,0,0011ff\n0.020,420,2,0x0102\n", LogFormat::Cabana, 2);
        assert_eq!((p.records[0].frame.id, p.records[1].frame.id, p.records[1].ts_us), (0x1A4, 420, 20_000));
    }

    #[test]
    fn busmaster_times_and_types() {
        let head = "***BUSMASTER Ver 2.4.0***\n***START DATE AND TIME 23:9:2015 22:17:28:928***\n***HEX***\n";
        let p = read(&format!("{head}23:59:59:992 Rx 1 0x21A s 2 FE 36 \n00:00:00:0100 Tx 1 18FEF100 x 1 01\n00:00:00:0200 Rx 1 7DF sr 8\n"), LogFormat::BusMaster, 3);
        assert_eq!(p.records[1].ts_us - p.records[0].ts_us, 18_000, "midnight, and three and four digit fractions");
        assert_eq!(p.records[0].ts_us / 86_400_000_000, 16_701);
        assert!(p.records[1].frame.extended && p.records[1].dir == Direction::Tx && p.records[2].frame.rtr);
        let p = read("***BUSMASTER Ver 2.4.0***\n***DEC***\n10:00:00:0000 Rx 1 538 s 2 254 54\n", LogFormat::BusMaster, 1);
        assert_eq!((p.records[0].frame.id, p.records[0].frame.data.clone()), (538, vec![254, 54]));
    }

    #[test]
    fn canwise_crtd_microchip_ixxat() {
        let p = read(
            "EV NUM/ERR F/F ID     LEN R/D   D0  D1 TIMESTAMP  DD MM YYYY TIME\nRX 0000318 EFF 14FF1605 2 HEX   7D  7E 0033299735 07.05.2022 14:10:08.135 0030958108 0675314032\n",
            LogFormat::CanWise,
            1,
        );
        assert_eq!((p.records[0].ts_us, p.records[0].frame.id, p.records[0].frame.data[1]), (33_299_735, 0x14FF1605, 0x7E));
        let p = read("166.064000 CXX OVMS log\n166.064000 R11 0000021A FE 36 \n166.065000 2T29 18DAF110 01\n", LogFormat::Crtd, 2);
        assert!(p.records[1].frame.extended && p.records[1].dir == Direction::Tx && p.records[1].iface == "can2");
        let p = read(
            "//---------------------------------\nMicrochip Technology Inc.\nCAN BUS Analyzer\n//--\n166064;RX;0x0000021A;2;0xFE;0x36;\n166065;TX;0x00000228;0;\n",
            LogFormat::Microchip,
            2,
        );
        assert_eq!((p.records[0].ts_us, p.records[1].dir), (166_064_000, Direction::Tx));
        let p = read(
            "Start Time  Thursday May 01 2025 10:47:15\nBitrate   500 kbit/s\n\"Bus\",\"No\",\"Time\",\"State\",\"ID (hex)\",\"DLC\",\"Data (hex)\",\"ASCII\"\n\"USB-to-CAN V2 compact  CAN-1\",\"1,001\",\"00:00:00.752\",\"      \",\"0C5\",\"2\",\"40 2C\",\"@,\"\n",
            LogFormat::Ixxat,
            1,
        );
        assert_eq!((p.records[0].ts_us, p.records[0].frame.id, p.records[0].iface.as_str()), (752_000, 0xC5, "can1"));
    }

    #[test]
    fn carbus_lone_returns_and_minutes() {
        let p = read("@ TEXT @ 2 @ 64 @ 0 @ 55 @ 10078 @ 00:00:10.078 @\r59,016\t1\t0004\t45A\t2\t5A 04\t00000000\tZ \r00,010\t1\t0004\t7C0\t1\t01\t00000000\t \r", LogFormat::CarBus, 2);
        assert_eq!((p.records[0].ts_us, p.records[1].ts_us), (59_016_000, 60_010_000));
        let p = read("@ TEXT @ 3 @ 64 @ 0 @ 1 @ 2 @ 00:00:07.283 @\r# $LocalTime=16:39:55.817\r00,469067\t1\t00000030\t0A1\t1\t0A        \t0\t \r", LogFormat::CarBus, 1);
        assert_eq!(p.records[0].ts_us, 469_067);
    }
}
