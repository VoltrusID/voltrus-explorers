//! Frames sent by rules: when another frame arrives, or every so often, with bytes computed on the way out. The texts
//! use the syntax of SavvyCAN's sender, so its lines work here:
//!
//! ```text
//! triggers       id0x200 5ms 10x, 1000ms
//! modifications  D0=D0+1, D1=ID:0x200:D3+ID:0x200:D4&0xF0
//! ```

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::frame::CanFrame;

/// One condition list: all of it has to hold.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trigger {
    /// Fires when a frame with this identifier arrives; without one it fires on its own every `ms`.
    pub id: Option<u32>,
    pub ms: Option<u64>,
    /// Fires at most this often.
    pub times: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Operand {
    Number(i64),
    /// A byte of the frame being sent.
    Own(usize),
    /// A byte of the last frame received with an identifier.
    Of(u32, usize),
}

/// `D<byte> = first (op operand)*`, computed left to right.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    byte: usize,
    first: Operand,
    rest: Vec<(char, Operand)>,
}

/// Decimal, or hex with `0x`.
fn number(s: &str) -> Option<i64> {
    match s.strip_prefix("0X") {
        Some(h) => i64::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
    .filter(|n| (0..=0x1FFF_FFFF).contains(n))
}

fn tidy(s: &str) -> String {
    s.trim().to_ascii_uppercase()
}

pub fn parse_triggers(text: &str) -> Result<Vec<Trigger>, String> {
    let mut out = Vec::new();
    for part in text.split(',').map(tidy).filter(|p| !p.is_empty()) {
        let mut t = Trigger::default();
        for c in part.split_whitespace() {
            let bad = || format!("\"{}\" is not a trigger. Use id0x200, 40ms and 10x.", c.to_ascii_lowercase());
            if let Some(id) = c.strip_prefix("ID") {
                t.id = Some(number(id.trim_start_matches(['=', ':'])).ok_or_else(bad)? as u32);
            } else if let Some(bus) = c.strip_prefix("BUS") {
                if bus != "0" {
                    return Err("There is one bus here: leave bus out, or use bus0.".into());
                }
            } else if let Some(ms) = c.strip_suffix("MS") {
                t.ms = Some(number(ms).ok_or_else(bad)? as u64);
            } else if let Some(n) = c.strip_suffix('X').filter(|n| *n != "0") {
                t.times = Some(number(n).ok_or_else(bad)? as u64);
            } else {
                return Err(bad());
            }
        }
        if t.id.is_none() && t.ms.is_none_or(|m| m == 0) {
            return Err("A trigger needs an identifier (id0x200) or a time of at least 1ms.".into());
        }
        out.push(t);
    }
    if out.is_empty() { Err("Enter when to send, for example id0x200 or 100ms.".into()) } else { Ok(out) }
}

fn byte_no(s: &str) -> Option<usize> {
    s.strip_prefix('D')?.parse().ok().filter(|n| *n < 64)
}

fn operand(s: &str) -> Result<Operand, String> {
    let bad = || format!("\"{}\" is not a value. Use D3, 0x10 or ID:0x200:D3.", s.to_ascii_lowercase());
    let (mut id, mut byte, mut num) = (None, None, None);
    let mut parts = s.split(':');
    while let Some(p) = parts.next() {
        match p {
            "ID" => id = Some(parts.next().and_then(number).ok_or_else(bad)? as u32),
            "BUS" if parts.next() == Some("0") => {}
            "BUS" => return Err("There is one bus here: leave BUS out, or use BUS:0.".into()),
            _ if byte_no(p).is_some() => byte = byte_no(p),
            _ => num = Some(number(p).ok_or_else(bad)?),
        }
    }
    match (id, byte, num) {
        (None, None, Some(n)) => Ok(Operand::Number(n)),
        (None, Some(b), None) => Ok(Operand::Own(b)),
        (Some(id), Some(b), None) => Ok(Operand::Of(id, b)),
        _ => Err(bad()),
    }
}

pub fn parse_changes(text: &str) -> Result<Vec<Change>, String> {
    let mut out = Vec::new();
    for part in text.split(',') {
        let part: String = tidy(part).split_whitespace().collect();
        if part.is_empty() {
            continue;
        }
        let (to, expr) = part.split_once('=').ok_or_else(|| format!("\"{}\" has no =. Example: D0=D0+1.", part.to_ascii_lowercase()))?;
        let byte = byte_no(to).ok_or_else(|| format!("\"{}\" is not a byte. Use D0 to D63.", to.to_ascii_lowercase()))?;
        const OPS: [char; 8] = ['+', '-', '*', '/', '&', '|', '^', '%'];
        let mut rest = Vec::new();
        let mut cur = expr;
        let mut op = None;
        let mut first = None;
        loop {
            let at = cur.find(OPS);
            let v = operand(&cur[..at.unwrap_or(cur.len())])?;
            match op {
                None => first = Some(v),
                Some(o) => rest.push((o, v)),
            }
            let Some(at) = at else { break };
            op = cur[at..].chars().next();
            cur = &cur[at + 1..];
        }
        out.push(Change { byte, first: first.ok_or("empty")?, rest });
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub key: String,
    pub frame: CanFrame,
    pub triggers: Vec<Trigger>,
    pub changes: Vec<Change>,
}

impl Rule {
    pub fn check(&self) -> Result<(), String> {
        self.frame.validate().map_err(|e| e.to_string())?;
        match self.changes.iter().find(|c| c.byte >= self.frame.data.len()) {
            Some(c) => Err(format!("D{} is changed, but the frame has {} bytes.", c.byte, self.frame.data.len())),
            None => Ok(()),
        }
    }
}

struct Armed {
    fired: u64,
    /// When it goes off next, ms.
    due: Option<f64>,
}

/// Runs rules against a clock the caller keeps (ms, from any start).
pub struct Engine {
    rules: Vec<Rule>,
    state: Vec<Vec<Armed>>,
    /// Frames sent per rule.
    pub sent: Vec<u64>,
    last: HashMap<u32, Vec<u8>>,
    /// Identifiers the modifications look at.
    used: HashSet<u32>,
}

/// A timer this far behind (the computer slept) starts again from now instead of catching up.
const MAX_BEHIND_MS: f64 = 100.0;

impl Engine {
    pub fn new(rules: Vec<Rule>, now: f64) -> Engine {
        let state = rules
            .iter()
            .map(|r| r.triggers.iter().map(|t| Armed { fired: 0, due: if t.id.is_none() { t.ms.map(|m| now + m as f64) } else { None } }).collect())
            .collect();
        let used = rules.iter().flat_map(|r| &r.changes).flat_map(|c| std::iter::once(&c.first).chain(c.rest.iter().map(|r| &r.1))).filter_map(|o| if let Operand::Of(id, _) = o { Some(*id) } else { None }).collect();
        Engine { sent: vec![0; rules.len()], rules, state, last: HashMap::new(), used }
    }

    /// A frame arrived: arms the rules that wait for it (they go off at the next [`Engine::poll`], or after their delay).
    pub fn received(&mut self, f: &CanFrame, now: f64) {
        if self.used.contains(&f.id) {
            self.last.insert(f.id, f.data.clone());
        }
        for (r, s) in self.rules.iter().zip(&mut self.state) {
            for (t, a) in r.triggers.iter().zip(s) {
                if t.id == Some(f.id) && a.due.is_none() && t.times.is_none_or(|n| a.fired < n) {
                    a.due = Some(now + t.ms.unwrap_or(0) as f64);
                }
            }
        }
    }

    /// When [`Engine::poll`] has something to do next.
    pub fn next_due(&self) -> Option<f64> {
        self.state.iter().flatten().filter_map(|a| a.due).reduce(f64::min)
    }

    /// Every trigger with a number of times has used them up.
    pub fn finished(&self) -> bool {
        self.rules.iter().zip(&self.state).all(|(r, s)| r.triggers.iter().zip(s).all(|(t, a)| t.times.is_some_and(|n| a.fired >= n)))
    }

    /// The frames to send now.
    pub fn poll(&mut self, now: f64) -> Vec<CanFrame> {
        let mut out = Vec::new();
        for (i, r) in self.rules.iter_mut().enumerate() {
            for (t, a) in r.triggers.iter().zip(&mut self.state[i]) {
                let Some(due) = a.due.filter(|d| *d <= now) else { continue };
                a.fired += 1;
                let more = t.times.is_none_or(|n| a.fired < n);
                a.due = match (t.id, t.ms) {
                    (None, Some(ms)) if more => Some(if now - due > MAX_BEHIND_MS { now } else { due } + ms as f64),
                    _ => None,
                };
                for c in &r.changes {
                    let get = |o: &Operand| match *o {
                        Operand::Number(n) => n,
                        Operand::Own(b) => r.frame.data.get(b).copied().unwrap_or(0) as i64,
                        Operand::Of(id, b) => self.last.get(&id).and_then(|d| d.get(b)).copied().unwrap_or(0) as i64,
                    };
                    let v = c.rest.iter().fold(get(&c.first), |a, (op, o)| {
                        let b = get(o);
                        match op {
                            '+' => a.wrapping_add(b),
                            '-' => a.wrapping_sub(b),
                            '*' => a.wrapping_mul(b),
                            '/' => a.checked_div(b).unwrap_or(0),
                            '%' => a.checked_rem(b).unwrap_or(0),
                            '&' => a & b,
                            '|' => a | b,
                            _ => a ^ b,
                        }
                    });
                    if let Some(d) = r.frame.data.get_mut(c.byte) {
                        *d = v as u8;
                    }
                }
                self.sent[i] += 1;
                out.push(r.frame.clone());
            }
        }
        out
    }

    /// Frames sent per rule key.
    pub fn counts(&self) -> BTreeMap<&str, u64> {
        self.rules.iter().zip(&self.sent).map(|(r, n)| (r.key.as_str(), *n)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(trigger: &str, change: &str, data: &[u8]) -> Rule {
        Rule { key: trigger.into(), frame: CanFrame::new(0x100, data).unwrap(), triggers: parse_triggers(trigger).unwrap(), changes: parse_changes(change).unwrap() }
    }

    #[test]
    fn savvycan_syntax() {
        assert_eq!(
            parse_triggers("id0x200 5ms 10x bus0,1000ms").unwrap(),
            vec![Trigger { id: Some(0x200), ms: Some(5), times: Some(10) }, Trigger { id: None, ms: Some(1000), times: None }]
        );
        for bad in ["", " , ", "id", "10x", "0ms", "bus1 10ms", "soon", "idxyz", "x"] {
            assert!(parse_triggers(bad).is_err(), "{bad}");
        }
        for bad in ["D0", "D64=1", "D0=", "D0=D1+", "D0=0xZZ", "D0=ID:0x200", "D0=BUS:1:D3", "E0=1", "D0=ID:0x200:5"] {
            assert!(parse_changes(bad).is_err(), "{bad}");
        }
        assert!(parse_changes("").unwrap().is_empty());
        assert!(rule("10ms", "D3=1", &[0, 0]).check().unwrap_err().contains("2 bytes"));
    }

    #[test]
    fn changes_go_left_to_right() {
        let mut e = Engine::new(vec![rule("id0x200", "D0=D0+1, D1=ID:0x200:D0+bus:0:id:0x200:D1&0xF0, D2=D3 * 10 + D0 & 0x3F, D3=D3/0", &[0xFF, 0, 0, 7])], 0.0);
        e.received(&CanFrame::new(0x200, &[0x18, 0x29]).unwrap(), 0.0);
        assert_eq!(e.poll(0.0)[0].data, vec![0, 0x40, (70 & 0x3F) as u8, 0]);
        e.received(&CanFrame::new(0x200, &[0x18]).unwrap(), 1.0);
        assert_eq!(e.poll(1.0)[0].data[..2], [1, 0x10], "a missing byte counts as 0, and D0 goes on from the last frame");
    }

    #[test]
    fn timing() {
        let mut e = Engine::new(vec![rule("40ms 3x", "", &[1]), rule("id0x200 5ms 2x", "", &[2])], 0.0);
        assert_eq!((e.poll(39.0).len(), e.next_due()), (0, Some(40.0)));
        assert_eq!(e.poll(40.0).len(), 1);
        let f = CanFrame::new(0x200, &[]).unwrap();
        e.received(&f, 41.0);
        e.received(&f, 42.0); // already waiting
        e.received(&CanFrame::new(0x201, &[]).unwrap(), 42.0);
        assert_eq!((e.poll(45.0).len(), e.poll(46.0).len()), (0, 1));
        assert_eq!((e.poll(80.0).len(), e.poll(5000.0).len()), (1, 1));
        assert!(!e.finished() && e.next_due().is_none());
        e.received(&f, 5001.0);
        assert_eq!(e.poll(5010.0).len(), 1);
        e.received(&f, 5011.0);
        assert!(e.finished() && e.poll(6000.0).is_empty());
        assert_eq!(e.sent, vec![3, 2]);
        // After a long stall: one frame, then the normal pace.
        let mut e = Engine::new(vec![rule("10ms", "", &[1])], 0.0);
        assert_eq!((e.poll(3000.0).len(), e.next_due()), (1, Some(3010.0)));
    }
}
