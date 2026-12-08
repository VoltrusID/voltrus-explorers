//! The CFX envelope, and decoding what arrives on the wire into validated envelopes.

use std::io::Read;

use serde::{Serialize, Serializer};
use serde_json::Value;
use uuid::Uuid;

use crate::messages::{Body, MessageKind, short_name, spec_for, spec_ignoring_case};
use crate::schema::{self, Issue, Severity};
use crate::time::Timestamp;

/// The CFX version this crate writes and checks against (the SDK's `CFXVERSION`).
pub const CFX_VERSION: &str = "2.1";

/// A CFX message: who sent it, when, to whom, and its body.
#[derive(Clone, Debug, PartialEq)]
pub struct Envelope {
    pub version: String,
    /// When the event happened (not when it was sent).
    pub time_stamp: Timestamp,
    pub unique_id: Uuid,
    /// The sender's CFX handle.
    pub source: Option<String>,
    /// The handle a request is for.
    pub target: Option<String>,
    /// On a request, its id; on a response, the id of the request it answers.
    pub request_id: Option<String>,
    pub body: Body,
}

impl Envelope {
    /// A message from `source`, stamped now.
    pub fn new(source: impl Into<String>, body: impl Into<Body>) -> Self {
        Self {
            version: CFX_VERSION.to_owned(),
            time_stamp: Timestamp::now(),
            unique_id: Uuid::new_v4(),
            source: Some(source.into()),
            target: None,
            request_id: None,
            body: body.into(),
        }
    }

    /// A request from `source` to the endpoint `target`, with a fresh request id (`REQUEST-<guid>`, as the SDK).
    pub fn request(
        source: impl Into<String>,
        target: impl Into<String>,
        body: impl Into<Body>,
    ) -> Self {
        Self {
            target: Some(target.into()),
            request_id: Some(format!("REQUEST-{}", Uuid::new_v4())),
            ..Self::new(source, body)
        }
    }

    /// The answer to `request` from `source`: addressed to the requester, with its request id.
    pub fn response(request: &Envelope, source: impl Into<String>, body: impl Into<Body>) -> Self {
        Self {
            target: request.source.clone(),
            request_id: request.request_id.clone(),
            ..Self::new(source, body)
        }
    }

    pub fn at(mut self, time_stamp: Timestamp) -> Self {
        self.time_stamp = time_stamp;
        self
    }

    pub fn message_name(&self) -> &str {
        self.body.message_name()
    }

    pub fn short_name(&self) -> &str {
        short_name(self.message_name())
    }

    pub fn kind(&self) -> MessageKind {
        self.body.kind().unwrap_or(MessageKind::Event)
    }

    /// The SDK's JSON (`ToJson()`), compact.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Read an envelope whose fields are known to be valid ([`validate`] reports why one is not).
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let map = value
            .as_object()
            .ok_or("the message is not a JSON object")?;
        let text = |key: &str| map.get(key).and_then(Value::as_str).map(str::to_owned);
        let name = text("MessageName").ok_or("MessageName is missing")?;
        let time_stamp = text("TimeStamp")
            .and_then(|time| Timestamp::parse(&time))
            .map(|(time, _)| time)
            .ok_or("TimeStamp is not a date-time")?;
        let unique_id = text("UniqueID")
            .and_then(|id| Uuid::parse_str(id.trim()).ok())
            .ok_or("UniqueID is not a GUID")?;
        let body_value = map.get("MessageBody").cloned().unwrap_or(Value::Null);
        let body =
            Body::from_value(&name, body_value).map_err(|err| format!("MessageBody: {err}"))?;
        Ok(Self {
            version: text("Version").unwrap_or_default(),
            time_stamp,
            unique_id,
            source: text("Source"),
            target: text("Target"),
            request_id: text("RequestID"),
            body,
        })
    }
}

impl Serialize for Envelope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Out<'a> {
            #[serde(rename = "MessageName")]
            message_name: &'a str,
            #[serde(rename = "Version")]
            version: &'a str,
            #[serde(rename = "TimeStamp")]
            time_stamp: &'a Timestamp,
            #[serde(rename = "UniqueID")]
            unique_id: &'a Uuid,
            #[serde(rename = "Source")]
            source: &'a Option<String>,
            #[serde(rename = "Target")]
            target: &'a Option<String>,
            #[serde(rename = "RequestID")]
            request_id: &'a Option<String>,
            #[serde(rename = "MessageBody")]
            body: &'a Body,
        }
        Out {
            message_name: self.message_name(),
            version: &self.version,
            time_stamp: &self.time_stamp,
            unique_id: &self.unique_id,
            source: &self.source,
            target: &self.target,
            request_id: &self.request_id,
            body: &self.body,
        }
        .serialize(serializer)
    }
}

/// One message as it was read: its JSON, the typed envelope when it is valid, and every problem found.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    /// The JSON as received; `Null` when it was not JSON.
    pub raw: Value,
    /// The typed envelope, when the message has no errors.
    pub envelope: Option<Envelope>,
    pub issues: Vec<Issue>,
    /// The envelope's fields as far as they could be read, for listing a message that has errors.
    pub message_name: Option<String>,
    pub source: Option<String>,
    pub target: Option<String>,
    pub request_id: Option<String>,
    pub unique_id: Option<String>,
    /// Position in a batch (the SDK may send a JSON array of envelopes in one AMQP message).
    pub batch_index: Option<usize>,
}

impl Decoded {
    fn failed(issue: Issue) -> Self {
        Self {
            raw: Value::Null,
            envelope: None,
            issues: vec![issue],
            message_name: None,
            source: None,
            target: None,
            request_id: None,
            unique_id: None,
            batch_index: None,
        }
    }

    /// Whether the message has no errors (warnings and notes are allowed).
    pub fn is_valid(&self) -> bool {
        !self
            .issues
            .iter()
            .any(|issue| issue.severity == Severity::Error)
    }

    pub fn errors(&self) -> impl Iterator<Item = &Issue> {
        self.issues
            .iter()
            .filter(|issue| issue.severity == Severity::Error)
    }

    pub fn worst(&self) -> Option<Severity> {
        self.issues.iter().map(|issue| issue.severity).max()
    }

    /// `StationStateChanged`, or `(not CFX)` for a message without a name.
    pub fn short_name(&self) -> &str {
        self.message_name
            .as_deref()
            .map_or("(no MessageName)", short_name)
    }
}

/// What came in an AMQP message's body, before decoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payload<'a> {
    /// A Data section (what the SDK sends): bytes, gzip-compressed when `content-encoding` says so.
    Bytes(&'a [u8]),
    /// An AMQP string value (some brokers and bridges send text).
    Text(&'a str),
}

/// Decode an AMQP message body: gzip when `content_encoding` is `gzip`, one envelope or a JSON array of them.
pub fn decode_payload(payload: Payload<'_>, content_encoding: Option<&str>) -> Vec<Decoded> {
    let text = match payload {
        Payload::Text(text) => text.to_owned(),
        Payload::Bytes(bytes) => {
            let bytes = if content_encoding
                .is_some_and(|encoding| encoding.trim().eq_ignore_ascii_case("gzip"))
            {
                let mut out = Vec::new();
                if let Err(err) = flate2::read::GzDecoder::new(bytes).read_to_end(&mut out) {
                    return vec![Decoded::failed(Issue::error(
                        "",
                        format!("content-encoding is gzip but the body does not decompress: {err}"),
                    ))];
                }
                out
            } else {
                bytes.to_vec()
            };
            match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(_) => {
                    return vec![Decoded::failed(Issue::error(
                        "",
                        "the body is not UTF-8 text",
                    ))];
                }
            }
        }
    };
    decode(&text)
}

/// Decode JSON text: one envelope, or a JSON array of envelopes.
pub fn decode(text: &str) -> Vec<Decoded> {
    let text = text.trim_start_matches('\u{feff}');
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(items)) => items
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                let mut decoded = decode_value(item);
                decoded.batch_index = Some(index);
                decoded
            })
            .collect(),
        Ok(value) => vec![decode_value(value)],
        Err(err) => vec![Decoded::failed(Issue::error(
            "",
            format!("not JSON: {err}"),
        ))],
    }
}

/// Validate and type one envelope.
pub fn decode_value(raw: Value) -> Decoded {
    let mut issues = validate(&raw);
    let text = |key: &str| raw.get(key).and_then(Value::as_str).map(str::to_owned);
    let envelope = if issues.iter().any(|issue| issue.severity == Severity::Error) {
        None
    } else {
        match Envelope::from_value(&raw) {
            Ok(envelope) => Some(envelope),
            Err(err) => {
                issues.push(Issue::error("", err));
                None
            }
        }
    };
    Decoded {
        message_name: text("MessageName"),
        source: text("Source"),
        target: text("Target"),
        request_id: text("RequestID"),
        unique_id: text("UniqueID"),
        raw,
        envelope,
        issues,
        batch_index: None,
    }
}

/// The SDK's `UnitCount` is `Units.Count`: what is sent is ignored on reading, and a null `Units` breaks it.
fn check_unit_count(body: &serde_json::Map<String, Value>, issues: &mut Vec<Issue>) {
    match body.get("Units") {
        Some(Value::Array(units)) => {
            if let Some(count) = body.get("UnitCount").and_then(Value::as_i64)
                && usize::try_from(count).ok() != Some(units.len())
            {
                issues.push(Issue::warning(
                    "MessageBody.UnitCount",
                    format!(
                        "is {count} but Units lists {}: the SDK takes the count from Units",
                        units.len()
                    ),
                ));
            }
        }
        Some(Value::Null) | None => issues.push(Issue::warning(
            "MessageBody.Units",
            "missing or null: the SDK counts units from this list, so send one (it may be empty)",
        )),
        Some(_) => {}
    }
}

/// Every problem with an envelope and, for a message this crate knows, with its body.
pub fn validate(value: &Value) -> Vec<Issue> {
    let mut issues = Vec::new();
    let Some(map) = value.as_object() else {
        issues.push(Issue::error(
            "",
            format!(
                "{} is not a CFX envelope (a JSON object)",
                schema::short(value)
            ),
        ));
        return issues;
    };
    schema::check_object(map, schema::ENVELOPE, "", &mut issues);

    let name = map
        .get("MessageName")
        .and_then(Value::as_str)
        .map(str::trim);
    let spec = match name {
        Some(name) if !name.starts_with("CFX.") => {
            issues.push(Issue::error(
                "MessageName",
                format!("“{name}” is not a CFX message name (CFX.…)"),
            ));
            None
        }
        Some(name) => match spec_for(name) {
            Some(spec) => Some(spec),
            None => {
                match spec_ignoring_case(name) {
                    Some(spec) => issues.push(Issue::error(
                        "MessageName",
                        format!("“{name}”: message names are case-sensitive, this is “{}”", spec.name),
                    )),
                    None => issues.push(Issue::note(
                        "MessageName",
                        format!("{name} is not one of the messages Voltrus checks field by field; its body is shown as is"),
                    )),
                }
                None
            }
        },
        None => None,
    };

    if let Some(version) = map.get("Version").and_then(Value::as_str) {
        let parts: Vec<Option<u32>> = version
            .trim()
            .split('.')
            .map(|part| part.parse().ok())
            .collect();
        match parts.as_slice() {
            [Some(major), Some(minor)] | [Some(major), Some(minor), _] => {
                if *major > 2 || (*major == 2 && *minor > 1) {
                    issues.push(Issue::note(
                        "Version",
                        format!(
                            "CFX {version} is newer than the {CFX_VERSION} this tool checks against"
                        ),
                    ));
                }
            }
            _ => issues.push(Issue::warning(
                "Version",
                format!("“{version}” is not a CFX version such as {CFX_VERSION}"),
            )),
        }
    }

    match map.get("MessageBody") {
        Some(Value::Object(body)) => {
            match body.get("$type") {
                Some(Value::String(type_name)) => {
                    let class = type_name.split(',').next().unwrap_or_default().trim();
                    if let Some(name) = name
                        && class != name
                    {
                        issues.push(Issue::error(
                                "MessageBody.$type",
                                format!("says {class} but MessageName is {name}: the SDK reads the body as {class}"),
                            ));
                    }
                }
                Some(other) => issues.push(Issue::error(
                    "MessageBody.$type",
                    format!("{} is not a type name", schema::short(other)),
                )),
                None => {
                    if spec.is_some() {
                        issues.push(Issue::note(
                            "MessageBody",
                            "no $type: the SDK falls back to MessageName to read the body",
                        ));
                    }
                }
            }
            if let Some(spec) = spec {
                schema::check_object(body, spec.fields, "MessageBody", &mut issues);
                if matches!(spec.short_name(), "WorkStarted" | "WorkCompleted") {
                    check_unit_count(body, &mut issues);
                }
            }
        }
        Some(Value::Null) | None => {}
        Some(other) => issues.push(Issue::error(
            "MessageBody",
            format!("{} is not an object", schema::short(other)),
        )),
    }

    if let Some(spec) = spec {
        let empty = |key: &str| {
            map.get(key)
                .and_then(Value::as_str)
                .is_none_or(|text| text.trim().is_empty())
        };
        match spec.kind {
            MessageKind::Request if empty("Target") => issues.push(Issue::warning(
                "Target",
                "a request names the endpoint it is for in Target",
            )),
            MessageKind::Response if empty("RequestID") => issues.push(Issue::warning(
                "RequestID",
                "a response carries the RequestID of the request it answers",
            )),
            _ => {}
        }
    }
    issues
}
