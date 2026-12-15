//! Drift between a drawing's I/O list and the tags a PLC has (a live connection's points or a
//! tag table): which drawn points the PLC has under another name or at another address, which
//! it lacks, and which of its I/O tags no drawing shows.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::rules::{digital_from_data_type, match_key, type_from_address};
use crate::{DrawingPoint, csv};

/// A tag the PLC side has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlcTag {
    pub name: String,
    pub address: String,
    /// `Bool`, `Int`, `Float32` ...; "" when unknown.
    pub data_type: String,
    pub description: String,
}

/// How a drawn point and the PLC's tag agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DriftKind {
    /// Same address and the same name (or the drawing gives no address and the name matches).
    Same,
    /// Same address, another name.
    NameDiffers,
    /// Same name, another address.
    AddressDiffers,
    /// Matched, but one side is digital and the other analog.
    TypeDiffers,
    /// Drawn, but the PLC has nothing at that address or under that name.
    OnlyInDrawing,
    /// A PLC tag on an I/O address that no drawn point has.
    OnlyInPlc,
    /// The address is on several PLC tags, or another drawn point took the tag.
    Ambiguous,
}

impl DriftKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Same => "Same",
            Self::NameDiffers => "Name differs",
            Self::AddressDiffers => "Address differs",
            Self::TypeDiffers => "Type differs",
            Self::OnlyInDrawing => "Only in drawing",
            Self::OnlyInPlc => "Only in PLC",
            Self::Ambiguous => "Check by hand",
        }
    }

    /// Whether the row is drift (anything but [`DriftKind::Same`]).
    pub fn differs(self) -> bool {
        self != Self::Same
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriftRow {
    pub kind: DriftKind,
    /// Index into the drawing's points.
    pub drawing: Option<usize>,
    /// Index into the PLC's tags.
    pub plc: Option<usize>,
    /// What differs, in words.
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drift {
    pub rows: Vec<DriftRow>,
    /// PLC tags left out because their address is not an I/O address (memory, data blocks).
    pub not_io: usize,
}

impl Drift {
    pub fn count(&self, kind: DriftKind) -> usize {
        self.rows.iter().filter(|r| r.kind == kind).count()
    }

    /// Rows that are drift.
    pub fn differences(&self) -> usize {
        self.rows.iter().filter(|r| r.kind.differs()).count()
    }
}

/// Names compared loosely: case, blanks, `-`, `_` and `.` don't count (`LT-101` = `lt_101`).
fn name_key(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | '.' | '"'))
        .flat_map(char::to_uppercase)
        .collect()
}

fn type_clash(point: &DrawingPoint, tag: &PlcTag) -> Option<String> {
    let plc_digital = digital_from_data_type(&tag.data_type)
        .or_else(|| type_from_address(&tag.address).map(|t| t.digital()))?;
    if !point.point_type.digital() && !point.point_type.analog() {
        return None;
    }
    (plc_digital != point.point_type.digital()).then(|| {
        format!(
            "Drawn as {}, the PLC tag is {}",
            point.point_type.as_str(),
            if tag.data_type.is_empty() {
                if plc_digital { "digital" } else { "analog" }.to_owned()
            } else {
                tag.data_type.clone()
            }
        )
    })
}

/// Compares a drawing's points with the PLC's tags. Rows follow the drawing's order; the PLC's
/// I/O tags no drawn point has come last.
pub fn drift(drawing: &[DrawingPoint], plc: &[PlcTag]) -> Drift {
    let mut by_address: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for (i, tag) in plc.iter().enumerate() {
        if !tag.address.trim().is_empty() {
            by_address
                .entry(match_key(&tag.address))
                .or_default()
                .push(i);
        }
        by_name.entry(name_key(&tag.name)).or_insert(i);
    }
    let mut used: HashSet<usize> = HashSet::new();
    let mut rows = Vec::new();
    for (di, point) in drawing.iter().enumerate() {
        let row = |kind, plc: Option<usize>, note: String| DriftRow {
            kind,
            drawing: Some(di),
            plc,
            note,
        };
        let hits = if point.address.trim().is_empty() {
            &[][..]
        } else {
            by_address
                .get(&match_key(&point.address))
                .map_or(&[][..], Vec::as_slice)
        };
        if hits.len() > 1 {
            let names: Vec<&str> = hits.iter().map(|&i| plc[i].name.as_str()).collect();
            used.extend(hits.iter().copied());
            rows.push(row(
                DriftKind::Ambiguous,
                None,
                format!(
                    "{} is on {} PLC tags: {}",
                    point.address,
                    hits.len(),
                    names.join(", ")
                ),
            ));
            continue;
        }
        if let Some(&pi) = hits.first() {
            if !used.insert(pi) {
                rows.push(row(
                    DriftKind::Ambiguous,
                    Some(pi),
                    format!("{} is already matched by another drawn point", plc[pi].name),
                ));
                continue;
            }
            let tag = &plc[pi];
            if let Some(note) = type_clash(point, tag) {
                rows.push(row(DriftKind::TypeDiffers, Some(pi), note));
            } else if name_key(&tag.name) == name_key(&point.tag) {
                rows.push(row(DriftKind::Same, Some(pi), String::new()));
            } else {
                rows.push(row(
                    DriftKind::NameDiffers,
                    Some(pi),
                    format!("Drawing says {}, the PLC says {}", point.tag, tag.name),
                ));
            }
            continue;
        }
        match by_name.get(&name_key(&point.tag)).copied() {
            Some(pi) if !used.contains(&pi) => {
                used.insert(pi);
                let tag = &plc[pi];
                if let Some(note) = type_clash(point, tag) {
                    rows.push(row(DriftKind::TypeDiffers, Some(pi), note));
                } else if point.address.trim().is_empty() {
                    let note = if tag.address.is_empty() {
                        String::new()
                    } else {
                        format!("The drawing gives no address; the PLC has {}", tag.address)
                    };
                    rows.push(row(DriftKind::Same, Some(pi), note));
                } else {
                    let plc_address = if tag.address.is_empty() {
                        "no address".to_owned()
                    } else {
                        tag.address.clone()
                    };
                    rows.push(row(
                        DriftKind::AddressDiffers,
                        Some(pi),
                        format!("Drawn at {}, the PLC has {plc_address}", point.address),
                    ));
                }
            }
            _ => {
                let note = if point.address.trim().is_empty() {
                    format!("No PLC tag named {}", point.tag)
                } else {
                    format!("No PLC tag at {} or named {}", point.address, point.tag)
                };
                rows.push(row(DriftKind::OnlyInDrawing, None, note));
            }
        }
    }
    let mut not_io = 0;
    for (pi, tag) in plc.iter().enumerate() {
        if used.contains(&pi) {
            continue;
        }
        if type_from_address(&tag.address).is_none() {
            not_io += 1;
            continue;
        }
        rows.push(DriftRow {
            kind: DriftKind::OnlyInPlc,
            drawing: None,
            plc: Some(pi),
            note: format!("No drawn point at {}", tag.address),
        });
    }
    Drift { rows, not_io }
}

/// The comparison as CSV (RFC 4180, CRLF).
pub fn to_csv(drift: &Drift, drawing: &[DrawingPoint], plc: &[PlcTag]) -> String {
    let mut out = String::from(
        "status,drawing_tag,drawing_address,type,description,plc_tag,plc_address,plc_data_type,note,page,device\r\n",
    );
    for row in &drift.rows {
        let d = row.drawing.and_then(|i| drawing.get(i));
        let p = row.plc.and_then(|i| plc.get(i));
        let cells = [
            row.kind.label().to_owned(),
            d.map(|d| d.tag.clone()).unwrap_or_default(),
            d.map(|d| d.address.clone()).unwrap_or_default(),
            d.map(|d| d.point_type.as_str().to_owned())
                .unwrap_or_default(),
            d.map(|d| d.description.clone())
                .or_else(|| p.map(|p| p.description.clone()))
                .unwrap_or_default(),
            p.map(|p| p.name.clone()).unwrap_or_default(),
            p.map(|p| p.address.clone()).unwrap_or_default(),
            p.map(|p| p.data_type.clone()).unwrap_or_default(),
            row.note.clone(),
            d.map(|d| d.reference.page.clone()).unwrap_or_default(),
            d.map(|d| d.reference.device.clone()).unwrap_or_default(),
        ];
        let line: Vec<String> = cells.iter().map(|c| csv::quote(c)).collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_text;

    fn plc(name: &str, address: &str, data_type: &str) -> PlcTag {
        PlcTag {
            name: name.into(),
            address: address.into(),
            data_type: data_type.into(),
            description: String::new(),
        }
    }

    #[test]
    fn finds_every_kind_of_drift() {
        let drawing = parse_text(
            "io.csv",
            "Symbolic address;PLC address;Function text\n\
             START_PB;%I0.0;Start\n\
             STOP_PB;%I0.1;Stop\n\
             AUTO_MAN;%I0.2;Auto\n\
             TANK_LEVEL;%IW64;Level\n\
             RUN_LAMP;%Q0.0;Run\n\
             DOOR;%I1.0;Door\n",
        )
        .points;
        let tags = vec![
            plc("START_PB", "I0.0", "Bool"),     // same (no %)
            plc("Stop_Button", "%I0.1", "Bool"), // another name
            plc("AUTO_MAN", "%I0.5", "Bool"),    // another address
            plc("TANK_LEVEL", "%IW64", "Bool"),  // digital on an analog point
            plc("RUN_LAMP", "%Q0.0", "Bool"),    // same
            plc("SPARE_INPUT", "%I2.0", "Bool"), // only in the PLC
            plc("Counter", "%MW10", "Int"),      // not I/O
        ];
        let d = drift(&drawing, &tags);
        let kinds: Vec<DriftKind> = d.rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DriftKind::Same,
                DriftKind::NameDiffers,
                DriftKind::AddressDiffers,
                DriftKind::TypeDiffers,
                DriftKind::Same,
                DriftKind::OnlyInDrawing,
                DriftKind::OnlyInPlc,
            ]
        );
        assert_eq!(d.not_io, 1);
        assert_eq!(d.differences(), 5);
        assert!(d.rows[2].note.contains("%I0.5"));
        let csv = to_csv(&d, &drawing, &tags);
        assert!(csv.contains("Only in PLC,,,,,SPARE_INPUT,%I2.0"));
    }

    #[test]
    fn an_address_on_two_plc_tags_is_checked_by_hand() {
        let drawing = parse_text("io.csv", "Symbol;Address;Comment\nA;%I0.0;x\n").points;
        let d = drift(&drawing, &[plc("A", "I0.0", ""), plc("B", "%IX0.0", "")]);
        assert_eq!(d.rows.len(), 1);
        assert_eq!(d.rows[0].kind, DriftKind::Ambiguous);
    }

    #[test]
    fn modbus_references_and_loose_names_match() {
        let drawing = parse_text("io.csv", "Tag;Address;Description\nLT-101;400101;Level\n").points;
        let d = drift(&drawing, &[plc("lt_101", "40101", "Float32")]);
        assert_eq!(d.rows[0].kind, DriftKind::Same);
    }
}
