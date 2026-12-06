//! GSDML (PROFINET device description): a read-only device summary. Tools
//! has no PROFINET client, so nothing is applied; the summary lists the
//! vendor, device and modules with their cyclic IO data sizes.

use std::collections::HashMap;

use super::xml::{self, Element};
use super::{clip, count};
use crate::proposal::{
    Change, Citation, Confidence, Group, Item, ItemId, Locator, Proposal, Summary,
};

/// Shown with every GSDML summary.
pub const UNSUPPORTED: &str = "PROFINET isn't supported in Voltrus Tools. If the device also speaks Modbus TCP, OPC UA or S7, drop its manual or add that connection instead";

/// Bytes of a GSDML `DataItem` type, when fixed.
fn size(data_type: &str, length: Option<&str>) -> Option<u32> {
    Some(match data_type {
        "Integer8" | "Unsigned8" | "OctetString_S" => 1,
        "Integer16" | "Unsigned16" | "N2" | "V2" | "E2" => 2,
        "Integer32" | "Unsigned32" | "Float32" | "N4" | "C4" => 4,
        "Integer64" | "Unsigned64" | "Float64" => 8,
        "OctetString" | "VisibleString" | "UnicodeString8" => length?.parse().ok()?,
        "Float32+Unsigned8" => 5,
        "Unsigned8+Unsigned8" => 2,
        "Unsigned16_S" | "Integer16_S" => 2,
        _ => return None,
    })
}

/// Input and output bytes of the `IOData` below `element`; `None` when a
/// type's size isn't known.
fn io_bytes(element: &Element) -> (Option<u32>, Option<u32>) {
    let total = |direction: &str| {
        let mut items = Vec::new();
        element.find_all(direction, &mut items);
        let mut sum = 0;
        for direction in items {
            for item in direction.children_named("DataItem") {
                sum += size(item.attr("DataType")?, item.attr("Length"))?;
            }
        }
        Some(sum)
    };
    (total("Input"), total("Output"))
}

fn bytes_text(bytes: Option<u32>) -> String {
    bytes.map_or_else(|| "?".to_owned(), |n| n.to_string())
}

pub fn read(text: &str, stem: &str, proposal: &mut Proposal) -> Result<(), String> {
    let root = xml::parse(text)?;
    let mut texts: HashMap<&str, &str> = HashMap::new();
    if let Some(primary) = root.find("PrimaryLanguage") {
        for entry in primary.children_named("Text") {
            if let (Some(id), Some(value)) = (entry.attr("TextId"), entry.attr("Value")) {
                texts.insert(id, value);
            }
        }
    }
    let text_of = |element: Option<&Element>| {
        element
            .and_then(|element| element.attr("TextId"))
            .and_then(|id| texts.get(id).copied())
            .unwrap_or_default()
            .to_owned()
    };
    let identity = root
        .find("DeviceIdentity")
        .ok_or("it has no DeviceIdentity")?;
    let vendor = identity
        .child("VendorName")
        .and_then(|name| name.attr("Value"))
        .unwrap_or_default()
        .to_owned();
    let info = text_of(identity.child("InfoText"));
    let family = root.find("Family");
    let product = family
        .and_then(|family| family.attr("ProductFamily"))
        .map_or_else(|| stem.to_owned(), str::to_owned);

    let mut facts = vec![
        ("Vendor".to_owned(), vendor.clone()),
        (
            "Vendor ID".to_owned(),
            identity.attr("VendorID").unwrap_or_default().to_owned(),
        ),
        (
            "Device ID".to_owned(),
            identity.attr("DeviceID").unwrap_or_default().to_owned(),
        ),
    ];
    if let Some(main) = family.and_then(|family| family.attr("MainFamily")) {
        facts.push(("Family".into(), main.to_owned()));
    }
    let mut lines = Vec::new();
    let mut access_points = Vec::new();
    root.find_all("DeviceAccessPointItem", &mut access_points);
    for dap in &access_points {
        let name = text_of(dap.child("ModuleInfo").and_then(|info| info.child("Name")));
        let order = dap
            .child("ModuleInfo")
            .and_then(|info| info.child("OrderNumber"))
            .and_then(|order| order.attr("Value"))
            .unwrap_or_default();
        let label = match (name.is_empty(), order.is_empty()) {
            (false, false) => format!("{name} ({order})"),
            (false, true) => name,
            (true, _) => dap.attr("ID").unwrap_or("access point").to_owned(),
        };
        facts.push(("Access point".into(), label));
    }
    let mut modules = Vec::new();
    root.find_all("ModuleItem", &mut modules);
    for module in &modules {
        let name = match text_of(
            module
                .child("ModuleInfo")
                .and_then(|info| info.child("Name")),
        ) {
            name if name.is_empty() => module.attr("ID").unwrap_or("module").to_owned(),
            name => name,
        };
        let (input, output) = io_bytes(module);
        lines.push(format!(
            "{name}: {} in, {} out",
            count_bytes(input),
            count_bytes(output)
        ));
    }
    if modules.is_empty() {
        lines.push("No IO modules listed".into());
    }
    lines.push(UNSUPPORTED.into());
    facts.retain(|(_, value)| !value.is_empty());
    let mut item = Item::new(
        ItemId(0),
        Change::DeviceSummary(Summary {
            title: product.clone(),
            facts,
            lines,
        }),
        Confidence::High,
    )
    .cite(Citation {
        doc: 0,
        at: Locator::Section {
            section: "DeviceIdentity".into(),
        },
        quote: clip(&format!("{vendor} {info}"), 160),
    });
    item.note = Some(format!("{} described", count(modules.len(), "module")));
    proposal.groups.push(Group {
        title: product,
        protocol: None,
        items: vec![item],
    });
    Ok(())
}

fn count_bytes(bytes: Option<u32>) -> String {
    match bytes {
        Some(1) => "1 byte".into(),
        other => format!("{} bytes", bytes_text(other)),
    }
}
