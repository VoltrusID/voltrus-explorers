//! `OPC UA Explorer --smoke [file]`: the app's own headless self-test (run by `mt_store::smoke`, see there).
//!
//! Starts the built-in OPC UA server on a free loopback port, connects the client (security None), browses, and
//! writes and reads back a value. The certificates go to a temporary folder that is removed afterwards.

use mt_opcua::{OpcUaConfig, OpcUaNode, OpcUaProtocolClient, OpcUaServer, OpcUaValue, ServerNodeDef};

pub async fn selftest() -> Result<String, String> {
    let pki = std::env::temp_dir().join(format!("opcua-explorer-smoke-{}", std::process::id()));
    mt_opcua::pki::set_root(pki.clone());
    let result = roundtrip().await;
    let _ = std::fs::remove_dir_all(&pki);
    result
}

async fn roundtrip() -> Result<String, String> {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map_err(|e| format!("loopback: {e}"))?
        .port();
    let mut server = OpcUaServer::new();
    let url = server.start(port, ServerNodeDef::default_nodes()).await.map_err(|e| format!("server start: {e}"))?;

    let mut client = OpcUaProtocolClient::new();
    client
        .connect(OpcUaConfig {
            endpoint_url: url.clone(),
            security_policy: "None".into(),
            security_mode: "None".into(),
            username: None,
            password: None,
            poll_interval_ms: 1000,
        })
        .await
        .map_err(|e| format!("connect to {url}: {e}"))?;
    let nodes = client.browse_nodes().await.map_err(|e| format!("browse: {e}"))?;
    let node = OpcUaNode { node_id: "ns=2;s=Reactor.Temperature".into(), name: "Temperature".into(), data_type: "Double".into() };
    if !nodes.iter().any(|n| n.node_id == node.node_id) {
        return Err(format!("browse found {} nodes but not {}", nodes.len(), node.node_id));
    }
    let value = OpcUaValue { node_id: node.node_id.clone(), name: String::new(), value: serde_json::json!(123.5), timestamp: 0 };
    client.write_tag(&node, &value).await.map_err(|e| format!("write: {e}"))?;
    let read = client.read_tags(std::slice::from_ref(&node)).await.map_err(|e| format!("read: {e}"))?;
    let _ = client.disconnect();
    let _ = server.stop();
    match read.first() {
        Some(v) if v.value == serde_json::json!(123.5) => {
            Ok(format!("built-in server on {url}, client browsed {} nodes, wrote and read back 123.5", nodes.len()))
        }
        other => Err(format!("read back {other:?}, expected 123.5")),
    }
}
