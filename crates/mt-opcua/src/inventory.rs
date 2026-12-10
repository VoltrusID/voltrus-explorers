//! An address-space inventory: every node found browsing a server from the Objects folder (or
//! another root), one row each, written as CSV or JSON and read back for browsing offline.
//!
//! The walk itself is [`crate::OpcUaProtocolClient::inventory`]; it only browses and reads.
//!
//! Each row has the node id in both forms (`ns=` as the server numbers it now, `nsu=` by namespace
//! URI), its browse path from the Objects folder in both forms (see [`crate::address`]), browse and
//! display name, node class, data type (by name where the server can say), the reference type from
//! its parent, its access level and namespace URI. The JSON carries the server's NamespaceArray,
//! the endpoint and when the inventory was made; the CSV has the same rows.

use serde::{Deserialize, Serialize};

/// What the JSON says it is.
pub const FORMAT: &str = "voltrus-opcua-inventory";
pub const FORMAT_VERSION: u32 = 1;

/// One node of an inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct InventoryNode {
    /// As the server numbers it at export: `ns=2;s=Plant.Temp`, `i=2258`.
    pub node_id: String,
    /// By namespace URI: `nsu=urn:voltrus:plant;s=Plant.Temp` (namespace 0 ids as they are).
    pub node_id_nsu: String,
    /// From the Objects folder, namespaces by index: `/2:Plant/2:Temp`.
    pub browse_path: String,
    /// From the Objects folder, namespaces by URI: `/{urn:voltrus:plant}Plant/…`.
    pub browse_path_nsu: String,
    /// `2:Temp` (namespace index, a colon and the name; namespace 0 without the index).
    pub browse_name: String,
    pub display_name: String,
    /// `Object`, `Variable`, `Method`, ...
    pub node_class: String,
    /// Variables: the data type's name (`Double`, or a server type's browse name), else its node
    /// id. Empty for other node classes.
    #[serde(default)]
    pub data_type: String,
    /// The reference from the parent: `Organizes`, `HasComponent`, `HasProperty`, ...
    #[serde(default)]
    pub reference_type: String,
    /// Variables: the AccessLevel bits (1 read, 2 write, 4 history read, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_level: Option<u8>,
    /// Variables: the access level in words, `CurrentRead|CurrentWrite`.
    #[serde(default)]
    pub access: String,
    #[serde(default)]
    pub namespace_uri: String,
    /// The node it was found under (the root's id for the first level).
    #[serde(default)]
    pub parent_node_id: String,
    /// 1 for the root's children.
    #[serde(default)]
    pub depth: u32,
}

/// A whole inventory, as the JSON holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Inventory {
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub version: u32,
    /// The server's endpoint URL as given (empty when read from CSV).
    #[serde(default)]
    pub endpoint: String,
    /// RFC 3339, UTC.
    #[serde(default)]
    pub exported_at: String,
    /// The node the walk started at (`i=85`, the Objects folder, unless another was asked for).
    #[serde(default)]
    pub root: String,
    /// The root's browse path from the Objects folder (empty for the Objects folder itself).
    #[serde(default)]
    pub root_path: String,
    /// The server's NamespaceArray, by index.
    #[serde(default)]
    pub namespaces: Vec<String>,
    #[serde(default)]
    pub max_depth: u32,
    #[serde(default)]
    pub max_nodes: u32,
    /// Whether a limit stopped the walk before every node was found.
    #[serde(default)]
    pub truncated: bool,
    pub nodes: Vec<InventoryNode>,
}

/// How far an inventory walk goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryOptions {
    /// Where to start: a node id, `nsu=` id or browse path; empty or `Objects` for the Objects
    /// folder.
    pub root: String,
    /// Levels below the root (1: only its children).
    pub max_depth: u32,
    /// Nodes at most; the walk stops there and marks the inventory truncated.
    pub max_nodes: u32,
}

impl Default for InventoryOptions {
    fn default() -> Self {
        Self {
            root: String::new(),
            max_depth: DEFAULT_MAX_DEPTH,
            max_nodes: DEFAULT_MAX_NODES,
        }
    }
}

pub const DEFAULT_MAX_DEPTH: u32 = 16;
pub const DEFAULT_MAX_NODES: u32 = 50_000;
/// Highest limits accepted.
pub const MAX_DEPTH_LIMIT: u32 = 64;
pub const MAX_NODES_LIMIT: u32 = 1_000_000;

/// How a walk is going, reported after each level's batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InventoryProgress {
    pub nodes: u32,
    pub depth: u32,
    /// Nodes found but not browsed yet.
    pub queued: u32,
}

/// The file formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryFormat {
    Csv,
    Json,
}

impl InventoryFormat {
    /// From `csv` / `json`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    /// From a file name's extension.
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        Self::from_name(path.extension()?.to_str()?)
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

const COLUMNS: [&str; 14] = [
    "node_id",
    "node_id_nsu",
    "browse_path",
    "browse_path_nsu",
    "browse_name",
    "display_name",
    "node_class",
    "data_type",
    "reference_type",
    "access_level",
    "access",
    "namespace_uri",
    "parent_node_id",
    "depth",
];

/// The AccessLevel bits in words.
pub fn access_words(level: u8) -> String {
    const BITS: [(u8, &str); 7] = [
        (0x01, "CurrentRead"),
        (0x02, "CurrentWrite"),
        (0x04, "HistoryRead"),
        (0x08, "HistoryWrite"),
        (0x10, "SemanticChange"),
        (0x20, "StatusWrite"),
        (0x40, "TimestampWrite"),
    ];
    BITS.iter()
        .filter(|(bit, _)| level & bit != 0)
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join("|")
}

fn csv_field(out: &mut String, text: &str) {
    // Quoted when it has to be; a leading = + - @ is left alone (node ids start with `ns=`, not
    // `=`), so spreadsheets see text as text.
    if text.contains([',', '"', '\n', '\r']) || text.starts_with(' ') || text.ends_with(' ') {
        out.push('"');
        out.push_str(&text.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(text);
    }
}

impl Inventory {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// The rows as CSV (RFC 4180, CRLF line ends), with a header line.
    pub fn to_csv(&self) -> String {
        let mut out = COLUMNS.join(",");
        out.push_str("\r\n");
        for node in &self.nodes {
            let depth = node.depth.to_string();
            let level = node
                .access_level
                .map(|level| level.to_string())
                .unwrap_or_default();
            let fields: [&str; 14] = [
                &node.node_id,
                &node.node_id_nsu,
                &node.browse_path,
                &node.browse_path_nsu,
                &node.browse_name,
                &node.display_name,
                &node.node_class,
                &node.data_type,
                &node.reference_type,
                &level,
                &node.access,
                &node.namespace_uri,
                &node.parent_node_id,
                &depth,
            ];
            for (i, field) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                csv_field(&mut out, field);
            }
            out.push_str("\r\n");
        }
        out
    }

    pub fn to_format(&self, format: InventoryFormat) -> String {
        match format {
            InventoryFormat::Csv => self.to_csv(),
            InventoryFormat::Json => self.to_json(),
        }
    }

    /// Read an inventory written as JSON or CSV (the first non-blank character tells).
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim_start_matches('\u{feff}');
        if text.trim_start().starts_with('{') {
            let inventory: Self = serde_json::from_str(text)
                .map_err(|e| format!("This is not an OPC UA inventory: {e}"))?;
            if !inventory.format.is_empty() && inventory.format != FORMAT {
                return Err(format!(
                    "This JSON is a “{}”, not an OPC UA inventory",
                    inventory.format
                ));
            }
            return Ok(inventory);
        }
        Self::from_csv(text)
    }

    /// Read the CSV [`to_csv`](Self::to_csv) writes. Columns are found by their header, so a
    /// spreadsheet that moved or added columns still reads. The NamespaceArray is rebuilt from the
    /// rows' node ids and namespace URIs.
    pub fn from_csv(text: &str) -> Result<Self, String> {
        let records = parse_csv(text)?;
        let mut records = records
            .into_iter()
            .filter(|record| !(record.len() == 1 && record[0].is_empty()));
        let header = records.next().ok_or("The file is empty")?;
        let column = |name: &str| header.iter().position(|h| h.trim() == name);
        let node_id = column("node_id")
            .ok_or("This CSV has no node_id column, so it is not an OPC UA inventory")?;
        let at: Vec<Option<usize>> = COLUMNS.iter().map(|name| column(name)).collect();
        let mut inventory = Self {
            format: FORMAT.into(),
            version: FORMAT_VERSION,
            ..Self::default()
        };
        for (line, record) in records.enumerate() {
            let get = |i: usize| {
                at[i]
                    .and_then(|column| record.get(column))
                    .cloned()
                    .unwrap_or_default()
            };
            if record.get(node_id).is_none_or(|id| id.is_empty()) {
                return Err(format!("Row {} has no node_id", line + 2));
            }
            let node = InventoryNode {
                node_id: get(0),
                node_id_nsu: get(1),
                browse_path: get(2),
                browse_path_nsu: get(3),
                browse_name: get(4),
                display_name: get(5),
                node_class: get(6),
                data_type: get(7),
                reference_type: get(8),
                access_level: get(9).parse().ok(),
                access: get(10),
                namespace_uri: get(11),
                parent_node_id: get(12),
                depth: get(13).parse().unwrap_or(0),
            };
            let index = usize::from(crate::address::namespace_index(&node.node_id));
            if !node.namespace_uri.is_empty() {
                if inventory.namespaces.len() <= index {
                    inventory.namespaces.resize(index + 1, String::new());
                }
                if inventory.namespaces[index].is_empty() {
                    inventory.namespaces[index] = node.namespace_uri.clone();
                }
            }
            inventory.nodes.push(node);
        }
        if inventory.namespaces.is_empty() {
            inventory
                .namespaces
                .push(crate::address::UA_NAMESPACE.into());
        }
        // The root is the parent of the first level.
        inventory.root = inventory
            .nodes
            .iter()
            .find(|node| node.depth <= 1)
            .map(|node| node.parent_node_id.clone())
            .unwrap_or_default();
        Ok(inventory)
    }

    /// The children of each node, in file order; the root's under [`Inventory::root`].
    pub fn children(&self) -> std::collections::HashMap<&str, Vec<usize>> {
        let mut children: std::collections::HashMap<&str, Vec<usize>> =
            std::collections::HashMap::new();
        for (index, node) in self.nodes.iter().enumerate() {
            children
                .entry(node.parent_node_id.as_str())
                .or_default()
                .push(index);
        }
        children
    }
}

/// RFC 4180 records: quoted fields may hold commas, quotes ("") and line breaks.
fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    let mut line = 1;
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push(c);
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => record.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                line += 1;
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
            }
            _ => field.push(c),
        }
    }
    if quoted {
        return Err(format!(
            "A quoted field that starts before line {line} never ends"
        ));
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Inventory {
        Inventory {
            format: FORMAT.into(),
            version: FORMAT_VERSION,
            endpoint: "opc.tcp://127.0.0.1:4840".into(),
            exported_at: "2026-12-10T08:00:00Z".into(),
            root: "i=85".into(),
            root_path: String::new(),
            namespaces: vec![
                crate::address::UA_NAMESPACE.into(),
                "urn:a".into(),
                "urn:voltrus:plant".into(),
            ],
            max_depth: 16,
            max_nodes: 100,
            truncated: false,
            nodes: vec![
                InventoryNode {
                    node_id: "ns=2;s=Plant".into(),
                    node_id_nsu: "nsu=urn:voltrus:plant;s=Plant".into(),
                    browse_path: "/2:Plant".into(),
                    browse_path_nsu: "/{urn:voltrus:plant}Plant".into(),
                    browse_name: "2:Plant".into(),
                    display_name: "Plant, \"main\"".into(),
                    node_class: "Object".into(),
                    reference_type: "Organizes".into(),
                    namespace_uri: "urn:voltrus:plant".into(),
                    parent_node_id: "i=85".into(),
                    depth: 1,
                    ..InventoryNode::default()
                },
                InventoryNode {
                    node_id: "ns=2;s=Plant.Temp".into(),
                    node_id_nsu: "nsu=urn:voltrus:plant;s=Plant.Temp".into(),
                    browse_path: "/2:Plant/2:Temp".into(),
                    browse_path_nsu: "/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Temp".into(),
                    browse_name: "2:Temp".into(),
                    display_name: "Temp\nline two".into(),
                    node_class: "Variable".into(),
                    data_type: "Double".into(),
                    reference_type: "HasComponent".into(),
                    access_level: Some(3),
                    access: access_words(3),
                    namespace_uri: "urn:voltrus:plant".into(),
                    parent_node_id: "ns=2;s=Plant".into(),
                    depth: 2,
                },
            ],
        }
    }

    #[test]
    fn csv_has_every_column_and_reads_back() {
        let inventory = sample();
        let csv = inventory.to_csv();
        assert!(csv.starts_with(
            "node_id,node_id_nsu,browse_path,browse_path_nsu,browse_name,display_name,node_class,data_type,\
             reference_type,access_level,access,namespace_uri,parent_node_id,depth\r\n"
        ));
        assert!(csv.contains("\"Plant, \"\"main\"\"\""), "{csv}");
        assert!(csv.contains(",3,CurrentRead|CurrentWrite,"), "{csv}");
        let back = Inventory::parse(&csv).unwrap();
        assert_eq!(back.nodes, inventory.nodes);
        assert_eq!(back.root, "i=85");
        assert_eq!(back.namespaces[2], "urn:voltrus:plant");
    }

    #[test]
    fn json_carries_namespaces_endpoint_and_time() {
        let inventory = sample();
        let json: serde_json::Value = serde_json::from_str(&inventory.to_json()).unwrap();
        assert_eq!(json["format"], FORMAT);
        assert_eq!(json["endpoint"], "opc.tcp://127.0.0.1:4840");
        assert_eq!(json["exported_at"], "2026-12-10T08:00:00Z");
        assert_eq!(json["namespaces"][2], "urn:voltrus:plant");
        assert_eq!(json["nodes"][1]["data_type"], "Double");
        assert_eq!(json["nodes"][1]["access_level"], 3);
        assert!(json["nodes"][0].get("access_level").is_none());
        assert_eq!(Inventory::parse(&inventory.to_json()).unwrap(), inventory);
    }

    #[test]
    fn other_files_are_refused() {
        assert!(Inventory::parse("{\"format\":\"something\",\"nodes\":[]}").is_err());
        assert!(
            Inventory::parse("a,b\r\n1,2\r\n")
                .unwrap_err()
                .contains("node_id")
        );
        assert!(Inventory::parse("").is_err());
        assert!(Inventory::parse("node_id\r\n\"open").is_err());
    }

    #[test]
    fn children_follow_the_parent_column() {
        let inventory = sample();
        let children = inventory.children();
        assert_eq!(children["i=85"], vec![0]);
        assert_eq!(children["ns=2;s=Plant"], vec![1]);
    }

    #[test]
    fn formats_from_names_and_paths() {
        assert_eq!(
            InventoryFormat::from_name("JSON"),
            Some(InventoryFormat::Json)
        );
        assert_eq!(
            InventoryFormat::from_path(std::path::Path::new("a/b.csv")),
            Some(InventoryFormat::Csv)
        );
        assert_eq!(
            InventoryFormat::from_path(std::path::Path::new("a/b.txt")),
            None
        );
        assert_eq!(access_words(0x05), "CurrentRead|HistoryRead");
    }
}
