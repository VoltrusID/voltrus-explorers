//! OPC UA values as the JSON the apps show, export and log.
//!
//! - Numbers stay numbers. Int64 and UInt64 beyond ±2^53 become decimal strings, because a JavaScript
//!   number cannot hold them exactly. NaN and ±Infinity become `"NaN"`, `"Infinity"`, `"-Infinity"`.
//! - DateTime is an ISO 8601 string, Guid / NodeId / ExpandedNodeId / StatusCode / XmlElement are
//!   strings, ByteString is base64, LocalizedText is its text, QualifiedName is `ns:name`.
//! - Arrays are JSON arrays, nested per dimension for matrices.
//! - Structures (ExtensionObject) become an object of their fields when the client can decode the
//!   type (OPC UA's JSON encoding of it, which leaves out fields at their default: 0, empty, null),
//!   otherwise `{ "type_id", "encoding", "body" }` with the raw body in base64.
//! - DataValue and DiagnosticInfo become objects; a Variant inside a Variant is its inner value.

use opcua::types::json::{JsonStreamWriter, JsonWriter};
use opcua::types::type_loader::{ByteStringBody, JsonBody, XmlBody};
use opcua::types::{
    Array, ContextOwned, DataValue, DiagnosticInfo, DynEncodable, ExpandedNodeId, ExtensionObject,
    Guid, Identifier, NodeId, Variant,
};
use serde_json::{Map, Value, json};

/// The largest integer a JavaScript number holds exactly (2^53 - 1).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// A value as JSON.
pub fn variant_to_json(value: &Variant) -> Value {
    match value {
        Variant::Empty => Value::Null,
        Variant::Boolean(b) => Value::Bool(*b),
        Variant::SByte(n) => json!(n),
        Variant::Byte(n) => json!(n),
        Variant::Int16(n) => json!(n),
        Variant::UInt16(n) => json!(n),
        Variant::Int32(n) => json!(n),
        Variant::UInt32(n) => json!(n),
        Variant::Int64(n) => {
            if n.unsigned_abs() <= MAX_SAFE_INTEGER {
                json!(n)
            } else {
                Value::String(n.to_string())
            }
        }
        Variant::UInt64(n) => {
            if *n <= MAX_SAFE_INTEGER {
                json!(n)
            } else {
                Value::String(n.to_string())
            }
        }
        // The shortest text that reads back as the same f32, so 0.1 stays 0.1 and not 0.10000000149.
        Variant::Float(n) => float(f64::from(*n), || {
            n.to_string().parse().unwrap_or(f64::from(*n))
        }),
        Variant::Double(n) => float(*n, || *n),
        Variant::String(text) => text
            .value()
            .as_ref()
            .map_or(Value::Null, |t| Value::String(t.clone())),
        Variant::XmlElement(xml) => Value::String(xml.to_string()),
        Variant::DateTime(at) => Value::String(at.to_rfc3339()),
        Variant::Guid(guid) => Value::String(guid_text(guid)),
        Variant::StatusCode(status) => Value::String(status.to_string()),
        Variant::ByteString(bytes) => {
            if bytes.is_null() {
                Value::Null
            } else {
                Value::String(bytes.as_base64())
            }
        }
        Variant::QualifiedName(name) => {
            if name.is_null() {
                Value::Null
            } else {
                Value::String(format!("{}:{}", name.namespace_index, name.name.as_ref()))
            }
        }
        Variant::LocalizedText(text) => text
            .text
            .value()
            .as_ref()
            .map_or(Value::Null, |t| Value::String(t.clone())),
        Variant::NodeId(id) => Value::String(node_id_text(id)),
        // On this server and without a namespace URI it is a plain node id: print it as one.
        Variant::ExpandedNodeId(id) if id.server_index == 0 && id.namespace_uri.is_null() => {
            Value::String(node_id_text(&id.node_id))
        }
        Variant::ExpandedNodeId(id) => Value::String(expanded_node_id_text(id)),
        Variant::ExtensionObject(object) => extension_object_json(object),
        Variant::Variant(inner) => variant_to_json(inner),
        Variant::DataValue(value) => data_value_json(value),
        Variant::DiagnosticInfo(info) => diagnostic_info_json(info),
        Variant::Array(array) => array_json(array),
    }
}

/// A Guid as the standard text other OPC UA tools show. On the wire its first three fields are
/// little-endian (OPC UA Part 6, 5.1.3); async-opcua 0.18 keeps the 16 bytes as they arrive and prints
/// them as if big-endian, which would show every Guid byte-swapped (`912b9672-75fa-e64a-…` for
/// `72962b91-fa75-4ae6-…`).
pub fn guid_text(guid: &Guid) -> String {
    Guid::from_bytes(swap_guid_fields(*guid.as_bytes())).to_string()
}

/// The Guid that [`guid_text`] shows as `text`: what writes send.
pub fn parse_guid(text: &str) -> Option<Guid> {
    let shown: Guid = text.trim().parse().ok()?;
    Some(Guid::from_bytes(swap_guid_fields(*shown.as_bytes())))
}

/// A node id as the standard text (`ns=1;g=72962b91-fa75-…`). Ids other than Guid ones print as
/// async-opcua prints them; a Guid identifier would print byte-swapped (see [`guid_text`]).
pub fn node_id_text(id: &NodeId) -> String {
    match &id.identifier {
        Identifier::Guid(_) => swap_node_guid(id.clone()).to_string(),
        _ => id.to_string(),
    }
}

/// An expanded node id as the standard text, its Guid identifier too (see [`node_id_text`]).
pub fn expanded_node_id_text(id: &ExpandedNodeId) -> String {
    match &id.node_id.identifier {
        Identifier::Guid(_) => {
            let mut id = id.clone();
            id.node_id = swap_node_guid(id.node_id);
            id.to_string()
        }
        _ => id.to_string(),
    }
}

/// The node id that [`node_id_text`] shows as `text` (any form the standard prints: `i=85`,
/// `ns=2;s=Pump`, `ns=1;g=…`, `ns=1;b=…`), whose Guid then goes on the wire as typed.
pub fn parse_node_id_text(text: &str) -> Option<NodeId> {
    let id: NodeId = text.trim().parse().ok()?;
    Some(swap_node_guid(id))
}

/// `id` with the first three fields of a Guid identifier byte-swapped, between the text form and
/// how async-opcua holds the wire bytes; it works both ways. Other ids are returned as they are.
pub fn swap_node_guid(mut id: NodeId) -> NodeId {
    if let Identifier::Guid(guid) = &id.identifier {
        id.identifier = Identifier::Guid(Guid::from_bytes(swap_guid_fields(*guid.as_bytes())));
    }
    id
}

fn swap_guid_fields(mut bytes: [u8; 16]) -> [u8; 16] {
    bytes[0..4].reverse();
    bytes[4..6].reverse();
    bytes[6..8].reverse();
    bytes
}

/// A JSON number, or a number in the text forms [`variant_to_json`] writes (`"NaN"`, `"Infinity"`,
/// `"-Infinity"`, a decimal string): what writes take back.
pub fn json_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => match text.trim() {
            "NaN" => Some(f64::NAN),
            "Infinity" => Some(f64::INFINITY),
            "-Infinity" => Some(f64::NEG_INFINITY),
            other => other.parse().ok(),
        },
        _ => None,
    }
}

/// A whole JSON number, or one written as a decimal string (how Int64 values past 2^53 arrive).
pub fn json_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// A whole non-negative JSON number, or one written as a decimal string.
pub fn json_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(n) => n.as_u64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// A finite number as a JSON number; NaN and the infinities as the names OPC UA's JSON encoding uses.
fn float(n: f64, exact: impl FnOnce() -> f64) -> Value {
    if n.is_nan() {
        Value::String("NaN".into())
    } else if n == f64::INFINITY {
        Value::String("Infinity".into())
    } else if n == f64::NEG_INFINITY {
        Value::String("-Infinity".into())
    } else {
        serde_json::Number::from_f64(exact()).map_or(Value::Null, Value::Number)
    }
}

/// An array, nested per dimension when it has more than one (the last index changes fastest).
fn array_json(array: &Array) -> Value {
    let items: Vec<Value> = array.values.iter().map(variant_to_json).collect();
    match array.dimensions.as_deref() {
        Some(dims)
            if dims.len() > 1
                && dims.iter().map(|d| *d as usize).product::<usize>() == items.len() =>
        {
            nest(&mut items.into_iter(), dims)
        }
        _ => Value::Array(items),
    }
}

fn nest(items: &mut impl Iterator<Item = Value>, dims: &[u32]) -> Value {
    match dims {
        [] => items.next().unwrap_or(Value::Null),
        [n] => Value::Array(items.take(*n as usize).collect()),
        [n, rest @ ..] => Value::Array((0..*n).map(|_| nest(items, rest)).collect()),
    }
}

/// A data value: its value, status and timestamps (the ones the server sent).
pub fn data_value_json(value: &DataValue) -> Value {
    let mut out = Map::new();
    out.insert(
        "value".into(),
        value.value.as_ref().map_or(Value::Null, variant_to_json),
    );
    out.insert(
        "status".into(),
        Value::String(
            value
                .status
                .unwrap_or(opcua::types::StatusCode::Good)
                .to_string(),
        ),
    );
    if let Some(at) = &value.source_timestamp {
        out.insert("source_timestamp".into(), Value::String(at.to_rfc3339()));
    }
    if let Some(at) = &value.server_timestamp {
        out.insert("server_timestamp".into(), Value::String(at.to_rfc3339()));
    }
    Value::Object(out)
}

fn diagnostic_info_json(info: &DiagnosticInfo) -> Value {
    let mut out = Map::new();
    let mut put = |name: &str, value: Option<Value>| {
        if let Some(value) = value {
            out.insert(name.into(), value);
        }
    };
    put("symbolic_id", info.symbolic_id.map(|n| json!(n)));
    put("namespace_uri", info.namespace_uri.map(|n| json!(n)));
    put("locale", info.locale.map(|n| json!(n)));
    put("localized_text", info.localized_text.map(|n| json!(n)));
    put(
        "additional_info",
        info.additional_info
            .as_ref()
            .and_then(|t| t.value().clone())
            .map(Value::String),
    );
    put(
        "inner_status_code",
        info.inner_status_code.map(|s| Value::String(s.to_string())),
    );
    put(
        "inner_diagnostic_info",
        info.inner_diagnostic_info
            .as_deref()
            .map(diagnostic_info_json),
    );
    Value::Object(out)
}

/// A structure as an object of its fields, or its type id and raw body when the type is unknown here.
fn extension_object_json(object: &ExtensionObject) -> Value {
    let Some(body) = &object.body else {
        return Value::Null;
    };
    if let Some(raw) = object.inner_as::<ByteStringBody>() {
        return raw_body(raw.encoding_id(), "binary", raw.raw_body().as_base64());
    }
    if let Some(raw) = object.inner_as::<XmlBody>() {
        return raw_body(
            raw.encoding_id(),
            "xml",
            String::from_utf8_lossy(raw.raw_body()).into_owned(),
        );
    }
    if let Some(raw) = object.inner_as::<JsonBody>() {
        if let Ok(value) = serde_json::from_slice::<Value>(raw.raw_body()) {
            return value;
        }
        return raw_body(
            raw.encoding_id(),
            "json",
            String::from_utf8_lossy(raw.raw_body()).into_owned(),
        );
    }
    match fields_json(body.as_ref()) {
        Some(value) => value,
        None => {
            let context = ContextOwned::default();
            let mut bytes = Vec::new();
            let encoded = body.encode_binary(&mut bytes, &context.context()).is_ok();
            raw_body(
                &body.binary_type_id().node_id,
                "binary",
                if encoded {
                    opcua::types::ByteString::from(bytes).as_base64()
                } else {
                    String::new()
                },
            )
        }
    }
}

fn raw_body(type_id: &opcua::types::NodeId, encoding: &str, body: String) -> Value {
    json!({ "type_id": type_id.to_string(), "encoding": encoding, "body": body })
}

/// A decoded structure's fields, through OPC UA's JSON encoding of it.
fn fields_json(body: &dyn DynEncodable) -> Option<Value> {
    let context = ContextOwned::default();
    let mut bytes: Vec<u8> = Vec::new();
    {
        let mut sink: &mut dyn std::io::Write = &mut bytes;
        let mut stream = JsonStreamWriter::new(&mut sink as &mut dyn std::io::Write);
        body.encode_json(&mut stream, &context.context()).ok()?;
        stream.finish_document().ok()?;
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use opcua::types::{
        ByteString, DateTime, EUInformation, ExpandedNodeId, Guid, LocalizedText, NodeId,
        QualifiedName, Range, StatusCode, UAString, VariantScalarTypeId, XmlElement,
    };

    fn array(kind: VariantScalarTypeId, values: Vec<Variant>, dims: Option<Vec<u32>>) -> Variant {
        Variant::Array(Box::new(Array {
            value_type: kind,
            values,
            dimensions: dims,
        }))
    }

    #[test]
    fn small_integers_and_booleans_are_json_numbers_and_booleans() {
        assert_eq!(variant_to_json(&Variant::Empty), Value::Null);
        assert_eq!(variant_to_json(&Variant::Boolean(true)), json!(true));
        assert_eq!(variant_to_json(&Variant::SByte(-8)), json!(-8));
        assert_eq!(variant_to_json(&Variant::Byte(200)), json!(200));
        assert_eq!(variant_to_json(&Variant::Int16(-300)), json!(-300));
        assert_eq!(variant_to_json(&Variant::UInt16(65535)), json!(65535));
        assert_eq!(variant_to_json(&Variant::Int32(i32::MIN)), json!(i32::MIN));
        assert_eq!(variant_to_json(&Variant::UInt32(u32::MAX)), json!(u32::MAX));
    }

    #[test]
    fn sixty_four_bit_integers_keep_every_digit() {
        assert_eq!(variant_to_json(&Variant::Int64(-42)), json!(-42));
        assert_eq!(
            variant_to_json(&Variant::Int64(9_007_199_254_740_991)),
            json!(9_007_199_254_740_991_i64)
        );
        assert_eq!(
            variant_to_json(&Variant::Int64(9_007_199_254_740_993)),
            json!("9007199254740993")
        );
        assert_eq!(
            variant_to_json(&Variant::Int64(i64::MIN)),
            json!("-9223372036854775808")
        );
        assert_eq!(variant_to_json(&Variant::UInt64(7)), json!(7));
        assert_eq!(
            variant_to_json(&Variant::UInt64(u64::MAX)),
            json!("18446744073709551615")
        );
    }

    #[test]
    fn writes_take_back_the_text_forms() {
        assert_eq!(
            json_i64(&json!("9007199254740993")),
            Some(9_007_199_254_740_993)
        );
        assert_eq!(json_i64(&json!(-4)), Some(-4));
        assert_eq!(json_u64(&json!("18446744073709551615")), Some(u64::MAX));
        assert_eq!(json_u64(&json!(-1)), None);
        assert!(json_f64(&json!("NaN")).unwrap().is_nan());
        assert_eq!(json_f64(&json!("-Infinity")), Some(f64::NEG_INFINITY));
        assert_eq!(json_f64(&json!(2.5)), Some(2.5));
        assert_eq!(json_f64(&json!(true)), None);
    }

    #[test]
    fn floats_read_as_written_and_non_finite_ones_by_name() {
        assert_eq!(variant_to_json(&Variant::Float(0.1)), json!(0.1));
        assert_eq!(variant_to_json(&Variant::Float(21.5)), json!(21.5));
        assert_eq!(variant_to_json(&Variant::Double(-1.25e-7)), json!(-1.25e-7));
        assert_eq!(variant_to_json(&Variant::Double(f64::NAN)), json!("NaN"));
        assert_eq!(
            variant_to_json(&Variant::Float(f32::INFINITY)),
            json!("Infinity")
        );
        assert_eq!(
            variant_to_json(&Variant::Double(f64::NEG_INFINITY)),
            json!("-Infinity")
        );
    }

    #[test]
    fn text_types_are_strings() {
        assert_eq!(
            variant_to_json(&Variant::String(UAString::from("Pump 1"))),
            json!("Pump 1")
        );
        assert_eq!(
            variant_to_json(&Variant::String(UAString::null())),
            Value::Null
        );
        assert_eq!(
            variant_to_json(&Variant::XmlElement(XmlElement::from("<a>1</a>"))),
            json!("<a>1</a>")
        );
        assert_eq!(
            variant_to_json(&Variant::LocalizedText(Box::new(LocalizedText::new(
                "en", "Running"
            )))),
            json!("Running")
        );
        assert_eq!(
            variant_to_json(&Variant::QualifiedName(Box::new(QualifiedName::new(
                3, "Counter"
            )))),
            json!("3:Counter")
        );
    }

    #[test]
    fn date_times_are_iso_8601() {
        let at = DateTime::parse_from_rfc3339("2026-12-18T09:30:15.250Z").unwrap();
        assert_eq!(
            variant_to_json(&Variant::DateTime(Box::new(at))),
            json!("2026-12-18T09:30:15.250Z")
        );
    }

    #[test]
    fn ids_guids_and_status_codes_are_their_standard_text() {
        // 72962b91-fa75-4ae6-8d28-b404dc7daf63 as OPC UA sends it: the first three fields little-endian.
        let wire = [
            0x91, 0x2b, 0x96, 0x72, 0x75, 0xfa, 0xe6, 0x4a, 0x8d, 0x28, 0xb4, 0x04, 0xdc, 0x7d,
            0xaf, 0x63,
        ];
        let mut stream = std::io::Cursor::new(wire);
        let decoded = <Guid as opcua::types::BinaryDecodable>::decode(
            &mut stream,
            &ContextOwned::default().context(),
        )
        .unwrap();
        assert_eq!(
            variant_to_json(&Variant::Guid(Box::new(decoded.clone()))),
            json!("72962b91-fa75-4ae6-8d28-b404dc7daf63")
        );
        // A write sends it back as it came.
        assert_eq!(
            parse_guid("72962b91-fa75-4ae6-8d28-b404dc7daf63"),
            Some(decoded.clone())
        );
        assert_eq!(parse_guid("not a guid"), None);
        // A Guid node id: the same bytes on the wire, shown and typed in the standard form.
        let on_wire = NodeId::new(3, decoded.clone());
        assert_eq!(
            node_id_text(&on_wire),
            "ns=3;g=72962b91-fa75-4ae6-8d28-b404dc7daf63"
        );
        assert_eq!(
            parse_node_id_text(" ns=3;g=72962b91-fa75-4ae6-8d28-b404dc7daf63 "),
            Some(on_wire.clone())
        );
        assert_eq!(
            variant_to_json(&Variant::NodeId(Box::new(on_wire.clone()))),
            json!("ns=3;g=72962b91-fa75-4ae6-8d28-b404dc7daf63")
        );
        let mut far = ExpandedNodeId::new(on_wire);
        far.server_index = 1;
        assert_eq!(
            variant_to_json(&Variant::ExpandedNodeId(Box::new(far))),
            json!("svr=1;ns=3;g=72962b91-fa75-4ae6-8d28-b404dc7daf63")
        );
        assert_eq!(node_id_text(&NodeId::new(0, 2258)), "i=2258");
        assert_eq!(
            parse_node_id_text("ns=2;s=Pump.Speed"),
            Some(NodeId::new(2, "Pump.Speed"))
        );
        assert_eq!(
            variant_to_json(&Variant::NodeId(Box::new(NodeId::new(2, "Pump.Speed")))),
            json!("ns=2;s=Pump.Speed")
        );
        let expanded = ExpandedNodeId::new(NodeId::new(0, 2258));
        assert_eq!(
            variant_to_json(&Variant::ExpandedNodeId(Box::new(expanded))),
            json!("i=2258")
        );
        assert_eq!(
            variant_to_json(&Variant::StatusCode(StatusCode::Good)),
            json!("Good")
        );
        assert_eq!(
            variant_to_json(&Variant::StatusCode(StatusCode::BadNodeIdUnknown)),
            json!("BadNodeIdUnknown")
        );
    }

    #[test]
    fn byte_strings_are_base64() {
        assert_eq!(
            variant_to_json(&Variant::ByteString(ByteString::from(vec![1u8, 2, 255]))),
            json!("AQL/")
        );
        assert_eq!(
            variant_to_json(&Variant::ByteString(ByteString::null())),
            Value::Null
        );
    }

    #[test]
    fn one_dimensional_arrays_are_json_arrays() {
        let value = array(
            VariantScalarTypeId::Double,
            vec![Variant::Double(1.5), Variant::Double(f64::NAN)],
            None,
        );
        assert_eq!(variant_to_json(&value), json!([1.5, "NaN"]));
        let text = array(
            VariantScalarTypeId::LocalizedText,
            vec![Variant::LocalizedText(Box::new(LocalizedText::new(
                "", "a",
            )))],
            Some(vec![1]),
        );
        assert_eq!(variant_to_json(&text), json!(["a"]));
    }

    #[test]
    fn matrices_nest_per_dimension_last_index_fastest() {
        let values = (0..12).map(Variant::Int32).collect();
        let value = array(VariantScalarTypeId::Int32, values, Some(vec![2, 3, 2]));
        assert_eq!(
            variant_to_json(&value),
            json!([[[0, 1], [2, 3], [4, 5]], [[6, 7], [8, 9], [10, 11]]])
        );
        // Dimensions that do not match the item count: the items as they came.
        let values = (0..3).map(Variant::Int32).collect();
        let value = array(VariantScalarTypeId::Int32, values, Some(vec![2, 2]));
        assert_eq!(variant_to_json(&value), json!([0, 1, 2]));
    }

    #[test]
    fn known_structures_become_their_fields() {
        let range = Variant::ExtensionObject(ExtensionObject::from_message(Range {
            low: -5.0,
            high: 100.0,
        }));
        assert_eq!(variant_to_json(&range), json!({ "Low": -5, "High": 100 }));
        // OPC UA's JSON encoding leaves out fields at their default.
        let range = Variant::ExtensionObject(ExtensionObject::from_message(Range {
            low: 0.0,
            high: 100.0,
        }));
        assert_eq!(variant_to_json(&range), json!({ "High": 100 }));
        let unit = Variant::ExtensionObject(ExtensionObject::from_message(EUInformation {
            namespace_uri: "http://www.opcfoundation.org/UA/units/un/cefact".into(),
            unit_id: 4408652,
            display_name: LocalizedText::new("", "°C"),
            description: LocalizedText::new("", "degree Celsius"),
        }));
        let json = variant_to_json(&unit);
        assert_eq!(json["UnitId"], json!(4408652));
        assert_eq!(json["DisplayName"]["Text"], json!("°C"));
    }

    #[test]
    fn unknown_structures_keep_type_id_and_raw_body() {
        let body = ByteStringBody::new(ByteString::from(vec![0x2A, 0, 0, 0]), NodeId::new(3, 5005));
        let value = Variant::ExtensionObject(ExtensionObject::new(body));
        assert_eq!(
            variant_to_json(&value),
            json!({ "type_id": "ns=3;i=5005", "encoding": "binary", "body": "KgAAAA==" })
        );
        assert_eq!(
            variant_to_json(&Variant::ExtensionObject(ExtensionObject::null())),
            Value::Null
        );
    }

    #[test]
    fn nested_variants_data_values_and_diagnostics() {
        assert_eq!(
            variant_to_json(&Variant::Variant(Box::new(Variant::Int32(5)))),
            json!(5)
        );
        let at = DateTime::parse_from_rfc3339("2026-12-18T00:00:00Z").unwrap();
        let value = DataValue {
            value: Some(Variant::Double(2.5)),
            status: Some(StatusCode::UncertainLastUsableValue),
            source_timestamp: Some(at),
            ..Default::default()
        };
        assert_eq!(
            variant_to_json(&Variant::DataValue(Box::new(value))),
            json!({
                "value": 2.5,
                "status": "UncertainLastUsableValue",
                "source_timestamp": "2026-12-18T00:00:00.000Z",
            })
        );
        let info = DiagnosticInfo {
            symbolic_id: Some(1),
            additional_info: Some(UAString::from("sensor offline")),
            inner_status_code: Some(StatusCode::BadTimeout),
            ..Default::default()
        };
        assert_eq!(
            variant_to_json(&Variant::DiagnosticInfo(Box::new(info))),
            json!({ "symbolic_id": 1, "additional_info": "sensor offline", "inner_status_code": "BadTimeout" })
        );
    }
}
