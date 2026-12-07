//! A PDF manual read by the assistant service (`POST
//! /api/connect/ai/assist/extract`, mode `pdf_rows`): its register rows
//! into a proposal, checked again here.
//!
//! The service returns each row with its page and the quoted line, plus the
//! exact text of every page it read. The quote check runs again on this
//! computer ([`crate::verify::verify_quotes`]): a row whose quote isn't on
//! its page is dropped, whatever the service said. Rows from scanned pages
//! (`verified: false`) are kept unticked at low confidence. Addresses come
//! from the service's code (`address`, computed from the printed `register`
//! and the numbering); when the manual doesn't say how it numbers, the
//! review offers the 0 / 1 choice.

use serde::Deserialize;
use vt_protocol::{
    Area, DataType, ModbusLink, ModbusMasterSpec, Protocol, RegisterBlock, SessionSpec, WordOrder,
};

use crate::detect::DocKind;
use crate::proposal::{
    Change, Citation, Confidence, Coverage, DocRef, Group, Item, ItemId, Locator, PointDraft,
    Proposal, ProposalId, ProposalOrigin, Target,
};
use crate::verify::{PageText, verify_quotes};

/// The largest PDF the app sends: the service's limit (`KB_DOC_MAX_BYTES`,
/// 24 MB). It goes as the raw request body, not base64.
pub const MAX_PDF_BYTES: usize = 24 * 1024 * 1024;

#[derive(Debug, Default, Deserialize)]
struct Device {
    #[serde(default)]
    manufacturer: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    word_order: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Row {
    page: u32,
    #[serde(default)]
    quote: String,
    #[serde(default)]
    register: Option<Value>,
    address: u32,
    #[serde(default)]
    area: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    printed_type: Option<String>,
    #[serde(rename = "type", default)]
    data_type: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    scale: Option<f64>,
    #[serde(default = "yes")]
    verified: bool,
    #[serde(default)]
    confidence: Option<String>,
    #[serde(default)]
    numbering_assumed: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct Page {
    n: u32,
    #[serde(default)]
    text: String,
}

#[derive(Debug, Default, Deserialize)]
struct Dropped {
    #[serde(default)]
    unverified_quote: u32,
    #[serde(default)]
    wrong_page: u32,
    #[serde(default)]
    no_number: u32,
}

#[derive(Debug, Deserialize)]
struct Extract {
    #[serde(default)]
    device: Device,
    #[serde(default)]
    rows: Vec<Row>,
    #[serde(default)]
    page_text: Vec<Page>,
    #[serde(default)]
    document: Option<Value>,
    #[serde(default)]
    skipped_pages: Vec<u32>,
    #[serde(default)]
    unreadable_pages: Vec<u32>,
    #[serde(default)]
    dropped: Dropped,
}

fn area(text: Option<&str>) -> Area {
    match text.unwrap_or("holding") {
        "input" => Area::Input,
        "coil" => Area::Coil,
        "discrete" => Area::Discrete,
        _ => Area::Holding,
    }
}

fn data_type(text: &str) -> Option<DataType> {
    Some(match text {
        "uint16" => DataType::U16,
        "int16" => DataType::I16,
        "int32" => DataType::I32,
        "uint32" => DataType::U32,
        "int64" => DataType::I64,
        "uint64" => DataType::U64,
        "float32" => DataType::F32,
        "float64" => DataType::F64,
        _ => return None,
    })
}

pub(crate) fn word_order(text: Option<&str>) -> Option<WordOrder> {
    match text? {
        "big" => Some(WordOrder::Big),
        // The service's "swapped" is low word first (CD AB): Tools' Little.
        "little" | "swapped" => Some(WordOrder::Little),
        "byte_swapped" => Some(WordOrder::Swapped),
        "reversed" => Some(WordOrder::Reversed),
        _ => None,
    }
}

fn pages_list(pages: &[u32]) -> String {
    let shown: Vec<String> = pages.iter().take(10).map(u32::to_string).collect();
    format!(
        "{}{}",
        shown.join(", "),
        if pages.len() > 10 { "…" } else { "" }
    )
}

pub use serde_json::Value;

/// The service's answer as text (recorded answers), `Null` when it isn't JSON.
pub fn parse_answer(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// The service's answer for `name` (`bytes`) into a proposal numbered `id`.
pub fn proposal_from_extract(
    id: ProposalId,
    name: &str,
    bytes: &[u8],
    answer: &Value,
) -> Result<Proposal, String> {
    let extract: Extract = serde_json::from_value(answer.clone())
        .map_err(|error| format!("The assistant service answered something unexpected: {error}"))?;
    let mut proposal = Proposal::new(
        id,
        ProposalOrigin::Model {
            call: "assist_extract".into(),
        },
    );
    let mut source = DocRef::new(name, bytes, DocKind::Pdf);
    source.pages = extract
        .document
        .as_ref()
        .and_then(|document| document.get("pages")?.as_u64())
        .and_then(|pages| u32::try_from(pages).ok());
    proposal.sources.push(source);

    let device = [
        extract.device.manufacturer.as_deref(),
        extract.device.model.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    let title = if device.is_empty() {
        name.rsplit_once('.')
            .map_or(name, |(stem, _)| stem)
            .to_owned()
    } else {
        device
    };
    let connection = ItemId(0);
    let mut spec = ModbusMasterSpec {
        link: ModbusLink::Tcp {
            host: String::new(),
            port: 502,
        },
        blocks: Vec::new(),
        ..ModbusMasterSpec::default()
    };
    let order = word_order(extract.device.word_order.as_deref());
    if let Some(order) = order {
        spec.word_order = order;
    }
    let mut items = vec![Item::new(
        connection,
        Change::NewConnection {
            name: title.clone(),
            spec: SessionSpec::ModbusMaster(spec),
            document_host: None,
        },
        Confidence::High,
    )];
    let mut assumed = false;
    for row in &extract.rows {
        let Ok(start) = u16::try_from(row.address) else {
            continue;
        };
        let item_id = ItemId(u32::try_from(items.len()).unwrap_or(u32::MAX));
        let readable = row.data_type.as_deref().and_then(data_type);
        let printed = row.register.as_ref().map(|register| match register {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        });
        let confidence = match row.confidence.as_deref() {
            Some("high") => Confidence::High,
            Some("medium") => Confidence::Medium,
            _ => Confidence::Low,
        };
        assumed |= row.numbering_assumed;
        let mut item = Item::new(
            item_id,
            Change::Point {
                target: Target::New { item: connection },
                point: PointDraft::Modbus {
                    block: RegisterBlock {
                        name: if row.name.trim().is_empty() {
                            format!("Register {start}")
                        } else {
                            row.name.trim().to_owned()
                        },
                        area: area(row.area.as_deref()),
                        start,
                        count: 1,
                        data_type: readable.unwrap_or(DataType::U16),
                        unit: row.unit.clone().unwrap_or_default(),
                        scale: row.scale.filter(|scale| *scale != 0.0).unwrap_or(1.0),
                        offset: 0.0,
                    },
                    documented_address: printed,
                    word_order: order,
                },
            },
            if row.numbering_assumed {
                confidence.min(Confidence::Medium)
            } else {
                confidence
            },
        )
        .cite(Citation {
            doc: 0,
            at: Locator::Page { page: row.page },
            quote: row.quote.clone(),
        });
        if readable.is_none() {
            item = item.unsupported(format!(
                "{}: Tools can't read this type",
                row.printed_type.as_deref().unwrap_or("Unknown type")
            ));
        }
        if !row.verified {
            item.confidence = Confidence::Low;
        }
        items.push(item);
    }
    let read = u32::try_from(items.len() - 1).unwrap_or(u32::MAX);
    proposal.groups.push(Group {
        title,
        protocol: Some(Protocol::Modbus),
        items,
    });

    // The same quote check, here, against the text the model saw.
    let pages: Vec<PageText> = extract
        .page_text
        .iter()
        .map(|page| PageText {
            n: page.n,
            text: page.text.clone(),
        })
        .collect();
    let rechecked = verify_quotes(&mut proposal, 0, &pages);
    let dropped = extract.dropped.unverified_quote
        + extract.dropped.wrong_page
        + extract.dropped.no_number
        + u32::try_from(rechecked.len()).unwrap_or(u32::MAX);
    proposal.coverage = Some(Coverage {
        rows: read + dropped - u32::try_from(rechecked.len()).unwrap_or(0),
        read: read - u32::try_from(rechecked.len()).unwrap_or(0),
        unread: Vec::new(),
    });
    if dropped > 0 {
        proposal.notes.push(format!(
            "{} left out because the quoted text wasn't on the page named",
            if dropped == 1 {
                "1 row was".to_owned()
            } else {
                format!("{dropped} rows were")
            }
        ));
    }
    if !extract.unreadable_pages.is_empty() {
        proposal.notes.push(format!(
            "Pages that couldn't be read: {}",
            pages_list(&extract.unreadable_pages)
        ));
    }
    if !extract.skipped_pages.is_empty() {
        proposal.notes.push(format!(
            "More register pages than one reading takes; not read: pages {}",
            pages_list(&extract.skipped_pages)
        ));
    }
    if assumed {
        // The service read the printed numbers as starting at 1.
        proposal.address_base = Some(1);
        proposal.notes.push(
            "The manual doesn't say whether its register numbers start at 0 or 1: 1 was assumed. Choose 0 if values look shifted by one register".into(),
        );
    }
    if proposal.items().count() <= 1 {
        return Err("No register table was found in this PDF.".into());
    }
    Ok(proposal)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::apply::{build_connection, set_address_base};

    fn answer() -> Value {
        json!({
            "mode": "pdf_rows",
            "document": { "sha256": "x", "pages": 90 },
            "device": { "manufacturer": "Schneider Electric", "model": "PM3200", "numbering": "one_based", "word_order": "unknown" },
            "rows": [
                { "page": 61, "quote": "0x0BF3 3060 R 2 Float32 kW Total Active Power", "register": 3060, "address": 3059,
                  "area": "holding", "name": "Total Active Power", "printed_type": "Float32", "type": "float32",
                  "unit": "kW", "scale": 1, "verified": true, "confidence": "high", "numbering_assumed": true },
                { "page": 61, "quote": "3110 Frequency Float32 Hz", "register": 3110, "address": 3109,
                  "name": "Frequency", "type": "float32", "unit": "Hz", "verified": true, "confidence": "high", "numbering_assumed": true },
                { "page": 62, "quote": "3204 Energy Int64 Wh", "register": 3204, "address": 3203,
                  "name": "Active energy", "printed_type": "Int64", "type": null, "verified": true, "confidence": "high", "numbering_assumed": true },
                { "page": 70, "quote": "scan 1000 Status", "register": 1000, "address": 999,
                  "name": "Status", "type": "uint16", "verified": false, "confidence": "medium", "numbering_assumed": true },
                { "page": 61, "quote": "9999 Invented row", "register": 9999, "address": 9998,
                  "name": "Invented", "type": "uint16", "verified": true, "confidence": "high" }
            ],
            "page_text": [
                { "n": 61, "text": "Register table\n0x0BF3     3060     R     2   Float32   kW   Total Active Power\n3110 Frequency Float32 Hz" },
                { "n": 62, "text": "3204   Energy   Int64   Wh" },
                { "n": 70, "text": "" }
            ],
            "unreadable_pages": [88],
            "dropped": { "unverified_quote": 2 }
        })
    }

    #[test]
    fn rows_become_checked_points() {
        let proposal =
            proposal_from_extract(ProposalId(1), "pm3200.pdf", b"%PDF", &answer()).unwrap();
        assert_eq!(proposal.groups[0].title, "Schneider Electric PM3200");
        assert_eq!(proposal.sources[0].pages, Some(90));
        // The invented row's quote isn't on page 61: dropped here.
        let names: Vec<String> = proposal
            .items()
            .filter_map(|item| match &item.change {
                Change::Point { point, .. } => Some(point.name()),
                _ => None,
            })
            .collect();
        assert_eq!(
            names,
            ["Total Active Power", "Frequency", "Active energy", "Status"]
        );
        // Int64 can't be read; the scanned row starts unticked.
        let tally = proposal.tally();
        assert_eq!(tally.unsupported, 1);
        assert_eq!(tally.selected, 3);
        assert_eq!(proposal.address_base, Some(1));
        let coverage = proposal.coverage.clone().unwrap();
        assert_eq!((coverage.read, coverage.rows), (4, 7));
        assert!(proposal.notes.iter().any(|note| note.contains("88")));
    }

    #[test]
    fn the_base_choice_moves_printed_numbers() {
        let mut proposal =
            proposal_from_extract(ProposalId(1), "pm3200.pdf", b"%PDF", &answer()).unwrap();
        set_address_base(&mut proposal, 1);
        let (_, spec) = build_connection(&proposal, ItemId(0), "10.0.0.2").unwrap();
        let SessionSpec::ModbusMaster(spec) = spec else {
            panic!("modbus");
        };
        assert_eq!(spec.blocks[0].start, 3059);
        set_address_base(&mut proposal, 0);
        let (_, spec) = build_connection(&proposal, ItemId(0), "10.0.0.2").unwrap();
        let SessionSpec::ModbusMaster(spec) = spec else {
            panic!("modbus");
        };
        assert_eq!(spec.blocks[0].start, 3060);
    }

    #[test]
    fn the_recorded_sample_answer_reads() {
        let text = include_str!("../tests/golden/assist-extract-sample.json");
        let proposal =
            proposal_from_extract(ProposalId(1), "pm.pdf", b"%PDF", &parse_answer(text)).unwrap();
        assert_eq!(proposal.groups[0].title, "ACME PM-300 power meter");
        assert_eq!(proposal.tally().unsupported, 1);
    }

    #[test]
    fn nothing_found_says_so() {
        let empty = json!({ "rows": [], "page_text": [] });
        assert!(proposal_from_extract(ProposalId(1), "x.pdf", b"%PDF", &empty).is_err());
        assert!(proposal_from_extract(ProposalId(1), "x.pdf", b"%PDF", &json!("nope")).is_err());
    }
}
