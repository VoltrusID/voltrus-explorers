//! More tags than a server allows in one subscription: 2,500 tags on async-opcua's server, which
//! takes at most 1,000 monitored items per subscription. The client splits them over as many
//! subscriptions as needed, whether the server announces its limit or not, and every tag's
//! changes still reach the one sink.

use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use mt_opcua::{
    MonitoredItemDef, NotificationSink, NotificationValue, OpcUaConfig, OpcUaProtocolClient,
    OpcUaServer, ServerNodeDef, SubscriptionConfig, UserIdentity, pki,
};

const TAGS: usize = 2500;
const LIMIT: usize = 1000;

static PKI: Once = Once::new();

fn init_pki() {
    PKI.call_once(|| {
        let root = std::env::temp_dir().join(format!("mt-opcua-split-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        pki::set_root(root);
    });
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn tag(n: usize) -> String {
    format!("ns=2;s=Tag{n:04}")
}

/// A server of [`TAGS`] Double tags taking at most [`LIMIT`] items per subscription.
async fn server(announced: bool) -> (OpcUaServer, String) {
    init_pki();
    let nodes = (0..TAGS)
        .map(|n| ServerNodeDef {
            node_id: tag(n),
            browse_name: format!("Tag{n:04}"),
            data_type: "Double".into(),
        })
        .collect();
    let mut server = OpcUaServer::new().with_item_limit(LIMIT, announced);
    let url = server
        .start(free_port(), nodes)
        .await
        .expect("server start");
    (server, url)
}

fn config(url: &str) -> OpcUaConfig {
    OpcUaConfig {
        endpoint_url: url.to_string(),
        security_policy: "None".into(),
        security_mode: "None".into(),
        username: None,
        password: None,
        poll_interval_ms: 1000,
    }
}

/// The latest value of each node, and how many batches brought them.
#[derive(Default)]
struct Latest {
    values: Mutex<HashMap<String, serde_json::Value>>,
    batches: Mutex<usize>,
}

impl NotificationSink for Latest {
    fn notify(&self, value: NotificationValue) {
        self.values
            .lock()
            .unwrap()
            .insert(value.node_id, value.value);
    }

    fn notify_batch(&self, values: Vec<NotificationValue>) {
        *self.batches.lock().unwrap() += 1;
        let mut latest = self.values.lock().unwrap();
        for value in values {
            latest.insert(value.node_id, value.value);
        }
    }
}

impl Latest {
    fn showing(&self, value: f64) -> usize {
        let want = serde_json::json!(value);
        self.values
            .lock()
            .unwrap()
            .values()
            .filter(|v| **v == want)
            .count()
    }
}

/// Write `value` to every tag on the server.
fn write_all(server: &OpcUaServer, value: f64) {
    let write = server.node_writer().expect("running");
    for n in 0..TAGS {
        write(&tag(n), serde_json::json!(value));
    }
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..100 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}");
}

fn item(node_id: String) -> MonitoredItemDef {
    MonitoredItemDef {
        node_id,
        attribute_id: 13,
        sampling_interval_ms: 100.0,
        queue_size: 10,
        discard_oldest: true,
        monitoring_mode: "Reporting".into(),
        trigger: "StatusValue".into(),
        deadband_type: 0,
        deadband_value: 0.0,
    }
}

/// OPC UA Explorer's path: create_subscription, then create_monitored_items of every tag.
async fn explorer_monitors_every_tag(announced: bool) {
    let (mut server, url) = server(announced).await;
    let sink = Arc::new(Latest::default());
    let mut client = OpcUaProtocolClient::new();
    client.set_notification_sink(sink.clone());
    client.connect(config(&url)).await.expect("connect");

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
        .create_monitored_items(sub, (0..TAGS).map(|n| item(tag(n))).collect())
        .await
        .expect("every tag monitored, no error");
    assert_eq!(created, TAGS);

    let parts = client.subscription_parts(sub).expect("open");
    eprintln!("announced={announced}: {created} items in {parts:?}");
    assert_eq!(parts.len(), TAGS.div_ceil(LIMIT), "{parts:?}");
    assert!(parts.iter().all(|&(_, items)| items <= LIMIT), "{parts:?}");
    assert_eq!(parts.iter().map(|&(_, items)| items).sum::<usize>(), TAGS);
    assert_eq!(
        parts[0].0, sub,
        "the first server subscription names the group"
    );
    let limit = client.subscriptions(sub).unwrap().limits().per_subscription;
    assert_eq!(limit, Some(LIMIT), "announced or learned");

    // Every tag's change reaches the one sink.
    write_all(&server, 7.0);
    until("every tag's change", || sink.showing(7.0) == TAGS).await;

    // Deleting the subscription deletes all its server subscriptions: no more changes arrive.
    client
        .delete_subscription(sub)
        .await
        .expect("delete subscription");
    assert!(client.subscription_parts(sub).is_none());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let batches = *sink.batches.lock().unwrap();
    write_all(&server, 8.0);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        sink.showing(8.0),
        0,
        "a server subscription outlived the delete"
    );
    assert_eq!(*sink.batches.lock().unwrap(), batches);

    client.disconnect().unwrap();
    server.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn explorer_splits_by_the_limit_the_server_announces() {
    explorer_monitors_every_tag(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn explorer_splits_when_the_server_keeps_its_limit_to_itself() {
    explorer_monitors_every_tag(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_subscription_that_takes_nothing_is_not_left_running() {
    let (mut server, url) = server(true).await;
    let mut client = OpcUaProtocolClient::new();
    client.set_notification_sink(Arc::new(Latest::default()));
    client.connect(config(&url)).await.expect("connect");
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
        .unwrap();
    let error = client
        .create_monitored_items(
            sub,
            vec![MonitoredItemDef {
                attribute_id: 999,
                ..item(tag(0))
            }],
        )
        .await
        .expect_err("nothing to monitor");
    assert!(error.contains("BadAttributeIdInvalid"), "{error}");
    assert!(
        client.subscription_parts(sub).is_none(),
        "the empty subscription was deleted"
    );
    assert!(client.subscription_id().is_none());
    client.disconnect().unwrap();
    server.stop().unwrap();
}

/// Voltrus Tools' path: subscribe_feed, then monitor with its own client handles, filed into one
/// feed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tools_feed_gets_every_tag_of_a_split_subscription() {
    let (mut server, url) = server(false).await;
    let mut client = OpcUaProtocolClient::new();
    client
        .connect_as(config(&url), &UserIdentity::Anonymous)
        .await
        .expect("connect");
    let (sub, feed) = client.subscribe_feed(100).await.expect("subscribe");
    let items: Vec<(String, f64, u32)> = (0..TAGS)
        .map(|n| (tag(n), 100.0, u32::try_from(n + 1).unwrap()))
        .collect();
    let results = client.monitor(sub, &items).await.expect("monitor");
    assert_eq!(results.len(), TAGS);
    assert!(
        results.iter().all(Result::is_ok),
        "{:?}",
        results.iter().find(|r| r.is_err())
    );
    let parts = client.subscription_parts(sub).unwrap();
    assert!(
        parts.len() == 3 && parts.iter().all(|&(_, items)| items <= LIMIT),
        "{parts:?}"
    );

    write_all(&server, 3.0);
    let mut seen = vec![false; TAGS];
    let mut batch = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while seen.iter().any(|seen| !seen) {
            feed.changed().await;
            feed.take(&mut batch);
            for (index, value) in batch.drain(..) {
                if mt_opcua::change_number(&value).0 == Some(3.0) {
                    seen[index as usize] = true;
                }
            }
        }
    })
    .await
    .expect("every tag's change in the feed");

    // Closing the session ends every subscription, and with them the feed.
    client.close().await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !feed.is_closed() {
            feed.changed().await;
        }
    })
    .await
    .expect("feed closed");
    server.stop().unwrap();
}
