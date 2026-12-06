//! BACnet EDE (engineering data exchange, the B.I.G.-EU layout, 2.x): a
//! BACnet/IP client per device instance, and the objects the file lists.
//! The client reads every object of its device, so the object rows name
//! what to expect rather than add anything to read.

use std::collections::BTreeMap;

use vt_protocol::{BacnetClientSpec, Protocol, SessionSpec};

use super::table::split_row;
use super::{clip, count};
use crate::proposal::{
    Change, Citation, Confidence, Group, Item, ItemId, Locator, PointDraft, Proposal, Target,
};

/// Columns of the EDE 2.x layout, used when the file has no header row.
const LAYOUT: [&str; 6] = [
    "keyname",
    "device obj.-instance",
    "object-name",
    "object-type",
    "object-instance",
    "description",
];

/// BACnet object types by number (ASHRAE 135, `BACnetObjectType`).
fn object_type(number: u32) -> String {
    let name = match number {
        0 => "analog-input",
        1 => "analog-output",
        2 => "analog-value",
        3 => "binary-input",
        4 => "binary-output",
        5 => "binary-value",
        6 => "calendar",
        7 => "command",
        8 => "device",
        9 => "event-enrollment",
        10 => "file",
        11 => "group",
        12 => "loop",
        13 => "multi-state-input",
        14 => "multi-state-output",
        15 => "notification-class",
        16 => "program",
        17 => "schedule",
        19 => "multi-state-value",
        20 => "trend-log",
        _ => return format!("object-type-{number}"),
    };
    name.to_owned()
}

/// Common BACnet engineering units (`BACnetEngineeringUnits`) as symbols.
fn unit(code: u32) -> Option<&'static str> {
    Some(match code {
        5 => "V",
        3 => "A",
        47 => "W",
        48 => "kW",
        19 => "kWh",
        27 => "Hz",
        29 => "%RH",
        53 => "Pa",
        54 => "kPa",
        55 => "bar",
        62 => "°C",
        63 => "K",
        64 => "°F",
        95 => "",
        98 => "%",
        104 => "rpm",
        _ => return None,
    })
}

pub fn read(text: &str, stem: &str, proposal: &mut Proposal) -> Result<(), String> {
    let lines: Vec<&str> = text.lines().collect();
    let separator = if lines
        .iter()
        .take(20)
        .filter(|line| line.contains(';'))
        .count()
        >= 2
    {
        ';'
    } else {
        ','
    };
    // The header is a comment row naming the columns.
    let header: Vec<String> = lines
        .iter()
        .take(40)
        .find(|line| {
            let lower = line.to_ascii_lowercase();
            lower.contains("object-type") && lower.contains("object-instance")
        })
        .map(|line| {
            split_row(line.trim_start_matches('#'), separator)
                .into_iter()
                .map(|cell| cell.trim().to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_else(|| LAYOUT.iter().map(|&name| name.to_owned()).collect());
    let column = |names: &[&str]| {
        header
            .iter()
            .position(|cell| names.iter().any(|name| cell == name))
    };
    let device_col = column(&[
        "device obj.-instance",
        "device-instance",
        "device obj-instance",
    ])
    .ok_or("no device instance column")?;
    let name_col = column(&["object-name"]).ok_or("no object-name column")?;
    let type_col = column(&["object-type"]).ok_or("no object-type column")?;
    let instance_col = column(&["object-instance"]).ok_or("no object-instance column")?;
    let unit_col = column(&["unit-code", "unit code"]);
    let description_col = column(&["description"]);

    struct Row {
        line: u32,
        raw: String,
        name: String,
        object_type: u32,
        instance: u32,
        unit: Option<u32>,
    }
    let mut devices: BTreeMap<u32, Vec<Row>> = BTreeMap::new();
    let mut bad = 0;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cells = split_row(trimmed, separator);
        let cell = |col: usize| cells.get(col).map_or("", |cell| cell.trim());
        let (Ok(device), Ok(object_type), Ok(instance)) = (
            cell(device_col).parse::<u32>(),
            cell(type_col).parse::<u32>(),
            cell(instance_col).parse::<u32>(),
        ) else {
            // The header block (PROJECT_NAME;…, VERSION_OF_LAYOUT;…) and broken rows.
            if cells.len() > 4 {
                bad += 1;
            }
            continue;
        };
        let mut name = cell(name_col).to_owned();
        if name.is_empty() {
            name = description_col.map(cell).unwrap_or_default().to_owned();
        }
        devices.entry(device).or_default().push(Row {
            line: u32::try_from(index + 1).unwrap_or(u32::MAX),
            raw: trimmed.to_owned(),
            name,
            object_type,
            instance,
            unit: unit_col.and_then(|col| cell(col).parse().ok()),
        });
    }
    if bad > 0 {
        proposal.notes.push(format!(
            "Skipped {} without a device, object type or instance number",
            count(bad, "row")
        ));
    }
    let several = devices.len() > 1;
    for (device, rows) in devices {
        let device_row = rows
            .iter()
            .find(|row| row.object_type == 8 && row.instance == device);
        let title = match device_row {
            Some(row) if !row.name.is_empty() => row.name.clone(),
            _ if several => format!("{stem} · device {device}"),
            _ => stem.to_owned(),
        };
        let connection = ItemId(0);
        let mut first = Item::new(
            connection,
            Change::NewConnection {
                name: title.clone(),
                spec: SessionSpec::BacnetClient(BacnetClientSpec {
                    host: String::new(),
                    device_instance: Some(device),
                    ..BacnetClientSpec::default()
                }),
                document_host: None,
            },
            Confidence::High,
        );
        if let Some(row) = device_row {
            first = first.cite(Citation {
                doc: 0,
                at: Locator::Line { line: row.line },
                quote: clip(&row.raw, 160),
            });
        }
        let mut items = vec![first];
        for row in rows.iter().filter(|row| row.object_type != 8) {
            let id = ItemId(u32::try_from(items.len()).unwrap_or(u32::MAX));
            let unit_text = row.unit.and_then(unit).filter(|unit| !unit.is_empty());
            let mut item = Item::new(
                id,
                Change::Point {
                    target: Target::New { item: connection },
                    point: PointDraft::Bacnet {
                        object_type: object_type(row.object_type),
                        instance: row.instance,
                        name: row.name.clone(),
                        unit: unit_text.map(str::to_owned),
                    },
                },
                Confidence::High,
            )
            .cite(Citation {
                doc: 0,
                at: Locator::Line { line: row.line },
                quote: clip(&row.raw, 160),
            });
            if let (Some(code), None) = (row.unit, unit_text)
                && code != 95
            {
                item = item.with_note(format!("BACnet unit code {code}"));
            }
            items.push(item);
        }
        proposal.groups.push(Group {
            title,
            protocol: Some(Protocol::Bacnet),
            items,
        });
    }
    // Item ids are unique per proposal: renumber across groups.
    let mut next = 0;
    for group in &mut proposal.groups {
        let base = next;
        for item in &mut group.items {
            item.id = ItemId(item.id.0 + base);
            if let Change::Point {
                target: Target::New { item: target },
                ..
            } = &mut item.change
            {
                *target = ItemId(target.0 + base);
            }
            next = next.max(item.id.0 + 1);
        }
    }
    proposal.notes.push(
        "The BACnet client reads every object of its device; the object rows show what the file lists"
            .into(),
    );
    Ok(())
}
