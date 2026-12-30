//! Changing a DBC file: only the statements of the message that is edited are written anew; everything else in the file,
//! also what this crate does not read, stays as it is.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::dbc::{Dbc, Signal};
use crate::frame::{MAX_EXT_ID, MAX_STD_ID, frame_key};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignalEdit {
    /// The name it had, when it is not new.
    #[serde(default)]
    pub was: Option<String>,
    pub name: String,
    pub start_bit: u16,
    pub length: u16,
    pub motorola: bool,
    /// `unsigned`, `signed`, `float` or `double`.
    pub value_type: String,
    pub factor: f64,
    pub offset: f64,
    pub min: f64,
    pub max: f64,
    pub unit: String,
    /// `M`, `m3` or `m3M`.
    #[serde(default)]
    pub multiplex: Option<String>,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub values: Vec<(i64, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageEdit {
    pub id: u32,
    pub ext: bool,
    pub name: String,
    pub size: u16,
    #[serde(default)]
    pub transmitter: String,
    #[serde(default)]
    pub comment: String,
    pub signals: Vec<SignalEdit>,
}

/// An empty file to add messages to.
pub const NEW_FILE: &str = "VERSION \"\"\n\nNS_ :\n\nBS_:\n\nBU_:\n\n";

fn is_name(s: &str) -> bool {
    s.len() <= 128 && s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_multiplex(s: &str) -> bool {
    s == "M" || s.strip_prefix('m').map(|r| r.strip_suffix('M').unwrap_or(r)).is_some_and(|n| n.parse::<u32>().is_ok())
}

impl MessageEdit {
    pub fn check(&self) -> Result<(), String> {
        if !is_name(&self.name) {
            return Err(format!("\"{}\" is not a message name: use letters, digits and _, and start with a letter.", self.name));
        }
        if self.id > if self.ext { MAX_EXT_ID } else { MAX_STD_ID } {
            return Err(format!("{:X} is too large for {} identifier.", self.id, if self.ext { "a 29-bit" } else { "an 11-bit" }));
        }
        if self.size > 64 {
            return Err("A message has at most 64 bytes.".into());
        }
        let mut seen = HashSet::new();
        for s in &self.signals {
            if !is_name(&s.name) {
                return Err(format!("\"{}\" is not a signal name: use letters, digits and _, and start with a letter.", s.name));
            }
            if !seen.insert(&s.name) {
                return Err(format!("There are two signals called {}.", s.name));
            }
            let fits = match s.value_type.as_str() {
                "unsigned" | "signed" => (1..=64).contains(&s.length),
                "float" => s.length == 32,
                "double" => s.length == 64,
                other => return Err(format!("{}: unknown type {other}.", s.name)),
            };
            if !fits {
                return Err(format!("{}: an integer has 1 to 64 bits, a float 32, a double 64.", s.name));
            }
            let field = crate::analysis::FieldSpec { start_bit: s.start_bit, length: s.length, motorola: s.motorola, signed: false };
            if field.bits().any(|b| b >= self.size as u32 * 8) {
                return Err(format!("{} does not fit in {} bytes.", s.name, self.size));
            }
            if ![s.factor, s.offset, s.min, s.max].iter().all(|v| v.is_finite()) || s.factor == 0.0 {
                return Err(format!("{}: the scale must be a number other than 0, and offset, minimum and maximum numbers.", s.name));
            }
            if s.multiplex.as_deref().is_some_and(|m| !is_multiplex(m)) {
                return Err(format!("{}: multiplexing is M for the switch, or m and a number.", s.name));
            }
        }
        Ok(())
    }
}

/// One statement: where it is in the text, and its first words.
struct Statement<'a> {
    text: &'a str,
    words: Vec<&'a str>,
}

fn statement(text: &str) -> Statement<'_> {
    Statement { text, words: text.split(|c: char| c.is_whitespace() || c == ':' || c == ';').filter(|w| !w.is_empty()).take(6).collect() }
}

/// Cuts a file into its statements; put together again they give the same text.
fn statements(text: &str) -> Vec<Statement<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut at = 0;
    let mut quoted = false;
    for line in text.split_inclusive('\n') {
        let first = line.split_whitespace().next().unwrap_or("");
        // A message is its BO_ line and the SG_ lines after it; it has no semicolon at the end.
        if !quoted && matches!(first, "BO_" | "BU_:" | "BU_" | "CM_" | "BA_" | "BA_DEF_" | "BA_DEF_DEF_" | "VAL_" | "VAL_TABLE_" | "SIG_VALTYPE_" | "SG_MUL_VAL_" | "BO_TX_BU_" | "SIG_GROUP_" | "EV_" | "BA_REL_" | "BA_DEF_REL_" | "BA_DEF_DEF_REL_" | "BU_SG_REL_") {
            if at > start {
                out.push(statement(&text[start..at]));
            }
            start = at;
        }
        for c in line.chars() {
            quoted ^= c == '"';
        }
        at += line.len();
    }
    if start < text.len() {
        out.push(statement(&text[start..]));
    }
    out
}

fn key_of(word: Option<&&str>) -> Option<u32> {
    word?.parse().ok()
}

fn text_of(s: &str) -> String {
    s.replace('"', "'")
}

/// The statements of a message: the BO_ block, and what is written after all messages (comments, value names, float types).
fn write(m: &MessageEdit, old: &HashMap<&str, &Signal>, eol: &str) -> (String, String) {
    let key = frame_key(m.id, m.ext);
    let from = if is_name(&m.transmitter) { &m.transmitter } else { "Vector__XXX" };
    let mut bo = format!("BO_ {key} {}: {} {from}{eol}", m.name, m.size);
    let mut after = String::new();
    if !m.comment.is_empty() {
        after += &format!("CM_ BO_ {key} \"{}\";{eol}", text_of(&m.comment));
    }
    for s in &m.signals {
        let mux = s.multiplex.as_deref().map(|x| format!(" {x}")).unwrap_or_default();
        let receivers = s.was.as_deref().and_then(|w| old.get(w)).map(|o| o.receivers.join(",")).filter(|r| !r.is_empty()).unwrap_or_else(|| "Vector__XXX".into());
        let sign = if s.value_type == "unsigned" { '+' } else { '-' };
        bo += &format!(
            " SG_ {}{mux} : {}|{}@{}{sign} ({},{}) [{}|{}] \"{}\" {receivers}{eol}",
            s.name, s.start_bit, s.length, if s.motorola { 0 } else { 1 }, s.factor, s.offset, s.min, s.max, text_of(&s.unit)
        );
        if !s.comment.is_empty() {
            after += &format!("CM_ SG_ {key} {} \"{}\";{eol}", s.name, text_of(&s.comment));
        }
        if !s.values.is_empty() {
            let v: String = s.values.iter().map(|(n, t)| format!(" {n} \"{}\"", text_of(t))).collect();
            after += &format!("VAL_ {key} {}{v} ;{eol}", s.name);
        }
        match s.value_type.as_str() {
            "float" => after += &format!("SIG_VALTYPE_ {key} {} : 1;{eol}", s.name),
            "double" => after += &format!("SIG_VALTYPE_ {key} {} : 2;{eol}", s.name),
            _ => {}
        }
    }
    (bo, after)
}

/// Replaces the first occurrences of whole words, in order: identifier, then names.
fn swap(text: &str, words: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = text;
    for (from, to) in words {
        let at = rest.match_indices(from).map(|(i, _)| i).find(|i| {
            let edge = |c: Option<char>| c.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
            edge(rest[..*i].chars().next_back()) && edge(rest[i + from.len()..].chars().next())
        });
        let Some(at) = at else { continue };
        out += &rest[..at];
        out += to;
        rest = &rest[at + from.len()..];
    }
    out + rest
}

/// Writes a message into the file: in place of the one with the key `old`, or as a new one. With `new` left out the old
/// message is removed.
pub fn change(text: &str, old: Option<u32>, new: Option<&MessageEdit>) -> Result<String, String> {
    let dbc = Dbc::parse(text).map_err(|e| e.to_string())?;
    let before = match old {
        Some(k) => Some(dbc.messages.iter().find(|m| m.key() == k).ok_or("The message is not in the file any more.")?),
        None => None,
    };
    if let Some(m) = new {
        m.check()?;
        let others = || dbc.messages.iter().filter(|o| Some(o.key()) != old);
        if others().any(|o| o.key() == frame_key(m.id, m.ext)) {
            return Err(format!("The file already has a message with the identifier {:X}.", m.id));
        }
        if others().any(|o| o.name == m.name) {
            return Err(format!("The file already has a message called {}.", m.name));
        }
    }
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let signals: HashMap<&str, &Signal> = before.iter().flat_map(|m| &m.signals).map(|s| (s.name.as_str(), s)).collect();
    // Old name to new name of the signals that stay.
    let kept: HashMap<&str, &SignalEdit> = new.iter().flat_map(|m| &m.signals).filter_map(|s| Some((s.was.as_deref()?, s))).collect();
    let (bo, after) = new.map(|m| write(m, &signals, eol)).unwrap_or_default();
    let key = new.map(|m| frame_key(m.id, m.ext).to_string()).unwrap_or_default();

    let mut out: Vec<String> = Vec::new();
    // Where the next new message would go: after the last one, or after the list of nodes.
    let (mut last_bo, mut nodes) = (None, None);
    let mut placed = false;
    for s in statements(text) {
        let w = &s.words;
        let mine = |i: usize| old.is_some() && key_of(w.get(i)) == old;
        let old_key = w.get(match w.first() { Some(&"BA_") => 3, Some(&"CM_") => 2, _ => 1 }).copied().unwrap_or("");
        let t = match w.first().copied() {
            Some("BO_") if mine(1) => {
                placed = true;
                // Blank lines and comments after the last signal stay.
                let body: usize = s.text.split_inclusive('\n').take_while(|l| l.trim_start().starts_with("BO_") || l.trim_start().starts_with("SG_")).map(str::len).sum();
                format!("{bo}{}", &s.text[body..])
            }
            Some("VAL_" | "SIG_VALTYPE_") if mine(1) => String::new(),
            Some("CM_") if matches!(w.get(1), Some(&"BO_" | &"SG_")) && mine(2) => String::new(),
            Some("BO_TX_BU_" | "SIG_GROUP_") if mine(1) => if new.is_some() { swap(s.text, &[(old_key, &key)]) } else { String::new() },
            Some("SG_MUL_VAL_") if mine(1) => match kept.get(w.get(2).copied().unwrap_or("")) {
                // Still multiplexed the same way: the ranges stay.
                Some(k) if k.multiplex == signals.get(w[2]).and_then(|o| o.mux_label_plain()) => {
                    let switch = w.get(3).copied().unwrap_or("");
                    match kept.get(switch) {
                        Some(sw) => swap(s.text, &[(old_key, &key), (w[2], &k.name), (switch, &sw.name)]),
                        None => String::new(),
                    }
                }
                _ => String::new(),
            },
            Some("BA_") if w.get(2) == Some(&"BO_") && mine(3) => if new.is_some() { swap(s.text, &[(old_key, &key)]) } else { String::new() },
            Some("BA_") if w.get(2) == Some(&"SG_") && mine(3) => match kept.get(w.get(4).copied().unwrap_or("")) {
                Some(k) => swap(s.text, &[(old_key, &key), (w[4], &k.name)]),
                None => String::new(),
            },
            _ => s.text.to_string(),
        };
        out.push(t);
        match w.first() {
            Some(&"BO_") => last_bo = Some(out.len()),
            Some(&"BU_") => nodes = Some(out.len()),
            _ => {}
        }
    }
    if new.is_some() && !placed {
        let at = last_bo.or(nodes).unwrap_or(out.len());
        if let Some(p) = at.checked_sub(1).and_then(|i| out.get_mut(i))
            && !p.ends_with('\n')
        {
            p.push_str(eol);
        }
        // One empty line between messages.
        let gap = if at > 0 && !out[at - 1].ends_with(&format!("{eol}{eol}")) { eol } else { "" };
        out.insert(at, format!("{gap}{bo}{eol}"));
    }
    let mut text = out.concat();
    if !after.is_empty() {
        if !text.ends_with('\n') {
            text.push_str(eol);
        }
        text.push_str(&after);
    }
    // What was written has to read back as it was meant.
    let check = Dbc::parse(&text).map_err(|e| e.to_string())?;
    if let Some(m) = new {
        let ok = check.message(m.id, m.ext).is_some_and(|c| c.name == m.name && c.signals.len() == m.signals.len());
        if !ok || check.messages.len() != dbc.messages.len() + old.is_none() as usize {
            return Err("The file could not be changed safely; nothing was changed.".into());
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "VERSION \"1\"\n\nNS_ :\n\tCM_\n\tBA_\n\nBS_:\n\nBU_: ECU Dash\n\nBO_ 256 Engine: 8 ECU\n SG_ Mode M : 0|8@1+ (1,0) [0|3] \"\" Dash\n SG_ Rpm m0 : 8|16@1+ (0.25,0) [0|16000] \"rpm\" Dash,ECU\n SG_ Temp m1 : 8|8@1- (1,-40) [-40|215] \"degC\" Dash\n\nBO_ 2566844158 Truck: 8 ECU\n SG_ Speed : 7|16@0+ (0.1,0) [0|0] \"km/h\" Dash\n\nCM_ \"a file; with\nBO_ 1 in a comment\";\nCM_ BO_ 256 \"Engine data\";\nCM_ SG_ 256 Rpm \"Engine speed\";\nCM_ SG_ 2566844158 Speed \"stays\";\nBA_DEF_ BO_ \"GenMsgCycleTime\" INT 0 10000;\nBA_DEF_ SG_ \"Weird\" STRING ;\nBA_DEF_DEF_ \"GenMsgCycleTime\" 0;\nBA_ \"GenMsgCycleTime\" BO_ 256 20;\nBA_ \"Weird\" SG_ 256 Rpm \"256 Rpm\";\nBA_ \"Weird\" SG_ 256 Temp \"x\";\nVAL_ 256 Mode 0 \"Off\" 1 \"On\" ;\nSG_MUL_VAL_ 256 Rpm Mode 0-0, 2-3;\n";

    fn edit(m: &crate::dbc::Message) -> MessageEdit {
        MessageEdit {
            id: m.id,
            ext: m.extended,
            name: m.name.clone(),
            size: m.size,
            transmitter: m.transmitter.clone(),
            comment: m.comment.clone(),
            signals: m
                .signals
                .iter()
                .map(|s| SignalEdit {
                    was: Some(s.name.clone()),
                    name: s.name.clone(),
                    start_bit: s.start_bit,
                    length: s.length,
                    motorola: s.byte_order == crate::dbc::ByteOrder::Motorola,
                    value_type: format!("{:?}", s.value_type).to_lowercase(),
                    factor: s.factor,
                    offset: s.offset,
                    min: s.min,
                    max: s.max,
                    unit: s.unit.clone(),
                    multiplex: s.mux_label_plain(),
                    comment: s.comment.clone(),
                    values: s.values.clone(),
                })
                .collect(),
        }
    }

    #[test]
    fn statements_cover_the_file() {
        for t in [FILE, "", "BO_ 1 A: 8 X", &FILE.replace('\n', "\r\n"), crate::sim::SIM_DBC] {
            assert_eq!(statements(t).iter().map(|s| s.text).collect::<String>(), t);
        }
    }

    #[test]
    fn saving_unchanged_messages_changes_nothing_that_matters() {
        for text in [FILE, crate::sim::SIM_DBC, include_str!("../tests/fixtures/can-demo.dbc")] {
            let d = Dbc::parse(text).unwrap();
            let mut t = text.to_string();
            for m in &d.messages {
                t = change(&t, Some(m.key()), Some(&edit(m))).unwrap();
            }
            let e = Dbc::parse(&t).unwrap();
            assert!(e.warnings.is_empty() || !d.warnings.is_empty(), "{:?}", e.warnings);
            assert_eq!(e.messages.len(), d.messages.len());
            for (a, b) in d.messages.iter().zip(&e.messages) {
                assert_eq!((a.key(), &a.name, a.size, &a.transmitter, &a.comment, a.cycle_ms, a.fd, a.brs), (b.key(), &b.name, b.size, &b.transmitter, &b.comment, b.cycle_ms, b.fd, b.brs));
                assert!(a.signals == b.signals, "{}: {:?}\n{:?}", a.name, a.signals, b.signals);
            }
        }
    }

    #[test]
    fn rename_move_and_remove() {
        let d = Dbc::parse(FILE).unwrap();
        let mut m = edit(&d.messages[0]);
        (m.id, m.name) = (0x321, "Motor".into());
        m.signals.retain(|s| s.name != "Temp");
        m.signals[1].name = "EngineSpeed".into();
        m.signals[1].comment = "say \"hi\"".into();
        let t = change(FILE, Some(256), Some(&m)).unwrap();
        let e = Dbc::parse(&t).unwrap();
        let n = e.message(0x321, false).unwrap();
        assert_eq!((n.name.as_str(), n.cycle_ms, n.comment.as_str(), n.signals.len()), ("Motor", Some(20), "Engine data", 2));
        let s = n.signal("EngineSpeed").unwrap();
        assert_eq!((s.mux_values.as_slice(), s.receivers.len(), s.comment.as_str()), (&[(0, 0), (2, 3)][..], 2, "say 'hi'"));
        assert!(t.contains("BA_ \"Weird\" SG_ 801 EngineSpeed \"256 Rpm\";") && !t.contains("Temp"), "{t}");
        assert!(t.contains("with\nBO_ 1 in a comment\";") && t.contains("Speed \"stays\""));
        assert!(e.message(256, false).is_none());

        let t = change(&t, Some(0x321), None).unwrap();
        let e = Dbc::parse(&t).unwrap();
        assert_eq!((e.messages.len(), e.messages[0].name.as_str(), e.messages[0].signals[0].comment.as_str()), (1, "Truck", "stays"));
        assert!(!t.contains("801"), "{t}");
        assert!(change(&t, Some(0x321), None).is_err());
    }

    #[test]
    fn new_messages_and_mistakes() {
        let sig = SignalEdit { was: None, name: "Pressed".into(), start_bit: 13, length: 1, motorola: false, value_type: "unsigned".into(), factor: 1.0, offset: 0.0, min: 0.0, max: 1.0, unit: String::new(), multiplex: None, comment: String::new(), values: vec![(1, "On".into())] };
        let m = MessageEdit { id: 0x18FEF100, ext: true, name: "Brake".into(), size: 8, transmitter: String::new(), comment: String::new(), signals: vec![sig.clone()] };
        for base in [NEW_FILE, FILE, ""] {
            let t = change(base, None, Some(&m)).unwrap();
            let e = Dbc::parse(&t).unwrap();
            let v = e.decode(&crate::frame::CanFrame::new(0x18FEF100, &[0, 0x20]).unwrap()).unwrap().1;
            assert_eq!((v[0].name.as_str(), v[0].label.as_deref()), ("Pressed", Some("On")));
            assert!(change(&t, None, Some(&m)).unwrap_err().contains("already"));
        }
        let bad = |f: &dyn Fn(&mut MessageEdit)| {
            let mut x = m.clone();
            f(&mut x);
            change(NEW_FILE, None, Some(&x)).unwrap_err()
        };
        assert!(bad(&|m| m.name = "2 words".into()).contains("name"));
        assert!(bad(&|m| m.ext = false).contains("11-bit"));
        assert!(bad(&|m| m.size = 1).contains("does not fit"));
        assert!(bad(&|m| m.signals.push(sig.clone())).contains("two signals"));
        assert!(bad(&|m| m.signals[0].factor = 0.0).contains("scale"));
        assert!(bad(&|m| m.signals[0].value_type = "float".into()).contains("32"));
        assert!(bad(&|m| m.signals[0].multiplex = Some("mx".into())).contains("multiplexing"));
        assert!(bad(&|m| m.size = 65).contains("64"));
    }
}
