//! I/O points from AutoCAD Electrical drawings. A PLC I/O module (parametric `PLCIO_*` or a
//! single I/O point symbol) carries, per point nn = 01, 02 ...: `TAGAnn` (address), `DESCAnn` to
//! `DESCEnn` (description lines), `TERMnn` (pin); the module itself `TAG` (`TAG1` on single
//! point symbols), `DESC`, `LOC`. Field devices carry `TAG1`, `DESC1`–`DESC3`, `LOC`.
//!
//! The connected device is found the way AutoCAD Electrical copies it: the point's description
//! lines equal the device's `DESC1`–`DESC3` (or `DESCA` is the device's tag), across every
//! drawing read together. Wires are not traced. Without a unique device the address is the tag.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::dxf::Insert;
use crate::rules::{is_spare, split_device_tag};
use crate::{Collector, DrawingFormat, DrawingResult, Fields};

pub struct CadFile {
    pub name: String,
    pub inserts: Vec<Insert>,
}

fn re(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

static INDEX: LazyLock<Regex> = LazyLock::new(|| re(r"^TAGA(\d{2,3})$"));
static INPUT_MODULE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(inputs?|in|eing\w*|DI|AI)\b"));
static OUTPUT_MODULE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(outputs?|out|ausg\w*|DO|AO)\b"));

fn norm(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

fn has_points(i: &Insert) -> bool {
    i.attrs.iter().any(|(k, _)| INDEX.is_match(k))
}

fn get<'a>(i: &'a Insert, tag: &str) -> &'a str {
    i.attr(tag).unwrap_or("")
}

/// The sheet: the drawing properties block (`WD_M` `SHEET`), else a title block's `SH#`.
fn sheet_of(f: &CadFile) -> String {
    for block in ["WD_M", "WD_PNLM"] {
        if let Some(v) = f
            .inserts
            .iter()
            .find(|i| i.block == block)
            .and_then(|i| i.attr("SHEET"))
            .filter(|v| !v.is_empty())
        {
            return v.to_owned();
        }
    }
    for i in &f.inserts {
        let v = ["SH#", "SHEET", "SHT", "SHEET_NO"]
            .iter()
            .map(|k| get(i, k))
            .find(|v| !v.is_empty());
        if let Some(v) = v
            && !has_points(i)
        {
            return v.to_owned();
        }
    }
    String::new()
}

struct Point<'a> {
    file: &'a str,
    page: String,
    address: String,
    descs: Vec<String>,
    module: &'a Insert,
    term: String,
    device: Option<String>,
    via_tag: bool,
}

pub fn parse_cad_drawings(files: &[CadFile]) -> DrawingResult {
    let label = files
        .iter()
        .map(|f| f.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = Collector::new(&label, DrawingFormat::Acadedwg);
    // Field devices by tag and by their description lines.
    let mut by_tag: HashMap<String, (String, String)> = HashMap::new();
    let mut by_desc: HashMap<String, Vec<String>> = HashMap::new();
    let mut modules = 0;
    for f in files {
        for i in &f.inserts {
            let tag = {
                let t = get(i, "TAG1");
                if t.is_empty() { get(i, "TAG1F") } else { t }
            }
            .trim()
            .to_owned();
            if tag.is_empty() || has_points(i) {
                continue;
            }
            by_tag.insert(
                tag.to_uppercase(),
                (tag.clone(), get(i, "LOC").trim().to_owned()),
            );
            let d = norm(
                &["DESC1", "DESC2", "DESC3"]
                    .iter()
                    .map(|k| get(i, k))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            if !d.is_empty() {
                let set = by_desc.entry(d).or_default();
                if !set.contains(&tag.to_uppercase()) {
                    set.push(tag.to_uppercase());
                }
            }
        }
    }

    let mut points: Vec<Point<'_>> = Vec::new();
    for f in files {
        let page = sheet_of(f);
        for m in &f.inserts {
            let mut idx: Vec<String> = m
                .attrs
                .iter()
                .filter_map(|(k, _)| INDEX.captures(k).map(|c| c[1].to_owned()))
                .collect();
            if idx.is_empty() {
                continue;
            }
            idx.sort_by_key(|n| n.parse::<u32>().unwrap_or(0));
            modules += 1;
            for n in idx {
                let address = get(m, &format!("TAGA{n}")).trim().to_owned();
                let descs: Vec<String> = ["A", "B", "C", "D", "E"]
                    .iter()
                    .map(|l| get(m, &format!("DESC{l}{n}")).trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                if address.is_empty() {
                    continue; // an unused position of the module
                }
                if descs.is_empty() || is_spare(&[&descs[0]]) {
                    out.spares += 1;
                    continue;
                }
                let first = by_tag.get(&descs[0].to_uppercase());
                let hits = by_desc.get(&norm(&descs.join(" ")));
                let device = match (first, hits) {
                    (Some((tag, _)), _) => Some(tag.to_uppercase()),
                    (None, Some(h)) if h.len() == 1 => Some(h[0].clone()),
                    _ => None,
                };
                points.push(Point {
                    file: &f.name,
                    page: page.clone(),
                    address,
                    descs,
                    module: m,
                    term: get(m, &format!("TERM{n}")).trim().to_owned(),
                    device,
                    via_tag: first.is_some(),
                });
            }
        }
    }
    // A device matched by more than one point (two contacts with the same text) is not the tag.
    let mut uses: HashMap<&str, usize> = HashMap::new();
    for p in &points {
        if let Some(d) = &p.device {
            *uses.entry(d.as_str()).or_default() += 1;
        }
    }
    for (i, p) in points.iter().enumerate() {
        let dev = p
            .device
            .as_deref()
            .filter(|d| uses.get(d) == Some(&1))
            .and_then(|d| by_tag.get(d));
        let description = if p.via_tag && dev.is_some() {
            p.descs[1..].join(" ")
        } else {
            p.descs.join(" ")
        };
        if dev.is_none() {
            out.warn(
                i + 1,
                format!(
                    "No device found for {} ({}): the address is used as the tag",
                    p.address,
                    p.descs.join(" ")
                ),
            );
        }
        let module_tag = {
            let t = get(p.module, "TAG");
            if t.is_empty() {
                get(p.module, "TAG1")
            } else {
                t
            }
        }
        .trim()
        .to_owned();
        let module_text = ["DESC", "DESC1", "CAT"]
            .iter()
            .map(|k| get(p.module, k))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let direction = if INPUT_MODULE.is_match(&module_text) {
            "input"
        } else if OUTPUT_MODULE.is_match(&module_text) {
            "output"
        } else {
            ""
        };
        let dev_tag = dev.map(|d| d.0.clone()).unwrap_or_default();
        // Location only: the device's LOC (or its tag's + segment), else the module's LOC.
        let panel = [
            dev.map(|d| d.1.clone()).unwrap_or_default(),
            split_device_tag(&dev_tag).0,
            get(p.module, "LOC").trim().to_owned(),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default();
        let module_ref = if module_tag.is_empty() {
            String::new()
        } else if p.term.is_empty() {
            module_tag.clone()
        } else {
            format!("{module_tag}:{}", p.term)
        };
        let device_text = [dev_tag.clone(), module_ref]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" → ");
        out.add(
            i + 1,
            Fields {
                file: Some(p.file),
                tag: if dev_tag.is_empty() {
                    &p.address
                } else {
                    &dev_tag
                },
                description: &description,
                address: &p.address,
                direction,
                panel: &panel,
                page: &p.page,
                device: &device_text,
                ..Fields::default()
            },
        );
    }
    if modules == 0 && out.errors.is_empty() {
        out.error(
            0,
            "No AutoCAD Electrical PLC I/O modules in this drawing (blocks with TAGA01, TAGA02… \
             address attributes). PLC blocks drawn by hand, without these attributes, can't be \
             read: in AutoCAD Electrical run Reports → Schematic → Reports → PLC I/O Address and \
             Descriptions, save it as CSV or Excel and open that file. If the PLC modules are on \
             other sheets, open those drawings too (you can pick several).",
        );
    }
    out.result()
}

const DWG_VERSIONS: &[(&str, &str)] = &[
    ("AC1012", "R13"),
    ("AC1014", "R14"),
    ("AC1015", "2000"),
    ("AC1018", "2004"),
    ("AC1021", "2007"),
    ("AC1024", "2010"),
    ("AC1027", "2013"),
    ("AC1032", "2018"),
];

/// The block references of a `.dwg` (R13 to 2018 format, which AutoCAD 2026 still saves) or a
/// binary DXF, in model space. Errors are worded for the user.
#[cfg(feature = "dwg")]
pub fn read_binary_cad(name: &str, bytes: &[u8]) -> Result<Vec<Insert>, String> {
    use acadrust::entities::EntityType;
    use std::io::Cursor;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let dxf = crate::dxf::is_binary_dxf(bytes);
    if !dxf {
        let version = String::from_utf8_lossy(&bytes[..bytes.len().min(6)]).into_owned();
        if !version.starts_with("AC") {
            return Err(format!("{name} is not a DWG drawing"));
        }
        if !DWG_VERSIONS.iter().any(|(v, _)| *v == version) {
            return Err(format!(
                "{name} is saved in a DWG format this import can't read ({version}). Save it as \
                 AutoCAD 2018 DWG or as DXF and open it again."
            ));
        }
    }
    let owned = bytes.to_vec();
    // A third-party reader on a file from anywhere: a panic in it is an unreadable file.
    let read = catch_unwind(AssertUnwindSafe(move || {
        if dxf {
            acadrust::io::dxf::DxfReader::from_reader(Cursor::new(owned))
                .and_then(|r| r.read())
                .map_err(|e| e.to_string())
        } else {
            acadrust::io::dwg::DwgReader::from_stream(Cursor::new(owned))
                .read()
                .map_err(|e| e.to_string())
        }
    }));
    let doc = match read {
        Ok(Ok(doc)) => doc,
        Ok(Err(error)) => {
            return Err(format!(
                "{name} could not be read: {error}. Save it as DXF in AutoCAD and open that, or \
                 use the PLC I/O report."
            ));
        }
        Err(_) => {
            return Err(format!(
                "{name} could not be read. Save it as DXF in AutoCAD and open that, or use the \
                 PLC I/O report."
            ));
        }
    };
    let mut inserts = Vec::new();
    for entity in doc.model_space_entities() {
        let EntityType::Insert(insert) = entity else {
            continue;
        };
        let mut out = Insert {
            block: insert.block_name.to_uppercase(),
            ..Insert::default()
        };
        for a in &insert.attributes {
            if !a.tag.is_empty() {
                let tag = a.tag.to_uppercase();
                let value = a.value.trim().to_owned();
                match out.attrs.iter_mut().find(|(t, _)| *t == tag) {
                    Some(slot) => slot.1 = value,
                    None => out.attrs.push((tag, value)),
                }
            }
        }
        if !out.attrs.is_empty() {
            inserts.push(out);
        }
    }
    Ok(inserts)
}
