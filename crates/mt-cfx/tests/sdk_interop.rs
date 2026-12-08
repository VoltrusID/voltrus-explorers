//! What Voltrus writes, for the official SDK to read (`interop/run.sh`). With `CFX_INTEROP_OUT=<dir>` this writes
//! every sample message and a few minutes of the simulated line, one envelope per file; the SDK harness's `read`
//! then checks that each is typed as its MessageName and loses or changes no field. Without the variable it only
//! checks that the files would be valid.

mod common;

use mt_cfx::sim::{Line, LineOptions};

fn messages() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = common::samples()
        .into_iter()
        .map(|(short, body)| {
            (
                format!("{short}.json"),
                common::envelope(short, body).to_json_pretty(),
            )
        })
        .collect();
    let mut line = Line::new(LineOptions::default());
    let start = 1_765_000_000_000;
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    let mut envelopes = line.start(start);
    for step in 1..=400 {
        envelopes.extend(line.tick(start + step * 500));
    }
    for handle in line.handles() {
        let request = mt_cfx::Envelope::request(
            "VOLTRUS.TOOLS",
            handle.clone(),
            mt_cfx::messages::GetEndpointInformationRequest {
                cfx_handle: Some(handle),
            },
        );
        envelopes.push(line.respond(&request, start + 400 * 500));
    }
    for envelope in envelopes {
        // Up to three of each message per station is plenty.
        let key = format!(
            "{}-{}",
            envelope.source.clone().unwrap_or_default(),
            envelope.short_name()
        );
        let count = seen.entry(key.clone()).or_default();
        *count += 1;
        if *count <= 3 {
            out.push((format!("sim-{key}-{count}.json"), envelope.to_json()));
        }
    }
    out
}

/// Broken messages, with what Voltrus says and what the SDK is expected to do with each: `throws` (its reader
/// fails) or `reads`. run.sh checks the SDK's side; this test checks Voltrus's.
fn negatives() -> Vec<(&'static str, String, mt_cfx::Severity, &'static str)> {
    use mt_cfx::Severity::{Error, Note, Warning};
    use serde_json::{Value, json};
    let base = |short: &str| -> Value {
        serde_json::from_str(&common::sample(short).to_json()).expect("JSON")
    };
    let mut cases: Vec<(&'static str, Value, mt_cfx::Severity, &'static str)> = Vec::new();
    let mut v = base("FaultOccurred");
    v["MessageBody"]["Fault"]["Severity"] = json!("Critical");
    cases.push(("unknown-enum-name", v, Error, "throws"));
    let mut v = base("FaultOccurred");
    v["MessageBody"]["Fault"]["FaultOccurrenceId"] = Value::Null;
    cases.push(("null-guid", v, Error, "throws"));
    let mut v = base("WorkStarted");
    v["MessageBody"]["TransactionID"] = json!("not-a-guid");
    cases.push(("bad-guid", v, Error, "throws"));
    let mut v = base("WorkStarted");
    v["MessageBody"]["Units"][1]["PositionNumber"] = json!("two");
    cases.push(("text-in-an-int", v, Error, "throws"));
    let mut v = base("StationStateChanged");
    v["MessageBody"]["OldStateDuration"] = json!("4.5 seconds");
    cases.push(("bad-timespan", v, Error, "throws"));
    let mut v = base("StationStateChanged");
    v["MessageBody"]["NewState"] = json!("9999");
    cases.push(("undefined-state", v, Error, "reads"));
    let mut v = base("StationStateChanged");
    v["MessageBody"]["NewState"] = json!(5300);
    cases.push(("state-as-number", v, Note, "reads"));
    let mut v = base("FaultOccurred");
    v["MessageBody"]["Fault"]["Severity"] = json!(2);
    cases.push(("enum-as-number", v, Note, "reads"));
    let mut v = base("WorkCompleted");
    v["MessageBody"]["UnitCount"] = json!(5);
    cases.push(("unit-count-mismatch", v, Warning, "reads"));
    let mut v = base("StationStateChanged");
    v["TimeStamp"] = json!("2026-12-08T04:25:18.400");
    cases.push(("time-without-offset", v, Warning, "reads"));
    cases
        .into_iter()
        .map(|(name, value, severity, sdk)| (name, value.to_string(), severity, sdk))
        .collect()
}

#[test]
fn broken_messages_get_the_verdicts_run_sh_compares_with_the_sdk() {
    let mut expectations = Vec::new();
    for (name, json, severity, sdk) in negatives() {
        let decoded = mt_cfx::decode(&json).remove(0);
        assert_eq!(
            decoded.worst(),
            Some(severity),
            "{name}: {:#?}",
            decoded.issues
        );
        expectations.push(serde_json::json!({"file": format!("{name}.json"), "voltrus": severity.name(), "sdk": sdk}));
        if let Some(dir) = std::env::var_os("CFX_INTEROP_NEGATIVE_OUT") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).expect("output folder");
            std::fs::write(dir.join(format!("{name}.json")), &json).expect("write");
        }
    }
    if let Some(dir) = std::env::var_os("CFX_INTEROP_NEGATIVE_OUT") {
        let path = std::path::PathBuf::from(dir).join("expected.json");
        std::fs::write(
            path,
            serde_json::to_string_pretty(&expectations).expect("JSON"),
        )
        .expect("write");
    }
}

#[test]
fn voltrus_messages_for_the_sdk() {
    let messages = messages();
    assert!(messages.len() > 40);
    for (name, json) in &messages {
        let decoded = mt_cfx::decode(json).remove(0);
        assert!(decoded.issues.is_empty(), "{name}: {:#?}", decoded.issues);
    }
    if let Some(dir) = std::env::var_os("CFX_INTEROP_OUT") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("output folder");
        for (name, json) in &messages {
            std::fs::write(dir.join(name), json).expect("write");
        }
    }
}
