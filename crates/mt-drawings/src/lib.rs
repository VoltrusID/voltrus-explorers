//! PLC I/O lists from electrical drawings, and how they drift from the PLC's tags.
//!
//! Reads the PLC I/O assignment that CAD tools export or keep in the drawing:
//!
//! - EPLAN Electric P8: the PLC data export and the assignment list (CSV or text in any of
//!   EPLAN's encodings, headerless STEP 7 SDF) and AutomationML AR APC;
//! - AutoCAD Electrical: the PLC I/O Utility spreadsheet and the "PLC I/O Address and
//!   Descriptions" report (CSV, XLSX, XLS), and the drawings themselves (DWG with the `dwg`
//!   feature, DXF);
//! - QElectroTech projects (`.qet`), following the wires from each PLC card pin to its device;
//! - PLC tag tables: Siemens PLC tag tables (XML, XLSX or CSV export) and OpenECraft's.
//!
//! The field mapping is the one Voltrus Commissioning uses for its I/O list import (its
//! `docs/drawing-import.md`); the golden files in `tests/golden` were written by that parser, so
//! the two read every file the same way. [`drift`] compares a drawing's points with the tags a
//! PLC has (a live connection's points or a tag table file).
//!
//! Pure: no I/O besides the bytes handed in, no network.

mod cad;
mod csv;
pub mod drift;
mod dxf;
mod qet;
mod rules;
mod sheet;
mod table;
mod tags;
mod xml;

use serde::{Deserialize, Serialize};

pub use rules::{
    address_key, digital_from_data_type, guess_type_from_tag, is_spare, match_key, page_location,
    parse_range, parse_type, split_device_tag, type_from_address,
};

/// Where a list of points came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DrawingFormat {
    /// EPLAN's PLC data export or assignment list.
    Eplan,
    /// AutoCAD Electrical's PLC I/O spreadsheet or report.
    Acade,
    /// A PLC tag table (Siemens XML, XLSX or CSV export, OpenECraft).
    Tagtable,
    /// AutomationML AR APC.
    Aml,
    /// A QElectroTech project.
    Qet,
    /// OpenECraft's PLC points JSON.
    Openecraft,
    /// AutoCAD Electrical drawings (DXF).
    Acadedwg,
}

impl DrawingFormat {
    /// The name shown to people.
    pub fn label(self) -> &'static str {
        match self {
            Self::Eplan => "EPLAN PLC export",
            Self::Acade => "AutoCAD Electrical PLC I/O",
            Self::Tagtable => "Siemens PLC tag table (XML/CSV export)",
            Self::Aml => "AutomationML (AR APC)",
            Self::Qet => "QElectroTech project",
            Self::Openecraft => "OpenECraft PLC points",
            Self::Acadedwg => "AutoCAD Electrical drawing",
        }
    }
}

/// DI, DO, AI, AO, or a communication point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PointType {
    #[serde(rename = "DI")]
    Di,
    #[serde(rename = "DO")]
    Do,
    #[serde(rename = "AI")]
    Ai,
    #[serde(rename = "AO")]
    Ao,
    #[serde(rename = "COMM")]
    Comm,
}

impl PointType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Di => "DI",
            Self::Do => "DO",
            Self::Ai => "AI",
            Self::Ao => "AO",
            Self::Comm => "COMM",
        }
    }

    /// DI and DO.
    pub fn digital(self) -> bool {
        matches!(self, Self::Di | Self::Do)
    }

    /// AI and AO.
    pub fn analog(self) -> bool {
        matches!(self, Self::Ai | Self::Ao)
    }
}

/// How the I/O type was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TypeSource {
    /// A type column.
    Column,
    /// The PLC address.
    Address,
    /// The data type (with the direction or the tag's prefix).
    Datatype,
    /// Guessed from the tag's prefix only.
    Tag,
}

/// Where a point is drawn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawingRef {
    pub file: String,
    pub format: DrawingFormat,
    /// Sheet, page or folio as the drawing names it (`5`, `3 · PLC inputs`).
    pub page: String,
    /// The connected device and the PLC card pin (`S1 → -A1:I0.0`), or the device tag.
    pub device: String,
}

/// One I/O point of a drawing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingPoint {
    pub tag: String,
    pub description: String,
    #[serde(rename = "type")]
    pub point_type: PointType,
    pub address: String,
    pub range_lo: Option<f64>,
    pub range_hi: Option<f64>,
    pub unit: String,
    /// Where the device is mounted (the `+` location aspect), never the plant or a rack.
    pub panel: String,
    pub type_from: TypeSource,
    #[serde(rename = "ref")]
    pub reference: DrawingRef,
}

/// A note about one row (1-based) of the source, or the whole file (row 0).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub row: usize,
    pub message: String,
}

/// What a drawing gave.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawingResult {
    pub format: DrawingFormat,
    pub points: Vec<DrawingPoint>,
    pub errors: Vec<Issue>,
    pub warnings: Vec<Issue>,
    /// Spare channels and unwired pins left out.
    pub spares: usize,
}

/// Field lengths kept, as in Voltrus Commissioning.
pub mod limits {
    pub const TAG: usize = 80;
    pub const DESCRIPTION: usize = 300;
    pub const ADDRESS: usize = 80;
    pub const UNIT: usize = 16;
    pub const PANEL: usize = 80;
    pub const REF_FILE: usize = 200;
    pub const REF_PAGE: usize = 60;
    pub const REF_DEVICE: usize = 80;
    /// Points one file may give.
    pub const POINTS: usize = 20_000;
    /// Largest file read, in bytes.
    pub const FILE_BYTES: usize = 64 * 1024 * 1024;
}

pub(crate) fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Collects points with the shared rules: tag checks, duplicates, the I/O type, range and unit.
pub(crate) struct Collector {
    file: String,
    format: DrawingFormat,
    pub points: Vec<DrawingPoint>,
    pub errors: Vec<Issue>,
    pub warnings: Vec<Issue>,
    pub spares: usize,
    seen: std::collections::HashMap<String, usize>,
}

/// The fields of one point as a reader found them.
#[derive(Default)]
pub(crate) struct Fields<'a> {
    pub file: Option<&'a str>,
    pub tag: &'a str,
    pub description: &'a str,
    pub type_col: &'a str,
    pub address: &'a str,
    pub data_type: &'a str,
    pub direction: &'a str,
    pub panel: &'a str,
    pub page: &'a str,
    pub device: &'a str,
    pub range: &'a str,
    pub lo: &'a str,
    pub hi: &'a str,
    pub unit: &'a str,
}

impl Collector {
    pub fn new(file: &str, format: DrawingFormat) -> Self {
        Self {
            file: file.to_owned(),
            format,
            points: Vec::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            spares: 0,
            seen: std::collections::HashMap::new(),
        }
    }

    pub fn warn(&mut self, row: usize, message: impl Into<String>) {
        self.warnings.push(Issue {
            row,
            message: message.into(),
        });
    }

    pub fn error(&mut self, row: usize, message: impl Into<String>) {
        self.errors.push(Issue {
            row,
            message: message.into(),
        });
    }

    pub fn add(&mut self, row: usize, f: Fields<'_>) {
        let tag = f.tag.trim();
        if tag.is_empty() {
            let what = if f.address.is_empty() {
                "a row"
            } else {
                f.address
            };
            self.warn(row, format!("No tag or device for {what}: skipped"));
            return;
        }
        if tag.chars().count() > limits::TAG {
            self.error(
                row,
                format!(
                    "Tag longer than {} characters: {}…",
                    limits::TAG,
                    cut(tag, 30)
                ),
            );
            return;
        }
        let key = tag.to_uppercase();
        if let Some(first) = self.seen.get(&key) {
            let first = *first;
            self.warn(
                row,
                format!("Duplicate tag {tag} skipped (first one kept, row {first})"),
            );
            return;
        }
        if self.points.len() >= limits::POINTS {
            if self.errors.iter().all(|e| e.row != 0) {
                self.error(0, format!("Too many points (more than {})", limits::POINTS));
            }
            return;
        }
        self.seen.insert(key, row);
        let (point_type, from) =
            rules::resolve_type(f.type_col, f.address, f.data_type, f.direction, tag);
        if from == TypeSource::Tag {
            self.warn(
                row,
                format!(
                    "Type of {tag} not found in the address \"{}\": {} guessed from the tag",
                    f.address,
                    point_type.as_str()
                ),
            );
        }
        let mut lo = rules::number(f.lo);
        let mut hi = rules::number(f.hi);
        let mut unit = f.unit.trim().to_owned();
        if (lo.is_none() || hi.is_none())
            && !f.range.trim().is_empty()
            && let Some(range) = parse_range(f.range)
        {
            lo = Some(range.lo);
            hi = Some(range.hi);
            if unit.is_empty() {
                unit = range.unit;
            }
        }
        let analog = point_type.analog();
        if let (Some(l), Some(h)) = (lo, hi)
            && l > h
        {
            lo = Some(h);
            hi = Some(l);
        }
        let file = f.file.unwrap_or(&self.file);
        self.points.push(DrawingPoint {
            tag: tag.to_owned(),
            description: cut(f.description.trim(), limits::DESCRIPTION),
            point_type,
            address: cut(f.address.trim(), limits::ADDRESS),
            range_lo: if analog { lo } else { None },
            range_hi: if analog { hi } else { None },
            unit: if analog {
                cut(&unit, limits::UNIT)
            } else {
                String::new()
            },
            panel: cut(f.panel.trim(), limits::PANEL),
            type_from: from,
            reference: DrawingRef {
                file: cut(file, limits::REF_FILE),
                format: self.format,
                page: cut(f.page.trim(), limits::REF_PAGE),
                device: cut(f.device.trim(), limits::REF_DEVICE),
            },
        });
    }

    pub fn result(mut self) -> DrawingResult {
        if self.spares > 0 {
            self.warnings.insert(
                0,
                Issue {
                    row: 0,
                    message: format!("{} spare or unwired channel(s) left out", self.spares),
                },
            );
        }
        if self.points.is_empty() && self.errors.is_empty() {
            self.error(0, "No I/O points found in the drawing");
        }
        DrawingResult {
            format: self.format,
            points: self.points,
            errors: self.errors,
            warnings: self.warnings,
            spares: self.spares,
        }
    }
}

/// Text of an exported file: UTF-8, UTF-16 with a byte-order mark (EPLAN's "Unicode") or
/// Windows-1252 (older EPLAN and AutoCAD Electrical exports).
pub fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xff, 0xfe]) {
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]));
        return char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
    }
    if bytes.starts_with(&[0xfe, 0xff]) {
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]));
        return char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.strip_prefix('\u{feff}').unwrap_or(text).to_owned(),
        Err(_) => bytes.iter().map(|&b| windows_1252(b)).collect(),
    }
}

fn windows_1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9f => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

const EPLAN_EXPORT: &str = "In EPLAN export the PLC data instead: File → Export → Project data → \
     PLC → PLC data, format AutomationML AR APC or a CSV scheme (EPLAN 2.9: Project data → PLC → \
     Export data; German: Datei → Exportieren → Projektdaten → SPS → SPS-Daten), or the \
     assignment list: Devices → PLC → Assignment list → [Extras] → Export assignment list. Then \
     open the exported file.";
const ACADE_REPORT: &str = "In AutoCAD Electrical run Reports → Schematic → Reports → PLC I/O \
     Address and Descriptions and save it as CSV or Excel, or save the drawings as DXF.";

fn extension(file: &str) -> String {
    file.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

/// A file this reader can't use, with what to export instead; `None` when it is worth reading.
/// EPLAN projects are EPLAN's own record database, so they get the export path.
pub fn unsupported_file_hint(file: &str, head: &[u8]) -> Option<String> {
    let ext = extension(file);
    let ext = ext.as_str();
    if [
        "elk", "elp", "elr", "els", "ell", "elx", "edb", "zw1", "zw9", "zx1", "ema", "epj",
    ]
    .contains(&ext)
    {
        return Some(format!(
            "{file} is an EPLAN project file. Its project database is EPLAN's own binary format \
             and can't be read outside EPLAN. {EPLAN_EXPORT}"
        ));
    }
    if ext == "epdz" {
        return Some(format!(
            "{file} is an EPLAN eVIEW package (page images). It has no PLC assignment list. \
             {EPLAN_EXPORT}"
        ));
    }
    if ["wdp", "wdt", "wdl"].contains(&ext) {
        return Some(format!(
            "{file} is an AutoCAD Electrical project list, not the drawings. {ACADE_REPORT}"
        ));
    }
    if ext == "dwg" && !cfg!(feature = "dwg") {
        return Some(format!(
            "{file} is an AutoCAD drawing in DWG format, which Voltrus Tools doesn't read. \
             Save the drawings as DXF (ASCII) in AutoCAD and open those, or: {ACADE_REPORT}"
        ));
    }
    if ext == "dwf" || ext == "dwfx" {
        return Some(format!(
            "{file} is a DWF viewing file without the drawing's attributes. {ACADE_REPORT}"
        ));
    }
    if ["pdf", "svg", "png", "jpg", "jpeg"].contains(&ext) {
        return Some(format!(
            "{file} is a picture of the drawing; the PLC assignment can't be read from it \
             reliably. Export the PLC list from the CAD tool: {EPLAN_EXPORT} {ACADE_REPORT}"
        ));
    }
    if ["zip", "7z", "rar"].contains(&ext) {
        return Some(format!(
            "{file} is an archive. Unpack it and open the export or the drawings inside."
        ));
    }
    if ext == "qeltt" || ext == "elmt" {
        return Some(format!(
            "{file} is a QElectroTech symbol, not a project. Open the project (.qet)."
        ));
    }
    if dxf::is_binary_dxf(head) && !cfg!(feature = "dwg") {
        return Some(format!(
            "{file} is a binary DXF. Save it as an ASCII DXF in AutoCAD and open that, or: \
             {ACADE_REPORT}"
        ));
    }
    if !["xlsx", "xlsm", "xls", "ods", "dwg", "dxf"].contains(&ext) {
        let utf16 = head.starts_with(&[0xff, 0xfe]) || head.starts_with(&[0xfe, 0xff]);
        let first = &head[..head.len().min(512)];
        if !utf16 && first.contains(&0) {
            return Some(format!(
                "{file} is a binary file this import doesn't know. Open a PLC export (.csv, \
                 .xlsx, .xls, .sdf, .aml, .xml), a QElectroTech project (.qet) or AutoCAD \
                 Electrical drawings saved as DXF."
            ));
        }
    }
    None
}

/// Reads one exported file by its name and content.
pub fn read_file(file: &str, bytes: &[u8]) -> DrawingResult {
    read_files(&[(file, bytes)])
}

/// Reads several files at once: AutoCAD Electrical drawings (DXF) are read together, so a
/// point's device is found on any sheet. Any other file is read on its own; with several of
/// them their points are put together.
pub fn read_files(files: &[(&str, &[u8])]) -> DrawingResult {
    let mut results = Vec::new();
    let mut cad_files = Vec::new();
    for (name, bytes) in files {
        if bytes.len() > limits::FILE_BYTES {
            let mut out = Collector::new(name, DrawingFormat::Tagtable);
            out.error(
                0,
                format!(
                    "{name} is larger than {} MB",
                    limits::FILE_BYTES / 1024 / 1024
                ),
            );
            results.push(out.result());
            continue;
        }
        if let Some(hint) = unsupported_file_hint(name, bytes) {
            let mut out = Collector::new(name, DrawingFormat::Tagtable);
            out.error(0, hint);
            results.push(out.result());
            continue;
        }
        let ext = extension(name);
        #[cfg(feature = "dwg")]
        if ext == "dwg" || (ext == "dxf" && dxf::is_binary_dxf(bytes)) {
            match cad::read_binary_cad(name, bytes) {
                Ok(inserts) => cad_files.push(cad::CadFile {
                    name: (*name).to_owned(),
                    inserts,
                }),
                Err(error) => {
                    let mut out = Collector::new(name, DrawingFormat::Acadedwg);
                    out.error(0, error);
                    results.push(out.result());
                }
            }
            continue;
        }
        if ext == "dxf" {
            match dxf::read_dxf(&decode_text(bytes)) {
                Ok(doc) => cad_files.push(cad::CadFile {
                    name: (*name).to_owned(),
                    inserts: doc.inserts,
                }),
                Err(error) => {
                    let mut out = Collector::new(name, DrawingFormat::Acadedwg);
                    out.error(0, format!("{name}: {error}"));
                    results.push(out.result());
                }
            }
            continue;
        }
        if ["xlsx", "xlsm", "xls", "ods"].contains(&ext.as_str()) {
            match sheet::rows(bytes) {
                Ok(rows) => results.push(table::table_to_points(rows, name, None)),
                Err(error) => {
                    let mut out = Collector::new(name, DrawingFormat::Tagtable);
                    out.error(0, format!("{name} could not be read: {error}"));
                    results.push(out.result());
                }
            }
            continue;
        }
        results.push(parse_text(name, &decode_text(bytes)));
    }
    if !cad_files.is_empty() {
        results.push(cad::parse_cad_drawings(&cad_files));
    }
    merge(results)
}

fn merge(mut results: Vec<DrawingResult>) -> DrawingResult {
    if results.len() == 1 {
        return results.remove(0);
    }
    let format = results
        .iter()
        .find(|r| !r.points.is_empty())
        .or(results.first())
        .map_or(DrawingFormat::Tagtable, |r| r.format);
    let mut out = DrawingResult {
        format,
        points: Vec::new(),
        errors: Vec::new(),
        warnings: Vec::new(),
        spares: 0,
    };
    let mut seen = std::collections::HashSet::new();
    for r in results {
        out.spares += r.spares;
        out.warnings.extend(r.warnings);
        // A file with points makes "No I/O points" of another one a warning.
        out.errors.extend(r.errors);
        for p in r.points {
            if seen.insert(p.tag.to_uppercase()) {
                out.points.push(p);
            } else {
                out.warnings.push(Issue {
                    row: 0,
                    message: format!(
                        "Duplicate tag {} in {} skipped (first one kept)",
                        p.tag, p.reference.file
                    ),
                });
            }
        }
    }
    if !out.points.is_empty() {
        let (keep, soft): (Vec<_>, Vec<_>) = out
            .errors
            .into_iter()
            .partition(|e| e.message != "No I/O points found in the drawing");
        out.errors = keep;
        out.warnings.extend(soft);
    }
    out
}

/// Parses a text export: QElectroTech, AutomationML, OpenECraft JSON, a Siemens PLC tag table
/// (XML), else a table (CSV, text or SDF).
pub fn parse_text(file: &str, text: &str) -> DrawingResult {
    let name = file.to_lowercase();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if name.ends_with(".qet") {
        return qet::parse_qet(text, file);
    }
    let head = xml_root_name(text);
    if name.ends_with(".aml") || head.as_deref() == Some("CAEXFile") {
        return tags::parse_automation_ml(text, file);
    }
    if name.ends_with(".json") {
        return tags::parse_openecraft_json(text, file);
    }
    if head.as_deref() == Some("project") {
        return qet::parse_qet(text, file);
    }
    if head.as_deref() == Some("Document") && text.contains("SW.Tags.PlcTag") {
        return tags::parse_siemens_xml(text, file);
    }
    table::table_to_points(csv::parse_csv(text), file, None)
}

/// The first element's name, when the text is XML.
fn xml_root_name(text: &str) -> Option<String> {
    let mut rest = text.trim_start();
    if rest.starts_with("<?xml") {
        rest = rest[rest.find("?>")? + 2..].trim_start();
    }
    while rest.starts_with("<!--") {
        rest = rest[rest.find("-->")? + 3..].trim_start();
    }
    let rest = rest.strip_prefix('<')?;
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(rest.len());
    Some(rest[..end].to_owned())
}

/// The points as CSV (RFC 4180, CRLF), one row per point with where it is drawn.
pub fn to_csv(points: &[DrawingPoint]) -> String {
    let mut out = String::from(
        "tag,type,address,description,panel,range_lo,range_hi,unit,page,device,file,format\r\n",
    );
    for p in points {
        let num = |v: Option<f64>| v.map(rules::js_number_text).unwrap_or_default();
        let cells = [
            p.tag.clone(),
            p.point_type.as_str().to_owned(),
            p.address.clone(),
            p.description.clone(),
            p.panel.clone(),
            num(p.range_lo),
            num(p.range_hi),
            p.unit.clone(),
            p.reference.page.clone(),
            p.reference.device.clone(),
            p.reference.file.clone(),
            p.reference.format.label().to_owned(),
        ];
        let line: Vec<String> = cells.iter().map(|c| csv::quote(c)).collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf16_and_windows_1252() {
        let text = "Symbolic address;PLC address;Function text\nXS_1;%I1.0;Door switch\n";
        let mut bytes = vec![0xff, 0xfe];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let r = parse_text("plc.csv", &decode_text(&bytes));
        assert_eq!(r.points.len(), 1);
        assert_eq!(r.points[0].tag, "XS_1");
        assert_eq!(r.points[0].point_type, PointType::Di);
        assert_eq!(decode_text(&[b'g', b'r', 0xfc, b'n']), "grün");
    }

    #[test]
    fn hints_at_the_export_for_files_it_cant_read() {
        assert!(
            unsupported_file_hint("Plant.elk", b"")
                .is_some_and(|h| h.contains("Export assignment list"))
        );
        assert_eq!(
            unsupported_file_hint("x.dwg", b"AC1032").is_some(),
            !cfg!(feature = "dwg")
        );
        assert!(unsupported_file_hint("x.bin", b"\x00\x01\x02").is_some());
        assert!(unsupported_file_hint("x.csv", b"a;b").is_none());
        let r = read_file("Plant.zw1", b"7z");
        assert_eq!(r.points.len(), 0);
        assert!(r.errors[0].message.contains("EPLAN project file"));
    }

    #[test]
    fn writes_csv() {
        let r = parse_text(
            "plc.csv",
            "Symbolic address;PLC address;Function text\nXS_1;%I1.0;\"Door, left\"\n",
        );
        let csv = to_csv(&r.points);
        assert!(csv.starts_with("tag,type,address"));
        assert!(csv.contains("XS_1,DI,%I1.0,\"Door, left\""));
    }
}
