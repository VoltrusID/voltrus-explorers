//! The path an App Review tester takes: start the built-in server, connect the client to it, browse, read, write.
//! Also covers the PKI folders, which must live under the configured root (the app data directory in the app).

use std::net::TcpListener;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use mt_opcua::{
    MonitoredItemDef, NotificationSink, NotificationValue, OpcUaConfig, OpcUaNode, OpcUaProtocolClient, OpcUaServer,
    OpcUaValue, ServerNodeDef, SubscriptionConfig, cert, pki,
};

static PKI: Once = Once::new();

fn init_pki() {
    PKI.call_once(|| {
        let root = std::env::temp_dir().join(format!("mt-opcua-loopback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        pki::set_root(root);
    });
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn config(url: &str, policy: &str, mode: &str) -> OpcUaConfig {
    OpcUaConfig {
        endpoint_url: url.to_string(),
        security_policy: policy.to_string(),
        security_mode: mode.to_string(),
        username: None,
        password: None,
        poll_interval_ms: 1000,
    }
}

async fn started_server() -> (OpcUaServer, String) {
    init_pki();
    let mut server = OpcUaServer::new();
    let url = server.start(free_port(), ServerNodeDef::default_nodes()).await.expect("server start");
    (server, url)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn client_browses_reads_and_writes_the_builtin_server() {
    let (mut server, url) = started_server().await;

    let mut client = OpcUaProtocolClient::new();
    client.connect(config(&url, "None", "None")).await.expect("connect");

    let nodes = client.browse_nodes().await.expect("browse");
    assert!(
        nodes.iter().any(|n| n.node_id == "ns=2;s=Reactor.Temperature"),
        "default nodes missing from browse: {nodes:?}"
    );

    let temperature = OpcUaNode {
        node_id: "ns=2;s=Reactor.Temperature".into(),
        name: "Temperature".into(),
        data_type: "Double".into(),
    };
    let before = client.read_tags(&[temperature.clone()]).await.expect("read");
    assert_eq!(before.len(), 1);

    client
        .write_tag(
            &temperature,
            &OpcUaValue {
                node_id: temperature.node_id.clone(),
                name: String::new(),
                value: serde_json::json!(123.5),
                timestamp: 0,
            },
        )
        .await
        .expect("write");
    let after = client.read_tags(&[temperature]).await.expect("read back");
    assert_eq!(after[0].value, serde_json::json!(123.5));

    let namespaces = client.read_namespaces().await.expect("namespaces");
    assert!(namespaces.iter().any(|n| n.uri == "urn:opcua-explorer:nodes"), "{namespaces:?}");

    client.disconnect().unwrap();
    server.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signed_and_encrypted_session_and_pki_lives_under_the_root() {
    let (mut server, url) = started_server().await;

    let mut client = OpcUaProtocolClient::new();
    client
        .connect(config(&url, "Basic256Sha256", "SignAndEncrypt"))
        .await
        .expect("secure connect");
    assert!(client.is_connected());
    client.disconnect().unwrap();
    server.stop().unwrap();

    let dirs = pki::all_dirs();
    assert!(dirs.iter().all(|d| d.starts_with(pki::root())), "{dirs:?}");
    let certs = cert::cert_list(&dirs);
    assert!(
        certs.iter().any(|c| c.bucket == "own" && c.kind == "client"),
        "client certificate was not created under the PKI root: {certs:?}"
    );
    assert!(
        certs.iter().any(|c| c.bucket == "own" && c.kind == "server"),
        "server certificate was not created under the PKI root: {certs:?}"
    );
}

struct Collect(Mutex<Vec<NotificationValue>>);

impl NotificationSink for Collect {
    fn notify(&self, value: NotificationValue) {
        self.0.lock().unwrap().push(value);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discovery_attributes_and_live_subscription() {
    let (mut server, url) = started_server().await;

    let endpoints = OpcUaProtocolClient::get_endpoints(&url).await.expect("get endpoints");
    assert!(endpoints.iter().any(|e| e.security_policy_uri.ends_with("#None")), "{endpoints:?}");
    assert!(endpoints.iter().any(|e| e.security_policy_uri.ends_with("#Basic256Sha256")), "{endpoints:?}");

    let sink = Arc::new(Collect(Mutex::new(Vec::new())));
    let mut client = OpcUaProtocolClient::new();
    client.set_notification_sink(sink.clone());
    client.connect(config(&url, "None", "None")).await.expect("connect");

    let children = client.browse_children("Objects").await.expect("browse children");
    assert!(!children.is_empty(), "Objects folder has no children");

    let attrs = client.read_attributes("ns=2;s=Reactor.Temperature").await.expect("attributes");
    assert!(attrs.iter().any(|a| a.attribute.contains("BrowseName")), "{attrs:?}");

    let sub = client
        .create_subscription(SubscriptionConfig {
            publishing_interval_ms: 100,
            lifetime_count: 60,
            max_keep_alive_count: 10,
            max_notifications_per_publish: 0,
            priority: 0,
            publishing_enabled: true,
        })
        .await
        .expect("create subscription");
    let created = client
        .create_monitored_items(
            sub,
            vec![MonitoredItemDef {
                node_id: "ns=2;s=Reactor.Temperature".into(),
                attribute_id: 13,
                sampling_interval_ms: 100.0,
                queue_size: 10,
                discard_oldest: true,
                monitoring_mode: "Reporting".into(),
                trigger: "StatusValue".into(),
                deadband_type: 0,
                deadband_value: 0.0,
            }],
        )
        .await
        .expect("create monitored items");
    assert_eq!(created, 1);

    // The first notification carries the current value; a server-side write must follow.
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.write_node("ns=2;s=Reactor.Temperature", serde_json::json!(42.0), "Double").unwrap();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let seen = sink.0.lock().unwrap().clone();
    assert!(
        seen.iter().any(|n| n.node_id == "ns=2;s=Reactor.Temperature" && n.value == serde_json::json!(42.0)),
        "no data-change notification with the written value: {seen:?}"
    );

    client.delete_subscription(sub).await.expect("delete subscription");
    client.disconnect().unwrap();
    server.stop().unwrap();
}

/// Every change of a value reaches the sink, also several between two publishes (the Explorer
/// records them all), oldest first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_change_between_two_publishes_arrives() {
    let (mut server, url) = started_server().await;
    let sink = Arc::new(Collect(Mutex::new(Vec::new())));
    let mut client = OpcUaProtocolClient::new();
    client.set_notification_sink(sink.clone());
    client.connect(config(&url, "None", "None")).await.expect("connect");
    let node = "ns=2;s=Reactor.Temperature";
    let sub = client
        .create_subscription(SubscriptionConfig {
            publishing_interval_ms: 3000,
            lifetime_count: 30,
            max_keep_alive_count: 10,
            max_notifications_per_publish: 0,
            priority: 0,
            publishing_enabled: true,
        })
        .await
        .expect("create subscription");
    let item = MonitoredItemDef {
        node_id: node.into(),
        attribute_id: 13,
        sampling_interval_ms: 100.0,
        queue_size: 10,
        discard_oldest: true,
        monitoring_mode: "Reporting".into(),
        trigger: "StatusValue".into(),
        deadband_type: 0,
        deadband_value: 0.0,
    };
    assert_eq!(client.create_monitored_items(sub, vec![item]).await.expect("monitor"), 1);
    // The first publish carries the current value; then five writes within one publishing interval.
    tokio::time::sleep(Duration::from_millis(3500)).await;
    for k in 1..=5 {
        server.write_node(node, serde_json::json!(1000.0 + f64::from(k)), "Double").unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    tokio::time::sleep(Duration::from_millis(4000)).await;
    let seen: Vec<serde_json::Value> = sink
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|n| n.node_id == node && n.value.as_f64().is_some_and(|v| v > 1000.0))
        .map(|n| n.value.clone())
        .collect();
    let want: Vec<serde_json::Value> = (1..=5).map(|k| serde_json::json!(1000.0 + f64::from(k))).collect();
    assert_eq!(seen, want);
    client.delete_subscription(sub).await.expect("delete subscription");
    client.disconnect().unwrap();
    server.stop().unwrap();
}

/// Values and lost / restored connection reports.
#[derive(Default)]
struct Watch {
    values: Mutex<Vec<NotificationValue>>,
    links: Mutex<Vec<bool>>,
}

impl NotificationSink for Watch {
    fn notify(&self, value: NotificationValue) {
        self.values.lock().unwrap().push(value);
    }

    fn link_state(&self, connected: bool, _detail: &str) {
        self.links.lock().unwrap().push(connected);
    }
}

async fn wait_until(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// OPC UA Explorer keeps its session across a server restart: the loss is reported, the client
/// reconnects by itself, and the subscription delivers again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_session_comes_back_after_a_server_restart() {
    init_pki();
    let port = free_port();
    let mut server = OpcUaServer::new();
    let url = server.start(port, ServerNodeDef::default_nodes()).await.expect("server start");

    let watch = Arc::new(Watch::default());
    let mut client = OpcUaProtocolClient::new();
    client.set_auto_reconnect(true);
    client.set_notification_sink(watch.clone());
    client.connect(config(&url, "None", "None")).await.expect("connect");
    let sub = client
        .create_subscription(SubscriptionConfig {
            publishing_interval_ms: 100,
            lifetime_count: 60,
            max_keep_alive_count: 10,
            max_notifications_per_publish: 0,
            priority: 0,
            publishing_enabled: true,
        })
        .await
        .expect("create subscription");
    client
        .create_monitored_items(
            sub,
            vec![MonitoredItemDef {
                node_id: "ns=2;s=Reactor.Temperature".into(),
                attribute_id: 13,
                sampling_interval_ms: 100.0,
                queue_size: 10,
                discard_oldest: true,
                monitoring_mode: "Reporting".into(),
                trigger: "StatusValue".into(),
                deadband_type: 0,
                deadband_value: 0.0,
            }],
        )
        .await
        .expect("create monitored items");
    wait_until("the first value", 5, || !watch.values.lock().unwrap().is_empty()).await;

    server.stop().unwrap();
    wait_until("the lost connection", 15, || watch.links.lock().unwrap().contains(&false)).await;
    // Down for a while: the client keeps trying.
    tokio::time::sleep(Duration::from_secs(3)).await;

    let mut server = OpcUaServer::new();
    server.start(port, ServerNodeDef::default_nodes()).await.expect("server restart");
    wait_until("the restored connection", 30, || watch.links.lock().unwrap().ends_with(&[true])).await;

    let fresh = |v: &NotificationValue| v.node_id == "ns=2;s=Reactor.Temperature" && v.value == serde_json::json!(77.0);
    // The server takes a moment to recreate the subscription; write until a change arrives.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while !watch.values.lock().unwrap().iter().any(fresh) {
        assert!(tokio::time::Instant::now() < deadline, "no value after the restart");
        server.write_node("ns=2;s=Reactor.Temperature", serde_json::json!(77.0), "Double").unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert!(client.read_tags(&[OpcUaNode {
        node_id: "ns=2;s=Reactor.Temperature".into(),
        name: String::new(),
        data_type: "Double".into(),
    }])
    .await
    .is_ok());
    client.disconnect().unwrap();
    server.stop().unwrap();
}

/// Writes take the text the Explorer's editor sends, and a variable of a type the client does not
/// know takes a value of the type it holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writes_take_typed_text_and_unknown_types() {
    let (mut server, url) = started_server().await;
    let mut client = OpcUaProtocolClient::new();
    client.connect(config(&url, "None", "None")).await.expect("connect");
    let write = |data_type: &str, value: serde_json::Value| {
        let tag = OpcUaNode {
            node_id: "ns=2;s=Reactor.Temperature".into(),
            name: String::new(),
            data_type: data_type.into(),
        };
        let value = OpcUaValue { node_id: tag.node_id.clone(), name: String::new(), value, timestamp: 0 };
        (tag, value)
    };
    let read = async |client: &OpcUaProtocolClient| {
        client
            .read_tags(&[write("Double", serde_json::Value::Null).0])
            .await
            .expect("read")[0]
            .value
            .clone()
    };

    let (tag, value) = write("Double", serde_json::json!(" 12.25 "));
    client.write_tag(&tag, &value).await.expect("text write");
    assert_eq!(read(&client).await, serde_json::json!(12.25));

    let (tag, value) = write("Unknown", serde_json::json!("7.5"));
    client.write_tag(&tag, &value).await.expect("write of an unknown type");
    assert_eq!(read(&client).await, serde_json::json!(7.5));

    let (tag, value) = write("Double", serde_json::json!("abc"));
    assert!(client.write_tag(&tag, &value).await.is_err());

    client.disconnect().unwrap();
    server.stop().unwrap();
}
