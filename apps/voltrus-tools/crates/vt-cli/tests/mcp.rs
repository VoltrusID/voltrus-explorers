//! The MCP server: protocol conformance (initialize, tools/list,
//! tools/call) and its safety rules, driven as a client would, against
//! simulators in this process.

mod common;

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use vt_app_core::Workspace;
use vt_cli::audit::Audit;
use vt_cli::mcp::{Config, Server};
use vt_protocol::{ModbusLink, ModbusMasterSpec, RegisterBlock, SessionSpec};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

/// A workspace with one saved Modbus connection to `port` on loopback.
fn workspace_with_device(dir: &std::path::Path, port: u16) -> std::path::PathBuf {
    let mut workspace = Workspace::default();
    workspace.add_connection(
        "Boiler PLC",
        SessionSpec::ModbusMaster(ModbusMasterSpec {
            link: ModbusLink::Tcp {
                host: "127.0.0.1".into(),
                port,
            },
            blocks: vec![RegisterBlock {
                name: "Setpoint".into(),
                area: vt_protocol::Area::Holding,
                start: 4,
                count: 1,
                data_type: vt_protocol::DataType::U16,
                unit: "°C".into(),
                scale: 1.0,
                offset: 0.0,
            }],
            ..ModbusMasterSpec::default()
        }),
    );
    let path = dir.join("workspace.json");
    fs::write(&path, serde_json::to_string(&workspace).expect("json")).expect("write");
    path
}

struct Client {
    server: Server,
    next: u64,
}

impl Client {
    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        self.server
            .handle(
                json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params }),
            )
            .await
            .expect("an answer")
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let answer = self
            .request(
                "tools/call",
                json!({ "name": tool, "arguments": arguments }),
            )
            .await;
        assert!(answer.get("error").is_none(), "{answer}");
        answer["result"].clone()
    }
}

fn client(
    dir: &std::path::Path,
    workspace: Option<std::path::PathBuf>,
    allow: Vec<String>,
) -> Client {
    Client {
        server: Server::new(Config {
            workspace,
            allow,
            allow_scan: false,
            timeout: Duration::from_secs(5),
            audit: Audit::new(Some(dir)),
        })
        .expect("server"),
        next: 0,
    }
}

#[test]
fn initialize_list_and_call_follow_the_protocol() {
    let dir = tempfile::tempdir().unwrap();
    runtime().block_on(async {
        let mut client = client(dir.path(), None, Vec::new());
        let init = client
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1" }
                }),
            )
            .await;
        assert_eq!(init["jsonrpc"], "2.0");
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "voltrus");
        assert!(init["result"]["capabilities"]["tools"].is_object());
        // An unknown version gets the newest one.
        let newer = client
            .request("initialize", json!({ "protocolVersion": "2099-01-01" }))
            .await;
        assert_eq!(newer["result"]["protocolVersion"], "2025-06-18");
        // Notifications get no answer.
        assert!(
            client
                .server
                .handle(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .await
                .is_none()
        );
        assert_eq!(client.request("ping", json!({})).await["result"], json!({}));

        let listed = client.request("tools/list", json!({})).await;
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        for wanted in [
            "list_connections",
            "read_points",
            "read_modbus",
            "browse_opcua",
            "start_simulator",
            "prepare_write",
        ] {
            assert!(names.contains(&wanted), "{wanted} missing from {names:?}");
        }
        assert!(
            !names
                .iter()
                .any(|name| name.contains("write") && *name != "prepare_write")
        );

        let unknown = client.request("nope/nope", json!({})).await;
        assert_eq!(unknown["error"]["code"], -32601);
        let bad_tool = client
            .request(
                "tools/call",
                json!({ "name": "write_register", "arguments": {} }),
            )
            .await;
        assert_eq!(bad_tool["error"]["code"], -32602);
        let empty = client.call("list_connections", json!({})).await;
        assert_eq!(empty["isError"], false);
        assert_eq!(empty["structuredContent"]["connections"], json!([]));
        assert_eq!(empty["content"][0]["type"], "text");
        client.server.shutdown().await;
    });
}

#[test]
fn saved_connections_are_read_without_showing_their_host() {
    let (_engine, _events, port) = common::modbus_simulator();
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace_with_device(dir.path(), port);
    runtime().block_on(async {
        let mut client = client(dir.path(), Some(workspace), Vec::new());
        let listed = client.call("list_connections", json!({})).await;
        let text = listed.to_string();
        assert!(text.contains("Boiler PLC"));
        assert!(!text.contains("127.0.0.1"), "hosts leak: {text}");
        let described = client
            .call("get_connection", json!({ "connection": "boiler plc" }))
            .await;
        assert_eq!(
            described["structuredContent"]["reads"]["blocks"][0]["start"],
            4
        );
        assert!(!described.to_string().contains("127.0.0.1"));

        let read = client
            .call("read_points", json!({ "connection": "Boiler PLC" }))
            .await;
        assert_eq!(read["isError"], false, "{read}");
        let points = &read["structuredContent"]["points"];
        assert_eq!(points[0]["name"], "Setpoint");
        assert_eq!(points[0]["unit"], "°C");
        assert_eq!(points[0]["quality"], "good");

        // The saved device by its connection, a range the connection doesn't list.
        let read = client
            .call(
                "read_modbus",
                json!({ "connection": "Boiler PLC", "area": "holding", "start": 0, "count": 3 }),
            )
            .await;
        assert_eq!(
            read["structuredContent"]["points"]
                .as_array()
                .unwrap()
                .len(),
            3,
            "{read}"
        );
        client.server.shutdown().await;
    });
    let log: String = fs::read_dir(dir.path().join("cli"))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(log.contains("\"origin\":\"mcp\""));
    assert!(log.contains("\"action\":\"read_points\""));
}

#[test]
fn addresses_need_the_persons_approval() {
    let (_engine, _events, port) = common::modbus_simulator();
    let dir = tempfile::tempdir().unwrap();
    runtime().block_on(async {
        let address = format!("127.0.0.1:{port}");
        let mut refused = client(dir.path(), None, Vec::new());
        let answer = refused
            .call("read_modbus", json!({ "address": address, "area": "holding", "start": 0, "count": 1 }))
            .await;
        assert_eq!(answer["isError"], true);
        let text = answer["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("--allow"), "{text}");
        refused.server.shutdown().await;

        let mut allowed = client(dir.path(), None, vec![address.clone()]);
        let answer = allowed
            .call("read_modbus", json!({ "address": address, "area": "holding", "start": 0, "count": 2, "type": "f32" }))
            .await;
        assert_eq!(answer["isError"], false, "{answer}");
        assert_eq!(answer["structuredContent"]["points"][1]["name"], "HR 2");
        // Allowing one port allows no other.
        let other = format!("127.0.0.1:{}", port + 1);
        let answer = allowed
            .call("read_modbus", json!({ "address": other, "area": "holding", "start": 0, "count": 1 }))
            .await;
        assert_eq!(answer["isError"], true);
        // Unknown arguments are not addresses in disguise.
        let answer = allowed
            .call("read_modbus", json!({ "connection": "x", "address": address, "area": "holding", "start": 0, "count": 1 }))
            .await;
        assert_eq!(answer["isError"], true);
        allowed.server.shutdown().await;
    });
}

#[test]
fn nothing_writes_and_scans_wait_for_the_person() {
    let (_engine, _events, port) = common::modbus_simulator();
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace_with_device(dir.path(), port);
    runtime().block_on(async {
        let mut client = client(dir.path(), Some(workspace), Vec::new());
        let prepared = client
            .call(
                "prepare_write",
                json!({ "connection": "Boiler PLC", "point": "Setpoint", "value": "42" }),
            )
            .await;
        assert_eq!(prepared["isError"], false, "{prepared}");
        assert_eq!(prepared["structuredContent"]["sent"], false);
        assert_eq!(
            prepared["structuredContent"]["command"],
            "voltrus write connection 'Boiler PLC' --point Setpoint --value 42"
        );
        // The register still reads what it read before.
        let read = client
            .call("read_points", json!({ "connection": "Boiler PLC" }))
            .await;
        assert_eq!(
            read["structuredContent"]["points"][0]["value"].as_f64(),
            Some(0.0)
        );

        let scan = client
            .call("scan_network", json!({ "kind": "bacnet" }))
            .await;
        assert_eq!(scan["isError"], true);
        assert!(
            scan["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("voltrus scan bacnet")
        );
        client.server.shutdown().await;
    });
    let log: String = fs::read_dir(dir.path().join("cli"))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(
        log.contains("\"outcome\":\"refused: Scanning the network is off"),
        "{log}"
    );
}

#[test]
fn simulators_run_on_loopback_and_can_be_read() {
    let dir = tempfile::tempdir().unwrap();
    runtime().block_on(async {
        let mut client = client(dir.path(), None, Vec::new());
        let port = common::free_port();
        let started = client
            .call("start_simulator", json!({ "protocol": "modbus", "template": "pm5560", "port": port }))
            .await;
        assert_eq!(started["isError"], false, "{started}");
        let address = started["structuredContent"]["address"].as_str().unwrap().to_owned();
        assert_eq!(address, format!("127.0.0.1:{port}"));
        let read = client
            .call("read_modbus", json!({ "address": address, "area": "holding", "start": 0, "count": 2, "type": "f32" }))
            .await;
        assert_eq!(read["isError"], false, "{read}");
        let listed = client.call("list_simulators", json!({})).await;
        assert_eq!(listed["structuredContent"]["simulators"].as_array().unwrap().len(), 1);
        let id = started["structuredContent"]["simulator_id"].clone();
        let stopped = client.call("stop_simulator", json!({ "simulator_id": id })).await;
        assert_eq!(stopped["isError"], false);
        let bad = client.call("start_simulator", json!({ "protocol": "modbus", "template": "nope" })).await;
        assert_eq!(bad["isError"], true);
        client.server.shutdown().await;
    });
}

/// The binary on stdio, as Claude Desktop runs it.
#[test]
fn the_binary_speaks_mcp_on_stdio() {
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_voltrus"))
        .arg("mcp")
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join(".local/share"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-06-18","capabilities":{{}},"clientInfo":{{"name":"t","version":"1"}}}}}}"#
    )
    .unwrap();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();
    writeln!(stdin, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list"}}"#).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    if vt_store::sells() {
        assert_eq!(output.status.code(), Some(3));
        return;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let answers: Vec<Value> = BufReader::new(&output.stdout[..])
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert_eq!(answers[0]["id"], 1);
    assert_eq!(answers[1]["id"], 2);
    assert!(answers[1]["result"]["tools"].as_array().unwrap().len() >= 10);
}

/// Streamable HTTP on loopback, and a page from another origin refused.
#[test]
fn the_binary_serves_http_on_loopback() {
    if vt_store::sells() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let port = common::free_port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_voltrus"))
        .args(["mcp", "--http", &format!("127.0.0.1:{port}")])
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join(".local/share"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let post = |origin: Option<&str>, body: &str| -> Option<String> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .ok()?;
        let origin = origin
            .map(|o| format!("Origin: {o}\r\n"))
            .unwrap_or_default();
        write!(
            stream,
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\n{origin}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).ok()?;
        Some(answer)
    };
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;
    let mut answer = None;
    for _ in 0..100 {
        answer = post(None, init);
        if answer.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let answer = answer.expect("the server answered");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("\"protocolVersion\":\"2025-06-18\""));
    let note = post(
        None,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .unwrap();
    assert!(note.starts_with("HTTP/1.1 202"), "{note}");
    let evil = post(Some("https://evil.example"), init).unwrap();
    assert!(evil.starts_with("HTTP/1.1 403"), "{evil}");
    let _ = child.kill();
    let _ = child.wait();
}
