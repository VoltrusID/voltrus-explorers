//! EDS (EtherNet/IP electronic data sheet): an EtherNet/IP client for the
//! device, points for the members of its assemblies (read from the
//! assembly object, class 4, attribute 3, at each member's byte offset) and
//! for parameters with a link path to another object's attribute, and a
//! summary of the device's identity.
//!
//! The format is an INI file whose entries run to a `;` and may span lines:
//! `Param1 = 0, 6, "20 0F 24 01 30 01", 0x0000, 0xC7, 2, "Speed", "rpm", …;`
//! (CIP Volume 1, chapter 7).

use vt_protocol::{CipType, EnipAddress, EnipClientSpec, EnipPoint, Protocol, SessionSpec};

use super::{clip, count};
use crate::proposal::{
    Change, Citation, Confidence, Group, Item, ItemId, Locator, PointDraft, Proposal, Summary,
    Target,
};

/// One `Key = field, field, …;` entry.
#[derive(Debug)]
pub struct Entry {
    pub key: String,
    pub fields: Vec<String>,
    pub raw: String,
}

#[derive(Debug)]
pub struct Section {
    pub name: String,
    pub entries: Vec<Entry>,
}

/// Sections and entries, comments (`$` to the end of the line) removed.
pub fn sections(text: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    let mut pending = String::new();
    for line in text.lines() {
        let line = strip_comment(line);
        let trimmed = line.trim();
        if pending.is_empty() && trimmed.starts_with('[') {
            if let Some(end) = trimmed.find(']') {
                sections.push(Section {
                    name: trimmed[1..end].trim().to_owned(),
                    entries: Vec::new(),
                });
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if !pending.is_empty() {
            pending.push(' ');
        }
        pending.push_str(trimmed);
        if ends_entry(&pending) {
            if let (Some(section), Some((key, value))) =
                (sections.last_mut(), pending.split_once('='))
            {
                let value = value.trim().trim_end_matches(';');
                section.entries.push(Entry {
                    key: key.trim().to_owned(),
                    fields: fields(value),
                    raw: pending.clone(),
                });
            }
            pending.clear();
        }
    }
    sections
}

/// The line up to a `$` that is not inside quotes.
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (at, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '$' if !quoted => return &line[..at],
            _ => {}
        }
    }
    line
}

/// Whether `text` ends with a `;` outside quotes.
fn ends_entry(text: &str) -> bool {
    let mut quoted = false;
    let mut last = None;
    for c in text.chars() {
        if c == '"' {
            quoted = !quoted;
        }
        if !c.is_whitespace() {
            last = Some(c);
        }
    }
    !quoted && last == Some(';')
}

/// Comma-separated fields, quotes removed; adjacent quoted strings join
/// (`"a" "b"` is `ab`, as EDS allows for long strings).
fn fields(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in value.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut current).trim().to_owned()),
            _ if quoted => current.push(c),
            _ if c.is_whitespace() => {}
            _ => current.push(c),
        }
    }
    out.push(current.trim().to_owned());
    out
}

fn number(text: &str) -> Option<u64> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// CIP elementary data type codes (Volume 1, C-6.1) Tools reads.
fn cip_type(code: u64) -> Option<CipType> {
    Some(match code {
        0xC1 => CipType::Bool,
        0xC2 => CipType::Sint,
        0xC3 => CipType::Int,
        0xC4 => CipType::Dint,
        0xC5 => CipType::Lint,
        0xC6 | 0xD1 => CipType::Usint,
        0xC7 | 0xD2 => CipType::Uint,
        0xC8 | 0xD3 => CipType::Udint,
        0xC9 | 0xD4 => CipType::Ulint,
        0xCA => CipType::Real,
        0xCB => CipType::Lreal,
        _ => return None,
    })
}

/// Class, instance and attribute of a logical-segment path such as
/// `20 04 24 64 30 03` (8- or 16-bit segments).
pub fn path(text: &str) -> Option<(u16, u32, Option<u16>)> {
    let bytes: Vec<u8> = text
        .split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).ok())
        .collect::<Option<_>>()?;
    let (mut class, mut instance, mut attribute) = (None, None, None);
    let mut at = 0;
    while at < bytes.len() {
        let segment = bytes[at];
        let (value, width) = match segment & 0x03 {
            0 => (u32::from(*bytes.get(at + 1)?), 2),
            // 16-bit: a pad byte, then little-endian.
            1 => (
                u32::from(u16::from_le_bytes([
                    *bytes.get(at + 2)?,
                    *bytes.get(at + 3)?,
                ])),
                4,
            ),
            _ => return None,
        };
        match segment & 0xFC {
            0x20 => class = Some(u16::try_from(value).ok()?),
            0x24 => instance = Some(value),
            0x30 => attribute = Some(u16::try_from(value).ok()?),
            _ => return None,
        }
        at += width;
    }
    Some((class?, instance?, attribute))
}

struct Param {
    name: String,
    unit: String,
    data_type: Option<CipType>,
    link: Option<(u16, u32, Option<u16>)>,
    raw: String,
}

fn param(entry: &Entry) -> Param {
    let field = |index: usize| entry.fields.get(index).map_or("", String::as_str);
    Param {
        name: field(6).to_owned(),
        unit: field(7).to_owned(),
        data_type: number(field(4)).and_then(cip_type),
        link: path(field(2)),
        raw: entry.raw.clone(),
    }
}

pub fn read(text: &str, stem: &str, proposal: &mut Proposal) -> Result<(), String> {
    let sections = sections(text);
    let section = |name: &str| {
        sections
            .iter()
            .find(|section| section.name.eq_ignore_ascii_case(name))
    };
    let device = section("Device").ok_or("it has no [Device] section")?;
    let value = |key: &str| {
        device
            .entries
            .iter()
            .find(|entry| entry.key.eq_ignore_ascii_case(key))
            .and_then(|entry| entry.fields.first())
            .cloned()
            .unwrap_or_default()
    };
    let product = match value("ProdName") {
        name if name.is_empty() => stem.to_owned(),
        name => name,
    };
    let params: Vec<(String, Param)> = section("Params")
        .map(|section| {
            section
                .entries
                .iter()
                .filter(|entry| entry.key.to_ascii_lowercase().starts_with("param"))
                .map(|entry| (entry.key.clone(), param(entry)))
                .collect()
        })
        .unwrap_or_default();
    let find_param = |reference: &str| {
        params
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(reference.trim()))
            .map(|(_, param)| param)
    };

    let connection = ItemId(0);
    let mut items = vec![
        Item::new(
            connection,
            Change::NewConnection {
                name: product.clone(),
                spec: SessionSpec::EnipClient(EnipClientSpec {
                    host: String::new(),
                    ..EnipClientSpec::default()
                }),
                document_host: None,
            },
            Confidence::High,
        )
        .cite(Citation {
            doc: 0,
            at: Locator::Section {
                section: "[Device]".into(),
            },
            quote: clip(&format!("{} {}", value("VendName"), value("ProdName")), 120),
        }),
    ];
    let push_point = |items: &mut Vec<Item>, point: EnipPoint, section: String, quote: &str| {
        let id = ItemId(u32::try_from(items.len()).unwrap_or(u32::MAX));
        items.push(
            Item::new(
                id,
                Change::Point {
                    target: Target::New { item: connection },
                    point: PointDraft::Enip { point },
                },
                Confidence::High,
            )
            .cite(Citation {
                doc: 0,
                at: Locator::Section { section },
                quote: clip(quote, 160),
            }),
        );
    };

    let mut covered: Vec<&str> = Vec::new();
    let mut skipped = 0;
    let assemblies = section("Assembly").map_or(&[][..], |section| &section.entries[..]);
    for entry in assemblies
        .iter()
        .filter(|entry| entry.key.to_ascii_lowercase().starts_with("assem"))
    {
        let field = |index: usize| entry.fields.get(index).map_or("", String::as_str);
        let instance = path(field(1))
            .map(|(_, instance, _)| instance)
            .or_else(|| entry.key.get(5..).and_then(|n| n.parse().ok()));
        let Some(instance) = instance else {
            skipped += 1;
            continue;
        };
        let assembly = match field(0) {
            "" => entry.key.clone(),
            name => name.to_owned(),
        };
        let mut offset_bits: u64 = 0;
        for pair in entry.fields.get(6..).unwrap_or_default().chunks(2) {
            let [size, reference] = pair else { break };
            let Some(bits) = number(size) else { break };
            let member = find_param(reference);
            match member {
                Some(param) if offset_bits.is_multiple_of(8) && param.data_type.is_some() => {
                    covered.push(reference.trim());
                    let data_type = param.data_type.unwrap_or(CipType::Dint);
                    push_point(
                        &mut items,
                        EnipPoint {
                            name: param.name.clone(),
                            address: EnipAddress::Attribute {
                                class: 0x04,
                                instance,
                                attribute: 3,
                                offset: u16::try_from(offset_bits / 8).unwrap_or(u16::MAX),
                                data_type,
                            },
                            unit: param.unit.clone(),
                        },
                        format!("[Assembly] {} ({assembly})", entry.key),
                        &param.raw,
                    );
                }
                // Padding (no reference) and members Tools can't place are skipped.
                Some(_) => skipped += 1,
                None if !reference.trim().is_empty() => skipped += 1,
                None => {}
            }
            offset_bits += bits;
        }
    }
    for (key, param) in &params {
        if covered.iter().any(|done| done.eq_ignore_ascii_case(key)) {
            continue;
        }
        match (param.link, param.data_type) {
            (Some((class, instance, Some(attribute))), Some(data_type)) if class != 0x04 => {
                push_point(
                    &mut items,
                    EnipPoint {
                        name: param.name.clone(),
                        address: EnipAddress::Attribute {
                            class,
                            instance,
                            attribute,
                            offset: 0,
                            data_type,
                        },
                        unit: param.unit.clone(),
                    },
                    format!("[Params] {key}"),
                    &param.raw,
                );
            }
            // Parameters without a link path or with a type Tools can't read.
            _ => skipped += 1,
        }
    }
    if skipped > 0 {
        proposal.notes.push(format!(
            "Skipped {} (parameters or assembly members) without a readable type or place",
            count(skipped, "entry")
        ));
    }

    let mut facts = vec![("Vendor".to_owned(), value("VendName"))];
    let mut add = |label: &str, key: &str| {
        let text = value(key);
        if !text.is_empty() {
            facts.push((label.to_owned(), text));
        }
    };
    add("Vendor code", "VendCode");
    add("Product type", "ProdTypeStr");
    add("Product code", "ProdCode");
    add("Catalog", "Catalog");
    let revision = format!("{}.{}", value("MajRev"), value("MinRev"));
    if revision != "." {
        facts.push(("Revision".into(), revision));
    }
    facts.retain(|(_, value)| !value.is_empty());
    let summary_id = ItemId(u32::try_from(items.len()).unwrap_or(u32::MAX));
    items.push(Item::new(
        summary_id,
        Change::DeviceSummary(Summary {
            title: product.clone(),
            facts,
            lines: vec![format!(
                "{} in the file",
                count(
                    assemblies
                        .iter()
                        .filter(|entry| entry.key.to_ascii_lowercase().starts_with("assem"))
                        .count(),
                    "assembly"
                )
            )],
        }),
        Confidence::High,
    ));
    proposal.groups.push(Group {
        title: product,
        protocol: Some(Protocol::Enip),
        items,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_span_lines_and_skip_comments() {
        let text = "[File]\n DescText = \"A $ not a comment\"; $ comment\n[Params]\n Param1 =\n  0, 6, \"20 0F 24 01 30 01\",\n  0x0000, 0xC7, 2, \"Speed\" \" ref\", \"rpm\", \"\";\n";
        let sections = sections(text);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].entries[0].fields, ["A $ not a comment"]);
        let param = &sections[1].entries[0];
        assert_eq!(param.key, "Param1");
        assert_eq!(param.fields[2], "20 0F 24 01 30 01");
        assert_eq!(param.fields[6], "Speed ref");
    }

    #[test]
    fn logical_paths() {
        assert_eq!(path("20 04 24 64 30 03"), Some((4, 100, Some(3))));
        assert_eq!(path("20 0F 24 01"), Some((15, 1, None)));
        assert_eq!(
            path("21 00 2C 01 25 00 00 01 30 05"),
            Some((300, 256, Some(5)))
        );
        assert_eq!(path("zz"), None);
        assert_eq!(path(""), None);
    }
}
