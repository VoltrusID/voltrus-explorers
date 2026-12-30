//! Writing software into a control unit over UDS (ISO 14229): a programming session, security access, erasing, the
//! download itself (services 34, 36, 37) and a restart. What to erase and check differs from maker to maker, so those
//! steps are requests the user gives; the key for security access comes from the user too.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};

use crate::error::CanError;
use crate::frame::parse_hex_bytes;
use crate::obd::{Client, Route};
use crate::protocols::nrc_name;

// ── Files ──

/// A piece of memory: where it goes and what is in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub address: u32,
    pub data: Vec<u8>,
}

/// Units take far less; this keeps a wrong file from filling the memory.
const MAX_FILE: usize = 64 * 1024 * 1024;

/// Reads a firmware file: Intel HEX or Motorola S-records, which carry their addresses, or anything else as plain bytes
/// for `address`.
pub fn read_file(bytes: &[u8], address: u32) -> Result<(&'static str, Vec<Segment>), String> {
    if bytes.is_empty() {
        return Err("The file is empty.".into());
    }
    if bytes.len() > MAX_FILE {
        return Err("The file is larger than 64 MB.".into());
    }
    let text = std::str::from_utf8(bytes).ok().map(str::trim_start);
    let (kind, parts) = match text {
        Some(t) if t.starts_with(':') => ("Intel HEX", intel_hex(t)?),
        Some(t) if t.starts_with('S') && t[1..].starts_with(|c: char| c.is_ascii_digit()) => ("Motorola S-record", s_record(t)?),
        _ => ("Binary", vec![Segment { address, data: bytes.to_vec() }]),
    };
    let segments = joined(parts)?;
    if segments.is_empty() {
        return Err(format!("The {kind} file has no data."));
    }
    Ok((kind, segments))
}

/// Puts pieces in order of address and joins the ones that touch.
fn joined(mut parts: Vec<Segment>) -> Result<Vec<Segment>, String> {
    parts.retain(|p| !p.data.is_empty());
    parts.sort_by_key(|p| p.address);
    let mut out: Vec<Segment> = Vec::new();
    for p in parts {
        let end = |s: &Segment| s.address as u64 + s.data.len() as u64;
        if end(&p) > 1 << 32 {
            return Err(format!("The data at {:08X} runs past the end of a 32-bit address.", p.address));
        }
        match out.last_mut() {
            Some(l) if end(l) > p.address as u64 => return Err(format!("The file has two values for address {:08X}.", p.address)),
            Some(l) if end(l) == p.address as u64 => l.data.extend(p.data),
            _ => out.push(p),
        }
    }
    Ok(out)
}

/// The bytes of a record, checked against its length and checksum. `base` is the sum a good record comes to.
fn record<'a>(line: &'a str, n: usize, digits: &'a str) -> Result<Vec<u8>, String> {
    parse_hex_bytes(digits).map_err(|_| format!("Line {n} is not a record: {}", line.chars().take(20).collect::<String>()))
}

fn intel_hex(text: &str) -> Result<Vec<Segment>, String> {
    let (mut out, mut base, mut ended) = (Vec::new(), 0u32, false);
    for (n, line) in text.lines().enumerate().map(|(n, l)| (n + 1, l.trim())).filter(|(_, l)| !l.is_empty()) {
        let b = record(line, n, line.strip_prefix(':').ok_or_else(|| format!("Line {n} does not start with a colon."))?)?;
        let [len, hi, lo, kind, rest @ ..] = &b[..] else { return Err(format!("Line {n} is too short.")) };
        if rest.len() != *len as usize + 1 || b.iter().fold(0u8, |a, x| a.wrapping_add(*x)) != 0 {
            return Err(format!("Line {n} is damaged: its length or checksum is wrong."));
        }
        let (offset, d) = ((*hi as u32) << 8 | *lo as u32, &rest[..rest.len() - 1]);
        match (*kind, d) {
            (0, _) => out.push(Segment { address: base.checked_add(offset).ok_or_else(|| format!("Line {n}: address too large."))?, data: d.to_vec() }),
            (1, _) => {
                ended = true;
                break;
            }
            (2, [a, b]) => base = ((*a as u32) << 8 | *b as u32) << 4,
            (4, [a, b]) => base = (*a as u32) << 24 | (*b as u32) << 16,
            (3 | 5, _) => {} // where to start running
            _ => return Err(format!("Line {n} has an unknown record type.")),
        }
    }
    if ended { Ok(out) } else { Err("The Intel HEX file has no end record: it is cut off.".into()) }
}

fn s_record(text: &str) -> Result<Vec<Segment>, String> {
    let (mut out, mut ended) = (Vec::new(), false);
    for (n, line) in text.lines().enumerate().map(|(n, l)| (n + 1, l.trim())).filter(|(_, l)| !l.is_empty()) {
        if !line.is_ascii() || line.len() < 4 || !line.starts_with('S') {
            return Err(format!("Line {n} is not an S-record."));
        }
        let b = record(line, n, &line[2..])?;
        if b.len() != b[0] as usize + 1 || b.iter().fold(0u8, |a, x| a.wrapping_add(*x)) != 0xFF {
            return Err(format!("Line {n} is damaged: its length or checksum is wrong."));
        }
        let wide = match line.as_bytes()[1] {
            b'1' => 2,
            b'2' => 3,
            b'3' => 4,
            b'7'..=b'9' => {
                ended = true;
                continue;
            }
            // Some tools end with the number of data records instead.
            b'5' | b'6' => {
                let count = b[1..b.len() - 1].iter().fold(0usize, |a, x| a << 8 | *x as usize);
                if count != out.len() {
                    return Err(format!("The S-record file says it has {count} data records, but {} are there.", out.len()));
                }
                ended = true;
                continue;
            }
            _ => continue, // a heading
        };
        let body = &b[1..b.len() - 1];
        if body.len() < wide {
            return Err(format!("Line {n} is too short."));
        }
        out.push(Segment { address: body[..wide].iter().fold(0, |a, x| a << 8 | *x as u32), data: body[wide..].to_vec() });
    }
    if ended { Ok(out) } else { Err("The S-record file has no end record: it is cut off.".into()) }
}

/// CRC-32 as zip files have it.
pub fn crc32(data: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(data);
    c.sum()
}

// ── The upload ──

/// How a unit wants to be programmed.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub route: Route,
    /// Requests before anything else, such as `10 03`.
    #[serde(default)]
    pub first: Vec<String>,
    /// Session to change to (2 is programming); 0 stays in the current one.
    pub session: u8,
    /// Level of security access (odd); 0 for none.
    pub security: u8,
    /// Requests before the download, such as erasing. `ADDR` and `SIZE` stand for the address and length of each part of
    /// the file, `CRC` for its CRC-32; a request with one of them is sent once for each part.
    #[serde(default)]
    pub before: Vec<String>,
    /// Compression and encryption of the data (service 34); 0 for none.
    #[serde(default)]
    pub data_format: u8,
    /// Bytes of an address and of a length, 1 to 4.
    pub address_bytes: u8,
    pub size_bytes: u8,
    /// Number of the first block: 1 by the standard.
    pub first_block: u8,
    /// Data bytes in a block at most; 0 takes what the unit allows.
    #[serde(default)]
    pub block_size: usize,
    /// Requests after the download, such as a check.
    #[serde(default)]
    pub after: Vec<String>,
    /// Restart the unit at the end (11 01).
    pub reset: bool,
}

/// What happens during an upload.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Event {
    Step(String),
    Progress { done: usize, total: usize },
    /// The unit's seed; the key is awaited.
    Seed(Vec<u8>),
}

fn placeholders(line: &str) -> bool {
    line.split_whitespace().any(|t| matches!(t.to_ascii_uppercase().as_str(), "ADDR" | "SIZE" | "CRC"))
}

/// The low `n` bytes of `v`, high byte first.
fn wide(v: u32, n: u8) -> Vec<u8> {
    v.to_be_bytes()[4 - n as usize..].to_vec()
}

impl Plan {
    /// The bytes of a request the user wrote, for one part of the file.
    fn request(&self, line: &str, part: &Segment) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        for t in line.split_whitespace() {
            match t.to_ascii_uppercase().as_str() {
                "ADDR" => out.extend(wide(part.address, self.address_bytes)),
                "SIZE" => out.extend(wide(part.data.len() as u32, self.size_bytes)),
                "CRC" => out.extend(crc32(&part.data).to_be_bytes()),
                t => out.extend(parse_hex_bytes(t).map_err(|_| format!("\"{line}\" is not a request in hex."))?),
            }
        }
        if out.is_empty() || out.len() > 4095 { Err(format!("\"{line}\" is not a request.")) } else { Ok(out) }
    }

    /// The requests of a list, in order, with the ones that name a part repeated for each.
    fn requests(&self, lines: &[String], parts: &[Segment]) -> Result<Vec<Vec<u8>>, String> {
        let mut out = Vec::new();
        for l in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
            for p in if placeholders(l) { parts } else { &parts[..1] } {
                out.push(self.request(l, p)?);
            }
        }
        Ok(out)
    }

    pub fn check(&self, parts: &[Segment]) -> Result<(), String> {
        if !(1..=4).contains(&self.address_bytes) || !(1..=4).contains(&self.size_bytes) {
            return Err("An address and a length have 1 to 4 bytes.".into());
        }
        if self.session > 0x7F {
            return Err("The session is a number up to 7F.".into());
        }
        if self.security != 0 && (self.security.is_multiple_of(2) || self.security > 0x7D) {
            return Err("The level of security access to ask a seed for is an odd number up to 7D.".into());
        }
        if parts.is_empty() {
            return Err("There is nothing to write.".into());
        }
        for p in parts {
            let fits = |v: u64, n: u8| v < 1 << (n * 8);
            if !fits(p.address as u64 + p.data.len() as u64 - 1, self.address_bytes) || !fits(p.data.len() as u64, self.size_bytes) {
                return Err(format!("The part at {:08X} ({} bytes) does not fit in {} address and {} length bytes.", p.address, p.data.len(), self.address_bytes, self.size_bytes));
            }
        }
        for list in [&self.first, &self.before, &self.after] {
            self.requests(list, parts)?;
        }
        Ok(())
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

fn failed(what: &str, why: &str) -> CanError {
    CanError::Unsupported(format!("{what}: {why}"))
}

/// A unit that is erasing or writing may take this long to say so much as "wait".
const PATIENCE: Duration = Duration::from_millis(3000);
/// How often the unit is told that the tester is still there while the user works out the key.
const KEEP_ALIVE: Duration = Duration::from_millis(2000);
const KEY_WAIT: Duration = Duration::from_secs(300);

/// Requests whose second byte can say "do not answer" (bit 7).
fn wants_no_answer(r: &[u8]) -> bool {
    matches!(r, [0x10 | 0x11 | 0x28 | 0x31 | 0x3E | 0x85, sub, ..] if sub & 0x80 != 0)
}

/// Asks, and waits while the unit is busy; anything but a good answer ends the upload.
async fn ask(c: &mut Client, r: Route, request: &[u8], what: &str) -> Result<Vec<u8>, CanError> {
    for tries in 0.. {
        match c.request(r, request).await? {
            Some(Ok(a)) => return Ok(a),
            None if wants_no_answer(request) => return Ok(Vec::new()),
            None => return Err(failed(what, "the unit did not answer")),
            Some(Err(0x21)) if tries < 20 => sleep(Duration::from_millis(100)).await,
            Some(Err(code)) => return Err(failed(what, &format!("the unit refused, {} ({code:02X})", nrc_name(code)))),
        }
    }
    unreachable!()
}

/// Writes `parts` into the unit. `tell` hears what happens and stops the upload by returning false; `key` brings the
/// answer to the seed.
pub async fn upload(c: &mut Client, plan: &Plan, parts: &[Segment], key: oneshot::Receiver<Vec<u8>>, mut tell: impl FnMut(Event) -> bool) -> Result<(), CanError> {
    plan.check(parts).map_err(CanError::Unsupported)?;
    let normal = std::mem::replace(&mut c.patience, PATIENCE);
    let mut started = false;
    let r = steps(c, plan, parts, key, &mut tell, &mut started).await;
    c.patience = normal;
    r.map_err(|e| if started { CanError::Unsupported(format!("{e}. The unit's software is now incomplete. Leave its power on and run the upload again.")) } else { e })
}

async fn steps(c: &mut Client, plan: &Plan, parts: &[Segment], mut key: oneshot::Receiver<Vec<u8>>, tell: &mut impl FnMut(Event) -> bool, started: &mut bool) -> Result<(), CanError> {
    let r = plan.route;
    let stopped = || CanError::Unsupported("The upload was stopped".into());
    let list = |l: &[String]| plan.requests(l, parts).map_err(CanError::Unsupported);
    let (first, before, after) = (list(&plan.first)?, list(&plan.before)?, list(&plan.after)?);
    macro_rules! step {
        ($request:expr, $what:expr) => {{
            let (request, what): (&[u8], String) = ($request, $what);
            if !tell(Event::Step(what.clone())) {
                return Err(stopped());
            }
            ask(c, r, request, &what).await?
        }};
    }
    for q in &first {
        step!(q, format!("Request {}", hex(q)));
    }
    if plan.session > 0 {
        step!(&[0x10, plan.session], format!("Session {:02X}", plan.session));
    }
    if plan.security > 0 {
        let a = step!(&[0x27, plan.security], format!("Asking for the seed of level {:02X}", plan.security));
        let seed = a.get(2..).unwrap_or(&[]).to_vec();
        if seed.iter().all(|b| *b == 0) {
            // All zeros: already unlocked.
            tell(Event::Step("The unit is unlocked already".into()));
        } else {
            if !tell(Event::Seed(seed)) {
                return Err(stopped());
            }
            let end = Instant::now() + KEY_WAIT;
            let k = loop {
                tokio::select! {
                    k = &mut key => break k.map_err(|_| stopped())?,
                    _ = sleep(KEEP_ALIVE) => {
                        if Instant::now() > end {
                            return Err(failed("Security access", "no key was entered"));
                        }
                        c.tell(r, &[0x3E, 0x80]).await?;
                    }
                }
            };
            step!(&[&[0x27, plan.security + 1][..], &k].concat(), "Sending the key".to_string());
        }
    }
    // From here on the unit may have lost what it had.
    *started = !before.is_empty();
    for q in &before {
        step!(q, format!("Request {}", hex(q)));
    }
    let total: usize = parts.iter().map(|p| p.data.len()).sum();
    let mut done = 0;
    for p in parts {
        let request = [&[0x34, plan.data_format, plan.size_bytes << 4 | plan.address_bytes][..], &wide(p.address, plan.address_bytes), &wide(p.data.len() as u32, plan.size_bytes)].concat();
        let a = step!(&request, format!("Download of {} bytes to {:08X}", p.data.len(), p.address));
        *started = true;
        // The longest block the unit takes, with its service and number.
        let n = (a.get(1).copied().unwrap_or(0) >> 4) as usize;
        let allowed = a.get(2..2 + n).unwrap_or(&[]).iter().fold(0usize, |v, b| v.saturating_mul(256) | *b as usize);
        if allowed < 3 {
            return Err(failed("Download", "the unit did not say how long a block may be"));
        }
        let mut size = allowed.min(4095) - 2;
        if plan.block_size > 0 {
            size = size.min(plan.block_size);
        }
        let mut number = plan.first_block;
        for block in p.data.chunks(size) {
            let request = [&[0x36, number][..], block].concat();
            let what = format!("Block at {done}");
            // A block whose answer got lost may be sent again; the unit knows it by its number.
            let mut tries = 0;
            loop {
                match c.request(r, &request).await? {
                    Some(Ok(_)) => break,
                    None if tries < 2 => tries += 1,
                    Some(Err(0x21)) if tries < 20 => {
                        tries += 1;
                        sleep(Duration::from_millis(100)).await;
                    }
                    None => return Err(failed(&what, "the unit did not answer")),
                    Some(Err(code)) => return Err(failed(&what, &format!("the unit refused, {} ({code:02X})", nrc_name(code)))),
                }
            }
            number = number.wrapping_add(1);
            done += block.len();
            if !tell(Event::Progress { done, total }) {
                return Err(stopped());
            }
        }
        step!(&[0x37], "End of the download".to_string());
    }
    for q in &after {
        step!(q, format!("Request {}", hex(q)));
    }
    if plan.reset {
        tell(Event::Step("Restarting the unit".into()));
        // Some units restart before they answer.
        if let Some(Err(code)) = c.request(r, &[0x11, 1]).await? {
            return Err(failed("Restart", &format!("the unit refused, {} ({code:02X}). The software is written; switch the unit off and on", nrc_name(code))));
        }
    }
    *started = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::VirtualBus;
    use crate::obd::tests::client;
    use crate::sim::Simulator;

    #[test]
    fn files() {
        // The end of the first record touches the second; the third is somewhere else.
        let hex = ":020000040800F2\n:0400000001020304F2\n:020004000506EF\n:02010000AABB98\n:04000005080000EF00\n:00000001FF\n";
        let (kind, s) = read_file(hex.as_bytes(), 0).unwrap();
        assert_eq!((kind, s), ("Intel HEX", vec![Segment { address: 0x0800_0000, data: vec![1, 2, 3, 4, 5, 6] }, Segment { address: 0x0800_0100, data: vec![0xAA, 0xBB] }]));
        assert!(read_file(hex.replace("F2\n:0200", "F3\n:0200").as_bytes(), 0).unwrap_err().contains("Line 2"));
        assert!(read_file(hex.replace(":00000001FF\n", "").as_bytes(), 0).unwrap_err().contains("cut off"));

        let srec = "S00600004844521B\nS1051000AABB85\nS30780000000CCDDCF\nS9030000FC\n";
        let (kind, s) = read_file(srec.as_bytes(), 0).unwrap();
        assert_eq!((kind, s), ("Motorola S-record", vec![Segment { address: 0x1000, data: vec![0xAA, 0xBB] }, Segment { address: 0x8000_0000, data: vec![0xCC, 0xDD] }]));
        assert!(read_file(srec.replace("BB85", "BC85").as_bytes(), 0).is_err());
        assert!(read_file(srec.replace("S9030000FC\n", "").as_bytes(), 0).unwrap_err().contains("cut off"));
        assert!(read_file(srec.replace("S9030000FC", "S5030002FA").as_bytes(), 0).is_ok());
        assert!(read_file(srec.replace("S9030000FC", "S5030003F9").as_bytes(), 0).unwrap_err().contains("says it has 3"));

        let (kind, s) = read_file(&[0xFF, 0, 1], 0x4000).unwrap();
        assert_eq!((kind, s), ("Binary", vec![Segment { address: 0x4000, data: vec![0xFF, 0, 1] }]));
        assert!(joined(vec![Segment { address: 0, data: vec![0; 4] }, Segment { address: 2, data: vec![1] }]).is_err());
        assert!(read_file(&[1, 2], u32::MAX).is_err());
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    fn plan() -> Plan {
        Plan {
            route: Route { tx: 0x7E4, rx: 0x7EC, ext: false },
            first: vec!["10 03".into()],
            session: 2,
            security: 1,
            before: vec!["31 01 FF 00 44 ADDR SIZE".into()],
            data_format: 0,
            address_bytes: 4,
            size_bytes: 4,
            first_block: 1,
            block_size: 0,
            after: vec!["31 01 02 02 CRC".into()],
            reset: true,
        }
    }

    #[test]
    fn plans() {
        let parts = [Segment { address: 0x1_0000, data: vec![1; 300] }, Segment { address: 0x2_0000, data: vec![2; 5] }];
        let p = plan();
        assert!(p.check(&parts).is_ok());
        let q = p.requests(&p.before, &parts).unwrap();
        assert_eq!((q.len(), &q[1][..]), (2, &[0x31, 1, 0xFF, 0, 0x44, 0, 2, 0, 0, 0, 0, 0, 5][..]));
        assert_eq!(p.requests(&["3E 00".into(), " ".into()], &parts).unwrap(), vec![vec![0x3E, 0]]);
        assert!(Plan { address_bytes: 2, ..p.clone() }.check(&parts).unwrap_err().contains("does not fit"));
        assert!(Plan { size_bytes: 1, ..p.clone() }.check(&parts).is_err());
        assert!(Plan { security: 2, ..p.clone() }.check(&parts).is_err());
        assert!(Plan { after: vec!["31 XY".into()], ..p }.check(&parts).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn into_the_simulated_unit() {
        let bus = VirtualBus::new();
        let sim = Simulator::start(&bus);
        let (mut c, _h) = client(&bus);
        let r = plan().route;
        let data: Vec<u8> = (0..5000u32).map(|i| (i * 7) as u8).collect();
        let parts = [Segment { address: 0x1_0000, data: data.clone() }, Segment { address: 0x2_0000, data: vec![5; 9] }];

        // The right key is the seed plus one.
        let (tx, rx) = oneshot::channel();
        let (mut tx, mut steps, mut last) = (Some(tx), Vec::new(), 0);
        upload(&mut c, &plan(), &parts, rx, |e| {
            match e {
                Event::Seed(s) => {
                    let k = u32::from_be_bytes(s.try_into().unwrap()).wrapping_add(1);
                    let _ = tx.take().unwrap().send(k.to_be_bytes().to_vec());
                }
                Event::Step(s) => steps.push(s),
                Event::Progress { done, total } => {
                    assert!(done > last && total == 5009);
                    last = done;
                }
            }
            true
        })
        .await
        .unwrap();
        assert_eq!(last, 5009);
        assert_eq!((steps[1].as_str(), steps.last().unwrap().as_str()), ("Session 02", "Restarting the unit"));
        // It runs the new software, and what it got is what was sent.
        let v = c.request(r, &[0x22, 0xF1, 0x89]).await.unwrap().unwrap().unwrap();
        assert_eq!(String::from_utf8_lossy(&v[3..]), format!("CRC {:08X}", crc32(&[&data[..], &[5; 9]].concat())));

        // A wrong key: nothing was touched, and the message does not say so.
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(vec![0; 4]);
        let e = upload(&mut c, &plan(), &parts, rx, |_| true).await.unwrap_err().to_string();
        assert!(e.contains("Sending the key") && e.contains("(35)") && !e.contains("incomplete"), "{e}");

        // Without security access the unit refuses to erase. Stopped half-way, the user hears what that means.
        let (_tx, rx) = oneshot::channel();
        let e = upload(&mut c, &Plan { security: 0, ..plan() }, &parts, rx, |_| true).await.unwrap_err().to_string();
        assert!(e.contains("(33)"), "{e}");
        let (tx, rx) = oneshot::channel();
        let mut tx = Some(tx);
        let e = upload(&mut c, &plan(), &parts, rx, |e| match e {
            Event::Seed(s) => tx.take().unwrap().send((u32::from_be_bytes(s.try_into().unwrap()).wrapping_add(1)).to_be_bytes().to_vec()).is_ok(),
            Event::Progress { done, .. } => done < 2000,
            _ => true,
        })
        .await
        .unwrap_err()
        .to_string();
        assert!(e.contains("stopped") && e.contains("incomplete"), "{e}");
        sim.stop().await;
    }
}
