//! What the assistant suggests, before anything is saved.
//!
//! A [`Proposal`] comes from one or more documents (a parser's output, the
//! model's, or a chat request) and holds [`Group`]s, one per device or
//! protocol found. Each [`Item`] is one row of the review sheet: a new
//! connection, one point, a simulator or a read-only device summary, with a
//! [`Confidence`], the [`Citation`]s it came from and the user's
//! [`Decision`]. Nothing here touches the workspace: the app applies the
//! selected items through its editors' validation.

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vt_app_core::ConnectionId;
use vt_protocol::{EnipPoint, Protocol, RegisterBlock, SessionSpec, WordOrder};

use crate::detect::DocKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProposalId(pub u64);

/// An item's number, unique within its proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ItemId(pub u32);

/// How sure the source is. Parsers of structured formats give `High`;
/// the model's items carry its own level, capped by the checks in
/// [`crate::verify`].
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    #[default]
    Low,
    Medium,
    High,
}

impl Confidence {
    pub fn name(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    /// Filled dots out of three, as the review sheet draws them.
    pub fn dots(self) -> usize {
        match self {
            Self::High => 3,
            Self::Medium => 2,
            Self::Low => 1,
        }
    }
}

/// A document a proposal came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocRef {
    /// The file name, without its folder.
    pub name: String,
    /// Hex SHA-256 of the file's bytes.
    pub sha256: String,
    pub kind: DocKind,
    pub bytes: u64,
    /// Pages, for PDFs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
}

impl DocRef {
    pub fn new(name: &str, bytes: &[u8], kind: DocKind) -> Self {
        let digest = Sha256::digest(bytes);
        Self {
            name: file_name(name).to_owned(),
            sha256: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
            kind,
            bytes: bytes.len() as u64,
            pages: None,
        }
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Where in a document an item was found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Locator {
    /// A PDF page, from 1.
    Page { page: u32 },
    /// A spreadsheet row, from 1 as the spreadsheet shows it.
    Sheet { sheet: String, row: u32 },
    /// A line of a text file, from 1.
    Line { line: u32 },
    /// An OPC UA node.
    Node { node_id: String },
    /// A named section: an EDS `[Assembly]` entry, a GSDML module.
    Section { section: String },
}

impl fmt::Display for Locator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Page { page } => write!(f, "p. {page}"),
            Self::Sheet { sheet, row } if sheet.is_empty() => write!(f, "row {row}"),
            Self::Sheet { sheet, row } => write!(f, "{sheet} row {row}"),
            Self::Line { line } => write!(f, "line {line}"),
            Self::Node { node_id } => f.write_str(node_id),
            Self::Section { section } => f.write_str(section),
        }
    }
}

/// The place an item came from and the text found there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Citation {
    /// Index into [`Proposal::sources`].
    pub doc: usize,
    pub at: Locator,
    /// The source text, as it appears in the document.
    pub quote: String,
}

/// What the user decided about an item in the review sheet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Untouched: selected unless its confidence is low or Tools can't use it.
    #[default]
    Pending,
    Accepted,
    Rejected,
    /// Changed by the user, and selected.
    Edited,
}

/// One point to add to a connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "snake_case")]
pub enum PointDraft {
    /// A Modbus block (usually one value). `documented_address` is the
    /// number as the document prints it (`40001`, `0x0BB8`); `block.start`
    /// is the zero-based protocol address computed from it.
    Modbus {
        block: RegisterBlock,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        documented_address: Option<String>,
        /// The word order the document gives for this value, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        word_order: Option<WordOrder>,
    },
    Opcua {
        node_id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_type: Option<String>,
    },
    /// A BACnet object. The client reads every object of its device, so
    /// these only name what the document lists.
    Bacnet {
        object_type: String,
        instance: u32,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// A DBC signal; the DBC itself goes with the CAN client's spec.
    Can {
        message_id: u32,
        message: String,
        signal: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        unit: String,
    },
    Enip {
        point: EnipPoint,
    },
}

impl PointDraft {
    pub fn protocol(&self) -> Protocol {
        match self {
            Self::Modbus { .. } => Protocol::Modbus,
            Self::Opcua { .. } => Protocol::Opcua,
            Self::Bacnet { .. } => Protocol::Bacnet,
            Self::Can { .. } => Protocol::Can,
            Self::Enip { .. } => Protocol::Enip,
        }
    }

    /// What the point is called.
    pub fn name(&self) -> String {
        match self {
            Self::Modbus { block, .. } => block.name.clone(),
            Self::Opcua { name, .. } | Self::Bacnet { name, .. } => name.clone(),
            Self::Can {
                message, signal, ..
            } => format!("{message}.{signal}"),
            Self::Enip { point } => point.label(),
        }
    }

    /// Where it lives, as the review sheet shows it: `HR 3000`, `ns=2;i=7`,
    /// `analog-input 3`, `0x0CF00400`, `@0x04/100/3:REAL`.
    pub fn address(&self) -> String {
        match self {
            Self::Modbus { block, .. } => format!("{} {}", block.area.short(), block.start),
            Self::Opcua { node_id, .. } => node_id.clone(),
            Self::Bacnet {
                object_type,
                instance,
                ..
            } => format!("{object_type} {instance}"),
            Self::Can { message_id, .. } => format!("0x{message_id:X}"),
            Self::Enip { point } => point.address.to_string(),
        }
    }

    /// The data type, when the document gives one.
    pub fn data_type(&self) -> Option<String> {
        match self {
            Self::Modbus { block, .. } if block.area.is_bit() => Some("Bit".to_owned()),
            Self::Modbus { block, .. } => Some(block.data_type.name().to_owned()),
            Self::Opcua { data_type, .. } => data_type.clone(),
            Self::Bacnet { .. } | Self::Can { .. } => None,
            Self::Enip { point } => match &point.address {
                vt_protocol::EnipAddress::Attribute { data_type, .. } => {
                    Some(data_type.name().to_owned())
                }
                vt_protocol::EnipAddress::Tag { .. } => None,
            },
        }
    }

    pub fn unit(&self) -> &str {
        match self {
            Self::Modbus { block, .. } => &block.unit,
            Self::Bacnet { unit, .. } => unit.as_deref().unwrap_or(""),
            Self::Can { unit, .. } => unit,
            Self::Enip { point } => &point.unit,
            Self::Opcua { .. } => "",
        }
    }
}

/// The connection a point goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum Target {
    /// A connection already in the workspace.
    Existing { connection: ConnectionId },
    /// The [`Change::NewConnection`] item of the same proposal.
    New { item: ItemId },
}

/// A read-only description of a device Tools can't connect to (PROFINET),
/// or of what a document holds beyond its points.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub title: String,
    /// Label and value: `Vendor` `ACME`, `Device ID` `0x0102`.
    pub facts: Vec<(String, String)>,
    /// Lines below the facts: modules and their IO data, what isn't supported.
    pub lines: Vec<String>,
}

/// What applying an item does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum Change {
    /// Save a new connection. Its target fields (host, serial port) are left
    /// empty unless the user gave them: an address printed in the document
    /// goes in `document_host`, which the sheet shows prefilled and marked
    /// "from the document, check it", and which is never approved by itself.
    NewConnection {
        name: String,
        spec: SessionSpec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        document_host: Option<String>,
    },
    Point {
        target: Target,
        point: PointDraft,
    },
    /// Save a simulator, bound to 127.0.0.1.
    NewSimulator {
        name: String,
        spec: SessionSpec,
    },
    /// Shown, never applied.
    DeviceSummary(Summary),
}

impl Change {
    /// Whether applying it changes the workspace.
    pub fn applies(&self) -> bool {
        !matches!(self, Self::DeviceSummary(_))
    }
}

/// One row of the review sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    pub change: Change,
    pub confidence: Confidence,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations: Vec<Citation>,
    /// "1-based numbering assumed", "from a scanned page, check it".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why Tools can't use it ("Int64: Tools can't read 64-bit integers"):
    /// such an item is shown but can't be selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported: Option<String>,
    #[serde(default)]
    pub decision: Decision,
}

impl Item {
    pub fn new(id: ItemId, change: Change, confidence: Confidence) -> Self {
        Self {
            id,
            change,
            confidence,
            citations: Vec::new(),
            note: None,
            unsupported: None,
            decision: Decision::Pending,
        }
    }

    #[must_use]
    pub fn cite(mut self, citation: Citation) -> Self {
        self.citations.push(citation);
        self
    }

    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    #[must_use]
    pub fn unsupported(mut self, why: impl Into<String>) -> Self {
        self.unsupported = Some(why.into());
        self
    }

    /// Whether Apply would include it now.
    pub fn is_selected(&self) -> bool {
        if self.unsupported.is_some() || !self.change.applies() {
            return false;
        }
        match self.decision {
            Decision::Accepted | Decision::Edited => true,
            Decision::Rejected => false,
            Decision::Pending => self.confidence > Confidence::Low,
        }
    }

    /// Select or deselect it. Unsupported items and summaries stay out.
    pub fn select(&mut self, selected: bool) {
        if self.unsupported.is_some() || !self.change.applies() {
            return;
        }
        self.decision = match (selected, self.decision) {
            (true, Decision::Edited) => Decision::Edited,
            (true, _) => Decision::Accepted,
            (false, _) => Decision::Rejected,
        };
    }
}

/// One device or protocol found in the documents.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Group {
    /// The device, as the document names it.
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<Protocol>,
    pub items: Vec<Item>,
}

/// Who made a proposal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum ProposalOrigin {
    /// A parser in this crate: no model, no network.
    Parser,
    /// The model, in the console call `call`.
    Model { call: String },
    /// The model, asked in chat.
    Chat,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: ProposalId,
    pub sources: Vec<DocRef>,
    pub groups: Vec<Group>,
    pub origin: ProposalOrigin,
    /// What was read but not proposed, and why ("12 multiplexed signals
    /// skipped"): nothing is dropped silently.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// How much of the document's table was read, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
    /// The number the document's register addresses start at (0 or 1),
    /// when the document doesn't say and the user can choose: addresses
    /// are taken as printed (0) until they pick 1. See
    /// [`crate::apply::set_address_base`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_base: Option<u16>,
}

/// Rows of a document's table, and which were read into items.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    pub rows: u32,
    pub read: u32,
    /// Row numbers (as the document shows them) not read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<u32>,
}

/// Selected items by confidence, for the proposal card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub high: usize,
    pub medium: usize,
    pub low: usize,
    pub selected: usize,
    pub unsupported: usize,
}

impl Proposal {
    pub fn new(id: ProposalId, origin: ProposalOrigin) -> Self {
        Self {
            id,
            sources: Vec::new(),
            groups: Vec::new(),
            origin,
            notes: Vec::new(),
            coverage: None,
            address_base: None,
        }
    }

    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.groups.iter().flat_map(|group| group.items.iter())
    }

    pub fn items_mut(&mut self) -> impl Iterator<Item = &mut Item> {
        self.groups
            .iter_mut()
            .flat_map(|group| group.items.iter_mut())
    }

    pub fn item(&self, id: ItemId) -> Option<&Item> {
        self.items().find(|item| item.id == id)
    }

    pub fn item_mut(&mut self, id: ItemId) -> Option<&mut Item> {
        self.items_mut().find(|item| item.id == id)
    }

    /// The next free item id.
    pub fn next_item_id(&self) -> ItemId {
        ItemId(self.items().map(|item| item.id.0 + 1).max().unwrap_or(0))
    }

    /// Items Apply would include, honouring targets: a point whose new
    /// connection is not selected can't be applied, so it is left out.
    pub fn selected(&self) -> impl Iterator<Item = &Item> {
        self.items()
            .filter(|item| item.is_selected() && self.target_selected(item))
    }

    fn target_selected(&self, item: &Item) -> bool {
        match &item.change {
            Change::Point {
                target: Target::New { item: connection },
                ..
            } => self.item(*connection).is_some_and(Item::is_selected),
            _ => true,
        }
    }

    /// Points left out because their new connection isn't selected.
    pub fn orphaned(&self) -> usize {
        self.items()
            .filter(|item| item.is_selected() && !self.target_selected(item))
            .count()
    }

    pub fn select_all(&mut self, selected: bool) {
        for item in self.items_mut() {
            item.select(selected);
        }
    }

    /// Points by confidence, and how many items are selected.
    pub fn tally(&self) -> Tally {
        let mut tally = Tally::default();
        for item in self.items().filter(|item| item.change.applies()) {
            if item.unsupported.is_some() {
                tally.unsupported += 1;
            }
            match item.confidence {
                Confidence::High => tally.high += 1,
                Confidence::Medium => tally.medium += 1,
                Confidence::Low => tally.low += 1,
            }
        }
        tally.selected = self.selected().count();
        tally
    }
}

#[cfg(test)]
mod tests {
    use vt_protocol::{Area, DataType, ModbusMasterSpec};

    use super::*;

    fn modbus_point(target: ItemId, name: &str, start: u16) -> Change {
        Change::Point {
            target: Target::New { item: target },
            point: PointDraft::Modbus {
                block: RegisterBlock {
                    name: name.into(),
                    area: Area::Holding,
                    start,
                    count: 1,
                    data_type: DataType::F32,
                    unit: "V".into(),
                    scale: 1.0,
                    offset: 0.0,
                },
                documented_address: Some(format!("4{:04}", start + 1)),
                word_order: None,
            },
        }
    }

    fn sample() -> Proposal {
        let mut proposal = Proposal::new(ProposalId(1), ProposalOrigin::Parser);
        proposal
            .sources
            .push(DocRef::new("/tmp/PM5560.csv", b"abc", DocKind::Csv));
        let connection = Item::new(
            ItemId(0),
            Change::NewConnection {
                name: "PM5560".into(),
                spec: SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
                document_host: Some("192.168.1.10".into()),
            },
            Confidence::High,
        );
        let high = Item::new(
            ItemId(1),
            modbus_point(ItemId(0), "Voltage", 3027),
            Confidence::High,
        )
        .cite(Citation {
            doc: 0,
            at: Locator::Sheet {
                sheet: String::new(),
                row: 4,
            },
            quote: "3028 Voltage A-B".into(),
        });
        let low = Item::new(
            ItemId(2),
            modbus_point(ItemId(0), "Energy", 3203),
            Confidence::Low,
        );
        let int64 = Item::new(
            ItemId(3),
            modbus_point(ItemId(0), "Energy 64", 3205),
            Confidence::High,
        )
        .unsupported("Int64: Tools can't read 64-bit integers");
        proposal.groups.push(Group {
            title: "PM5560".into(),
            protocol: Some(Protocol::Modbus),
            items: vec![connection, high, low, int64],
        });
        proposal
    }

    #[test]
    fn low_confidence_and_unsupported_start_unticked() {
        let proposal = sample();
        let selected: Vec<ItemId> = proposal.selected().map(|item| item.id).collect();
        assert_eq!(selected, [ItemId(0), ItemId(1)]);
        let tally = proposal.tally();
        assert_eq!((tally.high, tally.low, tally.unsupported), (3, 1, 1));
        assert_eq!(tally.selected, 2);
        assert_eq!(proposal.sources[0].name, "PM5560.csv");
        assert_eq!(
            proposal.sources[0].sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn selecting_follows_the_user() {
        let mut proposal = sample();
        proposal.select_all(true);
        // The unsupported row never joins.
        assert_eq!(proposal.selected().count(), 3);
        proposal.select_all(false);
        assert_eq!(proposal.selected().count(), 0);
        let item = proposal.item_mut(ItemId(2)).unwrap();
        item.decision = Decision::Edited;
        item.select(true);
        assert_eq!(item.decision, Decision::Edited);
        // Its connection is off, so the point can't be applied.
        assert_eq!(proposal.selected().count(), 0);
        assert_eq!(proposal.orphaned(), 1);
        proposal.item_mut(ItemId(0)).unwrap().select(true);
        assert_eq!(proposal.selected().count(), 2);
        assert_eq!(proposal.next_item_id(), ItemId(4));
    }

    #[test]
    fn round_trips_as_json() {
        let proposal = sample();
        let json = serde_json::to_string(&proposal).unwrap();
        let back: Proposal = serde_json::from_str(&json).unwrap();
        assert_eq!(back, proposal);
    }

    #[test]
    fn rows_read_like_the_sheet() {
        let proposal = sample();
        let Change::Point { point, .. } = &proposal.item(ItemId(1)).unwrap().change else {
            panic!("a point");
        };
        assert_eq!(point.address(), "HR 3027");
        assert_eq!(point.data_type().as_deref(), Some("Float32"));
        assert_eq!(point.unit(), "V");
        let at = &proposal.item(ItemId(1)).unwrap().citations[0].at;
        assert_eq!(at.to_string(), "row 4");
        assert_eq!(Locator::Page { page: 12 }.to_string(), "p. 12");
    }
}
