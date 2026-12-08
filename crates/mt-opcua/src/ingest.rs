//! Batched subscription ingest, the path Voltrus SCADA reads OPC UA devices with
//! (`voltrus-scada` `src/opcua.rs`, measured in the opcua-bench study as "Voltrus").
//!
//! * Each publish response is taken whole ([`FeedNotifier`]) and its data changes are filed by
//!   client handle into a [`Feed`] that keeps at most one pending change per monitored item: no
//!   lookup by node id, no per-value channel message, no allocation per value (the value is moved
//!   out of the decoded response). A newer change of the same item replaces the older one before
//!   the reader took it, so a slow reader costs memory bounded by the item count, never a queue.
//! * The reader takes everything pending at once ([`Feed::take`]) after [`Feed::changed`].
//! * Monitored items are created in calls of at most the server's MaxMonitoredItemsPerCall
//!   ([`items_per_call`], capped at [`ITEMS_PER_CALL`]); reads and browses go in calls of at most
//!   [`NODES_PER_CALL`] nodes.
//! * A publish response carries at most [`MAX_NOTIFICATIONS_PER_PUBLISH`] values and the client
//!   decodes arrays that long ([`MAX_ARRAY_LENGTH`]): async-opcua's default limit, 1,000, drops
//!   the session on the first larger response.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

/// A data change as the server sent it.
pub use opcua::types::DataValue;

use opcua::client::{MonitoredItemMap, OnSubscriptionNotificationCore, Session};
use opcua::types::{
    AttributeId, DataChangeNotification, NotificationMessage, NumericRange, ReadValueId,
    TimestampsToReturn, VariableId, Variant,
};

/// Monitored items per CreateMonitoredItems call, unless the server allows fewer: a common server
/// default, and requests that stay far below the default message size limit (about 60 bytes per
/// item).
pub const ITEMS_PER_CALL: usize = 1000;

/// Nodes per Read or Browse call: the responses stay within the decoder's array limit and far
/// below the default message size.
pub const NODES_PER_CALL: usize = 1000;

/// Values per publish response asked of the server; it sends the rest in the next responses, one
/// round trip each. At 1,000 a subscription of 50,000 tags all changing every second fell behind
/// async-opcua's server (which queues 20 notification messages per subscription); 5,000 Double
/// values with their timestamps are about 150 kB, well inside the default 320 kB message limit.
pub const MAX_NOTIFICATIONS_PER_PUBLISH: u32 = 5000;

/// Longest array the client decodes: a full publish response, and a read of [`NODES_PER_CALL`]
/// nodes with room to spare.
pub const MAX_ARRAY_LENGTH: usize = MAX_NOTIFICATIONS_PER_PUBLISH as usize;

/// How many monitored items to create per call: the server's MaxMonitoredItemsPerCall when it
/// announces one, at most [`ITEMS_PER_CALL`].
pub async fn items_per_call(session: &Session) -> usize {
    let limit = ReadValueId {
        node_id: VariableId::Server_ServerCapabilities_OperationLimits_MaxMonitoredItemsPerCall
            .into(),
        attribute_id: AttributeId::Value as u32,
        index_range: NumericRange::None,
        data_encoding: opcua::types::QualifiedName::null(),
    };
    let announced = session
        .read(&[limit], TimestampsToReturn::Neither, 0.0)
        .await
        .ok()
        .and_then(|values| values.into_iter().next())
        .and_then(|value| match value.value {
            Some(Variant::UInt32(n)) if n > 0 => Some(n as usize),
            _ => None,
        });
    announced.map_or(ITEMS_PER_CALL, |n| n.min(ITEMS_PER_CALL))
}

/// Read `reads` in calls of at most [`NODES_PER_CALL`]; one value per read, in order.
pub async fn read_chunked(
    session: &Session,
    reads: &[ReadValueId],
    timestamps: TimestampsToReturn,
) -> Result<Vec<DataValue>, opcua::types::StatusCode> {
    let mut out = Vec::with_capacity(reads.len());
    for chunk in reads.chunks(NODES_PER_CALL) {
        out.extend(session.read(chunk, timestamps, 0.0).await?);
    }
    Ok(out)
}

/// Data changes of one subscription between the callback that receives publish responses and the
/// task that uses them: at most one pending change per client handle.
pub struct Feed {
    pending: Mutex<Pending>,
    wake: tokio::sync::Notify,
    /// The subscription is gone: a reader stops once it has taken the rest.
    closed: AtomicBool,
    received: AtomicU64,
    superseded: AtomicU64,
}

#[derive(Default)]
struct Pending {
    /// By client handle - 1; `Some` while waiting for the reader.
    slots: Vec<Option<DataValue>>,
    /// Handles with a change waiting, in the order they first changed.
    waiting: Vec<u32>,
}

impl Pending {
    /// File the change of `client_handle` (≥ 1). Returns whether it replaced one the reader had
    /// not taken, `None` for handle 0. Slots grow to the highest handle seen, so items added later
    /// need no set-up.
    fn set(&mut self, client_handle: u32, value: DataValue) -> Option<bool> {
        let index = client_handle.checked_sub(1)? as usize;
        if index >= self.slots.len() {
            self.slots.resize_with(index + 1, || None);
        }
        let superseded = self.slots[index].replace(value).is_some();
        if !superseded {
            self.waiting.push(index as u32);
        }
        Some(superseded)
    }
}

impl Default for Feed {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Feed {
    /// A feed with room for `items` client handles (1..=items) before it grows.
    pub fn new(items: usize) -> Self {
        Self {
            pending: Mutex::new(Pending {
                slots: vec![None; items],
                waiting: Vec::new(),
            }),
            wake: tokio::sync::Notify::new(),
            closed: AtomicBool::new(false),
            received: AtomicU64::new(0),
            superseded: AtomicU64::new(0),
        }
    }

    fn pending(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wait until changes are pending (or the feed closed). Changes filed before the call but not
    /// taken yet wake it at once.
    pub async fn changed(&self) {
        self.wake.notified().await;
    }

    /// Move every pending change into `out` as `(client handle - 1, value)`, oldest first.
    pub fn take(&self, out: &mut Vec<(u32, DataValue)>) {
        let mut pending = self.pending();
        let Pending { slots, waiting } = &mut *pending;
        for index in waiting.drain(..) {
            if let Some(value) = slots.get_mut(index as usize).and_then(Option::take) {
                out.push((index, value));
            }
        }
    }

    /// Whether the subscription that fed this is gone.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Data changes received since the feed was made.
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    /// Data changes replaced by a newer one of the same item before the reader took them.
    pub fn superseded(&self) -> u64 {
        self.superseded.load(Ordering::Relaxed)
    }

    /// File the data changes of one publish response.
    pub fn file(&self, notification: NotificationMessage) {
        let Some(data) = notification.notification_data else {
            return;
        };
        let (mut received, mut superseded) = (0u64, 0u64);
        {
            let mut pending = self.pending();
            for object in data {
                let Some(changes) = object.into_inner_as::<DataChangeNotification>() else {
                    continue;
                };
                for item in changes.monitored_items.into_iter().flatten() {
                    if let Some(replaced) = pending.set(item.client_handle, item.value) {
                        received += 1;
                        superseded += u64::from(replaced);
                    }
                }
            }
        }
        if received > 0 {
            self.received.fetch_add(received, Ordering::Relaxed);
            if superseded > 0 {
                self.superseded.fetch_add(superseded, Ordering::Relaxed);
            }
            self.wake.notify_one();
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.wake.notify_one();
    }
}

/// The subscription callback: hands each publish response whole to its [`Feed`]. Dropped (and
/// the feed closed) with the subscription.
pub struct FeedNotifier {
    feed: std::sync::Arc<Feed>,
}

impl FeedNotifier {
    pub fn new(feed: std::sync::Arc<Feed>) -> Self {
        Self { feed }
    }
}

impl OnSubscriptionNotificationCore for FeedNotifier {
    fn on_subscription_notification(
        &mut self,
        notification: NotificationMessage,
        _items: MonitoredItemMap<'_>,
    ) {
        self.feed.file(notification);
    }
}

impl Drop for FeedNotifier {
    fn drop(&mut self) {
        self.feed.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opcua::types::{ExtensionObject, MonitoredItemNotification};

    fn publish(changes: &[(u32, f64)]) -> NotificationMessage {
        let items = changes
            .iter()
            .map(|&(client_handle, value)| MonitoredItemNotification {
                client_handle,
                value: DataValue::value_only(value),
            })
            .collect();
        NotificationMessage {
            notification_data: Some(vec![ExtensionObject::from_message(
                DataChangeNotification {
                    monitored_items: Some(items),
                    diagnostic_infos: None,
                },
            )]),
            ..Default::default()
        }
    }

    fn number(value: &DataValue) -> f64 {
        match value.value {
            Some(Variant::Double(n)) => n,
            _ => f64::NAN,
        }
    }

    #[test]
    fn keeps_the_latest_change_of_each_item_in_first_change_order() {
        let feed = Feed::new(2);
        feed.file(publish(&[(2, 1.0), (1, 2.0)]));
        feed.file(publish(&[(2, 3.0), (5, 4.0), (0, 9.0)]));
        let mut out = Vec::new();
        feed.take(&mut out);
        let got: Vec<(u32, f64)> = out.iter().map(|(i, v)| (*i, number(v))).collect();
        assert_eq!(got, vec![(1, 3.0), (0, 2.0), (4, 4.0)]);
        assert_eq!(feed.received(), 4, "handle 0 is not ours");
        assert_eq!(feed.superseded(), 1);
        out.clear();
        feed.take(&mut out);
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn wakes_the_reader_and_closes_with_the_subscription() {
        let feed = std::sync::Arc::new(Feed::new(1));
        let notifier = FeedNotifier::new(feed.clone());
        feed.file(publish(&[(1, 1.0)]));
        tokio::time::timeout(std::time::Duration::from_secs(1), feed.changed())
            .await
            .expect("woken");
        assert!(!feed.is_closed());
        drop(notifier);
        tokio::time::timeout(std::time::Duration::from_secs(1), feed.changed())
            .await
            .expect("woken");
        assert!(feed.is_closed());
    }
}
