//! Batched subscription ingest, the path Voltrus SCADA reads OPC UA devices with
//! (`voltrus-scada` `src/opcua.rs`, measured in the opcua-bench study as "Voltrus").
//!
//! * Each publish response is taken whole ([`FeedNotifier`]) and its data changes are filed by
//!   client handle into a [`Feed`] that keeps at most one pending change per monitored item: no
//!   lookup by node id, no per-value channel message, no allocation per value (the value is moved
//!   out of the decoded response). A newer change of the same item replaces the older one before
//!   the reader took it, so a slow reader costs memory bounded by the item count, never a queue.
//! * The reader takes everything pending at once ([`Feed::take`]) after [`Feed::changed`].
//! * A feed made with [`Feed::every_change`] keeps every change instead, in arrival order (the OPC
//!   UA Explorer records them all), up to [`MAX_KEPT_CHANGES`] waiting for the reader.
//! * Monitored items go in as many server subscriptions as the server needs ([`Subscriptions`]):
//!   at most its MaxMonitoredItemsPerSubscription each when it announces one, otherwise as many as
//!   it takes before it answers BadTooManyMonitoredItems. All of them file into the one feed.
//! * Monitored items are created in calls of at most the server's MaxMonitoredItemsPerCall
//!   ([`item_limits`], capped at [`ITEMS_PER_CALL`]); reads and browses go in calls of at most
//!   [`NODES_PER_CALL`] nodes.
//! * A publish response carries at most [`MAX_NOTIFICATIONS_PER_PUBLISH`] values and the client
//!   decodes arrays that long ([`MAX_ARRAY_LENGTH`]): async-opcua's default limit, 1,000, drops
//!   the session on the first larger response.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// A data change as the server sent it.
pub use opcua::types::DataValue;

use opcua::client::{MonitoredItemMap, OnSubscriptionNotificationCore, Session};
use opcua::types::{
    AttributeId, DataChangeNotification, MonitoredItemCreateRequest, MonitoredItemCreateResult,
    NotificationMessage, NumericRange, ReadValueId, StatusCode, TimestampsToReturn, VariableId,
    Variant,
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

/// Largest response the client accepts (any number of chunks). async-opcua's default, 5 chunks of
/// 64 KiB (320 KiB), is too small for a Read of everything Prosys Simulation Server shows, whose
/// ComplianceNodes hold multi-dimensional arrays; Prosys then sends no reply at all, and the Read
/// fails with BadTimeout after a minute.
pub const MAX_MESSAGE_SIZE: usize = 64 * 1024 * 1024;

/// Most changes a [`Feed::every_change`] feed holds for a reader that fell behind; past it the
/// oldest go (counted as superseded). About 100 MB of Double values.
pub const MAX_KEPT_CHANGES: usize = 1_000_000;

/// What the server allows for monitored items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemLimits {
    /// Most monitored items in one subscription (`None`: not announced, so not known yet).
    pub per_subscription: Option<usize>,
    /// Most monitored items in one CreateMonitoredItems call, at most [`ITEMS_PER_CALL`].
    pub per_call: usize,
}

impl Default for ItemLimits {
    fn default() -> Self {
        Self {
            per_subscription: None,
            per_call: ITEMS_PER_CALL,
        }
    }
}

/// The server's monitored-item limits, in one Read: ServerCapabilities'
/// MaxMonitoredItemsPerSubscription and OperationLimits' MaxMonitoredItemsPerCall. A value the
/// server leaves empty or 0 means no limit announced.
pub async fn item_limits(session: &Session) -> ItemLimits {
    let read = |id: VariableId| ReadValueId {
        node_id: id.into(),
        attribute_id: AttributeId::Value as u32,
        index_range: NumericRange::None,
        data_encoding: opcua::types::QualifiedName::null(),
    };
    let reads = [
        read(VariableId::Server_ServerCapabilities_MaxMonitoredItemsPerSubscription),
        read(VariableId::Server_ServerCapabilities_OperationLimits_MaxMonitoredItemsPerCall),
    ];
    let values = session
        .read(&reads, TimestampsToReturn::Neither, 0.0)
        .await
        .unwrap_or_default();
    let announced = |index: usize| {
        values.get(index).and_then(|value| match value.value {
            Some(Variant::UInt32(n)) if n > 0 => usize::try_from(n).ok(),
            _ => None,
        })
    };
    ItemLimits {
        per_subscription: announced(0),
        per_call: announced(1).map_or(ITEMS_PER_CALL, |n| n.min(ITEMS_PER_CALL)),
    }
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

/// Data changes of one or more subscriptions (see [`Subscriptions`]) between the callbacks that
/// receive publish responses and the task that uses them: at most one pending change per client
/// handle.
pub struct Feed {
    pending: Mutex<Pending>,
    wake: tokio::sync::Notify,
    /// Every subscription that fed this is gone: a reader stops once it has taken the rest.
    closed: AtomicBool,
    /// Callbacks ([`FeedNotifier`]) filing into this feed.
    notifiers: AtomicUsize,
    received: AtomicU64,
    superseded: AtomicU64,
    /// Keep every change (in `Pending::log`), not only the latest of each item.
    every: bool,
}

#[derive(Default)]
struct Pending {
    /// By client handle - 1; `Some` while waiting for the reader.
    slots: Vec<Option<DataValue>>,
    /// Handles with a change waiting, in the order they first changed.
    waiting: Vec<u32>,
    /// Every change waiting, oldest first, as `(client handle - 1, value)`: feeds that keep every
    /// change only.
    log: VecDeque<(u32, DataValue)>,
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
                log: VecDeque::new(),
            }),
            wake: tokio::sync::Notify::new(),
            closed: AtomicBool::new(false),
            notifiers: AtomicUsize::new(0),
            received: AtomicU64::new(0),
            superseded: AtomicU64::new(0),
            every: false,
        }
    }

    /// A feed that keeps every change, several of one item included, in the order they arrived
    /// (each item's oldest first), for a reader that records them all. A reader that falls more
    /// than [`MAX_KEPT_CHANGES`] behind loses the oldest.
    pub fn every_change() -> Self {
        Self {
            every: true,
            ..Self::new(0)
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
        let Pending {
            slots,
            waiting,
            log,
        } = &mut *pending;
        out.extend(log.drain(..));
        for index in waiting.drain(..) {
            if let Some(value) = slots.get_mut(index as usize).and_then(Option::take) {
                out.push((index, value));
            }
        }
    }

    /// Whether every subscription that fed this is gone.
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
                    if self.every {
                        let Some(index) = item.client_handle.checked_sub(1) else {
                            continue;
                        };
                        pending.log.push_back((index, item.value));
                        received += 1;
                    } else if let Some(replaced) = pending.set(item.client_handle, item.value) {
                        received += 1;
                        superseded += u64::from(replaced);
                    }
                }
            }
            if self.every && pending.log.len() > MAX_KEPT_CHANGES {
                let over = pending.log.len() - MAX_KEPT_CHANGES;
                pending.log.drain(..over);
                superseded += over as u64;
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

/// The subscription callback: hands each publish response whole to its [`Feed`]. Dropped with
/// the subscription; the feed closes when the last of its notifiers is dropped.
pub struct FeedNotifier {
    feed: Arc<Feed>,
}

impl FeedNotifier {
    pub fn new(feed: Arc<Feed>) -> Self {
        feed.notifiers.fetch_add(1, Ordering::AcqRel);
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
        if self.feed.notifiers.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.feed.close();
        }
    }
}

/// How each server subscription of a [`Subscriptions`] group is made.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubscriptionSettings {
    pub publishing_interval: Duration,
    pub lifetime_count: u32,
    pub max_keep_alive_count: u32,
    /// Values per publish response; 0 or more than [`MAX_NOTIFICATIONS_PER_PUBLISH`] asks for
    /// that many (a larger response would be longer than the client decodes).
    pub max_notifications_per_publish: u32,
    pub priority: u8,
    pub publishing_enabled: bool,
}

impl SubscriptionSettings {
    /// Publishing every `interval`, with the lifetime and keep-alive counts the spec recommends
    /// (lifetime ≥ 3 × keep-alive).
    pub fn publishing_every(interval: Duration) -> Self {
        Self {
            publishing_interval: interval,
            lifetime_count: 60,
            max_keep_alive_count: 10,
            max_notifications_per_publish: MAX_NOTIFICATIONS_PER_PUBLISH,
            priority: 0,
            publishing_enabled: true,
        }
    }

    fn notifications_per_publish(&self) -> u32 {
        match self.max_notifications_per_publish {
            0 => MAX_NOTIFICATIONS_PER_PUBLISH,
            n => n.min(MAX_NOTIFICATIONS_PER_PUBLISH),
        }
    }
}

/// The service calls a [`Subscriptions`] group makes, so tests can stand in for a server.
pub(crate) trait Calls {
    async fn create_subscription(
        &self,
        settings: &SubscriptionSettings,
        callback: FeedNotifier,
    ) -> Result<u32, StatusCode>;
    async fn create_items(
        &self,
        subscription_id: u32,
        items: Vec<MonitoredItemCreateRequest>,
    ) -> Result<Vec<MonitoredItemCreateResult>, StatusCode>;
    async fn delete_subscriptions(&self, ids: &[u32]) -> Result<(), StatusCode>;
}

impl Calls for Session {
    async fn create_subscription(
        &self,
        settings: &SubscriptionSettings,
        callback: FeedNotifier,
    ) -> Result<u32, StatusCode> {
        Session::create_subscription(
            self,
            settings.publishing_interval,
            settings.lifetime_count,
            settings.max_keep_alive_count,
            settings.notifications_per_publish(),
            settings.priority,
            settings.publishing_enabled,
            callback,
        )
        .await
    }

    async fn create_items(
        &self,
        subscription_id: u32,
        items: Vec<MonitoredItemCreateRequest>,
    ) -> Result<Vec<MonitoredItemCreateResult>, StatusCode> {
        let created = self
            .create_monitored_items(subscription_id, TimestampsToReturn::Both, items)
            .await?;
        Ok(created.into_iter().map(|item| item.result).collect())
    }

    async fn delete_subscriptions(&self, ids: &[u32]) -> Result<(), StatusCode> {
        Session::delete_subscriptions(self, ids).await.map(drop)
    }
}

/// One server subscription of a group and how many monitored items it holds.
#[derive(Debug, Clone, Copy)]
struct Part {
    id: u32,
    items: usize,
}

/// One logical subscription made of as many server subscriptions as the server's
/// monitored-items-per-subscription limit needs, all filing into one [`Feed`] (client handles
/// stay unique across them, so the reader cannot tell them apart).
///
/// The limit is the one the server announces ([`item_limits`]). When it announces none, or
/// answers BadTooManyMonitoredItems anyway, the group learns it: a subscription that already
/// holds items is full at what it holds, and an empty one that refuses a call takes half as many
/// next. Refused items go into new subscriptions; an item is only given up when an empty
/// subscription refuses it alone, or the server refuses another subscription.
pub struct Subscriptions {
    settings: SubscriptionSettings,
    feed: Arc<Feed>,
    limits: ItemLimits,
    /// Oldest first; never empty.
    parts: Vec<Part>,
}

fn refused(status: StatusCode) -> MonitoredItemCreateResult {
    MonitoredItemCreateResult {
        status_code: status,
        ..Default::default()
    }
}

impl Subscriptions {
    /// Read the server's limits and create the first subscription, filing into `feed`.
    pub async fn create(
        session: &Session,
        settings: SubscriptionSettings,
        feed: Arc<Feed>,
    ) -> Result<Self, StatusCode> {
        let limits = item_limits(session).await;
        Self::create_with(session, settings, feed, limits).await
    }

    pub(crate) async fn create_with<C: Calls>(
        calls: &C,
        settings: SubscriptionSettings,
        feed: Arc<Feed>,
        limits: ItemLimits,
    ) -> Result<Self, StatusCode> {
        let id = calls
            .create_subscription(&settings, FeedNotifier::new(feed.clone()))
            .await?;
        Ok(Self {
            settings,
            feed,
            limits,
            parts: vec![Part { id, items: 0 }],
        })
    }

    /// The group's id: its first server subscription's.
    pub fn id(&self) -> u32 {
        self.parts[0].id
    }

    /// The server subscriptions, oldest first.
    pub fn subscription_ids(&self) -> Vec<u32> {
        self.parts.iter().map(|part| part.id).collect()
    }

    /// Monitored items in each server subscription, oldest first.
    pub fn items_per_subscription(&self) -> Vec<usize> {
        self.parts.iter().map(|part| part.items).collect()
    }

    /// Monitored items the server took, in all the subscriptions.
    pub fn items(&self) -> usize {
        self.parts.iter().map(|part| part.items).sum()
    }

    /// The limits in use: the announced ones, lowered by what the server refused.
    pub fn limits(&self) -> ItemLimits {
        self.limits
    }

    pub fn feed(&self) -> &Arc<Feed> {
        &self.feed
    }

    /// Create `requests` (client handles set by the caller), filling the newest subscription and
    /// opening more as the limit needs. One result per request, in order: the server's, or the
    /// status that kept the item out.
    pub async fn monitor(
        &mut self,
        session: &Session,
        requests: Vec<MonitoredItemCreateRequest>,
    ) -> Vec<MonitoredItemCreateResult> {
        self.monitor_with(session, requests).await
    }

    /// Delete every server subscription of the group.
    pub async fn delete(&mut self, session: &Session) -> Result<(), StatusCode> {
        self.delete_with(session).await
    }

    pub(crate) async fn delete_with<C: Calls>(&mut self, calls: &C) -> Result<(), StatusCode> {
        let ids = self.subscription_ids();
        calls.delete_subscriptions(&ids).await?;
        for part in &mut self.parts {
            part.items = 0;
        }
        Ok(())
    }

    fn lower_limit(&mut self, items: usize) {
        let items = items.max(1);
        self.limits.per_subscription = Some(
            self.limits
                .per_subscription
                .map_or(items, |limit| limit.min(items)),
        );
    }

    pub(crate) async fn monitor_with<C: Calls>(
        &mut self,
        calls: &C,
        requests: Vec<MonitoredItemCreateRequest>,
    ) -> Vec<MonitoredItemCreateResult> {
        let mut results: Vec<Option<MonitoredItemCreateResult>> = vec![None; requests.len()];
        let mut queue: VecDeque<usize> = (0..requests.len()).collect();
        let give_up = |results: &mut Vec<Option<MonitoredItemCreateResult>>,
                       indices: &mut dyn Iterator<Item = usize>,
                       status: StatusCode| {
            for index in indices {
                results[index] = Some(refused(status));
            }
        };
        while !queue.is_empty() {
            let part = *self.parts.last().expect("a group has a subscription");
            let room = self
                .limits
                .per_subscription
                .map_or(usize::MAX, |limit| limit.saturating_sub(part.items));
            if room == 0 {
                match calls
                    .create_subscription(&self.settings, FeedNotifier::new(self.feed.clone()))
                    .await
                {
                    Ok(id) => self.parts.push(Part { id, items: 0 }),
                    Err(status) => {
                        give_up(&mut results, &mut queue.drain(..), status);
                        break;
                    }
                }
                continue;
            }
            let take = room.min(self.limits.per_call.max(1)).min(queue.len());
            let chunk: Vec<usize> = queue.drain(..take).collect();
            let sent = chunk.iter().map(|&index| requests[index].clone()).collect();
            match calls.create_items(part.id, sent).await {
                Ok(answers) => {
                    let mut answers = answers.into_iter();
                    let mut over = Vec::new();
                    let mut took = 0;
                    for &index in &chunk {
                        let answer = answers
                            .next()
                            .unwrap_or_else(|| refused(StatusCode::BadUnexpectedError));
                        if answer.status_code == StatusCode::BadTooManyMonitoredItems {
                            over.push(index);
                            continue;
                        }
                        took += usize::from(answer.status_code.is_good());
                        results[index] = Some(answer);
                    }
                    let held = part.items + took;
                    self.parts
                        .last_mut()
                        .expect("a group has a subscription")
                        .items = held;
                    if !over.is_empty() {
                        if held == 0 {
                            // An empty subscription refused them one by one: no subscription will
                            // take them.
                            give_up(
                                &mut results,
                                &mut over.into_iter().chain(queue.drain(..)),
                                StatusCode::BadTooManyMonitoredItems,
                            );
                            break;
                        }
                        // Full at what it took; the rest go in the next subscription.
                        self.lower_limit(held);
                        for index in over.into_iter().rev() {
                            queue.push_front(index);
                        }
                    }
                }
                Err(status)
                    if status == StatusCode::BadTooManyMonitoredItems
                        || status == StatusCode::BadTooManyOperations =>
                {
                    for &index in chunk.iter().rev() {
                        queue.push_front(index);
                    }
                    if status == StatusCode::BadTooManyMonitoredItems && part.items > 0 {
                        // Full at what it holds.
                        self.lower_limit(part.items);
                    } else if take > 1 {
                        if status == StatusCode::BadTooManyOperations {
                            self.limits.per_call = take / 2;
                        } else {
                            // An empty subscription took none of them: it holds fewer than that.
                            self.lower_limit(take / 2);
                        }
                    } else {
                        give_up(&mut results, &mut queue.drain(..), status);
                        break;
                    }
                }
                Err(status) => {
                    give_up(
                        &mut results,
                        &mut chunk.into_iter().chain(queue.drain(..)),
                        status,
                    );
                    break;
                }
            }
        }
        results
            .into_iter()
            .map(|result| result.unwrap_or_else(|| refused(StatusCode::BadUnexpectedError)))
            .collect()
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

    #[test]
    fn a_feed_of_every_change_keeps_them_all_in_arrival_order() {
        let feed = Feed::every_change();
        feed.file(publish(&[(2, 1.0), (1, 2.0), (2, 5.0)]));
        feed.file(publish(&[(2, 3.0), (0, 9.0)]));
        let mut out = Vec::new();
        feed.take(&mut out);
        let got: Vec<(u32, f64)> = out.iter().map(|(i, v)| (*i, number(v))).collect();
        assert_eq!(got, vec![(1, 1.0), (0, 2.0), (1, 5.0), (1, 3.0)]);
        assert_eq!(feed.received(), 4, "handle 0 is not ours");
        assert_eq!(feed.superseded(), 0);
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

    /// A server for [`Subscriptions`]: at most `limit` items per subscription (refused with a
    /// service fault, or item by item), at most `per_call` per call, at most `max_subscriptions`.
    struct FakeServer {
        limit: usize,
        per_item: bool,
        per_call: usize,
        max_subscriptions: usize,
        state: Mutex<FakeState>,
    }

    #[derive(Default)]
    struct FakeState {
        /// Id, items, the callback (dropped when deleted).
        subscriptions: Vec<(u32, usize, Option<FeedNotifier>)>,
        calls: Vec<usize>,
        faults: usize,
    }

    impl FakeServer {
        fn new(limit: usize) -> Self {
            Self {
                limit,
                per_item: false,
                per_call: usize::MAX,
                max_subscriptions: usize::MAX,
                state: Mutex::default(),
            }
        }

        fn counts(&self) -> Vec<usize> {
            let state = self.state.lock().unwrap();
            state
                .subscriptions
                .iter()
                .filter(|s| s.2.is_some())
                .map(|s| s.1)
                .collect()
        }
    }

    impl Calls for FakeServer {
        async fn create_subscription(
            &self,
            _settings: &SubscriptionSettings,
            callback: FeedNotifier,
        ) -> Result<u32, StatusCode> {
            let mut state = self.state.lock().unwrap();
            if state.subscriptions.len() >= self.max_subscriptions {
                return Err(StatusCode::BadTooManySubscriptions);
            }
            let id = state.subscriptions.len() as u32 + 1;
            state.subscriptions.push((id, 0, Some(callback)));
            Ok(id)
        }

        async fn create_items(
            &self,
            subscription_id: u32,
            items: Vec<MonitoredItemCreateRequest>,
        ) -> Result<Vec<MonitoredItemCreateResult>, StatusCode> {
            let mut state = self.state.lock().unwrap();
            state.calls.push(items.len());
            if items.len() > self.per_call {
                state.faults += 1;
                return Err(StatusCode::BadTooManyOperations);
            }
            let index = state
                .subscriptions
                .iter()
                .position(|s| s.0 == subscription_id && s.2.is_some())
                .ok_or(StatusCode::BadSubscriptionIdInvalid)?;
            let held = state.subscriptions[index].1;
            if !self.per_item && held + items.len() > self.limit {
                state.faults += 1;
                return Err(StatusCode::BadTooManyMonitoredItems);
            }
            let mut count = held;
            let results = items
                .iter()
                .map(|item| {
                    if item.item_to_monitor.node_id.namespace == 9 {
                        refused(StatusCode::BadNodeIdUnknown)
                    } else if count >= self.limit {
                        refused(StatusCode::BadTooManyMonitoredItems)
                    } else {
                        count += 1;
                        MonitoredItemCreateResult {
                            status_code: StatusCode::Good,
                            monitored_item_id: count as u32,
                            ..Default::default()
                        }
                    }
                })
                .collect();
            state.subscriptions[index].1 = count;
            Ok(results)
        }

        async fn delete_subscriptions(&self, ids: &[u32]) -> Result<(), StatusCode> {
            let mut state = self.state.lock().unwrap();
            for subscription in &mut state.subscriptions {
                if ids.contains(&subscription.0) {
                    subscription.2 = None;
                }
            }
            Ok(())
        }
    }

    fn requests(count: usize) -> Vec<MonitoredItemCreateRequest> {
        (0..count)
            .map(|n| {
                let namespace = if n % 1000 == 999 { 9 } else { 2 };
                let params = opcua::types::MonitoringParameters {
                    client_handle: n as u32 + 1,
                    ..Default::default()
                };
                MonitoredItemCreateRequest::new(
                    ReadValueId {
                        node_id: opcua::types::NodeId::new(namespace, n as u32),
                        attribute_id: AttributeId::Value as u32,
                        ..Default::default()
                    },
                    opcua::types::MonitoringMode::Reporting,
                    params,
                )
            })
            .collect()
    }

    fn settings() -> SubscriptionSettings {
        SubscriptionSettings::publishing_every(Duration::from_millis(1000))
    }

    /// Monitor `count` items (every thousandth an unknown node) on `server`; returns the group and
    /// how many items it took.
    async fn monitor(
        server: &FakeServer,
        limits: ItemLimits,
        count: usize,
    ) -> (Subscriptions, Arc<Feed>, usize) {
        let feed = Arc::new(Feed::default());
        let mut group = Subscriptions::create_with(server, settings(), feed.clone(), limits)
            .await
            .expect("subscription");
        let results = group.monitor_with(server, requests(count)).await;
        assert_eq!(results.len(), count);
        for (n, result) in results.iter().enumerate() {
            if n % 1000 == 999 {
                assert_eq!(result.status_code, StatusCode::BadNodeIdUnknown, "item {n}");
            } else {
                assert!(
                    result.status_code.is_good(),
                    "item {n}: {}",
                    result.status_code
                );
            }
        }
        let good = results.iter().filter(|r| r.status_code.is_good()).count();
        assert_eq!(group.items(), good);
        assert_eq!(group.items_per_subscription(), server.counts());
        (group, feed, good)
    }

    const ANNOUNCED: ItemLimits = ItemLimits {
        per_subscription: Some(1000),
        per_call: 1000,
    };

    #[tokio::test]
    async fn an_announced_limit_splits_the_items_without_a_refusal() {
        let server = FakeServer::new(1000);
        let (group, _, good) = monitor(&server, ANNOUNCED, 2500).await;
        assert_eq!(good, 2498);
        assert_eq!(server.counts(), vec![1000, 1000, 498]);
        assert_eq!(group.subscription_ids(), vec![1, 2, 3]);
        assert_eq!(server.state.lock().unwrap().faults, 0);
    }

    #[tokio::test]
    async fn an_unannounced_limit_is_learned_from_the_first_refusal() {
        let server = FakeServer::new(1000);
        let (group, _, _) = monitor(&server, ItemLimits::default(), 2500).await;
        // The first held 999 when it refused the next call; an unknown node takes no room.
        assert_eq!(server.counts(), vec![999, 999, 500]);
        assert_eq!(server.state.lock().unwrap().faults, 1);
        assert_eq!(group.limits().per_subscription, Some(999));
    }

    #[tokio::test]
    async fn a_limit_below_the_call_size_halves_the_calls() {
        let server = FakeServer::new(700);
        let _ = monitor(&server, ItemLimits::default(), 2500).await;
        let counts = server.counts();
        assert!(counts.iter().all(|&n| n <= 700), "{counts:?}");
        assert_eq!(counts.iter().sum::<usize>(), 2498);
        assert!(server.state.lock().unwrap().faults <= 2);
    }

    #[tokio::test]
    async fn items_refused_one_by_one_go_in_the_next_subscription() {
        let mut server = FakeServer::new(1000);
        server.per_item = true;
        let _ = monitor(&server, ItemLimits::default(), 2500).await;
        assert_eq!(server.counts(), vec![1000, 1000, 498]);
    }

    #[tokio::test]
    async fn a_call_limit_is_learned_from_too_many_operations() {
        let mut server = FakeServer::new(usize::MAX);
        server.per_call = 300;
        let (group, _, _) = monitor(&server, ItemLimits::default(), 2500).await;
        assert_eq!(server.counts(), vec![2498]);
        assert_eq!(group.limits().per_call, 250);
    }

    #[tokio::test]
    async fn a_server_out_of_subscriptions_refuses_only_the_rest() {
        let mut server = FakeServer::new(1000);
        server.max_subscriptions = 2;
        let feed = Arc::new(Feed::default());
        let mut group = Subscriptions::create_with(&server, settings(), feed, ANNOUNCED)
            .await
            .unwrap();
        let results = group.monitor_with(&server, requests(2500)).await;
        let refused: Vec<usize> = results
            .iter()
            .enumerate()
            .filter(|(_, r)| r.status_code == StatusCode::BadTooManySubscriptions)
            .map(|(n, _)| n)
            .collect();
        assert_eq!(server.counts(), vec![1000, 1000]);
        assert_eq!(refused.first(), Some(&2002));
        assert_eq!(refused.len(), 498);
    }

    #[tokio::test]
    async fn an_empty_subscription_that_refuses_one_item_gives_up() {
        let server = FakeServer::new(0);
        let feed = Arc::new(Feed::default());
        let mut group =
            Subscriptions::create_with(&server, settings(), feed, ItemLimits::default())
                .await
                .unwrap();
        let results = group.monitor_with(&server, requests(5)).await;
        assert!(
            results
                .iter()
                .all(|r| r.status_code == StatusCode::BadTooManyMonitoredItems)
        );
        assert_eq!(group.items(), 0);
        assert_eq!(
            server.counts(),
            vec![0],
            "no subscription opened for nothing"
        );
    }

    #[tokio::test]
    async fn more_items_later_fill_the_newest_subscription_first() {
        let server = FakeServer::new(1000);
        let feed = Arc::new(Feed::default());
        let mut group = Subscriptions::create_with(&server, settings(), feed, ANNOUNCED)
            .await
            .unwrap();
        group.monitor_with(&server, requests(1500)).await;
        group.monitor_with(&server, requests(600)).await;
        assert_eq!(server.counts(), vec![1000, 1000, 99]);
    }

    #[tokio::test]
    async fn the_feed_closes_when_every_subscription_is_deleted() {
        let server = FakeServer::new(1000);
        let (mut group, feed, _) = monitor(&server, ANNOUNCED, 2500).await;
        server.delete_subscriptions(&[1]).await.unwrap();
        assert!(!feed.is_closed(), "two subscriptions still feed it");
        group.delete_with(&server).await.unwrap();
        assert!(feed.is_closed());
        assert_eq!(server.counts(), Vec::<usize>::new());
    }
}
