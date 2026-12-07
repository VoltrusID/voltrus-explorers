//! The chat's agent loop, as data: the conversation the app holds, the
//! request for one turn (`POST /api/connect/ai/assist/turn`, contract in
//! voltrus-ai `docs/api.md`), and what a turn's event stream adds to it.
//!
//! The service makes one model call per turn and never runs anything: it
//! streams text and checked tool calls back. The app runs each tool call
//! itself, behind its gate, and sends the results in the next turn, echoing
//! each call's exact `id`. The loop stops at `end_turn` or `max_tokens`, or
//! after [`MAX_TOOL_ROUNDS`] tool rounds since the user's message.

use serde_json::{Value, json};

use crate::chat::{ToolRefusal, check_tool_call};

/// Tool rounds the app runs per user message (the service's limit too).
pub const MAX_TOOL_ROUNDS: u32 = 12;

/// One event of a turn's stream.
#[derive(Clone, Debug, PartialEq)]
pub enum TurnEvent {
    Start,
    Text(String),
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
    },
    Done {
        stop_reason: String,
        dropped: Vec<String>,
        cost_usd: Option<f64>,
    },
    Error(String),
}

/// The events of a whole `text/event-stream` body (`event: <name>` and one
/// `data: <JSON>` line each, blank lines between).
pub fn parse_sse(body: &str) -> Vec<TurnEvent> {
    let mut parser = SseParser::default();
    let mut events = parser.push(body);
    events.extend(parser.finish());
    events
}

/// The event stream read as it arrives: chunks may split lines and events
/// anywhere; each complete event comes out once.
#[derive(Debug, Default)]
pub struct SseParser {
    /// The part of the last line that hasn't ended yet.
    line: String,
    name: String,
    data: String,
}

impl SseParser {
    /// The events `chunk` completes.
    pub fn push(&mut self, chunk: &str) -> Vec<TurnEvent> {
        let mut events = Vec::new();
        self.line.push_str(chunk);
        while let Some(end) = self.line.find('\n') {
            let line: String = self.line.drain(..=end).collect();
            self.take_line(line.trim_end_matches(['\n', '\r']), &mut events);
        }
        events
    }

    /// The stream ended: the event still open, if any.
    pub fn finish(&mut self) -> Vec<TurnEvent> {
        let mut events = Vec::new();
        let rest = std::mem::take(&mut self.line);
        if !rest.is_empty() {
            self.take_line(rest.trim_end_matches('\r'), &mut events);
        }
        self.flush(&mut events);
        events
    }

    fn take_line(&mut self, line: &str, events: &mut Vec<TurnEvent>) {
        if line.is_empty() {
            self.flush(events);
        } else if let Some(rest) = line.strip_prefix("event:") {
            rest.trim().clone_into(&mut self.name);
        } else if let Some(rest) = line.strip_prefix("data:") {
            if !self.data.is_empty() {
                self.data.push('\n');
            }
            self.data.push_str(rest.trim_start());
        }
    }

    fn flush(&mut self, events: &mut Vec<TurnEvent>) {
        if !self.name.is_empty() || !self.data.is_empty() {
            events.extend(event(&self.name, &self.data));
        }
        self.name.clear();
        self.data.clear();
    }
}

fn event(name: &str, data: &str) -> Option<TurnEvent> {
    let value: Value = serde_json::from_str(data).unwrap_or(Value::Null);
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    match name {
        "start" => Some(TurnEvent::Start),
        "text" => Some(TurnEvent::Text(text("delta"))),
        "tool_call" => Some(TurnEvent::ToolCall {
            id: text("id"),
            name: text("name"),
            arguments: match value.get("arguments") {
                // Arguments may come as a JSON string.
                Some(Value::String(raw)) => serde_json::from_str(raw).unwrap_or(Value::Null),
                Some(other) => other.clone(),
                None => json!({}),
            },
        }),
        "done" => Some(TurnEvent::Done {
            stop_reason: text("stop_reason"),
            dropped: value
                .get("dropped")
                .and_then(Value::as_array)
                .map(|dropped| {
                    dropped
                        .iter()
                        .map(|item| {
                            format!(
                                "{} ({})",
                                item.get("name").and_then(Value::as_str).unwrap_or("?"),
                                item.get("reason").and_then(Value::as_str).unwrap_or("?")
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            cost_usd: value
                .pointer("/usage/turn_cost_usd")
                .and_then(Value::as_f64),
        }),
        "error" => Some(TurnEvent::Error({
            let message = text("message");
            if message.is_empty() {
                text("error")
            } else {
                message
            }
        })),
        _ => None,
    }
}

/// A tool the app offers: name, description and a JSON schema.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
}

fn id_param() -> Value {
    json!({ "type": "string", "description": "A connection id from app_state, e.g. conn-1" })
}

/// The tools Voltrus Tools offers. None confirms, applies or accepts
/// anything; `request_write` only parks a write for the user's click.
pub fn tools() -> Vec<Tool> {
    let object = |properties: Value, required: &[&str]| json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false });
    vec![
        Tool {
            name: "list_connections",
            description: "The saved connections: id, name, protocol, role, state",
            parameters: object(json!({}), &[]),
        },
        Tool {
            name: "open_connection",
            description: "Open a connection in a tab (does not connect)",
            parameters: object(json!({ "id": id_param() }), &["id"]),
        },
        Tool {
            name: "show_view",
            description: "Show a connection's points, trend, traffic or log",
            parameters: object(
                json!({ "id": id_param(), "view": { "type": "string", "enum": ["points", "trend", "traffic", "log"] } }),
                &["id", "view"],
            ),
        },
        Tool {
            name: "connect",
            description: "Connect a saved connection (reads only)",
            parameters: object(json!({ "id": id_param() }), &["id"]),
        },
        Tool {
            name: "disconnect",
            description: "Disconnect a connection",
            parameters: object(json!({ "id": id_param() }), &["id"]),
        },
        Tool {
            name: "read_points",
            description: "The latest values of a connected connection's points",
            parameters: object(json!({ "id": id_param() }), &["id"]),
        },
        Tool {
            name: "request_write",
            description: "Ask the user to write a value to a point. Nothing is sent until the user confirms it in a sheet",
            parameters: object(
                json!({ "id": id_param(), "point": { "type": "string", "description": "The point's name or address, as read_points shows it" }, "value": { "type": "number" } }),
                &["id", "point", "value"],
            ),
        },
    ]
}

/// The tools as the request carries them.
pub fn tools_json() -> Value {
    Value::Array(
        tools()
            .into_iter()
            .map(|tool| json!({ "name": tool.name, "description": tool.description, "parameters": tool.parameters }))
            .collect(),
    )
}

/// Why a turn failed when its stream ended before `done` with no error.
pub const CUT_OFF: &str = "The assistant's answer was cut off.";

/// One message the app keeps.
#[derive(Clone, Debug, PartialEq)]
pub enum Turn {
    User(String),
    Assistant { text: String, calls: Vec<Call> },
    ToolResult { id: String, content: Value },
}

/// A tool call the model made, with its exact id.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// What the app must do after a turn's stream.
#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    /// Run these calls (each through the gate), add their results, and ask
    /// for another turn.
    RunTools(Vec<Call>),
    /// The assistant finished: wait for the user.
    Done,
    /// The turn failed: say so; the conversation can go on.
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct Conversation {
    pub id: String,
    pub turns: Vec<Turn>,
    /// Tool rounds since the last user message.
    pub rounds: u32,
}

impl Conversation {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Self::default()
        }
    }

    pub fn user(&mut self, text: impl Into<String>) {
        self.turns.push(Turn::User(text.into()));
        self.rounds = 0;
    }

    /// The request for the next turn, with `app_state` (connection ids,
    /// names, protocols, roles and states; never hosts).
    pub fn request(&self, app_state: Value) -> Value {
        let messages: Vec<Value> = self
            .turns
            .iter()
            .map(|turn| match turn {
                Turn::User(text) => json!({ "role": "user", "content": text }),
                Turn::Assistant { text, calls } if calls.is_empty() => {
                    json!({ "role": "assistant", "content": text })
                }
                Turn::Assistant { text, calls } => json!({
                    "role": "assistant",
                    "content": text,
                    "tool_calls": calls.iter().map(|call| json!({ "id": call.id, "name": call.name, "arguments": call.arguments })).collect::<Vec<_>>(),
                }),
                Turn::ToolResult { id, content } => {
                    json!({ "role": "tool", "tool_call_id": id, "content": content })
                }
            })
            .collect();
        json!({
            "conversation_id": self.id,
            "messages": messages,
            "tools": tools_json(),
            "app_state": app_state,
        })
    }

    /// Take a turn's events: the assistant's text and calls join the
    /// conversation. Calls the app doesn't know, or whose arguments hold an
    /// address, are answered at once with an error result.
    pub fn apply(&mut self, events: &[TurnEvent]) -> Next {
        let mut text = String::new();
        let mut calls = Vec::new();
        let mut stop = None;
        for event in events {
            match event {
                TurnEvent::Start => {}
                TurnEvent::Text(delta) => text.push_str(delta),
                TurnEvent::ToolCall {
                    id,
                    name,
                    arguments,
                } => calls.push(Call {
                    id: id.clone(),
                    name: name.clone(),
                    arguments: arguments.clone(),
                }),
                TurnEvent::Done { stop_reason, .. } => stop = Some(stop_reason.clone()),
                TurnEvent::Error(message) => {
                    if !text.is_empty() {
                        self.turns.push(Turn::Assistant {
                            text,
                            calls: Vec::new(),
                        });
                    }
                    return Next::Failed(message.clone());
                }
            }
        }
        let Some(stop) = stop else {
            // What arrived stays in the conversation; its calls never run.
            if !text.is_empty() {
                self.turns.push(Turn::Assistant {
                    text,
                    calls: Vec::new(),
                });
            }
            return Next::Failed(CUT_OFF.into());
        };
        self.turns.push(Turn::Assistant {
            text,
            calls: calls.clone(),
        });
        if stop != "tool_use" || calls.is_empty() {
            return Next::Done;
        }
        self.rounds += 1;
        if self.rounds > MAX_TOOL_ROUNDS {
            return Next::Done;
        }
        let mut run = Vec::new();
        for call in calls {
            match check_tool_call(&call.name, &call.arguments) {
                Ok(()) if tools().iter().any(|tool| tool.name == call.name) => run.push(call),
                refusal => {
                    let why = match refusal {
                        Err(ToolRefusal::LiteralAddress { argument }) => format!(
                            "refused: argument {argument} holds an address; refer to connections by id"
                        ),
                        Err(ToolRefusal::NotAnObject) => {
                            "refused: arguments must be an object".into()
                        }
                        _ => format!("refused: unknown tool {}", call.name),
                    };
                    self.result(&call.id, json!({ "ok": false, "error": why }));
                }
            }
        }
        if run.is_empty() {
            // Every call was refused here: the model answers the refusals.
            return Next::RunTools(Vec::new());
        }
        Next::RunTools(run)
    }

    /// A tool call's result, under the call's exact id.
    pub fn result(&mut self, id: &str, content: Value) {
        self.turns.push(Turn::ToolResult {
            id: id.to_owned(),
            content,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOOL_TURN: &str = "event: start\ndata: {\"model\":\"m\",\"tool_rounds\":0,\"tools_offered\":7}\n\nevent: text\ndata: {\"delta\":\"Opening the meter first, \"}\n\nevent: text\ndata: {\"delta\":\"then its points.\"}\n\nevent: tool_call\ndata: {\"id\":\"chatcmpl-tool-9d7c\",\"name\":\"open_connection\",\"arguments\":{\"id\":\"conn-1\"}}\n\nevent: tool_call\ndata: {\"id\":\"chatcmpl-tool-aa01\",\"name\":\"read_points\",\"arguments\":\"{\\\"id\\\":\\\"conn-1\\\"}\"}\n\nevent: done\ndata: {\"stop_reason\":\"tool_use\",\"tool_calls\":2,\"dropped\":[{\"name\":\"confirm_write\",\"reason\":\"not_offered\"}],\"usage\":{\"turn_cost_usd\":0.0004}}\n\n";
    const END_TURN: &str = "event: start\r\ndata: {}\r\n\r\nevent: text\r\ndata: {\"delta\":\"The meter reads 231 V.\"}\r\n\r\nevent: done\r\ndata: {\"stop_reason\":\"end_turn\"}\r\n\r\n";

    #[test]
    fn parses_the_event_stream() {
        let events = parse_sse(TOOL_TURN);
        assert_eq!(events.len(), 6);
        assert_eq!(
            events[1],
            TurnEvent::Text("Opening the meter first, ".into())
        );
        // String arguments are parsed.
        assert_eq!(
            events[4],
            TurnEvent::ToolCall {
                id: "chatcmpl-tool-aa01".into(),
                name: "read_points".into(),
                arguments: json!({ "id": "conn-1" }),
            }
        );
        let TurnEvent::Done {
            stop_reason,
            dropped,
            cost_usd,
        } = &events[5]
        else {
            panic!("done");
        };
        assert_eq!(stop_reason, "tool_use");
        assert_eq!(dropped, &["confirm_write (not_offered)"]);
        assert_eq!(*cost_usd, Some(0.0004));
        // CRLF streams too.
        assert_eq!(parse_sse(END_TURN).len(), 3);
    }

    #[test]
    fn a_tool_round_echoes_the_exact_ids() {
        let mut conversation = Conversation::new("c_1");
        conversation.user("Open the meter and read it");
        let first = conversation.request(json!({ "connections": [] }));
        assert_eq!(first["messages"][0]["role"], "user");
        assert_eq!(first["tools"].as_array().unwrap().len(), tools().len());

        let Next::RunTools(calls) = conversation.apply(&parse_sse(TOOL_TURN)) else {
            panic!("tools to run");
        };
        assert_eq!(calls.len(), 2);
        conversation.result(&calls[0].id, json!({ "ok": true }));
        conversation.result(&calls[1].id, json!({ "ok": true, "points": [] }));
        let second = conversation.request(json!({}));
        let messages = second["messages"].as_array().unwrap();
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(
            messages[1]["content"],
            "Opening the meter first, then its points."
        );
        assert_eq!(messages[1]["tool_calls"][0]["id"], "chatcmpl-tool-9d7c");
        assert_eq!(messages[2]["tool_call_id"], "chatcmpl-tool-9d7c");
        assert_eq!(messages[3]["tool_call_id"], "chatcmpl-tool-aa01");

        assert_eq!(conversation.apply(&parse_sse(END_TURN)), Next::Done);
        assert_eq!(conversation.turns.len(), 5);
    }

    #[test]
    fn unknown_tools_and_addresses_are_answered_not_run() {
        let mut conversation = Conversation::new("c_2");
        conversation.user("write it");
        let stream = "event: tool_call\ndata: {\"id\":\"t1\",\"name\":\"request_write\",\"arguments\":{\"id\":\"10.0.0.5\",\"point\":\"HR 1\",\"value\":1}}\n\nevent: tool_call\ndata: {\"id\":\"t2\",\"name\":\"format_disk\",\"arguments\":{}}\n\nevent: done\ndata: {\"stop_reason\":\"tool_use\"}\n\n";
        assert_eq!(
            conversation.apply(&parse_sse(stream)),
            Next::RunTools(Vec::new())
        );
        let request = conversation.request(json!({}));
        let messages = request["messages"].as_array().unwrap();
        assert_eq!(messages[2]["tool_call_id"], "t1");
        assert!(
            messages[2]["content"]["error"]
                .as_str()
                .unwrap()
                .contains("address")
        );
        assert_eq!(messages[3]["tool_call_id"], "t2");
    }

    #[test]
    fn errors_cut_offs_and_the_round_limit() {
        let mut conversation = Conversation::new("c_3");
        conversation.user("hi");
        let error = "event: text\ndata: {\"delta\":\"Par\"}\n\nevent: error\ndata: {\"error\":\"ai_unavailable\",\"message\":\"The model stopped.\"}\n\n";
        assert_eq!(
            conversation.apply(&parse_sse(error)),
            Next::Failed("The model stopped.".into())
        );
        let cut = "event: text\ndata: {\"delta\":\"Par\"}\n\n";
        assert!(matches!(
            conversation.apply(&parse_sse(cut)),
            Next::Failed(_)
        ));
        for round in 0..MAX_TOOL_ROUNDS {
            assert!(
                matches!(conversation.apply(&parse_sse(TOOL_TURN)), Next::RunTools(_)),
                "{round}"
            );
        }
        assert_eq!(conversation.apply(&parse_sse(TOOL_TURN)), Next::Done);
        conversation.user("again");
        assert_eq!(conversation.rounds, 0);
    }

    #[test]
    fn chunks_split_anywhere_give_the_same_events() {
        let whole = parse_sse(TOOL_TURN);
        for size in [1, 2, 3, 7, 16, 64] {
            let mut parser = SseParser::default();
            let mut events = Vec::new();
            let bytes = TOOL_TURN.as_bytes();
            for piece in bytes.chunks(size) {
                events.extend(parser.push(std::str::from_utf8(piece).unwrap()));
            }
            events.extend(parser.finish());
            assert_eq!(events, whole, "{size}");
        }
        // The first text event comes out as soon as its blank line arrives.
        let mut parser = SseParser::default();
        assert!(
            parser
                .push("event: text\ndata: {\"delta\":\"Hel")
                .is_empty()
        );
        assert_eq!(
            parser.push("lo\"}\n\nevent: te"),
            [TurnEvent::Text("Hello".into())]
        );
        // A stream without a final blank line still ends its last event.
        assert_eq!(
            parse_sse("event: done\ndata: {\"stop_reason\":\"end_turn\"}"),
            [TurnEvent::Done {
                stop_reason: "end_turn".into(),
                dropped: Vec::new(),
                cost_usd: None,
            }]
        );
    }

    #[test]
    fn a_cut_off_answer_keeps_its_text_and_runs_no_call() {
        let mut conversation = Conversation::new("c_4");
        conversation.user("hi");
        let cut = "event: text\ndata: {\"delta\":\"Opening the \"}\n\nevent: tool_call\ndata: {\"id\":\"t1\",\"name\":\"open_connection\",\"arguments\":{\"id\":\"conn-1\"}}\n\n";
        assert_eq!(
            conversation.apply(&parse_sse(cut)),
            Next::Failed(CUT_OFF.into())
        );
        assert_eq!(
            conversation.turns.last(),
            Some(&Turn::Assistant {
                text: "Opening the ".into(),
                calls: Vec::new(),
            })
        );
    }

    #[test]
    fn no_offered_tool_confirms_or_applies() {
        for tool in tools() {
            for word in ["confirm", "approve", "accept", "apply", "authorize"] {
                assert!(!tool.name.contains(word), "{}", tool.name);
            }
        }
    }
}
