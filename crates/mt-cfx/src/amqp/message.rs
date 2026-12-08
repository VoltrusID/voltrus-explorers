//! Envelopes to AMQP messages and back, as the SDK's `AmqpUtilities` maps them.

use std::io::Write;

use fe2o3_amqp::types::messaging::{
    ApplicationProperties, Body as AmqpBody, Data, Header, Message, MessageId, Properties,
};
use fe2o3_amqp::types::primitives::{Binary, SimpleValue, Value as AmqpValue};

use crate::envelope::{Decoded, Envelope, Payload, decode_payload};

/// How the JSON is put in the Data section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Codec {
    /// Plain UTF-8 JSON.
    #[default]
    Raw,
    /// gzip-compressed JSON with `content-encoding: gzip` (the SDK's default).
    Gzip,
}

/// The AMQP properties of a received message that matter to CFX, for showing next to its envelope.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageInfo {
    pub message_id: Option<String>,
    pub subject: Option<String>,
    pub to: Option<String>,
    pub reply_to: Option<String>,
    pub correlation_id: Option<String>,
    pub content_type: Option<String>,
    pub content_encoding: Option<String>,
    /// `cfx-topic`, `cfx-message`, `cfx-handle`, `cfx-target` and any other application properties, as text.
    pub application_properties: Vec<(String, String)>,
    /// Bytes on the wire (the body as sent, compressed or not).
    pub size: usize,
}

impl MessageInfo {
    pub fn property(&self, name: &str) -> Option<&str> {
        self.application_properties
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn message_id_text(id: &MessageId) -> String {
    match id {
        MessageId::String(text) => text.clone(),
        MessageId::Ulong(number) => number.to_string(),
        MessageId::Uuid(uuid) => uuid::Uuid::from_bytes(*uuid.as_inner()).to_string(),
        MessageId::Binary(bytes) => bytes.iter().map(|b| format!("{b:02x}")).collect(),
    }
}

fn simple_text(value: &SimpleValue) -> String {
    match value {
        SimpleValue::String(text) => text.clone(),
        SimpleValue::Symbol(symbol) => symbol.0.clone(),
        SimpleValue::Null => "null".into(),
        SimpleValue::Bool(b) => b.to_string(),
        SimpleValue::Int(n) => n.to_string(),
        SimpleValue::Long(n) => n.to_string(),
        SimpleValue::Uint(n) => n.to_string(),
        SimpleValue::Ulong(n) => n.to_string(),
        other => format!("{other:?}"),
    }
}

/// The CFX-relevant properties of a message.
pub fn info<B>(message: &Message<B>, size: usize) -> MessageInfo {
    let properties = message.properties.as_ref();
    MessageInfo {
        message_id: properties
            .and_then(|p| p.message_id.as_ref())
            .map(message_id_text),
        subject: properties.and_then(|p| p.subject.clone()),
        to: properties.and_then(|p| p.to.clone()),
        reply_to: properties.and_then(|p| p.reply_to.clone()),
        correlation_id: properties
            .and_then(|p| p.correlation_id.as_ref())
            .map(message_id_text),
        content_type: properties
            .and_then(|p| p.content_type.as_ref())
            .map(|s| s.0.clone()),
        content_encoding: properties
            .and_then(|p| p.content_encoding.as_ref())
            .map(|s| s.0.clone()),
        application_properties: message
            .application_properties
            .as_ref()
            .map(|props| {
                props
                    .0
                    .iter()
                    .map(|(key, value)| (key.clone(), simple_text(value)))
                    .collect()
            })
            .unwrap_or_default(),
        size,
    }
}

/// The body's bytes and how big it was: the Data sections joined, or an AMQP string or binary value.
pub(crate) fn body_bytes(body: &AmqpBody<AmqpValue>) -> Option<Vec<u8>> {
    match body {
        AmqpBody::Data(batch) => {
            let mut out = Vec::new();
            for data in batch.iter() {
                out.extend_from_slice(&data.0);
            }
            Some(out)
        }
        AmqpBody::Value(value) => match &value.0 {
            AmqpValue::String(text) => Some(text.clone().into_bytes()),
            AmqpValue::Binary(bytes) => Some(bytes.to_vec()),
            _ => None,
        },
        _ => None,
    }
}

/// Decode a received message's body into envelopes.
pub(crate) fn decode_message(
    message: &Message<AmqpBody<AmqpValue>>,
) -> (MessageInfo, Vec<Decoded>) {
    match body_bytes(&message.body) {
        Some(bytes) => {
            let info = info(message, bytes.len());
            let decoded = decode_payload(Payload::Bytes(&bytes), info.content_encoding.as_deref());
            (info, decoded)
        }
        None => {
            let info = info(message, 0);
            let decoded = crate::decode("");
            let mut decoded = decoded;
            if let Some(first) = decoded.first_mut() {
                first.issues = vec![crate::Issue::error(
                    "",
                    "the AMQP body is not a Data section or a string: CFX sends JSON in one Data section",
                )];
            }
            (info, decoded)
        }
    }
}

/// Text sent as a CFX message would be, without checking it: one Data section, the subject and `cfx-*`
/// properties from `source` and `message_name`.
pub fn text_message(json: &str, source: &str, message_name: &str) -> Message<Data> {
    let topic = message_name
        .rsplit_once('.')
        .map_or(message_name, |(topic, _)| topic);
    Message::builder()
        .header(Header {
            durable: true,
            ..Header::default()
        })
        .properties(
            Properties::builder()
                .message_id(uuid::Uuid::new_v4().to_string())
                .subject(format!("{source}.{message_name}"))
                .reply_to(source.to_owned())
                .content_type("application/json; charset=\"utf-8\"")
                .build(),
        )
        .application_properties(
            ApplicationProperties::builder()
                .insert("cfx-topic", topic.to_owned())
                .insert("cfx-message", message_name.to_owned())
                .insert("cfx-handle", source.to_owned())
                .insert("cfx-target", SimpleValue::Null)
                .build(),
        )
        .data(Binary::from(json.as_bytes().to_vec()))
        .build()
}

/// An envelope as the SDK sends it: one Data section, its properties and the `cfx-*` application properties.
/// `subject` overrides the default `<source>.<MessageName>`; `reply_to` overrides the source (point-to-point
/// requests reply to a private address).
pub fn to_amqp(
    envelope: &Envelope,
    codec: Codec,
    subject: Option<&str>,
    reply_to: Option<&str>,
) -> Message<Data> {
    let json = envelope.to_json().into_bytes();
    let (bytes, encoding) = match codec {
        Codec::Raw => (json, None),
        Codec::Gzip => {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            let compressed = gz.write_all(&json).and_then(|()| gz.finish());
            match compressed {
                Ok(bytes) => (bytes, Some("gzip")),
                Err(_) => (json, None),
            }
        }
    };
    let source = envelope.source.clone().unwrap_or_default();
    let subject = subject.map_or_else(
        || format!("{source}.{}", envelope.message_name()),
        str::to_owned,
    );
    let mut properties = Properties::builder()
        .message_id(envelope.unique_id.to_string())
        .subject(subject)
        .content_type("application/json; charset=\"utf-8\"");
    if let Some(target) = &envelope.target {
        properties = properties.to(target.clone());
    }
    match reply_to {
        Some(reply_to) => properties = properties.reply_to(reply_to.to_owned()),
        None if !source.is_empty() => properties = properties.reply_to(source.clone()),
        None => {}
    }
    if let Some(request_id) = &envelope.request_id {
        properties = properties.correlation_id(request_id.clone());
    }
    if let Some(encoding) = encoding {
        properties = properties.content_encoding(encoding);
    }
    let topic = crate::spec_for(envelope.message_name()).map_or_else(
        || {
            envelope
                .message_name()
                .rsplit_once('.')
                .map_or(envelope.message_name(), |(topic, _)| topic)
                .to_owned()
        },
        |spec| spec.topic().to_owned(),
    );
    let mut application = ApplicationProperties::builder()
        .insert("cfx-topic", topic)
        .insert("cfx-message", envelope.message_name().to_owned())
        .insert("cfx-handle", source);
    application = match &envelope.target {
        Some(target) => application.insert("cfx-target", target.clone()),
        None => application.insert("cfx-target", SimpleValue::Null),
    };
    Message::builder()
        .header(Header {
            durable: true,
            ..Header::default()
        })
        .properties(properties.build())
        .application_properties(application.build())
        .data(Binary::from(bytes))
        .build()
}
