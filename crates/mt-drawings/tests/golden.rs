//! Every fixture read here must give what Voltrus Commissioning's parser gives for it (the
//! `.expected.json` files in `golden/`, written by that parser; see `golden/README.md`).

use std::path::{Path, PathBuf};

use serde_json::Value;

fn dir(sub: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(sub)
}

/// The fields both parsers produce, side by side, so a failure names the field.
fn compare(name: &str, got: &mt_drawings::DrawingResult, want: &Value) {
    let got = serde_json::to_value(got).expect("serialisable");
    assert_eq!(got["format"], want["format"], "{name}: format");
    assert_eq!(got["spares"], want["spares"], "{name}: spares");
    let messages = |v: &Value, key: &str| -> Vec<(u64, String)> {
        v[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|i| {
                        (
                            i["row"].as_u64().unwrap_or(0),
                            i["message"].as_str().unwrap_or("").to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    // The texts that point at Commissioning's own screens ("drop") are worded for Tools here.
    let worded = |v: Vec<(u64, String)>| -> Vec<(u64, String)> {
        v.into_iter()
            .map(|(r, m)| {
                (
                    r,
                    m.replace("drop that file", "open that file")
                        .replace("drop those drawings", "open those drawings"),
                )
            })
            .collect()
    };
    assert_eq!(
        worded(messages(&got, "errors")),
        worded(messages(want, "errors")),
        "{name}: errors"
    );
    assert_eq!(
        messages(&got, "warnings"),
        messages(want, "warnings"),
        "{name}: warnings"
    );
    let empty = Vec::new();
    let gp = got["points"].as_array().unwrap_or(&empty);
    let wp = want["points"].as_array().unwrap_or(&empty);
    for (i, (g, w)) in gp.iter().zip(wp).enumerate() {
        for key in [
            "tag",
            "description",
            "type",
            "address",
            "rangeLo",
            "rangeHi",
            "unit",
            "panel",
            "typeFrom",
            "ref",
        ] {
            let (gv, wv) = (&g[key], &w[key]);
            let same = match (gv.as_f64(), wv.as_f64()) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                _ => gv == wv,
            };
            assert!(same, "{name}: point {i} {key}: got {gv}, want {wv}");
        }
    }
    assert_eq!(gp.len(), wp.len(), "{name}: number of points");
}

fn check(fixtures: &Path, golden: &Path) -> usize {
    let mut checked = 0;
    let mut entries: Vec<_> = std::fs::read_dir(golden)
        .expect("golden dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".expected.json"))
        .collect();
    entries.sort();
    for expected in entries {
        let file = expected
            .file_name()
            .and_then(|f| f.to_str())
            .and_then(|f| f.strip_suffix(".expected.json"))
            .expect("named")
            .to_owned();
        let bytes = std::fs::read(fixtures.join(&file)).expect("fixture");
        let want: Value =
            serde_json::from_slice(&std::fs::read(&expected).expect("expected")).expect("json");
        compare(&file, &mt_drawings::read_file(&file, &bytes), &want);
        checked += 1;
    }
    checked
}

#[test]
fn reads_every_fixture_like_commissioning() {
    let checked = check(&dir("fixtures"), &dir("golden"));
    assert_eq!(checked, 13);
}

/// Real exports found online, kept outside the repository (most have no licence): set
/// `MT_DRAWINGS_REAL_SAMPLES` to a folder with the files and their `.expected.json`.
#[test]
fn reads_real_samples_like_commissioning() {
    let Ok(path) = std::env::var("MT_DRAWINGS_REAL_SAMPLES") else {
        return;
    };
    let path = PathBuf::from(path);
    let checked = check(&path, &path);
    assert!(checked > 0, "no samples in {}", path.display());
}

#[test]
fn the_lab_drawing_gives_the_lab_io() {
    let bytes = std::fs::read(dir("fixtures").join("voltrus-lab.qet")).expect("fixture");
    let r = mt_drawings::read_file("voltrus-lab.qet", &bytes);
    let brief: Vec<_> = r
        .points
        .iter()
        .map(|p| (p.tag.as_str(), p.point_type.as_str(), p.address.as_str()))
        .collect();
    assert_eq!(
        brief,
        vec![
            ("S1", "DI", "I0.0"),
            ("S2", "DI", "I0.1"),
            ("S3", "DI", "I0.2"),
            ("S0", "DI", "I0.3"),
            ("H1", "DO", "Q0.0"),
            ("H2", "DO", "Q0.1"),
            ("H3", "DO", "Q0.2"),
        ]
    );
    assert_eq!(r.points[0].reference.device, "S1 → -A1:I0.0");
    assert_eq!(r.spares, 9);
}

#[test]
fn several_dxf_sheets_read_together_and_other_files_add_up() {
    let dxf = std::fs::read(dir("fixtures").join("lab-acade.dxf")).expect("fixture");
    let csv = std::fs::read(dir("fixtures").join("lab-eplan-en.csv")).expect("fixture");
    let r = mt_drawings::read_files(&[("lab-acade.dxf", &dxf), ("lab-eplan-en.csv", &csv)]);
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert!(r.points.iter().any(|p| p.reference.file == "lab-acade.dxf"));
    assert!(
        r.points
            .iter()
            .any(|p| p.reference.file == "lab-eplan-en.csv")
    );
}

/// AutoCAD Electrical's WDDEMO drawings (Autodesk's sample project, not in the repository): set
/// `MT_DRAWINGS_DWG_SAMPLES` to the folder with DEMO01.DWG ... DEMO09.DWG. Commissioning reads
/// 54 points from them, 35 with their field device.
#[cfg(feature = "dwg")]
#[test]
fn reads_the_wddemo_drawings() {
    let Ok(path) = std::env::var("MT_DRAWINGS_DWG_SAMPLES") else {
        return;
    };
    let files: Vec<(String, Vec<u8>)> = (1..=9)
        .map(|n| {
            let name = format!("DEMO0{n}.DWG");
            let bytes = std::fs::read(PathBuf::from(&path).join(&name)).expect("sample");
            (name, bytes)
        })
        .collect();
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    let r = mt_drawings::read_files(&refs);
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let with_device = r.points.iter().filter(|p| p.tag != p.address).count();
    assert_eq!((r.points.len(), with_device), (54, 35));
}
