//! Modbus point lists as `modbus-point-list.csv`, the format of the
//! voltrus.id Modbus addressing playbook: one row per point with its area,
//! 0-based offset, type, word order, scale, offset and unit. Import reads it
//! into the editor's blocks (one named block per point); export writes a
//! connection's points back out.

use vt_protocol::{Area, DataType, ModbusMasterSpec, WordOrder};

use crate::forms::BlockForm;

/// The playbook's columns, in its order.
pub const COLUMNS: [&str; 18] = [
    "device",
    "unit_id",
    "name",
    "description",
    "area",
    "function_code",
    "offset",
    "manual_number",
    "data_type",
    "word_order",
    "scale",
    "value_offset",
    "unit",
    "access",
    "poll_ms",
    "verified_with",
    "verified_value",
    "notes",
];

/// The suggested file name.
pub const FILE_NAME: &str = "modbus-point-list.csv";

/// What an import found.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    /// The device whose rows were read (the first one in the file).
    pub device: String,
    pub blocks: Vec<BlockForm>,
    /// The order most multi-register points give; `None` when none give one.
    pub word_order: Option<WordOrder>,
    pub unit_id: Option<u8>,
    pub poll_ms: Option<u64>,
    /// Rows left out and why, mixed word orders, other devices.
    pub warnings: Vec<String>,
}

fn area_of(text: &str) -> Option<Area> {
    Some(
        match text
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '_', '-'], "")
            .as_str()
        {
            "holding" | "hr" | "holdingregister" | "holdingregisters" | "4x" => Area::Holding,
            "input" | "ir" | "inputregister" | "inputregisters" | "3x" => Area::Input,
            "coil" | "coils" | "0x" => Area::Coil,
            "discrete" | "di" | "discreteinput" | "discreteinputs" | "1x" => Area::Discrete,
            _ => return None,
        },
    )
}

fn area_of_function(text: &str) -> Option<Area> {
    match text.trim().trim_start_matches("FC").trim_start_matches('0') {
        "1" | "5" | "15" => Some(Area::Coil),
        "2" => Some(Area::Discrete),
        "3" | "6" | "16" => Some(Area::Holding),
        "4" => Some(Area::Input),
        _ => None,
    }
}

/// The area and 0-based offset of a Modicon number: 40001 is holding 0,
/// 300001 is input 0, 000001 is coil 0.
fn from_modicon(text: &str) -> Option<(Area, u16)> {
    let digits = text.trim();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number: u32 = digits.parse().ok()?;
    let (area, base) = match (digits.len(), digits.as_bytes()[0]) {
        (5, b'4') => (Area::Holding, 40_001),
        (5, b'3') => (Area::Input, 30_001),
        (5, b'1') => (Area::Discrete, 10_001),
        (6, b'4') => (Area::Holding, 400_001),
        (6, b'3') => (Area::Input, 300_001),
        (6, b'1') => (Area::Discrete, 100_001),
        (6, b'0') | (5, b'0') => (Area::Coil, 1),
        _ => return None,
    };
    u16::try_from(number.checked_sub(base)?)
        .ok()
        .map(|offset| (area, offset))
}

/// Parse CSV text into rows of fields: quoted fields, doubled quotes, commas
/// and line breaks inside quotes, CRLF.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') if field.is_empty() => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|field| !field.trim().is_empty()));
    rows
}

/// Read a point list. Rows for the first device are taken; others are
/// counted in the warnings.
pub fn import(text: &str) -> Result<Imported, String> {
    let rows = parse_csv(text);
    let Some((header, body)) = rows.split_first() else {
        return Err("The file is empty".into());
    };
    let header: Vec<String> = header
        .iter()
        .map(|name| name.trim().to_ascii_lowercase())
        .collect();
    let column = |name: &str| header.iter().position(|title| title == name);
    let has_address = column("offset").is_some() || column("manual_number").is_some();
    if column("name").is_none() || !has_address {
        return Err(
            "This is not a Modbus point list: it needs at least the name and offset (or \
             manual_number) columns of modbus-point-list.csv"
                .into(),
        );
    }
    let get = |row: &[String], name: &str| -> String {
        column(name)
            .and_then(|index| row.get(index))
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    };

    let mut imported = Imported {
        device: String::new(),
        blocks: Vec::new(),
        word_order: None,
        unit_id: None,
        poll_ms: None,
        warnings: Vec::new(),
    };
    let mut other_devices: Vec<String> = Vec::new();
    let mut other_rows = 0;
    let mut orders: Vec<WordOrder> = Vec::new();
    for (index, row) in body.iter().enumerate() {
        let line = index + 2;
        let device = get(row, "device");
        if imported.blocks.is_empty() && imported.device.is_empty() {
            imported.device.clone_from(&device);
        }
        if device != imported.device {
            other_rows += 1;
            if !other_devices.contains(&device) {
                other_devices.push(device);
            }
            continue;
        }
        let name = get(row, "name");
        let skip = |why: String| format!("Line {line} ({name}): {why}");
        let modicon = from_modicon(&get(row, "manual_number"));
        let area = area_of(&get(row, "area"))
            .or_else(|| area_of_function(&get(row, "function_code")))
            .or(modicon.map(|(area, _)| area));
        let Some(area) = area else {
            imported
                .warnings
                .push(skip("no area or function code, left out".into()));
            continue;
        };
        let offset_text = get(row, "offset");
        let start = if offset_text.is_empty() {
            modicon.map(|(_, offset)| offset)
        } else {
            offset_text.parse::<u16>().ok()
        };
        let Some(start) = start else {
            imported.warnings.push(skip(format!(
                "offset \"{offset_text}\" is not 0 to 65535, left out"
            )));
            continue;
        };
        let type_text = get(row, "data_type");
        let data_type = if area.is_bit() || type_text.is_empty() {
            DataType::U16
        } else if let Some(data_type) = DataType::parse(&type_text) {
            data_type
        } else {
            imported.warnings.push(skip(format!(
                "type \"{type_text}\" can't be read by Voltrus Tools, left out"
            )));
            continue;
        };
        if !area.is_bit()
            && data_type.words() > 1
            && let Some(order) = WordOrder::parse(&get(row, "word_order"))
        {
            orders.push(order);
        }
        let number = |name: &str, default: f64| -> f64 {
            get(row, name)
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .unwrap_or(default)
        };
        let scale = number("scale", 1.0);
        if imported.unit_id.is_none() {
            imported.unit_id = get(row, "unit_id").parse().ok();
        }
        if imported.poll_ms.is_none() {
            imported.poll_ms = get(row, "poll_ms").parse().ok();
        }
        let description = get(row, "description");
        imported.blocks.push(BlockForm {
            name: if name.is_empty() {
                description.chars().take(80).collect()
            } else {
                name.chars().take(80).collect()
            },
            area,
            start: start.to_string(),
            count: "1".into(),
            data_type,
            unit: get(row, "unit"),
            scale: if area.is_bit() || scale == 0.0 {
                1.0
            } else {
                scale
            },
            offset: if area.is_bit() {
                0.0
            } else {
                number("value_offset", 0.0)
            },
        });
    }
    if let Some(&first) = orders.first() {
        let mut counts: Vec<(WordOrder, usize)> = Vec::new();
        for order in &orders {
            match counts.iter_mut().find(|(seen, _)| seen == order) {
                Some((_, count)) => *count += 1,
                None => counts.push((*order, 1)),
            }
        }
        let (order, _) = counts
            .iter()
            .copied()
            .max_by_key(|(order, count)| (*count, *order == first))
            .unwrap_or((first, 0));
        imported.word_order = Some(order);
        if counts.len() > 1 {
            imported.warnings.push(format!(
                "The points use {} word orders; the connection reads all of them as {} (the \
                 most common). Check the others with Decode in all orders in the inspector.",
                counts.len(),
                order.name()
            ));
        }
    }
    if other_rows > 0 {
        imported.warnings.push(format!(
            "{other_rows} {} for {} left out: a connection reads one device.",
            if other_rows == 1 { "row" } else { "rows" },
            other_devices
                .iter()
                .map(|device| if device.is_empty() {
                    "(no device)"
                } else {
                    device.as_str()
                })
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if imported.blocks.is_empty() {
        return Err(imported
            .warnings
            .first()
            .cloned()
            .unwrap_or_else(|| "The point list has no points".into()));
    }
    Ok(imported)
}

fn quote(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

fn function_code(area: Area) -> u8 {
    match area {
        Area::Coil => 1,
        Area::Discrete => 2,
        Area::Holding => 3,
        Area::Input => 4,
    }
}

/// A device name the point list can carry: lowercase, words joined by `-`.
fn device_slug(name: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_owned()
}

/// A connection's points as `modbus-point-list.csv`: one row per value,
/// named as the points pane names them.
pub fn export(name: &str, spec: &ModbusMasterSpec) -> String {
    let device = device_slug(name);
    let mut out = COLUMNS.join(",");
    out.push('\n');
    for block in &spec.blocks {
        for index in 0..block.count {
            let Some(address) = block.address_of(index) else {
                break;
            };
            let point = if block.count == 1 {
                block.name.clone()
            } else {
                format!("{} {}", block.name, index + 1)
            };
            let bit = block.area.is_bit();
            let multi = !bit && block.data_type.words() > 1;
            let cells = [
                device.clone(),
                spec.unit_id.to_string(),
                point,
                String::new(),
                match block.area {
                    Area::Holding => "holding",
                    Area::Input => "input",
                    Area::Coil => "coil",
                    Area::Discrete => "discrete",
                }
                .to_owned(),
                function_code(block.area).to_string(),
                address.to_string(),
                block.area.modicon_label(address),
                if bit {
                    "bool".to_owned()
                } else {
                    block.data_type.short().to_owned()
                },
                if multi {
                    spec.word_order.code().to_owned()
                } else {
                    "n/a".to_owned()
                },
                if bit {
                    "1".to_owned()
                } else {
                    block.scale.to_string()
                },
                if bit {
                    "0".to_owned()
                } else {
                    block.offset.to_string()
                },
                block.unit.clone(),
                if block.area.writable() { "rw" } else { "r" }.to_owned(),
                spec.poll_ms.to_string(),
                String::new(),
                String::new(),
                String::new(),
            ];
            out.push_str(
                &cells
                    .iter()
                    .map(|cell| quote(cell))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use vt_protocol::RegisterBlock;

    use super::*;
    use crate::forms::MasterForm;

    /// The playbook's sample file (voltrus.id
    /// /playbooks/modbus-addressing/modbus-point-list.csv).
    const PLAYBOOK: &str = include_str!("../fixtures/modbus-point-list.csv");

    #[test]
    fn the_playbook_sample_imports_its_first_device() {
        let imported = import(PLAYBOOK).unwrap();
        assert_eq!(imported.device, "meter-01");
        assert_eq!(imported.blocks.len(), 4);
        assert_eq!(imported.unit_id, Some(1));
        assert_eq!(imported.poll_ms, Some(1000));
        assert_eq!(imported.word_order, Some(WordOrder::Big));
        let voltage = &imported.blocks[0];
        assert_eq!(voltage.name, "MTR01_V_L1N");
        assert_eq!((voltage.area, voltage.start.as_str()), (Area::Input, "0"));
        assert_eq!(voltage.data_type, DataType::F32);
        assert_eq!(voltage.unit, "V");
        assert_eq!(imported.blocks[1].start, "70");
        assert_eq!(
            imported.warnings,
            ["4 rows for vfd-03 left out: a connection reads one device."]
        );
    }

    #[test]
    fn scale_value_offset_and_low_word_first_come_through() {
        let text = PLAYBOOK
            .lines()
            .enumerate()
            .filter(|(index, line)| *index == 0 || line.starts_with("vfd-03"))
            .map(|(_, line)| line)
            .collect::<Vec<_>>()
            .join("\n");
        let imported = import(&text).unwrap();
        assert_eq!(imported.device, "vfd-03");
        assert_eq!(imported.unit_id, Some(3));
        let frequency = &imported.blocks[0];
        assert_eq!(frequency.start, "3202");
        assert!((frequency.scale - 0.01).abs() < 1e-12);
        let runtime = &imported.blocks[3];
        assert_eq!(runtime.data_type, DataType::U32);
        // The only 32-bit point is low word first.
        assert_eq!(imported.word_order, Some(WordOrder::Little));
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
    }

    #[test]
    fn modicon_numbers_fill_in_a_missing_offset_and_area() {
        let text = "name,manual_number,data_type,value_offset,scale\n\
                    Temp,30011,i16,-40,0.1\n\
                    Energy,400101,u64,,\n\
                    Run,000003,,,\n";
        let imported = import(text).unwrap();
        let b = &imported.blocks;
        assert_eq!((b[0].area, b[0].start.as_str()), (Area::Input, "10"));
        assert!((b[0].offset + 40.0).abs() < f64::EPSILON);
        assert_eq!(
            (b[1].area, b[1].start.as_str(), b[1].data_type),
            (Area::Holding, "100", DataType::U64)
        );
        assert_eq!((b[2].area, b[2].start.as_str()), (Area::Coil, "2"));
    }

    #[test]
    fn bad_rows_are_left_out_with_a_reason_and_orders_are_voted() {
        let text = "name,area,offset,data_type,word_order\n\
                    A,holding,0,f32,CDAB\n\
                    B,holding,2,f32,CDAB\n\
                    C,holding,4,f32,ABCD\n\
                    D,holding,x,u16,\n\
                    E,holding,6,string,\n\
                    F,,8,u16,\n";
        let imported = import(text).unwrap();
        assert_eq!(imported.blocks.len(), 3);
        assert_eq!(imported.word_order, Some(WordOrder::Little));
        assert_eq!(imported.warnings.len(), 4, "{:?}", imported.warnings);
        assert!(imported.warnings[0].starts_with("Line 5 (D)"));
        assert!(imported.warnings[3].contains("2 word orders"));
        assert!(import("hello,world\n1,2\n").is_err());
        assert!(import("").is_err());
    }

    #[test]
    fn quoted_fields_keep_commas_quotes_and_line_breaks() {
        let rows = parse_csv("a,\"b, c\",\"say \"\"hi\"\"\"\r\n\"two\nlines\",x,\n");
        assert_eq!(rows[0], ["a", "b, c", "say \"hi\""]);
        assert_eq!(rows[1], ["two\nlines", "x", ""]);
    }

    #[test]
    fn export_then_import_gives_the_same_blocks() {
        let spec = ModbusMasterSpec {
            unit_id: 7,
            poll_ms: 500,
            word_order: WordOrder::Reversed,
            blocks: vec![
                RegisterBlock {
                    name: "Voltage, L1".into(),
                    area: Area::Input,
                    start: 0,
                    count: 1,
                    data_type: DataType::F32,
                    unit: "V".into(),
                    scale: 1.0,
                    offset: 0.0,
                },
                RegisterBlock {
                    name: "Temp".into(),
                    area: Area::Holding,
                    start: 100,
                    count: 2,
                    data_type: DataType::I16,
                    unit: "°C".into(),
                    scale: 0.1,
                    offset: -40.0,
                },
                RegisterBlock {
                    name: "Energy".into(),
                    area: Area::Holding,
                    start: 200,
                    count: 1,
                    data_type: DataType::U64,
                    unit: "Wh".into(),
                    scale: 1.0,
                    offset: 0.0,
                },
                RegisterBlock {
                    name: "Run".into(),
                    area: Area::Coil,
                    start: 3,
                    count: 1,
                    data_type: DataType::U16,
                    unit: String::new(),
                    scale: 1.0,
                    offset: 0.0,
                },
            ],
            ..ModbusMasterSpec::default()
        };
        let csv = export("Meter 01 (roof)", &spec);
        let header = csv.lines().next().unwrap();
        assert_eq!(header, COLUMNS.join(","));
        assert!(
            csv.contains("meter-01-roof,7,\"Voltage, L1\",,input,4,0,30001,f32,DCBA,1,0,V,r,500")
        );
        assert!(csv.contains("Temp 2,,holding,3,101,40102,i16,n/a,0.1,-40,°C,rw"));
        let imported = import(&csv).unwrap();
        assert_eq!(imported.unit_id, Some(7));
        assert_eq!(imported.word_order, Some(WordOrder::Reversed));
        let mut form = MasterForm::from_spec("Meter", &spec);
        form.blocks = imported.blocks;
        let (_, back) = form.build().unwrap();
        assert_eq!(back.point_count(), spec.point_count());
        assert_eq!(back.blocks[2].name, "Temp 2");
        assert_eq!(back.blocks[2].start, 101);
        assert!((back.blocks[2].offset + 40.0).abs() < f64::EPSILON);
        assert_eq!(back.blocks[3].data_type, DataType::U64);
        assert_eq!(back.blocks[4].area, Area::Coil);
    }
}
