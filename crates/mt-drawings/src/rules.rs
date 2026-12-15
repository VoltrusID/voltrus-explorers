//! The rules every reader shares: the I/O type from an address, a data type or a tag, address
//! comparison, IEC 81346 device tags, spare channels, ranges.

use std::sync::LazyLock;

use regex::Regex;

use crate::{PointType, TypeSource};

fn re(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| re($pattern));
    };
}

regex!(S7_ADDRESS, r"^P?([IEQA])([XBWD])?(\d+)(\.\d+)?$");
regex!(
    ROCKWELL,
    r":([IO])\.(DATA\.\d+|CH\d+DATA|DATA\[\d+\]\.\d+|CH\d+\.DATA|PT\d+\.DATA)"
);
regex!(CHANNEL, r"CH\d+");
regex!(SLC, r"^([IO]):\d+(\.\d+)?(/\d+)?$");
regex!(MITSUBISHI_X, r"^X[0-7]{1,4}$");
regex!(MITSUBISHI_Y, r"^Y[0-7]{1,4}$");
regex!(MODBUS, r"^([0134])\d{4,5}$");
regex!(MODBUS_REF, r"^([0134])(\d{4,5})$");
regex!(DIGITAL_TYPE, r"^(bool|bit|boolean|binary|digital|x)$");
regex!(
    ANALOG_TYPE,
    r"(int|word|real|float|dword|lreal|double|analog|byte|dint|uint|sint|udint)"
);
regex!(ADDRESS_KEY, r"^(P?)([IEQA])(X?)(B|W|D)?(\d+(?:\.\d+)?)$");
regex!(LOCATION, r"\+([^=+\-\s]+(?:\.[^=+\-\s]+)*)");
regex!(DEVICE_END, r"-([^=+\s][^=+\s]*)$");
regex!(DEVICE_ANY, r"-([^=+\s]+)");
regex!(PAGE_LOCATION, r"\+([^=+\-\s/&]+)");
regex!(
    SPARE,
    r"(?i)^(spare|reserve|reserved|frei|res\.?|unused|not used|n/?c|—|-)(\b|_|\s|\d|$)"
);
regex!(DEVICE_PREFIX, r"^([=+\-]\S+)\s+(.*)$");
regex!(DEVICE_START, r"^[=+\-]\S+\s");
regex!(INPUT_DIRECTION, r"^(in|input|i|e|eingang|di|ai)");
regex!(OUTPUT_DIRECTION, r"^(out|output|o|q|a|ausgang|do|ao)");
regex!(
    RANGE,
    r"(?i)^(-?\d+(?:[.,]\d+)?)\s*(?:\.\.|to|~|–|—|-|/)\s*(-?\d+(?:[.,]\d+)?)\s*(.*)$"
);
regex!(TAG_PREFIX, r"^([A-Z]+)");
regex!(
    GUESS_AI,
    r"^(FT|LT|PT|TT|AT|IT|ST|WT|DT|FIT|LIT|PIT|TIT|TE)$"
);
regex!(
    GUESS_AO,
    r"^(FCV|LCV|PCV|TCV|FV|LV|PV|TV|SC|VFD|FY|LY|PY|TY)$"
);
regex!(GUESS_DO, r"^(XV|SV|M|K|Y|XY|HY|MV)$");

fn no_blanks(raw: &str) -> String {
    raw.trim()
        .to_uppercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// DI, DO, AI or AO from a PLC address: Siemens and IEC (`I0.0`, `%IX0.0`, German `E0.0`,
/// `IW64`, `PIW256`, `%QW2`), Rockwell (`Local:1:I.Data.0`, `:I.Ch0Data`), SLC and PLC-5
/// (`I:1/0`, `O:2.0`), Mitsubishi `X`/`Y`, and Modbus 5- or 6-digit references (0xxxx coil,
/// 1xxxx discrete input, 3xxxx input register, 4xxxx holding register).
pub fn type_from_address(raw: &str) -> Option<PointType> {
    let a = no_blanks(raw);
    if a.is_empty() {
        return None;
    }
    let s7 = a.strip_prefix('%').unwrap_or(&a);
    if let Some(m) = S7_ADDRESS.captures(s7) {
        let input = matches!(&m[1], "I" | "E");
        let size = m.get(2).map_or("", |s| s.as_str());
        let pick = |i: PointType, o: PointType| Some(if input { i } else { o });
        if m.get(4).is_some() {
            return if size.is_empty() || size == "X" {
                pick(PointType::Di, PointType::Do)
            } else {
                None
            };
        }
        return match size {
            "W" | "D" => pick(PointType::Ai, PointType::Ao),
            "B" => pick(PointType::Di, PointType::Do),
            _ => None,
        };
    }
    if let Some(m) = ROCKWELL.captures(&a) {
        let analog = CHANNEL.is_match(&m[2]);
        return Some(match (&m[1], analog) {
            ("I", true) => PointType::Ai,
            ("I", false) => PointType::Di,
            (_, true) => PointType::Ao,
            (_, false) => PointType::Do,
        });
    }
    if let Some(m) = SLC.captures(&a) {
        let input = &m[1] == "I";
        if m.get(3).is_some() {
            return Some(if input { PointType::Di } else { PointType::Do });
        }
        if m.get(2).is_some() {
            return Some(if input { PointType::Ai } else { PointType::Ao });
        }
        return None;
    }
    if MITSUBISHI_X.is_match(&a) {
        return Some(PointType::Di);
    }
    if MITSUBISHI_Y.is_match(&a) {
        return Some(PointType::Do);
    }
    if let Some(m) = MODBUS.captures(&a) {
        return Some(match &m[1] {
            "0" => PointType::Do,
            "1" => PointType::Di,
            "3" => PointType::Ai,
            _ => PointType::Ao,
        });
    }
    None
}

/// Digital (BOOL) or analog (INT, WORD, REAL ...) from a PLC data type; `None` when unknown.
pub fn digital_from_data_type(raw: &str) -> Option<bool> {
    let t = raw.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }
    if DIGITAL_TYPE.is_match(&t) {
        return Some(true);
    }
    if ANALOG_TYPE.is_match(&t) {
        return Some(false);
    }
    None
}

/// The address in the form two lists are compared on: upper case, no `%`, no blanks, `IX` → `I`,
/// German `E`/`A` → `I`/`Q`. (Voltrus Commissioning's rule.)
pub fn address_key(raw: &str) -> String {
    let a = no_blanks(raw);
    let bare = a.strip_prefix('%').unwrap_or(&a);
    if let Some(m) = ADDRESS_KEY.captures(bare) {
        let io = match &m[2] {
            "E" => "I",
            "A" => "Q",
            other => other,
        };
        return format!(
            "{}{io}{}{}",
            &m[1],
            m.get(4).map_or("", |s| s.as_str()),
            &m[5]
        );
    }
    a
}

/// [`address_key`] made looser for matching a drawing against a PLC's own tags: any leading `%`
/// goes, the periphery prefix too (`PIW64` and `IW64` are the same input word), Modbus
/// references compare by area and number (`40101` = `400101`), Rockwell tags by their text.
pub fn match_key(raw: &str) -> String {
    let key = address_key(raw);
    let key = key.strip_prefix('%').unwrap_or(&key).to_owned();
    if let Some(m) = MODBUS_REF.captures(&key) {
        let number: u32 = m[2].parse().unwrap_or(0);
        return format!("MB{}:{number}", &m[1]);
    }
    if let Some(rest) = key.strip_prefix('P')
        && ADDRESS_KEY.is_match(rest)
    {
        return rest.to_owned();
    }
    key
}

/// IEC 81346 device tag: `=PLANT+CAB1-S1` → location `CAB1`, device `S1`. The panel of a point
/// is only ever a location (`+`), never the plant or installation (`=`) or a rack.
pub fn split_device_tag(raw: &str) -> (String, String) {
    let s = raw.trim();
    let location = LOCATION
        .find_iter(s)
        .last()
        .map(|m| m.as_str()[1..].to_owned())
        .unwrap_or_default();
    let device = DEVICE_END
        .captures(s)
        .or_else(|| DEVICE_ANY.captures(s))
        .map(|m| m[1].to_owned());
    let plain = if !s.contains(['=', '+']) && !s.starts_with('-') {
        s.to_owned()
    } else {
        String::new()
    };
    (location, device.unwrap_or(plain))
}

/// Location (`+` segment) of an EPLAN page name like `=LAB+CAB1/3` or `+CAB1&EFS/12`.
pub fn page_location(raw: &str) -> String {
    PAGE_LOCATION
        .find_iter(raw)
        .last()
        .map(|m| m.as_str()[1..].to_owned())
        .unwrap_or_default()
}

/// A spare or reserve channel (`spare`, `Reserve`, `frei`, `n/c` ...).
pub fn is_spare(texts: &[&str]) -> bool {
    texts.iter().any(|t| SPARE.is_match(t.trim())) && !texts.iter().all(|t| t.trim().is_empty())
}

/// A comment like `-A1 START push button` → (`-A1`, `START push button`).
pub(crate) fn strip_device_prefix(comment: &str) -> (String, String) {
    let c = comment.trim();
    match DEVICE_PREFIX.captures(c) {
        Some(m) => (m[1].to_owned(), m[2].trim().to_owned()),
        None => (String::new(), c.to_owned()),
    }
}

pub(crate) fn starts_with_device(text: &str) -> bool {
    DEVICE_START.is_match(text)
}

fn norm(s: &str) -> String {
    let lowered = s.to_lowercase();
    let mut out = String::new();
    for c in lowered.chars() {
        out.push(if matches!(c, '_' | '-' | '.') { ' ' } else { c });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// DI, DO, AI, AO or COMM from the many ways I/O lists spell it.
pub fn parse_type(raw: &str) -> Option<PointType> {
    let s: String = norm(raw).chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() {
        return None;
    }
    match s.to_uppercase().as_str() {
        "DI" => return Some(PointType::Di),
        "DO" => return Some(PointType::Do),
        "AI" => return Some(PointType::Ai),
        "AO" => return Some(PointType::Ao),
        "COMM" => return Some(PointType::Comm),
        _ => {}
    }
    static TABLE: LazyLock<Vec<(Regex, PointType)>> = LazyLock::new(|| {
        vec![
            (
                re(r"^(di|bi|dig(ital)?in(put)?|discretein(put)?|binaryin(put)?|x)$"),
                PointType::Di,
            ),
            (
                re(r"^(do|bo|dig(ital)?out(put)?|discreteout(put)?|binaryout(put)?|y|coil)$"),
                PointType::Do,
            ),
            (
                re(r"^(ai|analog(ue)?in(put)?|aiw|pt100|rtd|tc|420mainput|420ma)$"),
                PointType::Ai,
            ),
            (re(r"^(ao|analog(ue)?out(put)?|aqw)$"), PointType::Ao),
            (
                re(
                    r"^(comm|com|comms|communication|network|bus|modbus|profibus|profinet|ethernetip|enip|opcua|serial|soft|softtag|virtual)$",
                ),
                PointType::Comm,
            ),
        ]
    });
    for (pattern, t) in TABLE.iter() {
        if pattern.is_match(&s) {
            return Some(*t);
        }
    }
    for (prefix, t) in [
        ("di", PointType::Di),
        ("do", PointType::Do),
        ("ai", PointType::Ai),
        ("ao", PointType::Ao),
    ] {
        if s.starts_with(prefix) {
            return Some(t);
        }
    }
    None
}

/// A number as a spreadsheet or JavaScript would read it (`,` as the decimal point too).
pub(crate) fn number(raw: &str) -> Option<f64> {
    let t = raw.trim().replacen(',', ".", 1);
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// A number written the way JavaScript's `String(n)` writes it.
pub(crate) fn js_number_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{n:.0}")
    } else {
        format!("{n}")
    }
}

/// A range: `0-100 %`, `4..20 mA`, `-50 to 150 °C`, `0~10 bar`.
pub struct Range {
    pub lo: f64,
    pub hi: f64,
    pub unit: String,
}

pub fn parse_range(raw: &str) -> Option<Range> {
    let m = RANGE.captures(raw.trim())?;
    Some(Range {
        lo: number(&m[1])?,
        hi: number(&m[2])?,
        unit: crate::cut(m[3].trim(), crate::limits::UNIT),
    })
}

/// ISA-style tag prefixes: switches are inputs, valves and motors outputs, transmitters analog.
pub fn guess_type_from_tag(tag: &str) -> PointType {
    let upper = tag.to_uppercase();
    let prefix = TAG_PREFIX
        .captures(&upper)
        .map(|m| m[1].to_owned())
        .unwrap_or_default();
    if GUESS_AI.is_match(&prefix) {
        PointType::Ai
    } else if GUESS_AO.is_match(&prefix) {
        PointType::Ao
    } else if GUESS_DO.is_match(&prefix) {
        PointType::Do
    } else {
        PointType::Di
    }
}

pub(crate) fn resolve_type(
    column: &str,
    address: &str,
    data_type: &str,
    direction: &str,
    tag: &str,
) -> (PointType, TypeSource) {
    let from_column = parse_type(column);
    if let Some(t) = from_column {
        return (t, TypeSource::Column);
    }
    if let Some(t) = type_from_address(address) {
        return (t, TypeSource::Address);
    }
    let source = if data_type.is_empty() && !column.is_empty() {
        column
    } else {
        data_type
    };
    let digital = digital_from_data_type(source);
    let dir = direction.trim().to_lowercase();
    let input = if INPUT_DIRECTION.is_match(&dir) {
        Some(true)
    } else if OUTPUT_DIRECTION.is_match(&dir) {
        Some(false)
    } else {
        None
    };
    match (digital, input) {
        (Some(digital), Some(input)) => {
            let t = match (digital, input) {
                (true, true) => PointType::Di,
                (true, false) => PointType::Do,
                (false, true) => PointType::Ai,
                (false, false) => PointType::Ao,
            };
            (t, TypeSource::Datatype)
        }
        (Some(digital), None) => {
            let guess = guess_type_from_tag(tag);
            if guess.digital() == digital {
                (guess, TypeSource::Datatype)
            } else if digital {
                (PointType::Di, TypeSource::Datatype)
            } else {
                (PointType::Ai, TypeSource::Datatype)
            }
        }
        (None, _) => (guess_type_from_tag(tag), TypeSource::Tag),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_from_the_plc_address() {
        use PointType::*;
        for (a, t) in [
            ("I0.0", Di),
            ("%I0.7", Di),
            ("%IX1.3", Di),
            ("E0.0", Di),
            ("Q0.0", Do),
            ("%QX0.1", Do),
            ("A4.0", Do),
            ("IW64", Ai),
            ("%IW66", Ai),
            ("PIW256", Ai),
            ("EW64", Ai),
            ("PEW300", Ai),
            ("QW80", Ao),
            ("%QW2", Ao),
            ("AW80", Ao),
            ("PAW100", Ao),
            ("Local:1:I.Data.3", Di),
            ("Local:2:I.Ch0Data", Ai),
            ("Local:3:O.Data.0", Do),
            ("Local:4:O.Ch1Data", Ao),
            ("I:1/0", Di),
            ("O:2/3", Do),
            ("I:3.0", Ai),
            ("O:4.1", Ao),
            ("X10", Di),
            ("Y7", Do),
            ("00001", Do),
            ("10001", Di),
            ("30001", Ai),
            ("40101", Ao),
            ("400101", Ao),
        ] {
            assert_eq!(type_from_address(a), Some(t), "{a}");
        }
        for a in ["", "ns=2;s=Tank.Level", "DB1.DBX0.0", "MW10", "1234"] {
            assert_eq!(type_from_address(a), None, "{a}");
        }
    }

    #[test]
    fn compares_addresses_the_way_engineers_write_them() {
        assert_eq!(address_key("%I0.0"), address_key("I0.0"));
        assert_eq!(address_key("%IX0.0"), "I0.0");
        assert_eq!(address_key("E0.0"), "I0.0");
        assert_eq!(address_key("AW80"), "QW80");
        assert_eq!(address_key("pew 300"), "PIW300");
        assert_eq!(match_key("PIW300"), match_key("%IW300"));
        assert_eq!(match_key("40101"), match_key("400101"));
        assert_ne!(match_key("40101"), match_key("30101"));
        assert_eq!(match_key("%MW10"), match_key("MW10"));
    }

    #[test]
    fn splits_iec_81346_device_tags() {
        let split = |s| split_device_tag(s);
        assert_eq!(split("=LAB+CAB1-S1"), ("CAB1".into(), "S1".into()));
        assert_eq!(split("+CAB2-K1"), ("CAB2".into(), "K1".into()));
        assert_eq!(split("-S1:14"), (String::new(), "S1:14".into()));
        assert_eq!(split("PB101"), (String::new(), "PB101".into()));
        assert_eq!(page_location("=LAB+CAB1/3"), "CAB1");
        assert_eq!(page_location("=LAB/3"), "");
    }

    #[test]
    fn spares_types_and_ranges() {
        assert!(is_spare(&["", "Spare"]));
        assert!(is_spare(&["Reserve 3"]));
        assert!(!is_spare(&["", ""]));
        assert!(!is_spare(&["Spark plug"]));
        assert_eq!(parse_type("Digital Input"), Some(PointType::Di));
        assert_eq!(parse_type("4-20mA"), Some(PointType::Ai));
        assert_eq!(parse_type("Profinet"), Some(PointType::Comm));
        let r = parse_range("4..20 mA").expect("a range");
        assert_eq!((r.lo, r.hi, r.unit.as_str()), (4.0, 20.0, "mA"));
        assert_eq!(guess_type_from_tag("FT-101"), PointType::Ai);
        assert_eq!(guess_type_from_tag("XV-2"), PointType::Do);
        assert_eq!(js_number_text(64.0), "64");
        assert_eq!(js_number_text(0.5), "0.5");
    }
}
