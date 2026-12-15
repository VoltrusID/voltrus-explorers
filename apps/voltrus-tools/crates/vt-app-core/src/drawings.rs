//! A drawing's I/O list next to a connection (`docs/drawings.md`): the PLC tags a connection has,
//! from its running session or its saved settings, and drawn points added to it as tags or
//! registers. The reading and the comparison are `mt-drawings`.

/// The reader and its CSV writers, for the app.
pub use mt_drawings as reader;
pub use mt_drawings::drift::{Drift, DriftKind, DriftRow, PlcTag, drift};
pub use mt_drawings::{DrawingFormat, DrawingPoint, DrawingResult, PointType};
use vt_protocol::{
    Area, DataType, EnipAddress, EnipPoint, PointInfo, RegisterBlock, S7Address, S7TagSpec, S7Type,
    S7Width, SessionSpec,
};

/// The tags of a running session, in its points' order (index = point id order).
pub fn plc_tags_from_points(points: &[PointInfo]) -> Vec<PlcTag> {
    points
        .iter()
        .map(|p| PlcTag {
            name: p.name.clone(),
            address: p.address.clone(),
            data_type: if p.boolean {
                "Bool".to_owned()
            } else {
                p.data_type.clone()
            },
            description: String::new(),
        })
        .collect()
}

/// The tags a saved connection reads, without connecting: S7 tags, EtherNet/IP tags and Modbus
/// blocks of one value. `None` for connections whose tags only the running session knows.
pub fn plc_tags_from_spec(spec: &SessionSpec) -> Option<Vec<PlcTag>> {
    match spec {
        SessionSpec::S7Client(s7) => Some(
            s7.tags
                .iter()
                .map(|t| PlcTag {
                    name: t.name.clone(),
                    address: t.address.to_string(),
                    data_type: t.data_type.name().to_owned(),
                    description: String::new(),
                })
                .collect(),
        ),
        SessionSpec::EnipClient(enip) if !enip.points.is_empty() => Some(
            enip.points
                .iter()
                .map(|p| PlcTag {
                    name: p.label(),
                    address: p.address.to_string(),
                    data_type: String::new(),
                    description: String::new(),
                })
                .collect(),
        ),
        SessionSpec::ModbusMaster(modbus) if modbus.blocks.iter().all(|b| b.count == 1) => Some(
            modbus
                .blocks
                .iter()
                .map(|b| PlcTag {
                    name: b.name.clone(),
                    address: b.area.modicon_label(b.start),
                    data_type: if b.area.is_bit() {
                        "Bool".to_owned()
                    } else {
                        b.data_type.name().to_owned()
                    },
                    description: String::new(),
                })
                .collect(),
        ),
        _ => None,
    }
}

/// Whether drawn points can be added to this connection as tags or registers.
pub fn can_add(spec: &SessionSpec) -> bool {
    matches!(
        spec,
        SessionSpec::S7Client(_) | SessionSpec::ModbusMaster(_) | SessionSpec::EnipClient(_)
    )
}

/// What adding drawn points to a connection did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Added {
    pub added: usize,
    /// Already on the connection (same address, or same name).
    pub present: usize,
    /// Points whose address this protocol can't read, with why.
    pub skipped: Vec<(String, String)>,
}

/// A Modbus reference (`40101`, `000001`, `30001`) → its area and 0-based address.
fn modbus_reference(address: &str) -> Option<(Area, u16)> {
    let digits: String = address
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if !(5..=6).contains(&digits.len()) || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let area = match digits.as_bytes()[0] {
        b'0' => Area::Coil,
        b'1' => Area::Discrete,
        b'3' => Area::Input,
        b'4' => Area::Holding,
        _ => return None,
    };
    let number: u32 = digits[1..].parse().ok()?;
    let address = u16::try_from(number.checked_sub(1)?).ok()?;
    Some((area, address))
}

fn s7_type(address: &S7Address, point: &DrawingPoint) -> S7Type {
    match address.width {
        S7Width::Bit => S7Type::Bool,
        S7Width::Byte => S7Type::Byte,
        S7Width::Word => S7Type::Int,
        S7Width::DWord if point.point_type.analog() => S7Type::Real,
        S7Width::DWord => S7Type::DInt,
    }
}

/// Adds drawn points to an S7, Modbus or EtherNet/IP client: an S7 tag per point (Bool for a
/// bit, Int for a word, Real for an analog double word), a one-value Modbus block per Modbus
/// reference, an EtherNet/IP tag per Logix tag path. Points already there (same address or
/// name) are left alone; nothing is removed or renamed.
pub fn add_points(spec: &mut SessionSpec, points: &[DrawingPoint]) -> Added {
    let mut out = Added::default();
    let known = |names: &[String], addresses: &[String], point: &DrawingPoint| {
        let key = mt_drawings::match_key(&point.address);
        names.iter().any(|n| n.eq_ignore_ascii_case(&point.tag))
            || (!point.address.trim().is_empty()
                && addresses.iter().any(|a| mt_drawings::match_key(a) == key))
    };
    match spec {
        SessionSpec::S7Client(s7) => {
            for point in points {
                let names: Vec<String> = s7.tags.iter().map(|t| t.name.clone()).collect();
                let addresses: Vec<String> =
                    s7.tags.iter().map(|t| t.address.to_string()).collect();
                if known(&names, &addresses, point) {
                    out.present += 1;
                    continue;
                }
                // German E/A are I/Q; the periphery prefix reads the same address.
                let text = mt_drawings::match_key(&point.address);
                match text.parse::<S7Address>() {
                    Ok(address) => {
                        s7.tags.push(S7TagSpec {
                            name: point.tag.clone(),
                            data_type: s7_type(&address, point),
                            address,
                            unit: point.unit.clone(),
                        });
                        out.added += 1;
                    }
                    Err(error) => out.skipped.push((point.tag.clone(), error)),
                }
            }
        }
        SessionSpec::ModbusMaster(modbus) => {
            for point in points {
                let names: Vec<String> = modbus.blocks.iter().map(|b| b.name.clone()).collect();
                let addresses: Vec<String> = modbus
                    .blocks
                    .iter()
                    .map(|b| b.area.modicon_label(b.start))
                    .collect();
                if known(&names, &addresses, point) {
                    out.present += 1;
                    continue;
                }
                let Some((area, start)) = modbus_reference(&point.address) else {
                    out.skipped.push((
                        point.tag.clone(),
                        format!(
                            "{} is not a Modbus reference (00001, 10001, 30001, 40001)",
                            if point.address.is_empty() {
                                "No address"
                            } else {
                                &point.address
                            }
                        ),
                    ));
                    continue;
                };
                let analog = !area.is_bit();
                modbus.blocks.push(RegisterBlock {
                    name: point.tag.clone(),
                    area,
                    start,
                    count: 1,
                    data_type: DataType::U16,
                    unit: if analog {
                        point.unit.clone()
                    } else {
                        String::new()
                    },
                    scale: 1.0,
                    offset: 0.0,
                });
                out.added += 1;
            }
        }
        SessionSpec::EnipClient(enip) => {
            for point in points {
                let names: Vec<String> = enip.points.iter().map(EnipPoint::label).collect();
                let addresses: Vec<String> =
                    enip.points.iter().map(|p| p.address.to_string()).collect();
                if known(&names, &addresses, point) {
                    out.present += 1;
                    continue;
                }
                let tag = point.address.trim();
                if tag.is_empty() || tag.contains(char::is_whitespace) {
                    out.skipped.push((
                        point.tag.clone(),
                        "No Logix tag path for this point".to_owned(),
                    ));
                    continue;
                }
                enip.points.push(EnipPoint {
                    name: point.tag.clone(),
                    address: EnipAddress::Tag {
                        tag: tag.to_owned(),
                    },
                    unit: point.unit.clone(),
                });
                out.added += 1;
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use vt_protocol::{EnipClientSpec, ModbusMasterSpec, S7ClientSpec};

    fn lab() -> Vec<DrawingPoint> {
        mt_drawings::parse_text(
            "io.csv",
            "Symbolic address;PLC address;Function text\n\
             START_PB;%I0.0;Start\n\
             STOP_PB;E0.1;Stop\n\
             TANK_LEVEL;PEW64;Level\n\
             VALVE_POS;%QD8;Valve\n",
        )
        .points
    }

    #[test]
    fn adds_s7_tags_once() {
        let mut spec = SessionSpec::S7Client(S7ClientSpec {
            tags: Vec::new(),
            ..S7ClientSpec::default()
        });
        let added = add_points(&mut spec, &lab());
        assert_eq!(added.added, 4, "{added:?}");
        let SessionSpec::S7Client(s7) = &spec else {
            unreachable!()
        };
        let tags: Vec<(String, String, S7Type)> = s7
            .tags
            .iter()
            .map(|t| (t.name.clone(), t.address.to_string(), t.data_type))
            .collect();
        assert_eq!(tags[1], ("STOP_PB".into(), "I0.1".into(), S7Type::Bool));
        assert_eq!(tags[2], ("TANK_LEVEL".into(), "IW64".into(), S7Type::Int));
        assert_eq!(tags[3].2, S7Type::Real);
        let again = add_points(&mut spec, &lab());
        assert_eq!((again.added, again.present), (0, 4));
        let tags = plc_tags_from_spec(&spec).expect("S7 tags");
        let d = drift(&lab(), &tags);
        assert_eq!(d.differences(), 0, "{d:?}");
    }

    #[test]
    fn adds_modbus_references_and_skips_the_rest() {
        let points = mt_drawings::parse_text(
            "io.csv",
            "Tag;Address;Description\nPUMP_RUN;000001;Run\nFLOW;30001;Flow\nDOOR;%I0.0;Door\n",
        )
        .points;
        let mut spec = SessionSpec::ModbusMaster(ModbusMasterSpec {
            blocks: Vec::new(),
            ..ModbusMasterSpec::default()
        });
        let added = add_points(&mut spec, &points);
        assert_eq!(added.added, 2);
        assert_eq!(added.skipped.len(), 1);
        let tags = plc_tags_from_spec(&spec).expect("one-value blocks");
        assert_eq!(tags[0].address, "000001");
        assert_eq!(tags[1].address, "30001");
    }

    #[test]
    fn adds_logix_tag_paths() {
        let points = mt_drawings::parse_text(
            "io.csv",
            "Tag;Address;Description\nPB1;Local:1:I.Data.0;Start\n",
        )
        .points;
        let mut spec = SessionSpec::EnipClient(EnipClientSpec::default());
        assert_eq!(add_points(&mut spec, &points).added, 1);
        assert!(plc_tags_from_spec(&spec).is_some_and(|t| t[0].name == "PB1"));
    }
}
