//! The chat behind the assistant panel, as a trait, so the console client
//! drops in later without touching the panel.
//!
//! The app never talks to a model provider: it talks to the Voltrus console
//! relay, which picks the model (today Cloudflare Workers AI) and holds the
//! prompt and the tool definitions. Messages and tool calls here are plain,
//! provider-neutral JSON: a tool call is a name and a JSON object of
//! arguments, checked by [`check_tool_call`] before the app runs it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Whether chat can run now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ChatStatus {
    /// This app has no assistant service to talk to yet.
    ComingSoon,
    /// The console can't be reached.
    Offline,
    Ready {
        /// AI document imports left this month (or ever, for the free
        /// taste), as the console reports them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        imports_left: Option<u32>,
        /// Share of the month's AI budget left, 0–100.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        budget_left_percent: Option<u8>,
    },
}

/// One message of the conversation, as the app keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    User {
        text: String,
    },
    Assistant {
        text: String,
    },
    /// The model asked the app to run a tool.
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
    },
    /// What the app answered.
    ToolResult {
        id: String,
        result: Value,
        is_error: bool,
    },
}

/// What comes back during a turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ChatEvent {
    Text {
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
    },
    Done,
    Error {
        message: String,
    },
}

/// The assistant service. Implemented by the console client (later) and by
/// [`Unavailable`] (now).
pub trait ChatService {
    fn status(&self) -> ChatStatus;
    /// Send the conversation so far; answers arrive through [`Self::poll`].
    fn send(&mut self, conversation: &[Message]) -> Result<(), String>;
    /// Events since the last call.
    fn poll(&mut self) -> Vec<ChatEvent>;
}

/// No assistant service yet: chat says so, and structured imports still work.
#[derive(Debug, Default)]
pub struct Unavailable;

/// What the panel says while [`Unavailable`] is in place.
pub const COMING_SOON: &str = "AI chat needs the assistant service, which is coming soon. Dropping device files works now, offline.";

impl ChatService for Unavailable {
    fn status(&self) -> ChatStatus {
        ChatStatus::ComingSoon
    }

    fn send(&mut self, _conversation: &[Message]) -> Result<(), String> {
        Err(COMING_SOON.into())
    }

    fn poll(&mut self) -> Vec<ChatEvent> {
        Vec::new()
    }
}

/// The tools the model may call, and what each does. None of them confirms,
/// applies or accepts anything: those exist only as buttons.
pub const TOOLS: &[(&str, &str)] = &[
    ("list_connections", "read"),
    ("get_connection", "read"),
    ("read_points", "read"),
    ("get_log", "read"),
    ("list_templates", "read"),
    ("lookup_register_map", "read"),
    ("open_connection", "ui"),
    ("show_view", "ui"),
    ("chart_points", "ui"),
    ("toggle_sidebar", "ui"),
    ("toggle_inspector", "ui"),
    ("connect", "session"),
    ("disconnect", "session"),
    ("propose_connection", "draft"),
    ("propose_points", "draft"),
    ("start_simulator", "session"),
    ("request_write", "write request"),
    ("request_publish", "write request"),
    ("scan_network", "network"),
];

/// Why a tool call is refused before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolRefusal {
    Unknown(String),
    /// An argument holds an address, host, URL, serial device or MAC: the
    /// model refers to connections, never to addresses.
    LiteralAddress {
        argument: String,
    },
    NotAnObject,
}

/// Check a tool call: a known tool, an object of arguments, and no literal
/// address anywhere in them.
pub fn check_tool_call(name: &str, arguments: &Value) -> Result<(), ToolRefusal> {
    if !TOOLS.iter().any(|(tool, _)| *tool == name) {
        return Err(ToolRefusal::Unknown(name.to_owned()));
    }
    let Value::Object(map) = arguments else {
        return Err(ToolRefusal::NotAnObject);
    };
    for (key, value) in map {
        if contains_address(value) {
            return Err(ToolRefusal::LiteralAddress {
                argument: key.clone(),
            });
        }
    }
    Ok(())
}

fn contains_address(value: &Value) -> bool {
    match value {
        Value::String(text) => looks_like_address(text),
        Value::Array(items) => items.iter().any(contains_address),
        Value::Object(map) => map.values().any(contains_address),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// An IPv4 or IPv6 address, `host:port`, a URL, a serial device path or a
/// MAC address, anywhere in `text`.
pub fn looks_like_address(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("://")
        || lower.contains("/dev/")
        || lower.starts_with("com")
            && lower[3..].chars().all(|c| c.is_ascii_digit())
            && lower.len() > 3
    {
        return true;
    }
    lower
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '"' | '\''))
        .any(|word| {
            let word = word.trim_matches(|c: char| matches!(c, '.' | '[' | ']'));
            ipv4(word) || ipv6(word) || mac(word) || host_port(word)
        })
}

fn ipv4(word: &str) -> bool {
    let host = word.split(':').next().unwrap_or(word);
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|part| part.parse::<u8>().is_ok())
}

fn ipv6(word: &str) -> bool {
    word.matches(':').count() >= 2
        && word.chars().all(|c| c.is_ascii_hexdigit() || c == ':')
        && !word.contains(":::")
}

fn mac(word: &str) -> bool {
    let parts: Vec<&str> = word.split([':', '-']).collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_hexdigit()))
}

/// `name.domain:port` or `name:port`.
fn host_port(word: &str) -> bool {
    match word.rsplit_once(':') {
        Some((host, port)) => {
            !host.is_empty()
                && port.parse::<u16>().is_ok()
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
                && host.chars().any(|c| c.is_ascii_alphabetic())
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn no_tool_confirms_applies_or_accepts() {
        for (name, _) in TOOLS {
            for word in ["confirm", "apply", "accept", "approve", "click", "key"] {
                assert!(!name.contains(word), "{name}");
            }
        }
        assert_eq!(
            check_tool_call("confirm_write", &json!({})),
            Err(ToolRefusal::Unknown("confirm_write".into()))
        );
    }

    #[test]
    fn literal_addresses_are_refused() {
        let refused = |arguments| check_tool_call("request_write", &arguments);
        for address in [
            "192.168.1.10",
            "10.0.0.5:502",
            "opc.tcp://plc:4840",
            "plc.local:502",
            "/dev/ttyUSB0",
            "COM3",
            "fe80::1",
            "00:1b:44:11:3a:b7",
        ] {
            assert!(
                matches!(
                    refused(json!({"connection": address})),
                    Err(ToolRefusal::LiteralAddress { .. })
                ),
                "{address}"
            );
        }
        // Deep inside arguments too.
        assert!(refused(json!({"points": [{"note": "at 10.1.1.1"}]})).is_err());
        // Names, numbers, placeholders and register addresses are fine.
        assert_eq!(
            refused(
                json!({"connection": "Boiler PLC", "point": "HR 200", "value": 55.5, "host": "[host-1]"})
            ),
            Ok(())
        );
        assert_eq!(
            check_tool_call("read_points", &json!([])),
            Err(ToolRefusal::NotAnObject)
        );
    }

    #[test]
    fn the_placeholder_service_says_coming_soon() {
        let mut service = Unavailable;
        assert_eq!(service.status(), ChatStatus::ComingSoon);
        assert!(
            service
                .send(&[Message::User { text: "hi".into() }])
                .is_err()
        );
        assert!(service.poll().is_empty());
    }
}
