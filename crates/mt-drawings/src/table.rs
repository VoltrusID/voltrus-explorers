//! Tables: EPLAN PLC exports and assignment lists, AutoCAD Electrical PLC I/O spreadsheets and
//! reports, PLC tag tables (CSV, text, SDF, or the rows of an Excel sheet).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::rules::{
    is_spare, page_location, split_device_tag, starts_with_device, strip_device_prefix,
    type_from_address,
};
use crate::{Collector, DrawingFormat, DrawingResult, Fields};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Col {
    Symbol,
    Device,
    Address,
    Description,
    DataType,
    IoType,
    Direction,
    Channel,
    Page,
    Location,
    Rack,
    Slot,
    Card,
    Desc1,
    Desc2,
    Desc3,
    Desc4,
    Desc5,
    AcadeTag,
    AcadeModule,
    Term,
    Range,
    Lo,
    Hi,
    Unit,
}

/// Names tried in order: the first listed name found in the header wins. EPLAN's qualifiers
/// ("(automatic)", "(identifying)" ...) are dropped before matching.
const ALIASES: &[(Col, &[&str])] = &[
    (
        Col::Symbol,
        &[
            "symbolic address",
            "symbolische adresse",
            "symbol",
            "symbol name",
            "symbolname",
            "name",
            "tag",
            "tag name",
            "tagname",
            "variable",
            "variable name",
            "signal",
            "signal name",
        ],
    ),
    (
        Col::Device,
        &[
            "device tag full",
            "full device tag",
            "full dt",
            "dt full",
            "vollständiges bmk",
            "bmk vollständig",
            "device tag",
            "dt",
            "visible dt",
            "displayed dt",
            "bmk",
            "sichtbares bmk",
            "betriebsmittelkennzeichen",
            "device",
            "connected device",
            "connected",
        ],
    ),
    (
        Col::Address,
        &[
            "plc address",
            "sps adresse",
            "sps-adresse",
            "address",
            "addr",
            "adresse",
            "logical address",
            "io address",
            "i/o address",
            "absolute address",
            "plc i/o address",
            "e/a adresse",
        ],
    ),
    (
        Col::Description,
        &[
            "function text",
            "funktionstext",
            "comment",
            "kommentar",
            "description",
            "beschreibung",
            "desc",
            "function",
        ],
    ),
    (
        Col::DataType,
        &[
            "data type",
            "datentyp",
            "datatype",
            "plc data type",
            "dt plc",
        ],
    ),
    (
        Col::IoType,
        &[
            "io type",
            "i/o type",
            "signal type",
            "signaltyp",
            "point type",
            "type",
            "typ",
            "kind",
        ],
    ),
    (
        Col::Direction,
        &[
            "direction",
            "io direction",
            "signal direction",
            "input/output",
            "e/a",
            "richtung",
        ],
    ),
    (
        Col::Channel,
        &[
            "channel designation",
            "kanalbezeichnung",
            "channel",
            "kanal",
            "connection point designation",
            "anschlussbezeichnung",
        ],
    ),
    (
        Col::Page,
        &[
            "page",
            "page name",
            "seite",
            "seitenname",
            "sheet",
            "blatt",
            "sheet no",
            "sh",
            "dwgix",
            "dwgnam",
            "shdwgnam",
            "drawing",
            "zeichnung",
            "folio",
        ],
    ),
    (
        Col::Location,
        &[
            "location",
            "loc",
            "ort",
            "mounting location",
            "einbauort",
            "cabinet",
            "panel",
            "schaltschrank",
        ],
    ),
    (
        Col::Rack,
        &[
            "rack",
            "baugruppenträger",
            "plc rack",
            "plc card is placed on rack id",
        ],
    ),
    (
        Col::Slot,
        &[
            "slot",
            "steckplatz",
            "plc slot",
            "position / (slot / module)",
            "an position / steckplatz",
        ],
    ),
    (
        Col::Card,
        &[
            "plc card name",
            "sps karte",
            "sps-karte",
            "card",
            "module",
            "plc card",
            "baugruppe",
        ],
    ),
    (Col::Desc1, &["desc1", "desca"]),
    (Col::Desc2, &["desc2", "descb"]),
    (Col::Desc3, &["desc3", "descc"]),
    (Col::Desc4, &["desc4", "descd"]),
    (Col::Desc5, &["desc5", "desce"]),
    (Col::AcadeTag, &[]),
    (Col::AcadeModule, &[]),
    (Col::Term, &[]),
    (
        Col::Range,
        &["range", "messbereich", "measuring range", "span", "scale"],
    ),
    (Col::Lo, &["min", "range min", "range lo", "eu min", "lrv"]),
    (Col::Hi, &["max", "range max", "range hi", "eu max", "urv"]),
    (Col::Unit, &["unit", "einheit", "eu", "engineering unit"]),
];

const EPLAN_HEADERS: &[&str] = &[
    "symbolic address",
    "symbolische adresse",
    "sps adresse",
    "sps-adresse",
    "funktionstext",
    "function text",
    "bmk",
    "dt",
    "device tag",
    "plc address",
    "kanalbezeichnung",
    "channel designation",
    "sichtbares bmk",
    "vollständiges bmk",
];

fn re(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

static QUALIFIER: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"\s*\((automatic|automatisch|identifying|identifizierend|indirect|indirekt|full|vollständig|complete)\)",
    )
});
static UNDERSCORE_DOT: LazyLock<Regex> = LazyLock::new(|| re(r"[_.]+"));
static BLANKS: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));
static ACADE_DESC: LazyLock<Regex> = LazyLock::new(|| re(r"^desc[1-5a-e]$"));
static ACADE_DEVICE: LazyLock<Regex> = LazyLock::new(|| re(r"^d([1-9])(tag|blk|loc|desc)$"));
static ACADE_KEYWORD: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^(spacer|break|skip|new_?dwg|new_?col(umn)?|new_?sheet|new_?module)$")
});
static ACADE_TERMINAL_BLOCK: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[HV]T\d"));
static PADDED_ADDRESS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^%?[A-Z]{1,3}\s+\d+(\.\d+)?$"));
static SDF_LABEL: LazyLock<Regex> = LazyLock::new(|| re(r"^([A-Za-z][A-Za-z ]{1,30}):"));
static TAG_CHARS: LazyLock<Regex> = LazyLock::new(|| re(r"[\d_\-]"));

/// A header cell as matched: lower case, qualifiers and `_`/`.` dropped, blanks collapsed.
fn header_name(cell: &str) -> String {
    let s = cell.to_lowercase();
    let s = QUALIFIER.replace_all(&s, " ");
    let s = UNDERSCORE_DOT.replace_all(&s, " ");
    let s = BLANKS.replace_all(&s, " ");
    let s = s.strip_suffix(':').unwrap_or(&s);
    s.trim().to_owned()
}

#[derive(Default, Clone, Copy)]
struct ChainEntry {
    tag: Option<usize>,
    blk: Option<usize>,
    loc: Option<usize>,
}

struct TableMap {
    map: HashMap<Col, usize>,
    /// AutoCAD Electrical's device chain D1TAG/D1BLK/D1LOC ... D6, by its number.
    chain: BTreeMap<u32, ChainEntry>,
    format: DrawingFormat,
}

fn map_table(header: &[String]) -> Option<TableMap> {
    let cells: Vec<String> = header.iter().map(|c| header_name(c)).collect();
    let acade = cells.iter().any(|c| ACADE_DESC.is_match(c)) || cells.iter().any(|c| c == "addr");
    let mut map = HashMap::new();
    let mut used = HashSet::new();
    let take = |map: &mut HashMap<Col, usize>, used: &mut HashSet<usize>, col, names: &[&str]| {
        for name in names {
            if let Some(i) = cells
                .iter()
                .enumerate()
                .position(|(idx, c)| !used.contains(&idx) && c == name)
            {
                map.insert(col, i);
                used.insert(i);
                return;
            }
        }
    };
    let mut chain: BTreeMap<u32, ChainEntry> = BTreeMap::new();
    if acade {
        // The "PLC I/O Address and Descriptions" report: TAGNAME is the PLC module, TERM its
        // pin. The PLC I/O Utility spreadsheet: R/G/S rack/group/slot, D1TAG ... D6LOC the
        // devices wired to the point.
        take(&mut map, &mut used, Col::AcadeModule, &["tagname"]);
        take(
            &mut map,
            &mut used,
            Col::AcadeTag,
            &["tag", "comp tag", "component tag"],
        );
        take(&mut map, &mut used, Col::Term, &["term"]);
        take(&mut map, &mut used, Col::Rack, &["r"]);
        take(&mut map, &mut used, Col::Slot, &["s"]);
        for (idx, c) in cells.iter().enumerate() {
            let Some(m) = ACADE_DEVICE.captures(c) else {
                continue;
            };
            if &m[2] == "desc" {
                continue;
            }
            let n: u32 = m[1].parse().unwrap_or(0);
            let entry = chain.entry(n).or_default();
            match &m[2] {
                "tag" => entry.tag = Some(idx),
                "blk" => entry.blk = Some(idx),
                _ => entry.loc = Some(idx),
            }
            used.insert(idx);
        }
    }
    for (col, names) in ALIASES {
        if !map.contains_key(col) {
            take(&mut map, &mut used, *col, names);
        }
    }
    if !map.contains_key(&Col::Address) {
        return None;
    }
    let named = [
        Col::Symbol,
        Col::Device,
        Col::Description,
        Col::Desc1,
        Col::AcadeTag,
    ];
    if named.iter().all(|c| !map.contains_key(c)) && chain.is_empty() {
        return None;
    }
    let eplan = cells.iter().any(|c| EPLAN_HEADERS.contains(&c.as_str()));
    let format = if acade {
        DrawingFormat::Acade
    } else if eplan {
        DrawingFormat::Eplan
    } else {
        DrawingFormat::Tagtable
    };
    Some(TableMap { map, chain, format })
}

fn looks_like_tag(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && !t.chars().any(char::is_whitespace) && t.chars().count() <= 40
}

/// Addresses written with padding (`I       0.0` in STEP 7 SDF) → `I0.0`.
fn compact_address(a: &str) -> String {
    if PADDED_ADDRESS.is_match(a.trim()) {
        a.chars().filter(|c| !c.is_whitespace()).collect()
    } else {
        a.trim().to_owned()
    }
}

/// A headerless STEP 7 symbol table (SDF: symbol, address, data type, comment), as EPLAN's
/// "Export assignment list" writes it. Some export schemes prefix each field with its label.
fn sdf_rows(rows: &[Vec<String>]) -> Option<Vec<Vec<String>>> {
    let body: Vec<&Vec<String>> = rows.iter().filter(|r| r.len() == 4).collect();
    if (body.len() as f64) < f64::max(1.0, rows.len() as f64 * 0.8) {
        return None;
    }
    let labels: Vec<Option<String>> = (0..4)
        .map(|col| {
            let label = SDF_LABEL
                .captures(&body[0][col])?
                .get(1)?
                .as_str()
                .to_owned();
            let prefix = format!("{label}:");
            body.iter()
                .all(|r| r[col].starts_with(&prefix))
                .then_some(label)
        })
        .collect();
    let clean: Vec<Vec<String>> = body
        .iter()
        .map(|r| {
            r.iter()
                .enumerate()
                .map(|(col, v)| match &labels[col] {
                    Some(label) => v[label.len() + 1..].trim().to_owned(),
                    None => v.trim().to_owned(),
                })
                .collect()
        })
        .collect();
    let addresses = clean
        .iter()
        .filter(|r| type_from_address(&r[1]).is_some())
        .count();
    if (addresses as f64) < clean.len() as f64 * 0.8 {
        return None;
    }
    let mut out = vec![vec![
        "Symbol".to_owned(),
        "Address".to_owned(),
        "Data type".to_owned(),
        "Comment".to_owned(),
    ]];
    out.extend(clean);
    Some(out)
}

/// Rows of a PLC assignment table (the first rows may be a title block) → points.
pub fn table_to_points(
    rows: Vec<Vec<String>>,
    file: &str,
    forced: Option<DrawingFormat>,
) -> DrawingResult {
    let mut rows: Vec<Vec<String>> = rows
        .into_iter()
        .filter(|r| r.iter().any(|c| !c.trim().is_empty()))
        .collect();
    let mut header = rows.iter().take(15).position(|r| map_table(r).is_some());
    let mut sdf = false;
    if header.is_none()
        && let Some(s) = sdf_rows(&rows)
    {
        rows = s;
        header = Some(0);
        sdf = true;
    }
    let Some(header) = header else {
        let mut c = Collector::new(file, forced.unwrap_or(DrawingFormat::Tagtable));
        c.error(
            0,
            "No header row with a PLC address column and a tag, device or description column \
             in the first 15 rows",
        );
        return c.result();
    };
    let Some(TableMap {
        map,
        chain,
        format: detected,
    }) = map_table(&rows[header])
    else {
        return Collector::new(file, DrawingFormat::Tagtable).result();
    };
    let format = forced.unwrap_or(if sdf { DrawingFormat::Eplan } else { detected });
    let mut out = Collector::new(file, format);
    let cell = |r: &[String], col: Col| -> String {
        map.get(&col)
            .and_then(|&i| r.get(i))
            .map(|c| c.trim().to_owned())
            .unwrap_or_default()
    };
    let at = |r: &[String], i: Option<usize>| -> String {
        i.and_then(|i| r.get(i))
            .map(|c| c.trim().to_owned())
            .unwrap_or_default()
    };
    let mut address_tags = 0;
    let mut seen_tags = HashSet::new();
    for (i, r) in rows.iter().enumerate().skip(header + 1) {
        let line = if sdf { i } else { i + 1 };
        let mut address = compact_address(&cell(r, Col::Address));
        if ACADE_KEYWORD.is_match(&address) {
            continue;
        }
        let channel = cell(r, Col::Channel);
        if address.is_empty() && !channel.is_empty() {
            address = channel;
        }
        let device_full = cell(r, Col::Device);
        let (location, device) = split_device_tag(&device_full);
        let mut symbol = cell(r, Col::Symbol);
        let mut description = cell(r, Col::Description);
        let mut device_ref = device_full.clone();
        let mut device_panel = String::new();
        if format == DrawingFormat::Acade {
            // The field device: the first device of the chain that is not a terminal (D2TAG
            // HS100BR after D1TAG TB1), else TAG.
            let mut chain_tag = String::new();
            for entry in chain.values() {
                let tag = at(r, entry.tag);
                if !tag.is_empty() && !ACADE_TERMINAL_BLOCK.is_match(&at(r, entry.blk)) {
                    chain_tag = tag;
                    device_panel = at(r, entry.loc);
                    break;
                }
            }
            let d1 = cell(r, Col::Desc1);
            let rest: Vec<String> = [Col::Desc2, Col::Desc3, Col::Desc4, Col::Desc5]
                .iter()
                .map(|c| cell(r, *c))
                .filter(|s| !s.is_empty())
                .collect();
            let acade_tag = if chain_tag.is_empty() {
                cell(r, Col::AcadeTag)
            } else {
                chain_tag
            };
            let all_descs = || {
                std::iter::once(d1.clone())
                    .chain(rest.iter().cloned())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            if symbol.is_empty() && !acade_tag.is_empty() {
                symbol = acade_tag.clone();
                if description.is_empty() {
                    description = all_descs();
                }
            } else if symbol.is_empty() && looks_like_tag(&d1) && TAG_CHARS.is_match(&d1) {
                symbol = d1.clone();
                if description.is_empty() {
                    description = rest.join(" ");
                }
            } else if description.is_empty() {
                description = all_descs();
            }
            let module_tag = cell(r, Col::AcadeModule);
            let term = cell(r, Col::Term);
            if device_ref.is_empty() {
                let first = if !acade_tag.is_empty() {
                    acade_tag.clone()
                } else if symbol == d1 {
                    d1.clone()
                } else {
                    String::new()
                };
                let module = if module_tag.is_empty() {
                    String::new()
                } else if term.is_empty() {
                    module_tag.clone()
                } else {
                    format!("{module_tag}:{term}")
                };
                device_ref = [first, module]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" → ");
            }
            if address.is_empty() {
                continue; // AutoCAD Electrical numbers the module's other rows itself
            }
        }
        if !description.is_empty() && starts_with_device(&description) {
            let (dev, text) = strip_device_prefix(&description);
            description = text;
            if device_ref.is_empty() {
                device_ref = dev;
            }
        }
        if address.is_empty() && symbol.is_empty() {
            continue; // an empty or heading row
        }
        if is_spare(&[&symbol, &description])
            || (symbol.is_empty() && device.is_empty() && description.is_empty())
        {
            out.spares += 1;
            continue;
        }
        // Location only: the device tag's `+` segment, the field device's location (ACADE
        // DnLOC), a location column, the page's `+` segment. Never the installation, the
        // plant, a rack, slot or card.
        let page = cell(r, Col::Page);
        let panel = [
            location.clone(),
            device_panel.clone(),
            cell(r, Col::Location),
            page_location(&page),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default();
        let mut tag = [symbol.clone(), device.clone(), address.clone()]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        if symbol.is_empty() && device.is_empty() {
            address_tags += 1;
        } else if format == DrawingFormat::Acade
            && seen_tags.contains(&tag.to_uppercase())
            && !address.is_empty()
        {
            // One field device on two points (a valve with two coils): the later ones by address.
            out.warn(
                line,
                format!(
                    "{tag} is wired to more than one point: {address} takes its address as the tag"
                ),
            );
            tag = address.clone();
        }
        seen_tags.insert(tag.to_uppercase());
        let device_text = if device_ref.is_empty() {
            cell(r, Col::Card)
        } else {
            device_ref
        };
        out.add(
            line,
            Fields {
                tag: &tag,
                description: &description,
                type_col: &cell(r, Col::IoType),
                address: &address,
                data_type: &cell(r, Col::DataType),
                direction: &cell(r, Col::Direction),
                panel: &panel,
                page: &page,
                device: &device_text,
                range: &cell(r, Col::Range),
                lo: &cell(r, Col::Lo),
                hi: &cell(r, Col::Hi),
                unit: &cell(r, Col::Unit),
                ..Fields::default()
            },
        );
    }
    if address_tags > 0 {
        out.warn(
            0,
            format!(
                "{address_tags} row(s) have no symbol or device tag: the PLC address is used as \
                 the tag"
            ),
        );
    }
    out.result()
}

#[cfg(test)]
mod tests {
    use crate::{PointType, parse_text};

    #[test]
    fn panel_is_a_location_only() {
        let acade = "ADDR,DESC1,TAG,INST,RACK,SLOT\nI:1/0,START_PB,PB101,LEAN_STARTER,0,1\n";
        let p = &parse_text("a.csv", acade).points[0];
        assert_eq!((p.tag.as_str(), p.panel.as_str()), ("PB101", ""));
        let acade = "ADDR,DESC1,TAG,INST,LOC\nI:1/0,START_PB,PB101,LEAN_STARTER,PNL1\n";
        assert_eq!(parse_text("a.csv", acade).points[0].panel, "PNL1");
        let eplan = "Symbolic address;PLC address;Function text;Page;PLC card name\n\
                     START_PB;%I0.0;Start;=LAB/3;-A1\nSTOP_PB;%I0.1;Stop;=LAB+CAB1/3;-A1\n";
        let ps = parse_text("e.csv", eplan).points;
        assert_eq!(ps[0].panel, "");
        assert_eq!(ps[1].panel, "CAB1");
        assert_eq!(ps[0].reference.device, "-A1");
    }

    #[test]
    fn reads_labelled_sdf_rows_with_blank_symbols() {
        let text = "\"Symbolic Address:                        \",\"Address:I       0.0 \",\"Data type:BOOL      \",\"Function Text:Door closed\"\n\
                    \"Symbolic Address:                        \",\"Address:IW      4   \",\"Data type:WORD      \",\"Function Text:SPARE\"";
        let r = parse_text("Assignment_lists.SDF", text);
        assert_eq!(r.points.len(), 1);
        let p = &r.points[0];
        assert_eq!(
            (
                p.tag.as_str(),
                p.point_type,
                p.address.as_str(),
                p.description.as_str()
            ),
            ("I0.0", PointType::Di, "I0.0", "Door closed")
        );
        assert_eq!(r.spares, 1);
    }

    #[test]
    fn maps_eplan_dialog_columns_and_prefers_the_full_device_tag() {
        let head = "PLC address\tData type\tSymbolic address (automatic)\tFunction text (automatic)\tDT (identifying)\tChannel designation\tPosition / (slot / module) (indirect)\tPLC card is placed on rack ID (indirect)";
        let r = parse_text(
            "al.txt",
            &format!("{head}\n%IW64\tINT\tTank_level\tTank level\t=LAB+TANK-B1\tAI 0\t3\t0\n"),
        );
        let p = &r.points[0];
        assert_eq!(
            (p.tag.as_str(), p.point_type, p.panel.as_str()),
            ("Tank_level", PointType::Ai, "TANK")
        );
        let text = "Symbolische Adresse\t\tAdresse\t\tFunktionstext\tSichtbares BMK\tVollständiges BMK\nB1_Fuellstand\t\tPEW138\t\tFüllstand\t-B1\t=U4+E2-B1\n";
        let p = &parse_text("al.txt", text).points[0];
        assert_eq!(
            (
                p.tag.as_str(),
                p.panel.as_str(),
                p.reference.device.as_str()
            ),
            ("B1_Fuellstand", "E2", "=U4+E2-B1")
        );
    }

    #[test]
    fn explains_a_table_it_cant_read() {
        let r = parse_text("x.csv", "Foo;Bar\n1;2");
        assert!(r.errors[0].message.starts_with("No header row"));
    }
}
