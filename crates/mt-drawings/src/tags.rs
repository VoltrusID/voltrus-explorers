//! Tag lists in XML and JSON: AutomationML (CAEX) AR APC exports, OpenECraft's PLC points and
//! Siemens PLC tag tables (XML export).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::rules::{digital_from_data_type, is_spare, split_device_tag, strip_device_prefix};
use crate::xml::{self, Node, text_of};
use crate::{Collector, DrawingFormat, DrawingResult, Fields};

fn re(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

fn attr_value(n: &Node, names: &[&str]) -> String {
    for name in names {
        let wanted = name.to_lowercase();
        if let Some(a) = n
            .children_named("Attribute")
            .find(|x| x.attr("Name").is_some_and(|v| v.to_lowercase() == wanted))
        {
            let v = text_of(a.child("Value"));
            let v = if v.is_empty() {
                a.attr("Value").unwrap_or("").to_owned()
            } else {
                v
            };
            if !v.is_empty() {
                return v;
            }
        }
    }
    String::new()
}

fn role_of(n: &Node) -> String {
    let mut parts: Vec<String> = n
        .children_named("RoleRequirements")
        .map(|r| r.attr("RefBaseRoleClassPath").unwrap_or("").to_owned())
        .collect();
    parts.extend(
        n.children_named("SupportedRoleClass")
            .map(|r| r.attr("RefRoleClassPath").unwrap_or("").to_owned()),
    );
    parts.push(n.attr("RefBaseSystemUnitPath").unwrap_or("").to_owned());
    parts.join(" ")
}

static TAG_ROLE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(^|/)(Tag|PlcTag|Signal|PLCSignal|IoSignal)$"));
static TAG_OR_SIGNAL: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)tag|signal"));
static IO_TYPE_COLUMN: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(di|do|ai|ao)$"));

/// AutomationML: tags as InternalElements with a Tag role (OpenECraft) or as AR APC
/// ExternalInterfaces linked to module channels (EPLAN and other engineering tools).
pub fn parse_automation_ml(text: &str, file: &str) -> DrawingResult {
    let mut out = Collector::new(file, DrawingFormat::Aml);
    let root = match xml::parse(text) {
        Ok(root) => root,
        Err(error) => {
            out.error(0, format!("Not valid XML: {error}"));
            return out.result();
        }
    };
    if root.name != "CAEXFile" {
        out.error(0, "Not an AutomationML file (no CAEXFile root)");
        return out.result();
    }
    let mut n = 0;
    for ih in root.children_named("InstanceHierarchy") {
        walk_aml(ih, "", "", &mut n, &mut out);
    }
    read_ar_apc_tags(&root, &mut out, n);
    out.result()
}

fn walk_aml(node: &Node, device: &str, panel: &str, n: &mut usize, out: &mut Collector) {
    for ie in node.children_named("InternalElement") {
        *n += 1;
        let role = role_of(ie);
        let dev_tag = attr_value(
            ie,
            &["DeviceTag", "Device tag", "BMK", "ReferenceDesignation"],
        );
        let loc = if dev_tag.is_empty() {
            String::new()
        } else {
            split_device_tag(&dev_tag).0
        };
        let address = attr_value(
            ie,
            &[
                "LogicalAddress",
                "PlcAddress",
                "PLCAddress",
                "IoAddress",
                "LocalChannel",
                "Address",
            ],
        );
        let tag_role = role
            .split(' ')
            .find(|r| TAG_OR_SIGNAL.is_match(r))
            .unwrap_or("");
        let is_tag = TAG_ROLE.is_match(tag_role)
            || (!address.is_empty() && ie.children_named("InternalElement").next().is_none());
        if is_tag && !address.is_empty() {
            let raw_comment = attr_value(
                ie,
                &["Comment", "FunctionText", "Description", "Funktionstext"],
            );
            let (comment_device, comment) = strip_device_prefix(&raw_comment);
            let symbol = {
                let s = attr_value(ie, &["SymbolicAddress", "Symbol", "SymbolicName"]);
                if s.is_empty() {
                    ie.attr("Name").unwrap_or("").to_owned()
                } else {
                    s
                }
            };
            if is_spare(&[&symbol, &comment]) {
                out.spares += 1;
            } else {
                let io_type = attr_value(ie, &["IoType", "SignalType"]);
                let type_col = if !io_type.is_empty() && IO_TYPE_COLUMN.is_match(&io_type) {
                    io_type
                } else {
                    String::new()
                };
                let device_text = [comment_device.as_str(), &dev_tag, device]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap_or("")
                    .to_owned();
                out.add(
                    *n,
                    Fields {
                        tag: &symbol,
                        description: &comment,
                        type_col: &type_col,
                        address: &address,
                        data_type: &attr_value(ie, &["DataType", "Datatype"]),
                        panel: if loc.is_empty() { panel } else { &loc },
                        page: &attr_value(ie, &["Page", "PageName", "Seite"]),
                        device: &device_text,
                        ..Fields::default()
                    },
                );
            }
        }
        let next_device = if dev_tag.is_empty() { device } else { &dev_tag };
        let next_panel = if loc.is_empty() { panel } else { &loc };
        walk_aml(ie, next_device, next_panel, n, out);
    }
}

struct Channel {
    device: String,
    location: String,
    io_type: String,
    kind: String,
    number: String,
}

static TAG_CLASS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)/Tag$"));
static CHANNEL_CLASS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)/Channel$"));
static INPUT_IO: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(input|in|i|e)$"));
static OUTPUT_IO: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(output|out|o|q|a)$"));
static INPUT_ADDRESS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^%?[IE]$"));
static OUTPUT_ADDRESS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^%?[QA]$"));
static BYTE_BIT: LazyLock<Regex> = LazyLock::new(|| re(r"^\d+(\.\d+)?$"));
static BYTE_TYPE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(byte|sint|usint|char)$"));
static DOUBLE_TYPE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(dword|dint|udint|real|time)$"));
static DIRECTION_ONLY: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^%?[IEQA]?$"));
static DIGITAL_KIND: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)digital"));

/// AR APC ("Automation Project Configuration"): tags are ExternalInterfaces of class `…/Tag` in
/// a tag table, linked by InternalLinks to the `…/Channel` interface of a module. The logical
/// address is `I`/`Q` alone (EPLAN), a number like `100.2` with the IoType, or a full address.
fn read_ar_apc_tags(root: &Node, out: &mut Collector, row_base: usize) {
    let mut channels: HashMap<String, Channel> = HashMap::new();
    let mut tags: Vec<(String, &Node)> = Vec::new();
    fn walk<'a>(
        ie: &'a Node,
        channels: &mut HashMap<String, Channel>,
        tags: &mut Vec<(String, &'a Node)>,
    ) {
        let id = ie.attr("ID").unwrap_or("");
        let plant = attr_value(ie, &["PlantDesignation IEC", "PlantDesignation"]);
        let loc = attr_value(
            ie,
            &["LocationIdentifier IEC", "LocationIdentifier", "DeviceTag"],
        );
        let joined = format!("{plant}{loc}");
        let device = if joined.is_empty() {
            ie.attr("Name").unwrap_or("").to_owned()
        } else {
            joined
        };
        for ei in ie.children_named("ExternalInterface") {
            let class = ei.attr("RefBaseClassPath").unwrap_or("");
            let key = format!("{id}:{}", ei.attr("Name").unwrap_or(""));
            if TAG_CLASS.is_match(class) {
                tags.push((key, ei));
            } else if CHANNEL_CLASS.is_match(class) {
                channels.insert(
                    key,
                    Channel {
                        device: device.clone(),
                        location: split_device_tag(&device).0,
                        io_type: attr_value(ei, &["IoType"]),
                        kind: attr_value(ei, &["Type"]),
                        number: attr_value(ei, &["Number"]),
                    },
                );
            }
        }
        for c in ie.children_named("InternalElement") {
            walk(c, channels, tags);
        }
    }
    for ih in root.children_named("InstanceHierarchy") {
        for ie in ih.children_named("InternalElement") {
            walk(ie, &mut channels, &mut tags);
        }
    }
    if tags.is_empty() {
        return;
    }
    let mut links: HashMap<String, String> = HashMap::new();
    for l in root.all("InternalLink") {
        let a = l.attr("RefPartnerSideA").unwrap_or("").to_owned();
        let b = l.attr("RefPartnerSideB").unwrap_or("").to_owned();
        links.insert(a.clone(), b.clone());
        links.insert(b, a);
    }
    let mut no_address = 0;
    for (i, (key, ei)) in tags.iter().enumerate() {
        let channel = links.get(key).and_then(|k| channels.get(k));
        let data_type = attr_value(ei, &["DataType"]);
        let io_type = {
            let own = attr_value(ei, &["IoType"]);
            if own.is_empty() {
                channel.map(|c| c.io_type.clone()).unwrap_or_default()
            } else {
                own
            }
        };
        let digital = digital_from_data_type(&data_type).or_else(|| {
            channel
                .filter(|c| !c.kind.is_empty())
                .map(|c| DIGITAL_KIND.is_match(&c.kind))
        });
        let mut address = attr_value(ei, &["LogicalAddress"]).trim().to_owned();
        let input = INPUT_IO.is_match(&io_type) || INPUT_ADDRESS.is_match(&address);
        let output = OUTPUT_IO.is_match(&io_type) || OUTPUT_ADDRESS.is_match(&address);
        if BYTE_BIT.is_match(&address) && (input || output) {
            // Byte.bit or a byte, with the direction in IoType and the size in the data type.
            let size = if address.contains('.') {
                ""
            } else if BYTE_TYPE.is_match(&data_type) {
                "B"
            } else if DOUBLE_TYPE.is_match(&data_type) {
                "D"
            } else {
                "W"
            };
            address = format!("{}{size}{address}", if input { "I" } else { "Q" });
        } else if DIRECTION_ONLY.is_match(&address) {
            // EPLAN writes only the direction: the absolute address is set in the PLC project.
            address = String::new();
            no_address += 1;
        }
        let (comment_device, comment) = strip_device_prefix(&attr_value(ei, &["Comment"]));
        let tag = ei.attr("Name").unwrap_or("").to_owned();
        if is_spare(&[&tag, &comment]) {
            out.spares += 1;
            continue;
        }
        let type_col = match digital {
            Some(d) if address.is_empty() && (input || output) => match (d, input) {
                (true, true) => "DI",
                (true, false) => "DO",
                (false, true) => "AI",
                (false, false) => "AO",
            },
            _ => "",
        };
        let device_first = if comment_device.is_empty() {
            channel.map(|c| c.device.clone()).unwrap_or_default()
        } else {
            comment_device
        };
        let device_text = [
            device_first,
            channel.map(|c| c.number.clone()).unwrap_or_default(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        out.add(
            row_base + i + 1,
            Fields {
                tag: &tag,
                description: &comment,
                type_col,
                address: &address,
                data_type: &data_type,
                direction: if input {
                    "input"
                } else if output {
                    "output"
                } else {
                    ""
                },
                panel: channel.map_or("", |c| c.location.as_str()),
                page: "",
                device: &device_text,
                ..Fields::default()
            },
        );
    }
    if no_address > 0 {
        out.warn(
            0,
            format!(
                "{no_address} tag(s) have no absolute address in the file (only I or Q): imported \
                 without an address, the I/O type from the direction and data type"
            ),
        );
    }
}

/// OpenECraft's `get_plc_points` JSON.
pub fn parse_openecraft_json(text: &str, file: &str) -> DrawingResult {
    let mut out = Collector::new(file, DrawingFormat::Openecraft);
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(text) else {
        out.error(0, "Not valid JSON");
        return out.result();
    };
    let list = match &doc {
        serde_json::Value::Array(list) => Some(list),
        serde_json::Value::Object(o) => o.get("points").and_then(|p| p.as_array()),
        _ => None,
    };
    let Some(list) = list else {
        out.error(
            0,
            "Expected a list of PLC points (openecraft-cli get_plc_points)",
        );
        return out.result();
    };
    static PORT: LazyLock<Regex> = LazyLock::new(|| re(r":[^:]*$"));
    for (i, p) in list.iter().enumerate() {
        let Some(o) = p.as_object() else { continue };
        let s = |k: &str| match o.get(k) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Number(n)) => n
                .as_f64()
                .map(crate::rules::js_number_text)
                .unwrap_or_default(),
            _ => String::new(),
        };
        let connected = s("connected");
        let device_full = PORT.replace(&connected, "").into_owned();
        let comment = s("comment");
        if connected.is_empty() && (is_spare(&[&comment]) || comment.is_empty()) {
            out.spares += 1;
            continue;
        }
        let (location, device) = split_device_tag(&device_full);
        let symbolic = s("symbolic");
        let card = s("card");
        out.add(
            i + 1,
            Fields {
                tag: if symbolic.is_empty() {
                    &device
                } else {
                    &symbolic
                },
                description: &comment,
                type_col: &s("kind"),
                address: &s("address"),
                data_type: &s("data_type"),
                panel: &location,
                page: &s("page"),
                device: if device_full.is_empty() {
                    &card
                } else {
                    &device_full
                },
                ..Fields::default()
            },
        );
    }
    out.result()
}

/// A Siemens PLC tag table exported as XML: `SW.Tags.PlcTag` objects with Name, LogicalAddress,
/// DataTypeName and a multilingual Comment.
pub fn parse_siemens_xml(text: &str, file: &str) -> DrawingResult {
    let mut out = Collector::new(file, DrawingFormat::Tagtable);
    let root = match xml::parse(text) {
        Ok(root) => root,
        Err(error) => {
            out.error(0, format!("Not valid XML: {error}"));
            return out.result();
        }
    };
    let field =
        |tag: &Node, name: &str| text_of(tag.child("AttributeList").and_then(|a| a.child(name)));
    for (i, tag) in root.all("SW.Tags.PlcTag").into_iter().enumerate() {
        let name = field(tag, "Name");
        let address = field(tag, "LogicalAddress");
        let data_type = field(tag, "DataTypeName");
        // The comment's first language with text, English preferred.
        let mut texts: Vec<(String, String)> = Vec::new();
        for ml in tag.all("MultilingualText") {
            if ml.attr("CompositionName") != Some("Comment") {
                continue;
            }
            for item in ml.all("MultilingualTextItem") {
                let culture = field(item, "Culture");
                let text = field(item, "Text");
                if !text.is_empty() {
                    texts.push((culture, text));
                }
            }
        }
        let comment = texts
            .iter()
            .find(|(c, _)| c.to_lowercase().starts_with("en"))
            .or(texts.first())
            .map(|(_, t)| t.clone())
            .unwrap_or_default();
        let (device, description) = if crate::rules::starts_with_device(&comment) {
            strip_device_prefix(&comment)
        } else {
            (String::new(), comment.trim().to_owned())
        };
        if is_spare(&[&name, &description]) {
            out.spares += 1;
            continue;
        }
        let (location, _) = split_device_tag(&device);
        out.add(
            i + 1,
            Fields {
                tag: &name,
                description: &description,
                address: &address,
                data_type: &data_type,
                panel: &location,
                device: &device,
                ..Fields::default()
            },
        );
    }
    out.result()
}

#[cfg(test)]
mod tests {
    use crate::{PointType, parse_text};

    #[test]
    fn builds_the_address_from_byte_bit_and_io_type() {
        let aml = r#"<CAEXFile><InstanceHierarchy Name="p"><InternalElement Name="Tags" ID="T">
      <ExternalInterface Name="ZSO-112B" RefBaseClassPath="AutomationProjectConfigurationInterfaceClassLib/Tag" ID="a">
        <Attribute Name="DataType"><Value>Bool</Value></Attribute><Attribute Name="IoType"><Value>Input</Value></Attribute>
        <Attribute Name="LogicalAddress"><Value>100.2</Value></Attribute><Attribute Name="Comment"><Value>Valve open</Value></Attribute></ExternalInterface>
      <ExternalInterface Name="FT-1" RefBaseClassPath="AutomationProjectConfigurationInterfaceClassLib/Tag" ID="b">
        <Attribute Name="DataType"><Value>Int</Value></Attribute><Attribute Name="IoType"><Value>Input</Value></Attribute>
        <Attribute Name="LogicalAddress"><Value>256</Value></Attribute></ExternalInterface>
    </InternalElement></InstanceHierarchy></CAEXFile>"#;
        let r = parse_text("x.aml", aml);
        let brief: Vec<_> = r
            .points
            .iter()
            .map(|p| {
                (
                    p.tag.as_str(),
                    p.point_type,
                    p.address.as_str(),
                    p.description.as_str(),
                )
            })
            .collect();
        assert_eq!(
            brief,
            vec![
                ("ZSO-112B", PointType::Di, "I100.2", "Valve open"),
                ("FT-1", PointType::Ai, "IW256", "")
            ]
        );
    }

    #[test]
    fn reports_a_file_without_tags() {
        let r = parse_text(
            "hw.aml",
            r#"<CAEXFile><InstanceHierarchy Name="x"><InternalElement Name="PLC"/></InstanceHierarchy></CAEXFile>"#,
        );
        assert!(r.points.is_empty());
        assert!(r.errors[0].message.contains("No I/O points"));
    }

    #[test]
    fn reads_a_siemens_tag_table_xml() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<Document><Engineering version="V18" />
<SW.Tags.PlcTagTable ID="0"><AttributeList><Name>Lab I/O</Name></AttributeList><ObjectList>
 <SW.Tags.PlcTag ID="1" CompositionName="Tags"><AttributeList><DataTypeName>Bool</DataTypeName><LogicalAddress>%I0.0</LogicalAddress><Name>START_PB</Name></AttributeList>
  <ObjectList><MultilingualText ID="2" CompositionName="Comment"><ObjectList>
   <MultilingualTextItem ID="3" CompositionName="Items"><AttributeList><Culture>de-DE</Culture><Text>Taster Start</Text></AttributeList></MultilingualTextItem>
   <MultilingualTextItem ID="4" CompositionName="Items"><AttributeList><Culture>en-US</Culture><Text>-S1 Start push button</Text></AttributeList></MultilingualTextItem>
  </ObjectList></MultilingualText></ObjectList></SW.Tags.PlcTag>
 <SW.Tags.PlcTag ID="5" CompositionName="Tags"><AttributeList><DataTypeName>Int</DataTypeName><LogicalAddress>%IW64</LogicalAddress><Name>Tank_level</Name></AttributeList></SW.Tags.PlcTag>
 <SW.Tags.PlcTag ID="6" CompositionName="Tags"><AttributeList><DataTypeName>Bool</DataTypeName><LogicalAddress>%I0.7</LogicalAddress><Name>Spare_I0_7</Name></AttributeList></SW.Tags.PlcTag>
</ObjectList></SW.Tags.PlcTagTable></Document>"#;
        let r = parse_text("PLC tags.xml", xml);
        assert_eq!(r.format, crate::DrawingFormat::Tagtable);
        assert_eq!(r.points.len(), 2);
        assert_eq!(r.points[0].tag, "START_PB");
        assert_eq!(r.points[0].description, "Start push button");
        assert_eq!(r.points[0].reference.device, "-S1");
        assert_eq!(r.points[1].point_type, PointType::Ai);
        assert_eq!(r.spares, 1);
    }
}
