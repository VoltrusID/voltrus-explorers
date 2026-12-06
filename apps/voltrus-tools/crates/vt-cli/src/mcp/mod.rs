//! `voltrus mcp`: a Model Context Protocol server on stdio (or streamable
//! HTTP on this computer) for AI agents such as Claude Desktop, Cursor and
//! VS Code.
//!
//! It serves read tools only ([`tools`]). The safety rules are the
//! assistant's (`docs/ai-assistant.md`, "Safety"), enforced here in code:
//!
//! - **No device writes.** No tool writes, publishes, calls a method or sends
//!   bytes. `prepare_write` returns the `voltrus write …` command for the
//!   person to run; it sends nothing.
//! - **Approved targets only.** A tool reaches a saved connection, an address
//!   the person passed with `--allow`, or a simulator the agent started on
//!   127.0.0.1. Any other address is refused.
//! - **No scans** unless the person started the server with `--allow-scan`;
//!   otherwise the agent gets the `voltrus scan …` command to suggest.
//! - **Simulators bind to loopback.**
//! - **Everything is logged** in `<data dir>/Voltrus Tools/cli/YYYY-MM-DD.jsonl`.
//! - Saved connections are listed without hosts or secrets.

mod allow;
mod http;
pub mod tools;

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

pub use allow::Allowlist;

use crate::args::McpArgs;
use crate::audit::Audit;
use crate::commands::{Context, Failure};
use crate::driver::Driver;

/// The protocol revisions this server speaks, newest first.
pub const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// What the server knows and runs.
pub struct Server {
    pub(crate) driver: Driver,
    pub(crate) workspace: Option<PathBuf>,
    pub(crate) allow: Allowlist,
    pub(crate) allow_scan: bool,
    pub(crate) timeout: Duration,
    pub(crate) audit: Audit,
    /// Simulators started by the agent: id, what, address.
    pub(crate) simulators: Vec<tools::Simulator>,
}

/// How the server is set up: the person's choices.
pub struct Config {
    pub workspace: Option<PathBuf>,
    pub allow: Vec<String>,
    pub allow_scan: bool,
    pub timeout: Duration,
    pub audit: Audit,
}

impl Server {
    pub fn new(config: Config) -> Result<Self, String> {
        let mut allow = Allowlist::default();
        for entry in &config.allow {
            allow.add(entry)?;
        }
        Ok(Self {
            driver: Driver::start()?,
            workspace: config.workspace,
            allow,
            allow_scan: config.allow_scan,
            timeout: config.timeout,
            audit: config.audit,
            simulators: Vec::new(),
        })
    }

    /// Answer one JSON-RPC message; `None` for notifications and responses.
    pub async fn handle(&mut self, message: Value) -> Option<Value> {
        if let Value::Array(batch) = message {
            let mut answers = Vec::new();
            for item in batch {
                if let Some(answer) = Box::pin(self.handle(item)).await {
                    answers.push(answer);
                }
            }
            return (!answers.is_empty()).then_some(Value::Array(answers));
        }
        let Some(object) = message.as_object() else {
            return Some(error(Value::Null, -32600, "Invalid request"));
        };
        let id = object.get("id").cloned();
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            // A response to something we never ask: ignore it.
            return id
                .is_none()
                .then(|| error(Value::Null, -32600, "Invalid request"));
        };
        let params = object.get("params").cloned().unwrap_or(Value::Null);
        let Some(id) = id else {
            // Notifications (initialized, cancelled) need no answer.
            return None;
        };
        let result = match method {
            "initialize" => Ok(initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools::definitions() })),
            "tools/call" => self.call(&params).await,
            "resources/list" => Ok(json!({ "resources": [] })),
            "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
            "prompts/list" => Ok(json!({ "prompts": [] })),
            _ => Err((-32601, format!("Method not found: {method}"))),
        };
        Some(match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => error(id, code, &message),
        })
    }

    async fn call(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or((-32602, "tools/call needs a tool name".to_owned()))?
            .to_owned();
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !tools::definitions()
            .iter()
            .any(|tool| tool["name"] == name.as_str())
        {
            return Err((-32602, format!("Unknown tool: {name}")));
        }
        let outcome = tools::call(self, &name, &arguments).await;
        let (logged, result) = match outcome {
            Ok(value) => (
                "ok".to_owned(),
                json!({
                    "content": [{ "type": "text", "text": text_of(&value) }],
                    "structuredContent": value,
                    "isError": false,
                }),
            ),
            Err(refusal) => (
                format!("{}: {}", refusal.kind(), refusal.message()),
                json!({
                    "content": [{ "type": "text", "text": refusal.message() }],
                    "isError": true,
                }),
            ),
        };
        let target = tools::target_of(&arguments);
        if let Err(problem) = self.audit.record(
            crate::audit::Origin::Mcp,
            &name,
            &target,
            tools::loggable(&arguments),
            &logged,
        ) {
            eprintln!("voltrus mcp: {problem}");
        }
        Ok(result)
    }

    /// Stop every simulator the agent started.
    pub async fn shutdown(&mut self) {
        for simulator in std::mem::take(&mut self.simulators) {
            self.driver.close(simulator.session).await;
        }
    }
}

fn text_of(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn initialize(params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = asked
        .filter(|asked| PROTOCOL_VERSIONS.contains(asked))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": "voltrus",
            "title": "Voltrus Tools",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": INSTRUCTIONS,
    })
}

const INSTRUCTIONS: &str = "Voltrus Tools reads industrial devices (Modbus, OPC UA, S7, MQTT, BACnet, \
EtherNet/IP and more) for the person running this server. Start with list_connections: the devices they \
saved in Voltrus Tools, by name (hosts are not shown). Read them with read_points. Addresses that are not \
saved connections work only if the person allowed them (voltrus mcp --allow host:port). Nothing here \
writes to a device: prepare_write returns a command for the person to check and run. Simulators you start \
run on this computer only and stop when the server stops. Register addresses are 0-based (HR 0 is 40001).";

/// Run the server until the client hangs up (stdio) or Ctrl-C (HTTP).
pub async fn serve(args: McpArgs, cx: &Context) -> Result<(), Failure> {
    let mut server = Server::new(Config {
        workspace: cx.workspace.clone(),
        allow: args.allow.clone(),
        allow_scan: args.allow_scan,
        timeout: cx.timeout,
        audit: cx.audit.clone(),
    })
    .map_err(Failure::usage)?;
    let result = match &args.http {
        Some(address) => http::serve(&mut server, address).await,
        None => stdio(&mut server).await,
    };
    server.shutdown().await;
    result
}

/// Newline-delimited JSON-RPC on stdin and stdout; logs go to stderr.
async fn stdio(server: &mut Server) -> Result<(), Failure> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    eprintln!("voltrus mcp: ready on stdio");
    loop {
        let line = tokio::select! {
            line = lines.next_line() => line,
            _ = tokio::signal::ctrl_c() => return Ok(()),
        };
        let line = match line {
            Ok(Some(line)) => line,
            Ok(None) => return Ok(()),
            Err(error) => return Err(Failure::device(format!("stdin: {error}"))),
        };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(message) => server.handle(message).await,
            Err(problem) => Some(error(
                Value::Null,
                -32700,
                &format!("Parse error: {problem}"),
            )),
        };
        if let Some(answer) = answer {
            let mut text = answer.to_string();
            text.push('\n');
            out.write_all(text.as_bytes())
                .await
                .map_err(|problem| Failure::device(format!("stdout: {problem}")))?;
            out.flush()
                .await
                .map_err(|problem| Failure::device(format!("stdout: {problem}")))?;
        }
    }
}
