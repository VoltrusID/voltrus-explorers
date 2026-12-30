//! Text logs of other CAN tools, for [`crate::log::parse_log`]: GVRET (SavvyCAN's own CSV), plain `ID,Data` CSV,
//! BUSMASTER, CANWise, CRTD (OVMS), CARBUS Analyzer, Microchip CAN BUS Analyzer, IXXAT canAnalyser CSV and text traces,
//! Cabana CSV, Kvaser CanKing, Vehicle Spy, CANHacker, CANopen Magic, tab-separated traces and raw SLCAN lines.

use crate::frame::{CanFrame, Direction, FlexRay, FD_LENGTHS, MAX_STD_ID};
use crate::log::{Entry, LogFormat, csv_fields, days_from_civil, parse_id, secs_to_us};

/// Formats that are only known from a line further down than the first, or from the first line of a longer heading.
pub(crate) fn detect_head(text: &str) -> Option<LogFormat> {
    let first = text.lines().find(|l| !l.trim().is_empty())?.to_ascii_uppercase();
    if first.contains("CANOPEN MAGIC") {
        return Some(LogFormat::CanopenMagic);
    }
    if first.contains("CANHACKER") {
        return Some(LogFormat::CanHacker);
    }
    if first.contains("IXXAT") && first.contains("TRACE") {
        return Some(LogFormat::IxxatTrace);
    }
    // The commands that opened the adapter may come first.
    let command = |l: &str| matches!(l.as_bytes(), [b'S' | b's' | b'O' | b'L' | b'C' | b'Z' | b'M' | b'V' | b'N' | b'Y', rest @ ..] if rest.len() <= 4 && rest.iter().all(u8::is_ascii_hexdigit));
    if command(first.trim()) && text.lines().map(str::trim).find(|l| !l.is_empty() && !command(l)).is_some_and(|l| matches!(lawicel(l), Ok(Some(_)))) {
        return Some(LogFormat::Lawicel);
    }
    // Vehicle Spy writes a page of settings above the table.
    text.lines().take(200).any(vspy_header).then_some(LogFormat::VehicleSpy)
}

fn vspy_header(line: &str) -> bool {
    let l = line.trim().to_ascii_uppercase();
    l.starts_with("LINE,") && l.contains("TIME") && l.contains(",B1")
}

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
    /// The header of a Vehicle Spy table has passed.
    in_table: bool,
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
    if flat.starts_with("chnidentifierflg") {
        return Some(LogFormat::Kvaser);
    }
    if flat.starts_with("timeiddlcdata") || canhacker_line(line) {
        return Some(LogFormat::CanHacker);
    }
    if tab_clock(line).is_some() {
        return Some(LogFormat::TabTrace);
    }
    if !matches!(lawicel(line), Err(_) | Ok(None)) {
        return Some(LogFormat::Lawicel);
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

/// `31,872 2D1 8 00 01 ...`
fn canhacker_line(line: &str) -> bool {
    let t: Vec<&str> = line.split_whitespace().collect();
    t.len() > 3
        && t[0].contains([',', '.'])
        && t[0].bytes().all(|b| b.is_ascii_digit() || b == b',' || b == b'.')
        && matches!(t[1].len(), 3 | 8)
        && t[1].bytes().all(|b| b.is_ascii_hexdigit())
        && t[2].len() == 1
        && t[2].parse::<usize>().is_ok_and(|n| n <= 8 && (t.len() >= n + 3 || t[3].eq_ignore_ascii_case("rtr")))
        && (t[3].len() == 2 || t[3].eq_ignore_ascii_case("rtr"))
}

/// The time of a line of a tab-separated trace, `hh:mm:ss:ffff` in tenths of a millisecond.
fn tab_clock(line: &str) -> Option<u64> {
    let mut f = line.split('\t');
    let t = f.nth(1)?;
    f.nth(1)?;
    let v: Vec<u64> = t.trim().split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let [h, m, s, frac] = v[..] else { return None };
    Some(((h * 60 + m) * 60 + s) * 1_000_000 + frac * 100)
}

/// A line an SLCAN adapter sent, with its time when it has one (ms, starting over every minute); `None` for commands
/// and answers. SavvyCAN's variant has three digits of identifier and then the data, with no type or length.
fn lawicel(line: &str) -> Result<Option<(CanFrame, Option<u64>)>, String> {
    use crate::slcan::{Reply, decode_line};
    let l = line.trim();
    if l.is_empty() || !l.is_ascii() {
        return Ok(None);
    }
    if l.bytes().all(|b| b.is_ascii_hexdigit()) && l.len() % 2 == 1 && (5..=19).contains(&l.len()) && !l.starts_with(['b', 'B', 'd', 'D']) {
        let (id, _) = parse_id(&l[..3], 16)?;
        let data = crate::frame::parse_hex_bytes(&l[3..]).map_err(|e| e.to_string())?;
        return data_frame(id, false, &data).map(|f| Some((f, None)));
    }
    match decode_line(l) {
        Ok(Reply::Frame(f)) => {
            let used = 2 + if f.extended { 8 } else { 3 } + f.data.len() * 2;
            let ts = match &l[used..] {
                "" => None,
                t if t.len() == 4 => Some(u64::from_str_radix(t, 16).map_err(|_| format!("bad time \"{t}\""))? * 1000),
                t => return Err(format!("\"{t}\" after the data")),
            };
            Ok(Some((f, ts)))
        }
        Ok(_) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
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
            LogFormat::Kvaser => kvaser(line),
            LogFormat::VehicleSpy => {
                if vspy_header(line) {
                    self.in_table = true;
                    return Ok(Entry::Skip);
                }
                let f = csv_fields(line);
                // A second heading, with the units, follows the first.
                if !self.in_table || f[0].trim().parse::<u64>().is_err() {
                    return Ok(Entry::Skip);
                }
                if f.len() <= 20 {
                    return Err("too few columns".into());
                }
                let ts = secs_to_us(f[1].trim()).ok_or_else(|| format!("bad time \"{}\"", f[1]))?;
                let yes = |i: usize| f[i].trim().to_ascii_uppercase().starts_with('T');
                let (id, _) = parse_id(&f[9], 16)?;
                let bytes: Vec<&str> = f[12..20].iter().map(|b| b.trim()).take_while(|b| !b.is_empty()).collect();
                let extended = yes(11) || id > MAX_STD_ID;
                let fr = if yes(10) { CanFrame::remote(id, extended, bytes.len() as u8).map_err(|e| e.to_string())? } else { data_frame(id, extended, &hex_list(bytes.iter().copied(), bytes.len())?)? };
                frame(Some(ts), None, if yes(5) { Direction::Tx } else { Direction::Rx }, fr)
            }
            LogFormat::IxxatTrace => {
                let f = csv_fields(line);
                let Some(ts) = clock(&f[0]) else { return Ok(Entry::Skip) }; // the heading
                if f.len() < 5 {
                    return Err("too few columns".into());
                }
                let ts = self.unwrap(ts, 86_400_000_000);
                let (id, _) = parse_id(&f[1], 16)?;
                let extended = !f[2].trim().to_ascii_lowercase().starts_with('s') || id > MAX_STD_ID;
                let toks: Vec<&str> = f[4].split_whitespace().collect();
                frame(Some(ts), None, Direction::Rx, data_frame(id, extended, &hex_list(toks.iter().copied(), toks.len())?)?)
            }
            LogFormat::CanHacker => {
                let t: Vec<&str> = line.split_whitespace().collect();
                if !t[0].starts_with(|c: char| c.is_ascii_digit()) {
                    return Ok(Entry::Skip);
                }
                if t.len() < 3 {
                    return Err("too few columns".into());
                }
                let bad = || format!("bad time \"{}\"", t[0]);
                // Seconds with a fraction, starting over every minute; a whole number is µs.
                let ts = if t[0].contains([',', '.']) { let s = secs_to_us(&t[0].replace(',', ".")).ok_or_else(bad)?; self.unwrap(s, 60_000_000) } else { t[0].parse().map_err(|_| bad())? };
                let (id, _) = parse_id(t[1], 16)?;
                let extended = t[1].len() > 3 && t[1].len() != 4 || id > MAX_STD_ID;
                let len = number(t[2], "length")?;
                let fr = if t.get(3).is_some_and(|x| x.eq_ignore_ascii_case("rtr")) { CanFrame::remote(id, extended, len.min(8) as u8).map_err(|e| e.to_string())? } else { data_frame(id, extended, &hex_list(t[3..].iter().copied(), len)?)? };
                frame(Some(ts), None, Direction::Rx, fr)
            }
            LogFormat::CanopenMagic => {
                let f = csv_fields(line);
                let Some(ts) = f.get(1).and_then(|t| t.trim().parse::<f64>().ok()).filter(|t| t.is_finite() && *t >= 0.0) else { return Ok(Entry::Skip) }; // the heading
                if f.len() < 12 {
                    return Err("too few columns".into());
                }
                let id = f[5].trim();
                let (id, _) = if id.to_ascii_lowercase().starts_with("0x") { parse_id(id, 16)? } else { parse_id(id, 10)? };
                let toks: Vec<&str> = f[11].split_whitespace().collect();
                frame(Some((ts * 1000.0).round() as u64), None, Direction::Rx, data_frame(id, id > MAX_STD_ID, &hex_list(toks.iter().copied(), toks.len())?)?)
            }
            LogFormat::TabTrace => {
                if line.starts_with(';') {
                    return Ok(Entry::Skip);
                }
                let f: Vec<&str> = line.split('\t').collect();
                let ts = tab_clock(line).ok_or("expected number, time, identifier, length and data")?;
                let ts = self.unwrap(ts, 86_400_000_000);
                let (id, _) = parse_id(f[2], 16)?;
                let len = number(f[3], "length")?;
                frame(Some(ts), None, Direction::Rx, data_frame(id, id > MAX_STD_ID, &hex_list(f.get(4).unwrap_or(&"").split_whitespace(), len)?)?)
            }
            LogFormat::Lawicel => match lawicel(line)? {
                Some((f, ts)) => { let ts = ts.map(|t| self.unwrap(t, 60_000_000)); frame(ts, None, Direction::Rx, f) }
                None => Ok(Entry::Skip),
            },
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
        let data = hex_list(f[at + 2..].iter().copied(), len)?;
        if flags.starts_with("FR") {
            // FlexRay: the cycle count, then the data.
            let (cycle, data) = data.split_first().ok_or("no cycle count")?;
            let info = FlexRay { cycle: cycle & 63, null: flags.contains("+NULL"), crc_error: flags.contains("+CRCERR") };
            return frame(ts, bus, dir, CanFrame::flexray(id, info, data).map_err(|e| e.to_string())?);
        }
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

/// ` 0    000000AD   X     8  FF  FF  00  00  00  00  00  00     154.266550 R`, in hex or in decimal.
fn kvaser(line: &str) -> Result<Entry, String> {
    let mut t: Vec<&str> = line.split_whitespace().collect();
    let Some(Ok(chn)) = t.first().map(|c| c.parse::<u32>()) else { return Ok(Entry::Skip) };
    let flags = if t.get(2).is_some_and(|f| f.starts_with(|c: char| c.is_ascii_alphabetic())) { t.remove(2).to_ascii_uppercase() } else { String::new() };
    if flags.contains('E') || t.get(1).is_some_and(|i| i.eq_ignore_ascii_case("errorframe")) {
        return Ok(Entry::ErrorFrame);
    }
    if t.len() < 5 {
        return Err("too few columns".into());
    }
    let len = number(t[2], "length")?;
    let dir = if t[t.len() - 1].eq_ignore_ascii_case("t") { Direction::Tx } else { Direction::Rx };
    let ts = secs_to_us(t[t.len() - 2]).ok_or_else(|| format!("bad time \"{}\"", t[t.len() - 2]))?;
    let bytes = &t[3..t.len() - 2];
    // Hex is padded with zeros, decimal with spaces.
    let hex = t[1].len() == 8 || !bytes.is_empty() && bytes.iter().all(|b| b.len() == 2) && t[1].len() == 3 || t[1].bytes().any(|b| b.is_ascii_alphabetic());
    let radix = if hex { 16 } else { 10 };
    let (id, _) = parse_id(t[1], radix)?;
    let extended = flags.contains('X') || id > MAX_STD_ID;
    if flags.contains('R') {
        return frame(Some(ts), Some(chn), dir, CanFrame::remote(id, extended, len.min(8) as u8).map_err(|e| e.to_string())?);
    }
    if bytes.len() < len {
        return Err(format!("{len} data bytes expected, {} found", bytes.len()));
    }
    let data = bytes[..len].iter().map(|b| u8::from_str_radix(b, radix).map_err(|_| format!("bad data byte \"{b}\""))).collect::<Result<Vec<_>, _>>()?;
    frame(Some(ts), Some(chn), dir, data_frame(id, extended, &data)?)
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
        let v2 = "Time Stamp,ID,Extended,Dir,Bus,LEN,D1,D2,D3,D4,D5,D6,D7,D8\n1000000,7DF,false,Tx,0,3,02,01,0C,,,,,,\n1000500,123,false,Rx,0,2,AA,BB,00,00,00,00,00,00,FD+BRS\n1000600,124,false,Rx,0,12,1,2,3,4,5,6,7,8,9,A,B,C,FD\n1000700,3,false,Rx,0,2,2A,BB,00,00,00,00,00,00,FR\n";
        let p = read(v2, LogFormat::Gvret, 4);
        assert_eq!((p.records[3].frame.flexray, p.records[3].frame.data.clone()), (Some(FlexRay { cycle: 0x2A, null: false, crc_error: false }), vec![0xBB]));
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

    #[test]
    fn kvaser_hex_and_decimal() {
        let head = "Chn Identifier Flg   DLC  D0...1...2...3...4...5...6..D7       Time     Dir\n";
        let p = read(&format!("{head} 0    000000AD         8  FF  FF  00  00  00  00  00  10     154.266550 R\n 1    18DAF110   X     2  01  02                             154.300000 T\n"), LogFormat::Kvaser, 2);
        assert_eq!((p.records[0].ts_us, p.records[0].frame.id, p.records[0].frame.data[7]), (154_266_550, 0xAD, 0x10));
        assert!(p.records[1].frame.extended && p.records[1].dir == Direction::Tx && p.records[1].iface == "can1");
        let p = read(&format!("{head} 0         173         3 255  12   0                         1.500000 R\n"), LogFormat::Kvaser, 1);
        assert_eq!((p.records[0].frame.id, p.records[0].frame.data.clone()), (173, vec![255, 12, 0]));
    }

    #[test]
    fn vehicle_spy() {
        let head = "Vehicle Spy 3\nLog Session Name:,x\nLine,Abs Time(Sec),Rel Time (Sec),Status,Er,Tx,Description,Network,Node,Arb ID,Remote,Xtd,B1,B2,B3,B4,B5,B6,B7,B8,Value,Trigger,Signals\nLine,Abs Time,Rel Time,Status,Er,Tx,Description,Network,Node,Arb ID,Remote,Xtd,B1,B2,B3,B4,B5,B6,B7,B8,Value,Trigger,Signals\n";
        let p = read(&format!("{head}1,0.0015,0,0,F,F,HS CAN $123,HS CAN,,123,F,F,01,FF,,,,,,,,,\n2,0.0025,0.001,0,F,T,x,HS CAN,,18FEF100,F,T,01,02,03,04,05,06,07,08,,,\n"), LogFormat::VehicleSpy, 2);
        assert_eq!((p.records[0].ts_us, p.records[0].frame.id, p.records[0].frame.data.clone()), (1500, 0x123, vec![1, 255]));
        assert!(p.records[1].frame.extended && p.records[1].dir == Direction::Tx && p.records[1].frame.data.len() == 8);
    }

    #[test]
    fn ixxat_trace_canhacker_magic_tabs() {
        let p = read("ASCII Trace IXXAT canAnalyser3\nDate: 1:5:2025\nStart time: 10:0:0\nStop time: 10:0:9\nOverruns: 0\nBaudrate: 500 kbit/s\n\"Time\",\"Identifier (hex)\",\"Format\",\"Flags\",\"Data (hex)\"\n\"0:1:2.345\",\"0000021A\",\"Std\",\"\",\"FE 36 \"\n\"0:1:2.346\",\"00000012\",\"Ext\",\"\",\"\"\n", LogFormat::IxxatTrace, 2);
        assert_eq!((p.records[0].ts_us, p.records[0].frame.id, p.records[1].frame.extended), (62_345_000, 0x21A, true));
        for head in ["Time   ID     DLC Data                    Comment\n", "CANHacker trace\n", ""] {
            let p = read(&format!("{head}59,872 2D1    8 00 01 02 03 04 05 06 07 \n00,010 18FEF100 2 AA BB\n"), LogFormat::CanHacker, 2);
            assert_eq!((p.records[0].ts_us, p.records[1].ts_us, p.records[1].frame.extended), (59_872_000, 60_010_000, true));
        }
        let p = read("\"CANopen Magic trace\"\n\"a\"\n\"b\"\n\n\"No\",\"Time (ms)\",\"\",\"\",\"\",\"ID\",\"\",\"\",\"\",\"\",\"\",\"Data\"\n\"1\",\"12.5\",\"\",\"\",\"\",\"0x181\",\"\",\"\",\"\",\"\",\"\",\"01 0A\"\n", LogFormat::CanopenMagic, 1);
        assert_eq!((p.records[0].ts_us, p.records[0].frame.id, p.records[0].frame.data.clone()), (12_500, 0x181, vec![1, 10]));
        let p = read("; a comment\n1\t10:00:01:0005\t123\t2\t01 FF\n2\t10:00:01:0010\t124\t0\n", LogFormat::TabTrace, 2);
        assert_eq!((p.records[1].ts_us - p.records[0].ts_us, p.records[0].frame.data.clone()), (500, vec![1, 255]));
    }

    #[test]
    fn slcan_lines() {
        let p = read("S6\nO\nt21A2FE36EA5F\nT18FEF1001010002\nr7DF8\n", LogFormat::Lawicel, 3);
        assert_eq!((p.records[0].frame.id, p.records[0].ts_us, p.records[1].ts_us), (0x21A, 59_999_000, 60_002_000));
        assert!(p.records[1].frame.extended && p.records[2].frame.rtr);
        let p = read("21AFE36\n4020102030405060708\n", LogFormat::Lawicel, 2);
        assert_eq!((p.records[0].frame.data.clone(), p.records[1].frame.data.len()), (vec![0xFE, 0x36], 8));
    }
}
