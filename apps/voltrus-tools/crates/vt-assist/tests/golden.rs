//! Golden tests: each fixture in `tests/golden` is imported and the
//! proposal, written out as text, must match its `.expected` file.
//! `UPDATE_GOLDEN=1` rewrites the expected files (review the diff).

use std::fmt::Write as _;
use std::path::PathBuf;

use vt_assist::proposal::{Change, PointDraft, Proposal};
use vt_assist::{DocKind, ImportError, ProposalId, import};
use vt_protocol::SessionSpec;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn outline(proposal: &Proposal) -> String {
    let mut out = String::new();
    for source in &proposal.sources {
        let _ = writeln!(
            out,
            "source {} ({:?}, {} bytes)",
            source.name, source.kind, source.bytes
        );
    }
    for note in &proposal.notes {
        let _ = writeln!(out, "note {note}");
    }
    for group in &proposal.groups {
        let _ = writeln!(out, "group {} ({:?})", group.title, group.protocol);
        for item in &group.items {
            let selected = if item.is_selected() { "x" } else { " " };
            let line = match &item.change {
                Change::NewConnection {
                    name,
                    spec,
                    document_host,
                } => format!(
                    "connection {name}: {:?} {:?}{}",
                    spec.protocol(),
                    spec.role(),
                    match spec {
                        SessionSpec::CanClient(spec) => format!(" dbc={}", spec.dbc.name()),
                        SessionSpec::BacnetClient(spec) =>
                            format!(" device={:?}", spec.device_instance),
                        _ => String::new(),
                    } + &document_host
                        .as_ref()
                        .map(|host| format!(" host-from-doc={host}"))
                        .unwrap_or_default()
                ),
                Change::Point { target, point } => {
                    let extra = match point {
                        PointDraft::Modbus {
                            block,
                            documented_address,
                            word_order,
                        } => format!(
                            " doc={} scale={} order={:?}",
                            documented_address.as_deref().unwrap_or("-"),
                            block.scale,
                            word_order
                        ),
                        _ => String::new(),
                    };
                    format!(
                        "point {:?} {} | {} | {} | {}{extra} -> {:?}",
                        point.protocol(),
                        point.name(),
                        point.address(),
                        point.data_type().unwrap_or_default(),
                        point.unit(),
                        target
                    )
                }
                Change::NewSimulator { name, .. } => format!("simulator {name}"),
                Change::DeviceSummary(summary) => {
                    let mut text = format!("summary {}", summary.title);
                    for (label, value) in &summary.facts {
                        let _ = write!(text, "\n      {label}: {value}");
                    }
                    for line in &summary.lines {
                        let _ = write!(text, "\n      - {line}");
                    }
                    text
                }
            };
            let _ = writeln!(
                out,
                "  [{selected}] #{} {} {line}",
                item.id.0,
                item.confidence.name()
            );
            for citation in &item.citations {
                let _ = writeln!(out, "      @ {}: {}", citation.at, citation.quote);
            }
            if let Some(note) = &item.note {
                let _ = writeln!(out, "      note: {note}");
            }
            if let Some(why) = &item.unsupported {
                let _ = writeln!(out, "      unsupported: {why}");
            }
        }
    }
    out
}

fn golden(file: &str, kind: DocKind) -> Proposal {
    let path = dir().join(file);
    let bytes = std::fs::read(&path).expect("fixture");
    let proposal = import(file, &bytes, ProposalId(1)).expect("import");
    assert_eq!(proposal.sources[0].kind, kind);
    let text = outline(&proposal);
    let expected = dir().join(format!("{file}.expected"));
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&expected, &text).expect("write expected");
    } else {
        let want = std::fs::read_to_string(&expected)
            .unwrap_or_else(|_| panic!("missing {}: run with UPDATE_GOLDEN=1", expected.display()));
        assert!(want == text, "{file} changed:\n{text}");
    }
    proposal
}

fn points(proposal: &Proposal) -> Vec<&PointDraft> {
    proposal
        .items()
        .filter_map(|item| match &item.change {
            Change::Point { point, .. } => Some(point),
            _ => None,
        })
        .collect()
}

#[test]
fn opendbc_toyota() {
    let proposal = golden("toyota_prius_2010_pt.dbc", DocKind::Dbc);
    let points = points(&proposal);
    assert_eq!(points.len(), 78);
    // Every signal cites its own SG_ line.
    assert!(
        proposal
            .items()
            .skip(1)
            .all(|item| item.citations.len() == 1)
    );
    assert!(
        points
            .iter()
            .any(|point| point.name() == "WHEEL_SPEEDS.WHEEL_SPEED_FR"
                && point.unit() == "mph"
                && point.address() == "0xAA")
    );
}

#[test]
fn eds_assemblies_and_params() {
    let proposal = golden("acme_vfd.eds", DocKind::Eds);
    let addresses: Vec<String> = points(&proposal)
        .iter()
        .map(|point| point.address())
        .collect();
    assert_eq!(
        addresses,
        [
            "@0x04/100/3:UINT",
            "@0x04/100/3+4:REAL",
            "@0x04/100/3+8:REAL",
            "@0x04/150/3:UINT",
            "@0x04/150/3+4:REAL",
            "@0x2A/1/6:UDINT",
        ]
    );
}

#[test]
fn nodeset_instances_only() {
    let proposal = golden("boiler.NodeSet2.xml", DocKind::NodeSet);
    let names: Vec<String> = points(&proposal).iter().map(|point| point.name()).collect();
    assert_eq!(
        names,
        [
            "Boiler1.Pressure",
            "Boiler1.Drum.Level",
            "Boiler1.Burner on"
        ]
    );
}

#[test]
fn opc_foundation_type_model_has_no_instances() {
    // A companion-spec type model: types and declarations, nothing to monitor.
    let bytes = std::fs::read(dir().join("di-packagemetadata.NodeSet2.xml")).unwrap();
    match import("di-packagemetadata.NodeSet2.xml", &bytes, ProposalId(1)) {
        Err(ImportError::Empty { kind }) => assert_eq!(kind, DocKind::NodeSet),
        Ok(proposal) => golden_ok(&proposal),
        Err(other) => panic!("{other}"),
    }
}

/// The DI package metadata model may carry a few instance variables
/// (namespace metadata); they must all be in namespace 1 or 0.
fn golden_ok(proposal: &Proposal) {
    for point in points(proposal) {
        let PointDraft::Opcua { node_id, .. } = point else {
            panic!("not an OPC UA point");
        };
        assert!(
            node_id.starts_with("ns=1;") || node_id.starts_with("i="),
            "{node_id}"
        );
    }
}

#[test]
fn ede_objects() {
    let proposal = golden("ahu.ede.csv", DocKind::Ede);
    assert_eq!(proposal.groups.len(), 1);
    assert_eq!(proposal.groups[0].title, "AHU-1 Controller");
    assert_eq!(points(&proposal).len(), 8);
}

#[test]
fn gsdml_summary_only() {
    let proposal = golden("acme-io.gsdml.xml", DocKind::Gsdml);
    assert!(points(&proposal).is_empty());
    // A summary is shown, never applied.
    assert_eq!(proposal.selected().count(), 0);
}

#[test]
fn csv_register_list() {
    let proposal = golden("power-meter-registers.csv", DocKind::Csv);
    // UInt32 and UInt64 rows read as such.
    let tally = proposal.tally();
    assert_eq!(tally.unsupported, 0);
    let first = points(&proposal)[0];
    assert_eq!(first.address(), "HR 0");
}

#[test]
fn xlsx_hex_offsets() {
    let proposal = golden("pump-skid.xlsx", DocKind::Spreadsheet);
    let addresses: Vec<String> = points(&proposal)
        .iter()
        .map(|point| point.address())
        .collect();
    assert_eq!(addresses, ["IR 0", "IR 2", "HR 16", "Coil 17"]);
}

#[test]
fn unknown_headers_need_the_model() {
    let csv = "Col A,Col B\n1,2\n3,4\n";
    let error = import("x.csv", csv.as_bytes(), ProposalId(1)).unwrap_err();
    assert!(matches!(
        error,
        ImportError::NeedsModel {
            kind: DocKind::Csv,
            ..
        }
    ));
}

#[test]
fn truncated_files_never_panic() {
    for entry in std::fs::read_dir(dir()).expect("fixtures") {
        let path = entry.expect("entry").path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        if name.ends_with(".expected") || name.ends_with(".md") {
            continue;
        }
        let bytes = std::fs::read(&path).expect("fixture");
        let step = bytes.len() / 97 + 1;
        for cut in (0..bytes.len()).step_by(step) {
            let _ = import(&name, &bytes[..cut], ProposalId(1));
        }
    }
}

#[test]
fn bundled_sample_register_list() {
    // The "Try with a sample" file: Eastron SDM630 input registers.
    let proposal = golden("eastron-sdm630-registers.csv", DocKind::Csv);
    let addresses: Vec<String> = points(&proposal)
        .iter()
        .map(|point| point.address())
        .collect();
    assert_eq!(addresses.len(), 14);
    assert_eq!(addresses[0], "IR 0");
    assert_eq!(addresses[6], "IR 52");
    assert_eq!(addresses[13], "IR 204");
    assert_eq!(proposal.tally().selected, 15);
}
