//! Connect to a real OPC UA server the way OPC UA Explorer and Voltrus Tools do, and report each
//! step: GetEndpoints, connect, namespaces, browse, read, a short subscription.
//!
//! ```text
//! cargo run -p mt-opcua --example probe -- <endpoint url> [policy] [mode] [user] [password]
//! ```
//!
//! The client's PKI folder is `$PROBE_PKI` (default `<temp>/opcua-probe-pki`).

use std::sync::Arc;
use std::time::Duration;

use mt_opcua::{
    MonitoredItemDef, NotificationSink, NotificationValue, OpcUaConfig, OpcUaProtocolClient, SubscriptionConfig, pki,
};

struct Count(std::sync::atomic::AtomicUsize);

impl NotificationSink for Count {
    fn notify(&self, _value: NotificationValue) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    if std::env::var_os("RUST_LOG").is_some() {
        tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(url) = args.first().cloned() else {
        eprintln!("usage: probe <endpoint url> [policy] [mode] [user] [password]");
        std::process::exit(2);
    };
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    pki::set_root(std::env::var("PROBE_PKI").unwrap_or_else(|_| {
        std::env::temp_dir().join("opcua-probe-pki").to_string_lossy().into_owned()
    }));

    match OpcUaProtocolClient::get_endpoints(&url).await {
        Ok(endpoints) => {
            println!("GetEndpoints: {} endpoints", endpoints.len());
            for e in &endpoints {
                println!("  {} {} {} {:?}", e.url, e.security_policy_uri.rsplit('#').next().unwrap_or(""), e.security_mode, e.user_token_policies);
            }
        }
        Err(e) => println!("GetEndpoints FAILED: {e}"),
    }

    let user = arg(3);
    let config = OpcUaConfig {
        endpoint_url: url.clone(),
        security_policy: if arg(1).is_empty() { "None".into() } else { arg(1) },
        security_mode: if arg(2).is_empty() { "None".into() } else { arg(2) },
        username: (!user.is_empty()).then(|| user.clone()),
        password: (!user.is_empty()).then(|| arg(4)),
        poll_interval_ms: 1000,
    };
    let mut client = OpcUaProtocolClient::new();
    let sink = Arc::new(Count(Default::default()));
    client.set_notification_sink(sink.clone());
    let started = std::time::Instant::now();
    if let Err(e) = client.connect(config).await {
        println!("CONNECT FAILED after {:.1}s: {e}", started.elapsed().as_secs_f32());
        std::process::exit(1);
    }
    println!("connected in {:.1}s", started.elapsed().as_secs_f32());

    match client.read_namespaces().await {
        Ok(ns) => println!("namespaces: {}", ns.iter().map(|n| format!("{}={}", n.index, n.uri)).collect::<Vec<_>>().join(", ")),
        Err(e) => println!("namespaces FAILED: {e}"),
    }
    let top = client.browse_children("").await.unwrap_or_else(|e| {
        println!("browse Objects FAILED: {e}");
        Vec::new()
    });
    println!("Objects: {}", top.iter().map(|c| c.browse_name.as_str()).collect::<Vec<_>>().join(", "));
    for child in top.iter().filter(|c| !c.node_id.starts_with("i=")) {
        match client.browse_children(&child.node_id).await {
            Ok(kids) => println!("  {} ({}): {} children", child.browse_name, child.node_id, kids.len()),
            Err(e) => println!("  {} FAILED: {e}", child.browse_name),
        }
    }
    let nodes = match client.browse_nodes().await {
        Ok(nodes) => nodes,
        Err(e) => {
            println!("browse_nodes FAILED: {e}");
            Vec::new()
        }
    };
    println!("browse_nodes: {} variables", nodes.len());
    match client.read_tags(&nodes).await {
        Ok(values) => {
            let set = values.iter().filter(|v| !v.value.is_null()).count();
            println!("read: {set}/{} values", values.len());
        }
        Err(e) => println!("read FAILED: {e}"),
    }
    let settings = SubscriptionConfig {
        publishing_interval_ms: 500,
        lifetime_count: 60,
        max_keep_alive_count: 10,
        max_notifications_per_publish: 0,
        priority: 0,
        publishing_enabled: true,
    };
    match client.create_subscription(settings).await {
        Ok(id) => {
            let items = nodes
                .iter()
                .map(|n| MonitoredItemDef {
                    node_id: n.node_id.clone(),
                    attribute_id: 13,
                    sampling_interval_ms: 500.0,
                    queue_size: 1,
                    discard_oldest: true,
                    monitoring_mode: "Reporting".into(),
                    trigger: "StatusValue".into(),
                    deadband_type: 0,
                    deadband_value: 0.0,
                })
                .collect();
            match client.create_monitored_items(id, items).await {
                Ok(n) => {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    println!("subscription {id}: {n} items, {} notifications in 3 s", sink.0.load(std::sync::atomic::Ordering::Relaxed));
                }
                Err(e) => println!("monitored items FAILED: {e}"),
            }
        }
        Err(e) => println!("subscription FAILED: {e}"),
    }
    client.close().await;
    println!("OK");
}
