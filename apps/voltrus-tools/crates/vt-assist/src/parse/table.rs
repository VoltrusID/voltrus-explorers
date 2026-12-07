//! Register lists as tables (CSV or a spreadsheet): a Modbus client with one
//! point per row.
//!
//! First the columns are mapped ([`Mapping`]): deterministically here, when
//! the header row uses words this module knows (`Address`, `Register`,
//! `Name`, `Type`, `Unit`, `Scale`, `Function`, …). When it doesn't, the
//! model will map them later (through the console), but the rows are always
//! read by this code, so every number comes from the file.
//!
//! Register numbering is decided per column: when nearly every address is a
//! Modicon number (`40001`, `300001`) the area and the zero-based address come
//! from it; hex addresses and headers saying `offset` are taken as protocol
//! addresses; plain numbers are used as printed, at medium confidence, with a
//! note that they might be 1-based.

use std::io::Cursor;

use calamine::{Data, Reader, open_workbook_auto_from_rs};
use serde::{Deserialize, Serialize};
use vt_protocol::{
    Area, DataType, ModbusLink, ModbusMasterSpec, Protocol, RegisterBlock, SessionSpec, WordOrder,
};

use super::{ImportError, clip, count};
use crate::detect::{DocKind, decode_text};
use crate::proposal::{
    Change, Citation, Confidence, Coverage, Group, Item, ItemId, Locator, PointDraft, Proposal,
    Target,
};

/// One sheet's cells as text. Row `i` is row `i + 1` in the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    /// Empty for CSV.
    pub sheet: String,
    pub rows: Vec<Vec<String>>,
}

/// Which column holds what. Indexes into a row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    pub address: usize,
    #[serde(default)]
    pub name: Option<usize>,
    #[serde(default)]
    pub data_type: Option<usize>,
    #[serde(default)]
    pub unit: Option<usize>,
    #[serde(default)]
    pub scale: Option<usize>,
    /// Function code or register table (holding, input, coil, discrete).
    #[serde(default)]
    pub area: Option<usize>,
    /// Registers per value.
    #[serde(default)]
    pub words: Option<usize>,
    #[serde(default)]
    pub word_order: Option<usize>,
    /// The header calls the addresses offsets: zero-based.
    #[serde(default)]
    pub zero_based: bool,
}

/// How a column numbers its registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Numbering {
    /// Protocol addresses (hex, or a header that says offset).
    ZeroBased,
    /// `4xxxx` / `4xxxxx`: area and 1-based address in one number.
    Modicon,
    /// Plain numbers; used as printed.
    Unknown,
}

fn words(cell: &str) -> String {
    cell.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is(cell: &str, names: &[&str]) -> bool {
    names.contains(&cell)
}

/// Map a header row, if it names an address column and at least one of
/// name or type.
pub fn map_columns(header: &[String]) -> Option<Mapping> {
    let cells: Vec<String> = header.iter().map(|cell| words(cell)).collect();
    let find = |test: &dyn Fn(&str) -> bool| cells.iter().position(|cell| test(cell));
    let address = find(&|cell| {
        let other = ["type", "name", "description", "count", "length", "unit"]
            .iter()
            .any(|word| cell.split(' ').any(|part| part == *word));
        !other
            && [
                "address",
                "addr",
                "register",
                "reg",
                "offset",
                "modbus address",
                "register address",
                "start address",
                "register offset",
                "register no",
            ]
            .iter()
            .any(|name| cell.starts_with(&format!("{name} ")))
            || is(
                cell,
                &[
                    "address",
                    "addr",
                    "register",
                    "reg",
                    "register address",
                    "modbus address",
                    "start address",
                    "starting address",
                    "offset",
                    "register offset",
                    "address offset",
                    "protocol address",
                    "pdu address",
                    "reg no",
                    "register no",
                    "register number",
                    "address dec",
                    "address decimal",
                    "address hex",
                    "hex address",
                    "modbus register",
                ],
            )
    })?;
    let name = find(&|cell| {
        is(
            cell,
            &[
                "name",
                "description",
                "parameter",
                "parameter name",
                "tag",
                "tag name",
                "signal",
                "measurement",
                "variable",
                "point",
                "point name",
                "label",
                "register name",
                "object",
            ],
        )
    });
    let data_type = find(&|cell| {
        is(
            cell,
            &[
                "type",
                "data type",
                "datatype",
                "format",
                "data format",
                "value type",
            ],
        )
    });
    if name.is_none() && data_type.is_none() {
        return None;
    }
    let header_text = &cells[address];
    Some(Mapping {
        address,
        name,
        data_type,
        unit: find(&|cell| {
            is(
                cell,
                &["unit", "units", "uom", "eng unit", "engineering unit"],
            )
        }),
        scale: find(&|cell| {
            is(
                cell,
                &[
                    "scale",
                    "scaling",
                    "multiplier",
                    "factor",
                    "gain",
                    "scale factor",
                    "resolution",
                ],
            )
        }),
        area: find(&|cell| {
            is(
                cell,
                &[
                    "function",
                    "function code",
                    "fc",
                    "register type",
                    "table",
                    "area",
                    "object type",
                ],
            )
        }),
        words: find(&|cell| {
            is(
                cell,
                &[
                    "words",
                    "length",
                    "size",
                    "registers",
                    "no of registers",
                    "number of registers",
                    "count",
                    "quantity",
                ],
            )
        }),
        word_order: find(&|cell| is(cell, &["word order", "byte order", "endian", "endianness"])),
        zero_based: header_text.contains("offset")
            || header_text.contains("pdu")
            || header_text.contains("protocol"),
    })
}

/// Split one CSV line on `separator`, honouring double quotes.
pub fn split_row(line: &str, separator: char) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == separator && !quoted => cells.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    cells.push(cell);
    cells
}

/// The most common non-zero number of `separator` per line, and on how
/// many lines it occurs: a title line above the table doesn't hide it.
pub(crate) fn common_count(lines: &[&str], separator: char) -> (usize, usize) {
    let mut counts: Vec<usize> = lines
        .iter()
        .map(|line| line.matches(separator).count())
        .filter(|&n| n > 0)
        .collect();
    counts.sort_unstable();
    let mut best = (0, 0);
    for group in counts.chunk_by(|a, b| a == b) {
        if group.len() > best.1 || (group.len() == best.1 && group[0] > best.0) {
            best = (group[0], group.len());
        }
    }
    best
}

/// Rows of a CSV text; quoted cells may hold separators and line breaks.
pub fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(30)
        .collect();
    let separator = [',', ';', '\t', '|']
        .into_iter()
        .max_by_key(|&sep| {
            let (count, lines) = common_count(&lines, sep);
            (lines, count)
        })
        .unwrap_or(',');
    let mut rows = Vec::new();
    let mut pending = String::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        if !pending.is_empty() {
            pending.push('\n');
        }
        pending.push_str(line);
        // An odd number of quotes: the cell goes on to the next line.
        if pending.matches('"').count() % 2 == 1 {
            continue;
        }
        rows.push(split_row(&pending, separator));
        pending.clear();
    }
    if !pending.is_empty() {
        rows.push(split_row(&pending, separator));
    }
    rows
}

fn sheets(kind: DocKind, bytes: &[u8]) -> Result<Vec<Table>, ImportError> {
    if kind == DocKind::Csv {
        return Ok(vec![Table {
            sheet: String::new(),
            rows: csv_rows(&decode_text(bytes)),
        }]);
    }
    let mut workbook =
        open_workbook_auto_from_rs(Cursor::new(bytes.to_vec())).map_err(|error| {
            ImportError::Invalid {
                kind,
                message: error.to_string(),
            }
        })?;
    let names = workbook.sheet_names().clone();
    let mut tables = Vec::new();
    for name in names {
        let Ok(range) = workbook.worksheet_range(&name) else {
            continue;
        };
        // Rows keep their spreadsheet numbers: pad above the used range.
        let top = range.start().map_or(0, |(row, _)| row as usize);
        let left = range.start().map_or(0, |(_, col)| col as usize);
        let mut rows = vec![Vec::new(); top];
        for row in range.rows() {
            let mut cells = vec![String::new(); left];
            cells.extend(row.iter().map(cell_text));
            rows.push(cells);
        }
        tables.push(Table { sheet: name, rows });
    }
    Ok(tables)
}

fn cell_text(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(text) => text.clone(),
        Data::Float(value) if value.fract() == 0.0 && value.abs() < 1e15 => {
            format!("{}", *value as i64)
        }
        Data::Float(value) => value.to_string(),
        Data::Int(value) => value.to_string(),
        Data::Bool(value) => value.to_string(),
        other => other.to_string(),
    }
}

/// Where the header is, and how its columns map.
pub fn find_header(table: &Table) -> Option<(usize, Mapping)> {
    table
        .rows
        .iter()
        .take(25)
        .enumerate()
        .find_map(|(index, row)| map_columns(row).map(|mapping| (index, mapping)))
}

/// A number as printed: decimal, `0x0BB8` or `0BB8h`, with thousands
/// separators and spaces ignored. `hex` says whether it was hex.
fn parse_number(text: &str) -> Option<(u32, bool)> {
    let text: String = text
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | ',' | '_' | '\''))
        .collect();
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).ok().map(|n| (n, true));
    }
    if let Some(hex) = text.strip_suffix('h').or_else(|| text.strip_suffix('H')) {
        return u32::from_str_radix(hex, 16).ok().map(|n| (n, true));
    }
    text.parse().ok().map(|n| (n, false))
}

/// The area and zero-based address of a Modicon number, if it is one.
/// `digits` is how the number was printed (leading zeros count).
fn modicon(n: u32, digits: usize) -> Option<(Area, u16)> {
    let (scale, max) = if digits >= 6 {
        (100_000, 65_536)
    } else {
        (10_000, 9_999)
    };
    let prefix = n / scale;
    let rest = n % scale;
    if rest == 0 || rest > max {
        return None;
    }
    let area = match prefix {
        0 if digits >= 5 => Area::Coil,
        1 => Area::Discrete,
        3 => Area::Input,
        4 => Area::Holding,
        _ => return None,
    };
    u16::try_from(rest - 1).ok().map(|address| (area, address))
}

/// What a type cell says: a data type, a bit, or a type Tools can't read.
#[derive(Debug, PartialEq)]
enum TypeCell {
    Data(DataType, Option<&'static str>),
    Bit,
    Unsupported(&'static str),
    Unknown,
}

fn data_type(cell: &str) -> TypeCell {
    let text: String = cell
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    match text.as_str() {
        "" => TypeCell::Unknown,
        "u16" | "uint16" | "unsigned16" | "unsigned" | "uint" | "word" | "ushort"
        | "unsignedint" | "16bitunsigned" | "u" => TypeCell::Data(DataType::U16, None),
        "i16" | "int16" | "signed16" | "signed" | "int" | "short" | "sint16" | "16bitsigned"
        | "s16" | "integer" => TypeCell::Data(DataType::I16, None),
        "i32" | "int32" | "signed32" | "dint" | "long" | "sint32" | "32bitsigned" | "s32" => {
            TypeCell::Data(DataType::I32, None)
        }
        "u32" | "uint32" | "unsigned32" | "udint" | "dword" | "ulong" | "32bitunsigned" => {
            TypeCell::Data(DataType::U32, None)
        }
        "f32" | "float" | "float32" | "real" | "ieee754" | "ieeefloat" | "single" | "fl32" => {
            TypeCell::Data(DataType::F32, None)
        }
        "f64" | "float64" | "double" | "lreal" => TypeCell::Data(DataType::F64, None),
        "u64" | "uint64" | "ulint" | "unsigned64" | "qword" => TypeCell::Data(DataType::U64, None),
        "i64" | "int64" | "lint" | "signed64" => TypeCell::Data(DataType::I64, None),
        "bit" | "bool" | "boolean" | "coil" | "binary" | "digital" => TypeCell::Bit,
        "string" | "ascii" | "char" | "text" => {
            TypeCell::Unsupported("Text: Tools reads numbers only")
        }
        _ => TypeCell::Unknown,
    }
}

fn area_cell(cell: &str) -> Option<Area> {
    let text = words(cell);
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    Some(match compact.as_str() {
        "3" | "03" | "fc3" | "fc03" | "hr" | "holding" | "holdingregister" | "holdingregisters"
        | "4x" | "rw" | "16" | "06" | "6" => Area::Holding,
        "4" | "04" | "fc4" | "fc04" | "ir" | "input" | "inputregister" | "inputregisters"
        | "3x" => Area::Input,
        "1" | "01" | "fc1" | "fc01" | "coil" | "coils" | "0x" | "05" | "5" => Area::Coil,
        "2" | "02" | "fc2" | "fc02" | "di" | "discrete" | "discreteinput" | "discreteinputs"
        | "1x" => Area::Discrete,
        _ => return None,
    })
}

fn word_order_cell(cell: &str) -> Option<WordOrder> {
    let text: String = cell
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    Some(match text.as_str() {
        "abcd" | "big" | "bigendian" | "msw" | "highfirst" | "1234" => WordOrder::Big,
        "cdab" | "little" | "wordswap" | "wordswapped" | "lsw" | "lowfirst" | "3412" => {
            WordOrder::Little
        }
        "badc" | "byteswap" | "byteswapped" | "2143" => WordOrder::Swapped,
        "dcba" | "reversed" | "littleendian" | "4321" => WordOrder::Reversed,
        _ => return None,
    })
}

fn scale_cell(cell: &str) -> Option<f64> {
    let text = cell.trim().replace(',', ".");
    let text = text.trim_start_matches(['x', 'X', '×', '*']).trim();
    if let Some(divisor) = text.strip_prefix(['/', '÷']) {
        let divisor: f64 = divisor.trim().parse().ok()?;
        return (divisor != 0.0).then(|| 1.0 / divisor);
    }
    if let Some((top, bottom)) = text.split_once('/') {
        let (top, bottom): (f64, f64) = (top.trim().parse().ok()?, bottom.trim().parse().ok()?);
        return (bottom != 0.0).then(|| top / bottom);
    }
    text.parse().ok().filter(|scale: &f64| *scale != 0.0)
}

/// The column's numbering: Modicon when at least 80% of its numbers are.
fn numbering(table: &Table, header: usize, mapping: &Mapping) -> Numbering {
    if mapping.zero_based {
        return Numbering::ZeroBased;
    }
    let (mut total, mut modicon_like, mut hex) = (0, 0, 0);
    for row in table.rows.iter().skip(header + 1) {
        let Some(cell) = row.get(mapping.address) else {
            continue;
        };
        let Some((n, is_hex)) = parse_number(cell) else {
            continue;
        };
        total += 1;
        if is_hex {
            hex += 1;
        } else if modicon(n, cell.trim().len()).is_some() {
            modicon_like += 1;
        }
    }
    if total == 0 {
        Numbering::Unknown
    } else if hex * 2 > total {
        Numbering::ZeroBased
    } else if modicon_like * 5 >= total * 4 {
        Numbering::Modicon
    } else {
        Numbering::Unknown
    }
}

/// Points of every table with a recognised header, into `proposal`.
pub fn read(
    kind: DocKind,
    bytes: &[u8],
    stem: &str,
    proposal: &mut Proposal,
) -> Result<(), ImportError> {
    let tables = sheets(kind, bytes)?;
    let mapped: Vec<(&Table, usize, Mapping)> = tables
        .iter()
        .filter_map(|table| find_header(table).map(|(row, mapping)| (table, row, mapping)))
        .collect();
    if mapped.is_empty() {
        return Err(ImportError::NeedsModel {
            kind,
            reason: "Tools couldn't tell which column holds the register addresses".into(),
        });
    }
    fill(mapped, stem, proposal);
    Ok(())
}

/// The rows under each mapped header, as points of one new connection.
fn fill(mapped: Vec<(&Table, usize, Mapping)>, stem: &str, proposal: &mut Proposal) {
    let connection = ItemId(0);
    let mut items = vec![Item::new(
        connection,
        Change::NewConnection {
            name: stem.to_owned(),
            spec: SessionSpec::ModbusMaster(ModbusMasterSpec {
                link: ModbusLink::Tcp {
                    host: String::new(),
                    port: 502,
                },
                blocks: Vec::new(),
                ..ModbusMasterSpec::default()
            }),
            document_host: None,
        },
        Confidence::High,
    )];
    let mut skipped = 0;
    let mut unread = Vec::new();
    let mut rows = 0u32;
    let mut unknown_numbering = false;
    for (table, header, mapping) in mapped {
        let numbering = numbering(table, header, &mapping);
        unknown_numbering |= numbering == Numbering::Unknown;
        for (index, row) in table.rows.iter().enumerate().skip(header + 1) {
            if row.iter().all(|cell| cell.trim().is_empty()) {
                continue;
            }
            rows += 1;
            let id = ItemId(u32::try_from(items.len()).unwrap_or(u32::MAX));
            match row_item(row, &mapping, numbering, id, connection) {
                Some(item) => items.push(
                    item.cite(Citation {
                        doc: 0,
                        at: Locator::Sheet {
                            sheet: table.sheet.clone(),
                            row: u32::try_from(index + 1).unwrap_or(u32::MAX),
                        },
                        quote: clip(
                            &row.iter()
                                .map(|cell| cell.trim())
                                .filter(|cell| !cell.is_empty())
                                .collect::<Vec<_>>()
                                .join(" | "),
                            160,
                        ),
                    }),
                ),
                // Section titles, notes, rows without an address.
                None => {
                    skipped += 1;
                    unread.push(u32::try_from(index + 1).unwrap_or(u32::MAX));
                }
            }
        }
    }
    if skipped > 0 {
        proposal.notes.push(format!(
            "Skipped {} without a register address",
            count(skipped, "row")
        ));
    }
    if unknown_numbering {
        proposal.address_base = Some(0);
        proposal.notes.push(UNKNOWN_NUMBERING.into());
    }
    proposal.coverage = Some(Coverage {
        rows,
        read: rows.saturating_sub(u32::try_from(unread.len()).unwrap_or(u32::MAX)),
        unread,
    });
    proposal.groups.push(Group {
        title: stem.to_owned(),
        protocol: Some(Protocol::Modbus),
        items,
    });
}

const UNKNOWN_NUMBERING: &str = "The file doesn't say whether its register numbers start at 0 or 1: they are used as printed. If values look shifted by one register, choose 1";

// ---- tables Tools can't map: the assistant service maps the columns ----------------------------

/// Sample rows sent with the header when the assistant service maps the
/// columns: the rest of the file never leaves this computer.
pub const SAMPLE_ROWS: usize = 5;
/// Columns sent at most, and characters per cell.
const SEND_COLUMNS: usize = 40;
const SEND_CELL: usize = 80;

/// A register list whose header Tools couldn't map: the header and the few
/// rows the assistant service gets, and where they are in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmapped {
    /// Empty for CSV.
    pub sheet: String,
    /// Row index of the header (0 = the file's first row).
    pub header_row: usize,
    pub header: Vec<String>,
    pub sample: Vec<Vec<String>>,
}

impl Unmapped {
    /// The key of this header in the mapping cache: the same column names
    /// (case, spacing and punctuation aside) in the same order.
    pub fn signature(&self) -> String {
        header_signature(&self.header)
    }
}

/// The cache key of a header row (see [`Unmapped::signature`]).
pub fn header_signature(header: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for cell in header {
        hash.update(words(cell).as_bytes());
        hash.update([0x1f]);
    }
    let digest = hash.finalize();
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("h1:{hex}")
}

fn has_number(row: &[String]) -> bool {
    row.iter().any(|cell| parse_number(cell).is_some())
}

fn filled(row: &[String]) -> usize {
    row.iter().filter(|cell| !cell.trim().is_empty()).count()
}

fn send_cells(row: &[String], columns: usize) -> Vec<String> {
    row.iter()
        .take(columns)
        .map(|cell| clip(cell.trim(), SEND_CELL))
        .collect()
}

/// The table to have mapped, when no header in the file is recognised: in
/// the sheet with the most rows holding a number, the first row (of its
/// first 25) with two or more filled cells, one of them text, followed by
/// rows holding numbers. `None` when nothing looks like a table.
pub fn unmapped(kind: DocKind, bytes: &[u8]) -> Result<Option<Unmapped>, ImportError> {
    let tables = sheets(kind, bytes)?;
    let best = tables
        .iter()
        .filter_map(|table| {
            let header_row = table
                .rows
                .iter()
                .take(25)
                .enumerate()
                .position(|(index, row)| {
                    filled(row) >= 2
                        && row
                            .iter()
                            .any(|cell| !cell.trim().is_empty() && parse_number(cell).is_none())
                        && table
                            .rows
                            .iter()
                            .skip(index + 1)
                            .filter(|row| filled(row) > 0)
                            .take(SAMPLE_ROWS)
                            .any(|row| has_number(row))
                })?;
            let numbered = table
                .rows
                .iter()
                .skip(header_row + 1)
                .filter(|row| has_number(row))
                .count();
            Some((numbered, table, header_row))
        })
        .max_by_key(|(numbered, ..)| *numbered);
    let Some((_, table, header_row)) = best else {
        return Ok(None);
    };
    let header = &table.rows[header_row];
    // Up to the last filled header cell.
    let columns = header
        .iter()
        .rposition(|cell| !cell.trim().is_empty())
        .map_or(0, |last| last + 1)
        .min(SEND_COLUMNS);
    let sample = table
        .rows
        .iter()
        .skip(header_row + 1)
        .filter(|row| has_number(row))
        .take(SAMPLE_ROWS)
        .map(|row| send_cells(row, columns))
        .collect();
    Ok(Some(Unmapped {
        sheet: table.sheet.clone(),
        header_row,
        header: send_cells(header, columns),
        sample,
    }))
}

/// How the register numbers in a mapped column count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiNumbering {
    OneBased,
    ZeroBased,
    Unknown,
}

/// The assistant service's column mapping (`map_columns`), as Tools uses it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AiMapping {
    pub mapping: Mapping,
    /// Read/write access: shown in the review, not used.
    #[serde(default)]
    pub access: Option<usize>,
    pub numbering: AiNumbering,
    /// The device's word order, when the table says.
    #[serde(default)]
    pub word_order: Option<WordOrder>,
    /// The service's note for the engineer.
    #[serde(default)]
    pub notes: String,
}

impl AiMapping {
    /// The service's answer (`{ columns: { address, name, ... }, numbering,
    /// word_order, notes }`) for a header of `width` columns.
    pub fn from_answer(answer: &serde_json::Value, width: usize) -> Result<Self, String> {
        let column = |key: &str| {
            answer
                .pointer(&format!("/columns/{key}"))
                .and_then(serde_json::Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n < width)
        };
        let text = |key: &str| {
            answer
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
        };
        let Some(address) = column("address") else {
            return Err(
                "The assistant found no column of register addresses in this table.".into(),
            );
        };
        let numbering = match text("numbering") {
            "one_based" => AiNumbering::OneBased,
            "zero_based" => AiNumbering::ZeroBased,
            _ => AiNumbering::Unknown,
        };
        Ok(Self {
            mapping: Mapping {
                address,
                name: column("name").or_else(|| column("description")),
                data_type: column("type"),
                unit: column("unit"),
                scale: column("scale"),
                area: column("area"),
                words: column("words"),
                word_order: None,
                zero_based: numbering == AiNumbering::ZeroBased,
            },
            access: column("access"),
            numbering,
            word_order: crate::remote::word_order(Some(text("word_order"))),
            notes: clip(text("notes").trim(), 300),
        })
    }

    /// What each mapped column is, for the review: the field, the column's
    /// header and the first sample value.
    pub fn lines(&self, table: &Unmapped) -> Vec<(&'static str, String, String)> {
        let m = &self.mapping;
        [
            ("Address", Some(m.address)),
            ("Name", m.name),
            ("Type", m.data_type),
            ("Unit", m.unit),
            ("Scale", m.scale),
            ("Register table", m.area),
            ("Registers", m.words),
            ("Access", self.access),
        ]
        .into_iter()
        .filter_map(|(field, column)| {
            let column = column?;
            let header = table.header.get(column).cloned().unwrap_or_default();
            let example = table
                .sample
                .iter()
                .find_map(|row| {
                    row.get(column)
                        .filter(|cell| !cell.trim().is_empty())
                        .cloned()
                })
                .unwrap_or_default();
            Some((field, header, example))
        })
        .collect()
    }
}

/// `bytes` read with `ai`'s mapping of the table at `table` (a register
/// list whose header Tools couldn't map), into a proposal numbered `id`.
/// Every row is still read by this code: the model only named the columns.
pub fn import_mapped(
    name: &str,
    bytes: &[u8],
    id: crate::proposal::ProposalId,
    table: &Unmapped,
    ai: &AiMapping,
) -> Result<Proposal, ImportError> {
    let kind = crate::detect(name, bytes);
    if !matches!(kind, DocKind::Csv | DocKind::Spreadsheet) {
        return Err(ImportError::Unknown);
    }
    let tables = sheets(kind, bytes)?;
    let Some(sheet) = tables.iter().find(|sheet| sheet.sheet == table.sheet) else {
        return Err(ImportError::Empty { kind });
    };
    let mut proposal = Proposal::new(
        id,
        crate::proposal::ProposalOrigin::Model {
            call: "assist_map_columns".into(),
        },
    );
    proposal
        .sources
        .push(crate::proposal::DocRef::new(name, bytes, kind));
    let stem = super::stem(name);
    fill(
        vec![(sheet, table.header_row, ai.mapping.clone())],
        &stem,
        &mut proposal,
    );
    if ai.numbering == AiNumbering::OneBased && proposal.address_base == Some(0) {
        // Plain numbers the assistant read as starting at 1.
        crate::apply::set_address_base(&mut proposal, 1);
        proposal.notes.retain(|note| note != UNKNOWN_NUMBERING);
        proposal.notes.push(
            "The assistant read the register numbers as starting at 1. If values look shifted by one register, choose 0".into(),
        );
    }
    if let Some(order) = ai.word_order {
        for item in proposal.items_mut() {
            if let Change::NewConnection {
                spec: SessionSpec::ModbusMaster(spec),
                ..
            } = &mut item.change
            {
                spec.word_order = order;
            }
        }
    }
    if !ai.notes.is_empty() {
        proposal.notes.push(format!("The assistant: {}", ai.notes));
    }
    if !proposal
        .items()
        .any(|item| !matches!(item.change, Change::NewConnection { .. }))
    {
        return Err(ImportError::Empty { kind });
    }
    Ok(proposal)
}

fn row_item(
    row: &[String],
    mapping: &Mapping,
    numbering: Numbering,
    id: ItemId,
    connection: ItemId,
) -> Option<Item> {
    let cell = |col: Option<usize>| col.and_then(|col| row.get(col)).map_or("", |c| c.trim());
    let address_text = cell(Some(mapping.address));
    let (n, _) = parse_number(address_text)?;
    let mut notes: Vec<&str> = Vec::new();
    let mut confidence = Confidence::High;
    let (modicon_area, start) = match numbering {
        Numbering::Modicon => {
            let (area, address) = modicon(n, address_text.len())?;
            (Some(area), address)
        }
        Numbering::ZeroBased | Numbering::Unknown => (None, u16::try_from(n).ok()?),
    };
    if numbering == Numbering::Unknown {
        confidence = Confidence::Medium;
    }
    let type_cell = data_type(cell(mapping.data_type));
    let area = match (
        modicon_area,
        mapping.area.and_then(|col| area_cell(cell(Some(col)))),
    ) {
        (Some(area), _) | (None, Some(area)) => area,
        (None, None) if type_cell == TypeCell::Bit => Area::Coil,
        (None, None) => {
            notes.push("Register table not given: holding registers assumed");
            confidence = confidence.min(Confidence::Medium);
            Area::Holding
        }
    };
    let words_given = cell(mapping.words).parse::<u16>().ok();
    let mut unsupported = None;
    let data_type = match type_cell {
        TypeCell::Data(data_type, note) => {
            if let Some(note) = note {
                notes.push(note);
                confidence = confidence.min(Confidence::Medium);
            }
            data_type
        }
        TypeCell::Bit => DataType::U16,
        TypeCell::Unsupported(why) => {
            unsupported = Some(why);
            DataType::U16
        }
        TypeCell::Unknown => {
            confidence = confidence.min(Confidence::Medium);
            match words_given {
                Some(2) => {
                    notes.push("Type not given: 2 registers, read as Float32");
                    DataType::F32
                }
                Some(4) => {
                    notes.push("Type not given: 4 registers, read as Float64");
                    DataType::F64
                }
                _ => {
                    notes.push("Type not given: read as UInt16");
                    DataType::U16
                }
            }
        }
    };
    if let Some(given) = words_given
        && !area.is_bit()
        && unsupported.is_none()
        && given != data_type.words()
        && given > 0
    {
        notes.push("The register count doesn't match the type");
        confidence = Confidence::Low;
    }
    let name = match cell(mapping.name) {
        "" => format!("{} {}", area.short(), start),
        name => name.to_owned(),
    };
    let word_order = word_order_cell(cell(mapping.word_order));
    let block = RegisterBlock {
        name,
        area,
        start,
        count: 1,
        data_type,
        unit: cell(mapping.unit).to_owned(),
        scale: scale_cell(cell(mapping.scale)).unwrap_or(1.0),
        offset: 0.0,
    };
    block.end_address()?;
    let mut item = Item::new(
        id,
        Change::Point {
            target: Target::New { item: connection },
            point: PointDraft::Modbus {
                block,
                documented_address: Some(address_text.to_owned()),
                word_order,
            },
        },
        confidence,
    );
    if !notes.is_empty() {
        item = item.with_note(notes.join(". "));
    }
    if let Some(why) = unsupported {
        item = item.unsupported(why);
    }
    Some(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(cells: &[&str]) -> Vec<String> {
        cells.iter().map(|&cell| cell.to_owned()).collect()
    }

    #[test]
    fn maps_known_headers_only() {
        let mapping = map_columns(&strings(&[
            "Register Offset",
            "Description",
            "Data Type",
            "Units",
        ]))
        .unwrap();
        assert_eq!(
            (
                mapping.address,
                mapping.name,
                mapping.data_type,
                mapping.unit
            ),
            (0, Some(1), Some(2), Some(3))
        );
        assert!(mapping.zero_based);
        assert!(map_columns(&strings(&["Foo", "Bar"])).is_none());
        // An address alone isn't enough.
        assert!(map_columns(&strings(&["Address", "Notes"])).is_none());
    }

    #[test]
    fn numbers_and_cells() {
        assert_eq!(parse_number("40,001"), Some((40001, false)));
        assert_eq!(parse_number("0x0BB8"), Some((3000, true)));
        assert_eq!(parse_number("0BB8h"), Some((3000, true)));
        assert_eq!(modicon(40001, 5), Some((Area::Holding, 0)));
        assert_eq!(modicon(300_101, 6), Some((Area::Input, 100)));
        assert_eq!(modicon(1, 5), Some((Area::Coil, 0)));
        assert_eq!(modicon(3000, 4), None);
        assert_eq!(modicon(40000, 5), None);
        assert_eq!(scale_cell("/10"), Some(0.1));
        assert_eq!(scale_cell("x0,01"), Some(0.01));
        assert_eq!(scale_cell("1/100"), Some(0.01));
        assert_eq!(word_order_cell("CD AB"), Some(WordOrder::Little));
        assert_eq!(area_cell("FC 04"), Some(Area::Input));
        assert_eq!(data_type("IEEE-754"), TypeCell::Data(DataType::F32, None));
        assert_eq!(data_type("UINT64"), TypeCell::Data(DataType::U64, None));
        assert!(matches!(data_type("STRING"), TypeCell::Unsupported(_)));
        assert_eq!(word_order_cell("DC BA"), Some(WordOrder::Reversed));
    }

    #[test]
    fn csv_with_quotes_and_separators() {
        let rows = csv_rows("a;b;c\n1;\"x;y\";\"two\nlines\"\n2;\"say \"\"hi\"\"\";3\n");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1], strings(&["1", "x;y", "two\nlines"]));
        assert_eq!(rows[2][1], "say \"hi\"");
    }

    const GERMAN: &str = "Registerliste XYZ\nNr.;Bezeichnung;Datentyp;Einheit;Faktor;Zugriff\n30001;Spannung L1;FLOAT;V;1;R\n30003;Spannung L2;FLOAT;V;1;R\n;Sollwerte;;;;\n40001;Sollwert;UINT;%;0.1;RW\n";

    fn german_answer() -> serde_json::Value {
        serde_json::json!({
            "mode": "map_columns",
            "columns": { "address": 0, "name": 1, "type": 2, "unit": 3, "scale": 4, "access": 5, "words": null, "area": null, "description": null },
            "numbering": "one_based",
            "word_order": "swapped",
            "notes": "German headers; 3xxxx and 4xxxx numbers."
        })
    }

    #[test]
    fn an_unknown_header_goes_out_with_a_few_rows_only() {
        let bytes = GERMAN.as_bytes();
        assert!(matches!(
            crate::import("liste.csv", bytes, crate::ProposalId(1)),
            Err(ImportError::NeedsModel { .. })
        ));
        let table = unmapped(DocKind::Csv, bytes).unwrap().unwrap();
        assert_eq!(table.header_row, 1);
        assert_eq!(table.header[0], "Nr.");
        assert_eq!(table.header.len(), 6);
        // The section title has no number: not a sample.
        assert_eq!(table.sample.len(), 3);
        assert_eq!(table.sample[2][1], "Sollwert");
        // Case, spacing and punctuation don't change the signature; order does.
        assert_eq!(
            table.signature(),
            header_signature(&strings(&[
                "NR",
                " bezeichnung",
                "DATENTYP",
                "einheit",
                "Faktor",
                "zugriff"
            ]))
        );
        assert_ne!(
            table.signature(),
            header_signature(&strings(&[
                "Bezeichnung",
                "Nr.",
                "Datentyp",
                "Einheit",
                "Faktor",
                "Zugriff"
            ]))
        );
        // Nothing table-like: nothing to send.
        assert_eq!(
            unmapped(DocKind::Csv, b"just a note\nand another").unwrap(),
            None
        );
        // Many rows: still five samples.
        let long: String = std::iter::once("Nr.;Bezeichnung\n".to_owned())
            .chain((0..100).map(|i| format!("{i};Wert {i}\n")))
            .collect();
        assert_eq!(
            unmapped(DocKind::Csv, long.as_bytes())
                .unwrap()
                .unwrap()
                .sample
                .len(),
            SAMPLE_ROWS
        );
    }

    #[test]
    fn the_assistants_mapping_reads_every_row_here() {
        let bytes = GERMAN.as_bytes();
        let table = unmapped(DocKind::Csv, bytes).unwrap().unwrap();
        let ai = AiMapping::from_answer(&german_answer(), table.header.len()).unwrap();
        assert_eq!(ai.access, Some(5));
        assert_eq!(ai.word_order, Some(WordOrder::Little));
        let lines = ai.lines(&table);
        assert_eq!(lines[0], ("Address", "Nr.".to_owned(), "30001".to_owned()));
        assert!(
            lines
                .iter()
                .any(|(field, header, _)| *field == "Access" && header == "Zugriff")
        );

        let proposal =
            import_mapped("liste.csv", bytes, crate::ProposalId(2), &table, &ai).unwrap();
        assert!(matches!(
            proposal.origin,
            crate::ProposalOrigin::Model { .. }
        ));
        let blocks: Vec<RegisterBlock> = proposal
            .items()
            .filter_map(|item| match &item.change {
                Change::Point {
                    point: PointDraft::Modbus { block, .. },
                    ..
                } => Some(block.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(blocks.len(), 3);
        // Modicon numbers: the area and the zero-based address come from the number.
        assert_eq!(
            (blocks[0].area, blocks[0].start, blocks[0].data_type),
            (Area::Input, 0, DataType::F32)
        );
        assert_eq!(
            (blocks[2].area, blocks[2].start, blocks[2].scale),
            (Area::Holding, 0, 0.1)
        );
        let spec = proposal.items().find_map(|item| match &item.change {
            Change::NewConnection {
                spec: SessionSpec::ModbusMaster(spec),
                ..
            } => Some(spec.word_order),
            _ => None,
        });
        assert_eq!(spec, Some(WordOrder::Little));
        assert!(
            proposal
                .notes
                .iter()
                .any(|note| note.contains("German headers"))
        );
    }

    #[test]
    fn plain_numbers_the_assistant_reads_as_one_based_shift_down() {
        let bytes = b"Nr.;Bezeichnung\n100;A\n102;B\n";
        let table = unmapped(DocKind::Csv, bytes).unwrap().unwrap();
        let answer = serde_json::json!({ "columns": { "address": 0, "name": 1 }, "numbering": "one_based", "word_order": "unknown", "notes": "" });
        let ai = AiMapping::from_answer(&answer, table.header.len()).unwrap();
        let proposal = import_mapped("x.csv", bytes, crate::ProposalId(3), &table, &ai).unwrap();
        assert_eq!(proposal.address_base, Some(1));
        let starts: Vec<u16> = proposal
            .items()
            .filter_map(|item| match &item.change {
                Change::Point {
                    point: PointDraft::Modbus { block, .. },
                    ..
                } => Some(block.start),
                _ => None,
            })
            .collect();
        assert_eq!(starts, [99, 101]);
        assert!(!proposal.notes.iter().any(|note| note == UNKNOWN_NUMBERING));
        // No address column, or one outside the header: refused.
        let none = serde_json::json!({ "columns": { "address": null, "name": 1 } });
        assert!(AiMapping::from_answer(&none, 2).is_err());
        let outside = serde_json::json!({ "columns": { "address": 7 } });
        assert!(AiMapping::from_answer(&outside, 2).is_err());
    }
}
