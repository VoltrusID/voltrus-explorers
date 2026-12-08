//! One test per supported message type, and the ways a message can be wrong.
//!
//! Each type test checks both directions against the official SDK's output (`tests/fixtures/sdk`, written by
//! `interop/run.sh gen`): the SDK's JSON reads in Voltrus as the same typed message, with no issue at all, and the
//! JSON Voltrus writes for it reads back the same and has the SDK's field names and values.

mod common;

use mt_cfx::{Body, Payload, Severity, decode, decode_payload};
use serde_json::{Value, json};

/// The SDK's fixture and Voltrus's own sample are the same message, both ways.
fn both_ways(short: &str) {
    let expected = common::sample(short);

    let from_sdk = decode(&common::fixture(short));
    assert_eq!(from_sdk.len(), 1, "{short}");
    let from_sdk = &from_sdk[0];
    assert!(
        from_sdk.issues.is_empty(),
        "SDK {short}: {:#?}",
        from_sdk.issues
    );
    assert_eq!(
        from_sdk.envelope.as_ref(),
        Some(&expected),
        "SDK {short} read as"
    );

    let ours = expected.to_json();
    let decoded = decode(&ours).remove(0);
    assert!(
        decoded.issues.is_empty(),
        "Voltrus {short}: {:#?}",
        decoded.issues
    );
    assert_eq!(decoded.envelope.as_ref(), Some(&expected));

    // Same fields and values as the SDK writes (times compared as instants: the SDK trims trailing zeros).
    let sdk_json: Value = serde_json::from_str(&common::fixture(short)).expect("fixture JSON");
    let our_json: Value = serde_json::from_str(&ours).expect("our JSON");
    assert_same(&sdk_json, &our_json, short);
    assert_eq!(
        our_json["MessageBody"]["$type"],
        json!(format!("{}, CFX", expected.message_name())),
        "{short}: $type"
    );
}

fn assert_same(sdk: &Value, ours: &Value, path: &str) {
    match (sdk, ours) {
        (Value::Object(a), Value::Object(b)) => {
            let keys_a: Vec<&String> = a.keys().collect();
            let keys_b: Vec<&String> = b.keys().collect();
            assert_eq!(keys_a, keys_b, "{path}: field names");
            for (key, value) in a {
                assert_same(value, &b[key], &format!("{path}.{key}"));
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{path}: length");
            for (index, (x, y)) in a.iter().zip(b).enumerate() {
                assert_same(x, y, &format!("{path}[{index}]"));
            }
        }
        (Value::String(a), Value::String(b)) if a != b => {
            let time = |text: &str| mt_cfx::time::Timestamp::parse(text).map(|(t, _)| t);
            assert!(
                time(a).is_some() && time(a) == time(b),
                "{path}: {a} vs {b}"
            );
        }
        (Value::Number(a), Value::Number(b)) => {
            assert_eq!(a.as_f64(), b.as_f64(), "{path}");
        }
        // The SDK writes an empty list where Voltrus leaves an untyped field null.
        (Value::Array(a), Value::Null) if a.is_empty() => {}
        (a, b) => assert_eq!(a, b, "{path}"),
    }
}

#[test]
fn station_state_changed() {
    both_ways("StationStateChanged");
    // The SDK writes resource states as code strings.
    assert!(common::fixture("StationStateChanged").contains("\"NewState\": \"1100\""));
}

#[test]
fn fault_occurred() {
    both_ways("FaultOccurred");
}

#[test]
fn fault_cleared() {
    both_ways("FaultCleared");
}

#[test]
fn work_started() {
    both_ways("WorkStarted");
}

#[test]
fn work_completed() {
    both_ways("WorkCompleted");
}

#[test]
fn units_processed() {
    both_ways("UnitsProcessed");
}

#[test]
fn materials_installed() {
    both_ways("MaterialsInstalled");
}

#[test]
fn identifiers_read() {
    both_ways("IdentifiersRead");
}

#[test]
fn identifiers_not_read() {
    both_ways("IdentifiersNotRead");
}

#[test]
fn identify_units_request() {
    both_ways("IdentifyUnitsRequest");
}

#[test]
fn identify_units_response() {
    both_ways("IdentifyUnitsResponse");
}

#[test]
fn endpoint_connected() {
    both_ways("EndpointConnected");
}

#[test]
fn endpoint_shutting_down() {
    both_ways("EndpointShuttingDown");
}

#[test]
fn heartbeat() {
    both_ways("Heartbeat");
}

#[test]
fn get_endpoint_information_request() {
    both_ways("GetEndpointInformationRequest");
}

#[test]
fn get_endpoint_information_response() {
    both_ways("GetEndpointInformationResponse");
    // Enums without a converter are numbers in the SDK's JSON.
    let json: Value =
        serde_json::from_str(&common::fixture("GetEndpointInformationResponse")).expect("JSON");
    assert_eq!(
        json["MessageBody"]["EndpointInformation"]["OperatingSystem"],
        json!(15)
    );
}

#[test]
fn are_you_there_request() {
    both_ways("AreYouThereRequest");
}

#[test]
fn are_you_there_response() {
    both_ways("AreYouThereResponse");
}

#[test]
fn not_supported_response() {
    both_ways("NotSupportedResponse");
}

#[test]
fn every_typed_message_has_a_test_and_an_sdk_fixture() {
    let samples: Vec<&str> = common::samples().iter().map(|(name, _)| *name).collect();
    for spec in mt_cfx::messages::MESSAGES {
        assert!(
            samples.contains(&spec.short_name()),
            "no sample for {}",
            spec.name
        );
        common::fixture(spec.short_name());
    }
}

#[test]
fn an_sdk_batch_reads_as_its_envelopes_in_order() {
    let decoded = decode(&common::fixture("_batch"));
    let names: Vec<&str> = decoded.iter().map(|d| d.short_name()).collect();
    assert_eq!(
        names,
        ["StationStateChanged", "FaultOccurred", "FaultCleared"]
    );
    assert!(
        decoded
            .iter()
            .all(|d| d.issues.is_empty() && d.envelope.is_some())
    );
    assert_eq!(decoded[2].batch_index, Some(2));
}

// ---- the ways a message can be wrong ----

/// The SDK's state change, with `change` applied to its JSON.
fn station_state(change: impl FnOnce(&mut Value)) -> mt_cfx::Decoded {
    let mut value: Value =
        serde_json::from_str(&common::fixture("StationStateChanged")).expect("JSON");
    change(&mut value);
    decode(&value.to_string()).remove(0)
}

fn issue<'a>(decoded: &'a mt_cfx::Decoded, path: &str) -> &'a mt_cfx::Issue {
    decoded
        .issues
        .iter()
        .find(|issue| issue.path == path)
        .unwrap_or_else(|| panic!("no issue at {path}: {:#?}", decoded.issues))
}

#[test]
fn text_that_is_not_json_is_one_error() {
    let decoded = decode("{\"MessageName\": ").remove(0);
    assert!(!decoded.is_valid());
    assert!(
        decoded.issues[0].message.starts_with("not JSON"),
        "{:?}",
        decoded.issues
    );
    let decoded = decode("[1, 2]");
    assert_eq!(decoded.len(), 2);
    assert!(decoded.iter().all(|d| !d.is_valid()));
}

#[test]
fn every_problem_is_reported_with_its_path_not_just_the_first() {
    let decoded = station_state(|v| {
        v["MessageBody"]["NewState"] = json!("9999");
        v["MessageBody"]["OldStateDuration"] = json!("4.5 seconds");
        v["UniqueID"] = json!("not-a-guid");
        v.as_object_mut().map(|m| m.remove("TimeStamp"));
    });
    assert!(!decoded.is_valid());
    assert!(decoded.envelope.is_none());
    assert_eq!(
        issue(&decoded, "MessageBody.NewState").severity,
        Severity::Error
    );
    assert!(
        issue(&decoded, "MessageBody.NewState")
            .message
            .contains("not a resource state")
    );
    assert_eq!(
        issue(&decoded, "MessageBody.OldStateDuration").severity,
        Severity::Error
    );
    assert_eq!(issue(&decoded, "UniqueID").severity, Severity::Error);
    assert_eq!(issue(&decoded, "TimeStamp").message, "missing");
    assert_eq!(decoded.errors().count(), 4, "{:#?}", decoded.issues);
    // What could be read is kept for the list.
    assert_eq!(decoded.short_name(), "StationStateChanged");
    assert_eq!(decoded.source.as_deref(), Some("SDK.LINE.PLACER"));
}

#[test]
fn a_resource_state_as_a_number_is_read_with_a_note() {
    let decoded = station_state(|v| v["MessageBody"]["NewState"] = json!(5300));
    assert!(decoded.is_valid());
    assert_eq!(
        issue(&decoded, "MessageBody.NewState").severity,
        Severity::Note
    );
    let Some(Body::StationStateChanged(change)) = decoded.envelope.map(|e| e.body) else {
        panic!("typed");
    };
    assert_eq!(change.new_state.0, 5300);
}

#[test]
fn null_in_a_value_type_is_an_error_the_sdk_would_throw_on() {
    let decoded = station_state(|v| v["MessageBody"]["OldState"] = Value::Null);
    assert_eq!(
        issue(&decoded, "MessageBody.OldState").severity,
        Severity::Error
    );
    // A nullable one may be null.
    let decoded = station_state(|v| v["MessageBody"]["OldStateDuration"] = Value::Null);
    assert!(decoded.issues.is_empty(), "{:#?}", decoded.issues);
}

#[test]
fn message_names_must_be_cfx_and_exact() {
    let decoded = station_state(|v| v["MessageName"] = json!("StationStateChanged"));
    assert!(
        issue(&decoded, "MessageName")
            .message
            .contains("not a CFX message name")
    );
    let decoded = station_state(|v| {
        v["MessageName"] = json!("CFX.ResourcePerformance.stationstatechanged");
        v["MessageBody"]["$type"] = json!("CFX.ResourcePerformance.stationstatechanged, CFX");
    });
    assert_eq!(issue(&decoded, "MessageName").severity, Severity::Error);
    assert!(
        issue(&decoded, "MessageName")
            .message
            .contains("case-sensitive")
    );
    // A CFX message this crate does not type is shown as is, with a note.
    let decoded = station_state(|v| {
        v["MessageName"] = json!("CFX.Production.UnitsArrived");
        v["MessageBody"] = json!({"$type": "CFX.Production.UnitsArrived, CFX", "Units": []});
    });
    assert!(decoded.is_valid());
    assert_eq!(issue(&decoded, "MessageName").severity, Severity::Note);
    assert!(matches!(
        decoded.envelope.map(|e| e.body),
        Some(Body::Other { .. })
    ));
}

#[test]
fn a_type_that_disagrees_with_the_name_is_an_error() {
    let decoded = station_state(|v| {
        v["MessageBody"]["$type"] = json!("CFX.ResourcePerformance.FaultOccurred, CFX")
    });
    let found = issue(&decoded, "MessageBody.$type");
    assert_eq!(found.severity, Severity::Error);
    assert!(
        found
            .message
            .contains("reads the body as CFX.ResourcePerformance.FaultOccurred")
    );
    // No $type at all: the SDK falls back to the name.
    let decoded = station_state(|v| {
        v["MessageBody"].as_object_mut().map(|m| m.remove("$type"));
    });
    assert!(decoded.is_valid());
    assert_eq!(issue(&decoded, "MessageBody").severity, Severity::Note);
}

#[test]
fn wrong_enum_values_name_the_allowed_ones() {
    let mut value: Value = serde_json::from_str(&common::fixture("FaultOccurred")).expect("JSON");
    value["MessageBody"]["Fault"]["Severity"] = json!("Critical");
    value["MessageBody"]["Fault"]["Cause"] = json!(2);
    let decoded = decode(&value.to_string()).remove(0);
    let severity = issue(&decoded, "MessageBody.Fault.Severity");
    assert_eq!(severity.severity, Severity::Error);
    assert_eq!(
        severity.message,
        "“Critical” is not one of Information, Warning, Error, Alarm"
    );
    let cause = issue(&decoded, "MessageBody.Fault.Cause");
    assert_eq!(cause.severity, Severity::Note);
    assert!(cause.message.contains("AutoSafetyStop"));
}

#[test]
fn missing_fields_are_errors_or_warnings_by_what_the_message_needs() {
    let mut value: Value = serde_json::from_str(&common::fixture("FaultOccurred")).expect("JSON");
    let fault = value["MessageBody"]["Fault"]
        .as_object_mut()
        .expect("fault");
    fault.remove("FaultOccurrenceId");
    fault.remove("Severity");
    fault.remove("Lane");
    let decoded = decode(&value.to_string()).remove(0);
    assert_eq!(
        issue(&decoded, "MessageBody.Fault.FaultOccurrenceId").severity,
        Severity::Error
    );
    assert_eq!(
        issue(&decoded, "MessageBody.Fault.Severity").severity,
        Severity::Warning
    );
    assert!(
        !decoded.issues.iter().any(|i| i.path.ends_with("Lane")),
        "Lane is optional"
    );
}

#[test]
fn wrong_types_deep_in_lists_carry_their_index() {
    let mut value: Value = serde_json::from_str(&common::fixture("WorkStarted")).expect("JSON");
    value["MessageBody"]["Units"][1]["PositionNumber"] = json!("two");
    value["MessageBody"]["Units"][0]["X"] = json!("60.5");
    value["MessageBody"]["TransactionID"] = json!(42);
    let decoded = decode(&value.to_string()).remove(0);
    assert_eq!(
        issue(&decoded, "MessageBody.Units[1].PositionNumber").severity,
        Severity::Error
    );
    assert_eq!(
        issue(&decoded, "MessageBody.Units[0].X").severity,
        Severity::Warning
    );
    assert_eq!(
        issue(&decoded, "MessageBody.TransactionID").message,
        "42 is not a GUID"
    );
}

#[test]
fn a_unit_count_that_disagrees_with_the_units_is_a_warning() {
    let mut value: Value = serde_json::from_str(&common::fixture("WorkCompleted")).expect("JSON");
    value["MessageBody"]["UnitCount"] = json!(5);
    let decoded = decode(&value.to_string()).remove(0);
    assert!(decoded.is_valid());
    assert!(
        issue(&decoded, "MessageBody.UnitCount")
            .message
            .contains("takes the count from Units")
    );
    value["MessageBody"]["Units"] = Value::Null;
    let decoded = decode(&value.to_string()).remove(0);
    assert_eq!(
        issue(&decoded, "MessageBody.Units").severity,
        Severity::Warning
    );
}

#[test]
fn field_names_in_another_case_and_unknown_fields_are_flagged() {
    let decoded = station_state(|v| {
        let body = v["MessageBody"].as_object_mut().expect("body");
        let state = body.remove("NewState").expect("state");
        body.insert("newstate".into(), state);
        body.insert("VendorExtra".into(), json!(1));
    });
    assert!(decoded.is_valid());
    assert_eq!(
        issue(&decoded, "MessageBody.newstate").severity,
        Severity::Warning
    );
    assert!(
        issue(&decoded, "MessageBody")
            .message
            .contains("VendorExtra")
    );
}

#[test]
fn a_time_without_an_offset_is_a_warning() {
    let decoded = station_state(|v| v["TimeStamp"] = json!("2026-12-08T04:25:18.400"));
    assert!(decoded.is_valid());
    assert_eq!(issue(&decoded, "TimeStamp").severity, Severity::Warning);
}

#[test]
fn requests_name_a_target_and_responses_carry_the_request_id() {
    let mut value: Value =
        serde_json::from_str(&common::fixture("AreYouThereRequest")).expect("JSON");
    value["Target"] = Value::Null;
    let decoded = decode(&value.to_string()).remove(0);
    assert_eq!(issue(&decoded, "Target").severity, Severity::Warning);
    let mut value: Value =
        serde_json::from_str(&common::fixture("AreYouThereResponse")).expect("JSON");
    value["RequestID"] = Value::Null;
    let decoded = decode(&value.to_string()).remove(0);
    assert_eq!(issue(&decoded, "RequestID").severity, Severity::Warning);
}

#[test]
fn a_newer_version_is_a_note_and_a_bad_one_a_warning() {
    let decoded = station_state(|v| v["Version"] = json!("2.2"));
    assert_eq!(issue(&decoded, "Version").severity, Severity::Note);
    let decoded = station_state(|v| v["Version"] = json!("two"));
    assert_eq!(issue(&decoded, "Version").severity, Severity::Warning);
}

#[test]
fn gzip_bodies_decode_and_a_broken_one_says_so() {
    use std::io::Write;
    let json = common::fixture("FaultCleared");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(json.as_bytes()).expect("gzip");
    let bytes = gz.finish().expect("gzip");
    let decoded = decode_payload(Payload::Bytes(&bytes), Some("gzip"));
    assert!(decoded[0].issues.is_empty(), "{:?}", decoded[0].issues);
    let decoded = decode_payload(Payload::Bytes(json.as_bytes()), Some("gzip"));
    assert!(decoded[0].issues[0].message.contains("does not decompress"));
    let decoded = decode_payload(Payload::Bytes(&[0xff, 0xfe, 0x00]), None);
    assert!(decoded[0].issues[0].message.contains("not UTF-8"));
    let decoded = decode_payload(Payload::Text(&json), None);
    assert!(decoded[0].is_valid());
}
