//! Reads an OPC UA server: signs in on the endpoint matching the spec's security policy and mode
//! (anonymous, user name or user certificate), monitors the spec's variables in one subscription
//! (split over as many server subscriptions as the server's per-subscription limit needs),
//! and on the app's request browses the address space, reads a node's attributes, monitors more
//! variables, writes typed values and calls methods.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mt_opcua::ingest::{DataValue, Feed};
use mt_opcua::{OpcUaConfig, OpcUaProtocolClient, UaQuality, UaValue, UserIdentity};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use vt_protocol::{
    Direction, LogLevel, OpcuaArgument, OpcuaAttribute, OpcuaAuth, OpcuaBrowseNode,
    OpcuaClientSpec, OpcuaEvent, OpcuaMethodInfo, OpcuaNode, OpcuaNodeAddresses, OpcuaNodeClass,
    OpcuaRequest, OpcuaScalar, PointInfo, PointText, Quality, Reading, SessionState, Stats,
    ValueFrame, opcua_host_port, opcua_writable_type, parse_opcua_value,
};

use super::{clock, traffic};
use crate::Control;
use crate::emit::{Emitter, now_ms};

/// Values reach the app at most this often, however fast the server publishes.
const FLUSH: Duration = Duration::from_millis(100);
/// How often the client checks that its connection is still up.
const HEALTH: Duration = Duration::from_secs(1);
/// Longest a connection attempt (discovery, secure channel, session) may take.
const CONNECT_WAIT: Duration = Duration::from_secs(15);
/// Longest one request (browse, read, monitor, write, call) may take before it is answered with
/// an error, so a stalled server never freezes the session.
const REQUEST_WAIT: Duration = Duration::from_secs(10);
const MAX_BACKOFF: Duration = Duration::from_secs(10);
/// A subscription silent this long is backed up by a direct read of the values.
const QUIET: Duration = Duration::from_secs(3);
/// Fastest publishing interval the engine asks for.
pub(crate) const MIN_PUBLISHING_MS: u32 = 50;

/// A monitored variable.
struct Point {
    node_id: String,
    data_type: String,
    info: PointInfo,
}

/// A server the client signed in to and what it monitors there.
struct Link {
    client: OpcUaProtocolClient,
    subscription: u32,
    /// The subscription's data changes, by client handle.
    feed: Arc<Feed>,
    /// The point of each client handle - 1 (`None`: the server refused the item).
    by_handle: Vec<Option<usize>>,
    points: Vec<Point>,
    by_node: HashMap<String, usize>,
    /// The server's NamespaceArray at sign-in: `nsu=` ids and browse paths were resolved against
    /// it, so a change means they must be resolved again.
    namespaces: Vec<String>,
}

/// The latest data change of a point.
#[derive(Clone, Default)]
struct PointState {
    number: Option<f64>,
    text: String,
    quality: Option<UaQuality>,
    status: String,
    source_ms: u64,
    /// A data change whose text is made only when the app is sent it (most changes of a fast
    /// point are replaced before that).
    raw: Option<DataValue>,
}

impl PointState {
    /// The point's latest data change, as it came: number and quality now, text when sent.
    fn set(&mut self, value: DataValue) {
        let (number, quality) = mt_opcua::change_number(&value);
        self.number = number;
        self.quality = Some(quality);
        self.raw = Some(value);
    }

    /// Make the text of a data change kept raw.
    fn format(&mut self) {
        if let Some(raw) = self.raw.take() {
            let value = mt_opcua::ua_value(String::new(), &raw);
            self.text = value.text;
            self.status = value.status;
            self.source_ms = value.source_ms;
        }
    }

    fn from_read(value: UaValue) -> Self {
        Self {
            number: value.number,
            text: value.text,
            quality: Some(value.quality),
            status: value.status,
            source_ms: value.source_ms,
            raw: None,
        }
    }

    fn reading(&self) -> Reading {
        match (self.quality, self.number) {
            (Some(UaQuality::Good | UaQuality::Uncertain), Some(value)) if value.is_finite() => {
                Reading {
                    value,
                    raw: [0; 4],
                    raw_len: 0,
                    quality: Quality::Good,
                }
            }
            // Text and other non-numbers: the value is in the payload.
            (Some(UaQuality::Good | UaQuality::Uncertain), None) => Reading {
                value: f64::NAN,
                raw: [0; 4],
                raw_len: 0,
                quality: Quality::Good,
            },
            _ => Reading::bad(),
        }
    }

    /// The value, its status and source time, for the inspector.
    fn payload(&self) -> String {
        let mut text = format!("{}\n{}", self.text, self.status);
        if self.source_ms > 0 {
            text.push_str(&format!(" · source {} UTC", clock(self.source_ms)));
        }
        text
    }
}

pub(crate) async fn run(
    spec: OpcuaClientSpec,
    mut control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    super::init_pki();
    if opcua_host_port(&spec.endpoint).is_none() {
        let message = format!(
            "“{}” is not an OPC UA endpoint (opc.tcp://host:port)",
            spec.endpoint
        );
        out.log(LogLevel::Error, message.clone());
        out.state(SessionState::Closed {
            error: Some(message),
        });
        return;
    }
    let mut wanted: Vec<OpcuaNode> = spec.nodes.clone();
    let mut stats = Stats::default();
    let mut attempt: u32 = 0;
    // The client's certificate, made before the connect wait starts: a new key can take longer
    // than the wait.
    out.state(SessionState::Connecting);
    let prepared = tokio::select! {
        prepared = OpcUaProtocolClient::prepare_certificate() => prepared,
        () = until_closed(&mut control, out) => {
            out.state(SessionState::Closed { error: None });
            return;
        }
    };
    if let Err(error) = prepared {
        out.log(LogLevel::Error, error.clone());
        out.state(SessionState::Closed { error: Some(error) });
        return;
    }

    'session: loop {
        out.state(SessionState::Connecting);
        let connected = tokio::select! {
            result = tokio::time::timeout(CONNECT_WAIT, connect(&spec, out, &mut stats)) => {
                result.unwrap_or_else(|_| Err(format!("{} did not answer within 15 s", spec.endpoint)))
            }
            () = until_closed(&mut control, out) => break 'session,
        };
        let mut link = match connected {
            Ok(link) => link,
            Err(error) if refused(&error) => {
                // Retrying cannot fix a refused identity or a security setting the server lacks.
                out.log(LogLevel::Error, error.clone());
                out.state(SessionState::Closed { error: Some(error) });
                return;
            }
            Err(error) => {
                attempt += 1;
                stats.errors += 1;
                out.log(LogLevel::Error, error.clone());
                out.stats(stats);
                if !retry(&mut control, attempt, &error, out).await {
                    break 'session;
                }
                continue 'session;
            }
        };
        let Ok((points, results)) = tokio::time::timeout(
            add_wait(wanted.len()),
            add(&mut link, &wanted, spec.sampling_ms, out),
        )
        .await
        else {
            let error = format!(
                "{} did not describe the variables within {} s",
                spec.endpoint,
                add_wait(wanted.len()).as_secs()
            );
            stats.errors += 1;
            out.log(LogLevel::Error, error.clone());
            link.client.close().await;
            attempt += 1;
            if !retry(&mut control, attempt, &error, out).await {
                break 'session;
            }
            continue 'session;
        };
        // Variables the server no longer has stay saved, but are not points of this run.
        out.points(points);
        if results.iter().any(|(_, result)| result.is_err()) {
            out.opcua(OpcuaEvent::Monitored(results));
        }
        out.state(SessionState::Connected);
        let mut states = vec![PointState::default(); link.points.len()];
        let mut dirty = vec![false; link.points.len()];
        // The first values are read, not made up: a point with no value yet would read as Bad
        // until the subscription's first publish, which a busy server sends late.
        let mut changed = initial_read(&link, &mut states, &mut dirty, out).await;
        if link.points.is_empty() {
            out.values(frame(&states, 0));
        }
        out.stats(stats);

        let mut flush = tokio::time::interval(FLUSH);
        flush.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut health = tokio::time::interval(HEALTH);
        health.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // When the subscription has been quiet, values are read directly now and then, so a
        // change the subscription did not deliver still shows.
        let mut last_heard = Instant::now();
        let feed = link.feed.clone();
        let mut batch: Vec<(u32, DataValue)> = Vec::new();
        // Data changes received, including those a newer change of the same point replaced before
        // this loop took them (the table shows only the newest).
        let mut counted = feed.received();
        loop {
            tokio::select! {
                () = feed.changed() => {
                    // Every change of every publish response since the last wake-up, at most one
                    // per point, filed by client handle.
                    feed.take(&mut batch);
                    tracing::trace!(changes = batch.len(), "data changes");
                    let received = feed.received();
                    stats.frames += received - counted;
                    counted = received;
                    if !batch.is_empty() {
                        last_heard = Instant::now();
                    }
                    for (handle, value) in batch.drain(..) {
                        if let Some(index) = link.by_handle.get(handle as usize).copied().flatten()
                            && let Some(state) = states.get_mut(index)
                        {
                            state.set(value);
                            dirty[index] = true;
                            changed = true;
                        }
                    }
                }
                _ = flush.tick(), if changed => {
                    changed = false;
                    stats.polls += 1;
                    out.values(frame(&states, stats.last_latency_us));
                    let texts: Vec<PointText> = dirty
                        .iter_mut()
                        .enumerate()
                        .filter(|(_, dirty)| **dirty)
                        .map(|(index, dirty)| {
                            *dirty = false;
                            states[index].format();
                            PointText {
                                point: u32::try_from(index).unwrap_or(u32::MAX),
                                text: states[index].payload(),
                            }
                        })
                        .collect();
                    out.payloads(texts);
                    out.stats(stats);
                }
                _ = health.tick() => {
                    tracing::trace!("health tick");
                    if !link.client.is_alive() {
                        let error = format!("Lost the session with {}", spec.endpoint);
                        stats.errors += 1;
                        out.log(LogLevel::Error, error.clone());
                        out.values(ValueFrame {
                            at_ms: now_ms(),
                            latency_us: 0,
                            readings: vec![Reading::bad(); states.len()],
                        });
                        out.stats(stats);
                        link.client.close().await;
                        attempt = 1;
                        if !retry(&mut control, attempt, &error, out).await {
                            break 'session;
                        }
                        continue 'session;
                    }
                    // The stack can reconnect to a restarted server by itself, keeping the node
                    // ids resolved before. A server that numbers its namespaces differently now
                    // gets a new sign-in, which resolves `nsu=` ids and browse paths again.
                    if wanted.iter().any(|node| mt_opcua::address::is_portable(&node.node_id))
                        && let Ok(Ok(now)) =
                            tokio::time::timeout(REQUEST_WAIT, link.client.namespace_uris()).await
                        && !link.namespaces.is_empty()
                        && now != link.namespaces
                    {
                        let error = format!(
                            "{} numbers its namespaces differently now; signing in again to find the nodes",
                            spec.endpoint
                        );
                        out.log(LogLevel::Warn, error.clone());
                        out.values(ValueFrame {
                            at_ms: now_ms(),
                            latency_us: 0,
                            readings: vec![Reading::bad(); states.len()],
                        });
                        link.client.close().await;
                        attempt = 1;
                        if !retry(&mut control, attempt, &error, out).await {
                            break 'session;
                        }
                        continue 'session;
                    }
                    if !link.points.is_empty() && last_heard.elapsed() >= QUIET {
                        tracing::trace!("reading the values directly");
                        last_heard = Instant::now();
                        let ids: Vec<String> = link.points.iter().map(|point| point.node_id.clone()).collect();
                        let read = match tokio::time::timeout(REQUEST_WAIT, link.client.read_values(&ids)).await {
                            Ok(Ok(read)) => read,
                            Ok(Err(error)) => {
                                out.log(LogLevel::Warn, format!("Reading the values directly failed: {error}"));
                                Vec::new()
                            }
                            Err(_) => {
                                // A session that answers nothing is as good as lost: start over.
                                let error = format!("{} stopped answering", spec.endpoint);
                                stats.errors += 1;
                                out.log(LogLevel::Error, error.clone());
                                out.values(ValueFrame {
                                    at_ms: now_ms(),
                                    latency_us: 0,
                                    readings: vec![Reading::bad(); states.len()],
                                });
                                out.stats(stats);
                                link.client.close().await;
                                attempt = 1;
                                if !retry(&mut control, attempt, &error, out).await {
                                    break 'session;
                                }
                                continue 'session;
                            }
                        };
                        tracing::trace!(count = read.len(), "read the values directly");
                        let before = changed;
                        {
                            for (index, value) in read.into_iter().enumerate() {
                                let fresh = PointState::from_read(value);
                                let Some(state) = states.get_mut(index) else {
                                    continue;
                                };
                                state.format();
                                if state.number != fresh.number
                                    || state.text != fresh.text
                                    || state.quality != fresh.quality
                                {
                                    *state = fresh;
                                    dirty[index] = true;
                                    changed = true;
                                }
                            }
                        }
                        if changed && !before {
                            out.log(LogLevel::Info, "The subscription was quiet; read the values directly");
                        }
                    }
                }
                command = control.recv() => match command {
                    None | Some(Control::Close) => {
                        link.client.close().await;
                        break 'session;
                    }
                    Some(Control::Write { point, value }) => {
                        let text = match link.points.get(usize::try_from(point).unwrap_or(usize::MAX)) {
                            Some(found) if found.info.boolean => (value != 0.0).to_string(),
                            _ => value.to_string(),
                        };
                        let wrote = tokio::time::timeout(REQUEST_WAIT, write(&link, point, &text, out, &mut stats)).await;
                        if wrote.is_err() {
                            stats.errors += 1;
                            out.log(LogLevel::Warn, "The write got no answer within 10 s");
                            out.written(point, Err("No answer within 10 s".into()));
                        }
                        out.stats(stats);
                    }
                    Some(Control::Opcua(request)) => {
                        tracing::trace!(?request, "request");
                        let asked = request.clone();
                        let handled = tokio::time::timeout(
                            REQUEST_WAIT,
                            handle(&mut link, &spec, &mut wanted, request, out, &mut stats),
                        )
                        .await;
                        tracing::trace!(answered = handled.is_ok(), "request done");
                        let added = handled.unwrap_or_else(|_| {
                            stats.errors += 1;
                            out.log(LogLevel::Warn, format!("No answer within 10 s to {asked:?}"));
                            refuse(asked, "No answer within 10 s", out);
                            0
                        });
                        if added > 0 {
                            states.resize(link.points.len(), PointState::default());
                            dirty.resize(link.points.len(), false);
                        }
                        out.stats(stats);
                    }
                    // Clients serve nothing, so there is nothing to hold.
                    Some(_) => {}
                },
            }
        }
    }
    out.stats(stats);
    out.state(SessionState::Closed { error: None });
}

/// Report a lost server and wait before the next attempt. Returns `false` when the app closed the
/// session while waiting.
async fn retry(
    control: &mut mpsc::UnboundedReceiver<Control>,
    attempt: u32,
    reason: &str,
    out: &Emitter,
) -> bool {
    let exponent = attempt.saturating_sub(1).min(5);
    let wait = (Duration::from_millis(500) * 2u32.pow(exponent)).min(MAX_BACKOFF);
    out.state(SessionState::Reconnecting {
        attempt,
        retry_in_ms: u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
        reason: reason.to_owned(),
    });
    tokio::select! {
        () = tokio::time::sleep(wait) => true,
        () = until_closed(control, out) => false,
    }
}

/// Wait for the app to close the session while there is no server, answering what it asks.
async fn until_closed(control: &mut mpsc::UnboundedReceiver<Control>, out: &Emitter) {
    loop {
        match control.recv().await {
            None | Some(Control::Close) => return,
            Some(Control::Write { point, .. }) => out.written(point, Err("Not connected".into())),
            Some(Control::Opcua(request)) => refuse(request, "Not connected", out),
            Some(_) => {}
        }
    }
}

/// Answer a request that cannot be served now, so the app stops waiting for it.
fn refuse(request: OpcuaRequest, reason: &str, out: &Emitter) {
    let reason = reason.to_owned();
    match request {
        OpcuaRequest::Browse { node_id } => out.opcua(OpcuaEvent::Children {
            parent: node_id,
            result: Err(reason),
        }),
        OpcuaRequest::Attributes { node_id } => out.opcua(OpcuaEvent::Attributes {
            node_id,
            result: Err(reason),
        }),
        OpcuaRequest::Monitor { nodes } => out.opcua(OpcuaEvent::Monitored(
            nodes
                .into_iter()
                .map(|node| (node.node_id, Err(reason.clone())))
                .collect(),
        )),
        OpcuaRequest::Write { point, .. } => out.written(point, Err(reason)),
        OpcuaRequest::Method { method_id } => out.opcua(OpcuaEvent::Method {
            method_id,
            result: Err(reason),
        }),
        OpcuaRequest::Call { method_id, .. } => out.opcua(OpcuaEvent::Called {
            method_id,
            result: Err(reason),
        }),
        OpcuaRequest::Addresses { node_id } => out.opcua(OpcuaEvent::Addresses {
            node_id,
            result: Err(reason),
        }),
        OpcuaRequest::Endpoints { .. } => {}
    }
}

/// Whether a connection failed because the server refused who or how the client signs in, which
/// another attempt cannot change.
fn refused(error: &str) -> bool {
    [
        "BadIdentityTokenRejected",
        "BadIdentityTokenInvalid",
        "BadUserAccessDenied",
        "BadSecurityPolicyRejected",
        "BadCertificateInvalid",
        "Cannot use the user certificate",
    ]
    .iter()
    .any(|status| error.contains(status))
}

fn latency(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX)
}

/// Who the spec signs in as.
pub(super) fn identity(spec: &OpcuaClientSpec) -> UserIdentity {
    match &spec.auth {
        OpcuaAuth::Anonymous => UserIdentity::Anonymous,
        OpcuaAuth::UserName { username, password } => UserIdentity::UserName {
            user: username.clone(),
            password: password.clone(),
        },
        OpcuaAuth::Certificate {
            certificate,
            private_key,
        } => UserIdentity::Certificate {
            certificate: PathBuf::from(certificate),
            private_key: PathBuf::from(private_key),
        },
    }
}

/// The endpoint, security policy and mode the spec connects with.
pub(super) fn config(spec: &OpcuaClientSpec) -> OpcUaConfig {
    OpcUaConfig {
        endpoint_url: spec.endpoint.trim().to_owned(),
        security_policy: spec.policy.name().to_owned(),
        security_mode: spec.mode.key().to_owned(),
        username: None,
        password: None,
        poll_interval_ms: u64::from(spec.publishing_ms),
    }
}

/// Sign in and create the subscription the points are monitored in.
async fn connect(spec: &OpcuaClientSpec, out: &Emitter, stats: &mut Stats) -> Result<Link, String> {
    let identity = identity(spec);
    let config = config(spec);
    out.traffic(vec![traffic(
        Direction::Tx,
        "Connect",
        format!(
            "{} · {} · {} · {}",
            spec.endpoint,
            spec.policy.name(),
            spec.mode.name(),
            spec.auth.label()
        ),
    )]);
    let started = Instant::now();
    let mut client = OpcUaProtocolClient::new();
    client.connect_as(config, &identity).await?;
    stats.last_latency_us = latency(started);
    out.traffic(vec![traffic(
        Direction::Rx,
        "Session active",
        "GetEndpoints · OpenSecureChannel · CreateSession · ActivateSession",
    )]);
    out.log(
        LogLevel::Info,
        format!(
            "Signed in to {} ({} / {}, {})",
            spec.endpoint,
            spec.policy.name(),
            spec.mode.name(),
            spec.auth.label().to_lowercase()
        ),
    );
    let namespaces = client.namespace_uris().await.unwrap_or_default();
    if !namespaces.is_empty() {
        out.log(
            LogLevel::Info,
            format!(
                "Namespaces: {}",
                namespaces
                    .iter()
                    .enumerate()
                    .map(|(index, uri)| format!("{index} {uri}"))
                    .collect::<Vec<_>>()
                    .join(" · ")
            ),
        );
    }
    let publishing = spec.publishing_ms.max(MIN_PUBLISHING_MS);
    let (subscription, feed) = client.subscribe_feed(publishing).await?;
    out.traffic(vec![traffic(
        Direction::Tx,
        "CreateSubscription",
        format!("publishing every {publishing} ms · subscription {subscription}"),
    )]);
    Ok(Link {
        client,
        subscription,
        feed,
        by_handle: Vec::new(),
        points: Vec::new(),
        by_node: HashMap::new(),
        namespaces,
    })
}

/// Describe and monitor `nodes`; the ones the server takes become points after those the link
/// has. Returns their points and each node's outcome.
/// How long describing and monitoring `nodes` variables may take: the request wait, plus a second
/// for every thousand (they go in calls of at most a thousand).
fn add_wait(nodes: usize) -> Duration {
    REQUEST_WAIT + Duration::from_secs(u64::try_from(nodes / 1000).unwrap_or(u64::MAX))
}

async fn add(
    link: &mut Link,
    nodes: &[OpcuaNode],
    sampling_ms: u32,
    out: &Emitter,
) -> (Vec<PointInfo>, Vec<(String, Result<(), String>)>) {
    if nodes.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let typed: Vec<String> = nodes
        .iter()
        .map(|node| node.node_id.trim().to_owned())
        .collect();
    // `nsu=` ids and browse paths become the server's node ids now, on every connect: the
    // namespace order of this server (or of this start of it) decides the `ns=` index.
    let resolved: Vec<Result<String, String>> = if typed
        .iter()
        .any(|text| mt_opcua::address::is_portable(text))
    {
        let portable = typed
            .iter()
            .filter(|text| mt_opcua::address::is_portable(text))
            .count();
        out.traffic(vec![traffic(
            Direction::Tx,
            "TranslateBrowsePathsToNodeIds",
            format!(
                "NamespaceArray and {portable} address{} by namespace URI or browse path",
                if portable == 1 { "" } else { "es" }
            ),
        )]);
        match link.client.resolve_addresses(&typed).await {
            Ok(resolved) => resolved,
            Err(error) => vec![Err(error); typed.len()],
        }
    } else {
        typed.iter().cloned().map(Ok).collect()
    };
    for (text, result) in typed.iter().zip(&resolved) {
        if let Ok(id) = result
            && mt_opcua::address::is_portable(text)
        {
            out.log(LogLevel::Info, format!("{text} is {id} on this server"));
        }
    }
    let mut results = Vec::new();
    let mut asked: Vec<&OpcuaNode> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    for (node, result) in nodes.iter().zip(resolved) {
        match result {
            Ok(id) => {
                asked.push(node);
                ids.push(id);
            }
            Err(error) => results.push((node.node_id.clone(), Err(error))),
        }
    }
    if ids.is_empty() {
        report_refusals(&results, out);
        return (Vec::new(), results);
    }
    out.traffic(vec![traffic(
        Direction::Tx,
        "Read",
        format!(
            "NodeClass, DisplayName, DataType, UserAccessLevel, EngineeringUnits of {} node{}",
            ids.len(),
            if ids.len() == 1 { "" } else { "s" }
        ),
    )]);
    let described = match link.client.describe_variables(&ids).await {
        Ok(described) => described,
        Err(error) => {
            out.log(LogLevel::Error, error.clone());
            results.extend(
                asked
                    .iter()
                    .map(|node| (node.node_id.clone(), Err(error.clone()))),
            );
            return (Vec::new(), results);
        }
    };
    let mut fresh: Vec<(&OpcuaNode, mt_opcua::VariableInfo)> = Vec::new();
    for (node, info) in asked.into_iter().zip(described) {
        match info {
            Ok(info)
                if link.by_node.contains_key(&info.node_id)
                    || fresh.iter().any(|(_, other)| other.node_id == info.node_id) =>
            {
                results.push((node.node_id.clone(), Err("Already a point".to_owned())));
            }
            Ok(info) => fresh.push((node, info)),
            Err(error) => results.push((node.node_id.clone(), Err(error))),
        }
    }
    if fresh.is_empty() {
        report_refusals(&results, out);
        in_order(&mut results, nodes);
        return (Vec::new(), results);
    }
    // A client handle of its own for every item; `by_handle` maps it to the item's point.
    let first = link.by_handle.len();
    let items: Vec<(String, f64, u32)> = fresh
        .iter()
        .enumerate()
        .map(|(offset, (_, info))| {
            let handle = u32::try_from(first + offset + 1).unwrap_or(u32::MAX);
            (info.node_id.clone(), f64::from(sampling_ms), handle)
        })
        .collect();
    out.traffic(vec![traffic(
        Direction::Tx,
        "CreateMonitoredItems",
        format!("{} items · sampling every {sampling_ms} ms", items.len()),
    )]);
    let monitored = match link.client.monitor(link.subscription, &items).await {
        Ok(monitored) => monitored,
        Err(error) => vec![Err(error); items.len()],
    };
    let mut added = Vec::new();
    for ((node, info), outcome) in fresh.into_iter().zip(monitored) {
        link.by_handle
            .push(outcome.is_ok().then_some(link.points.len()));
        match outcome {
            Ok(_revised_sampling) => {
                let id = link.points.len();
                let point = PointInfo {
                    id: u32::try_from(id).unwrap_or(u32::MAX),
                    name: [node.name.trim(), info.display_name.as_str()]
                        .into_iter()
                        .find(|name| !name.is_empty())
                        .unwrap_or(info.node_id.as_str())
                        .to_owned(),
                    // The address as the user gave it: an `nsu=` id or browse path stays one,
                    // so the connection keeps it and finds the node again on another server.
                    address: if mt_opcua::address::is_portable(&node.node_id) {
                        node.node_id.trim().to_owned()
                    } else {
                        info.node_id.clone()
                    },
                    data_type: if info.data_type.is_empty() {
                        "Unknown".to_owned()
                    } else {
                        info.data_type.clone()
                    },
                    unit: info.unit.clone(),
                    writable: info.writable && opcua_writable_type(&info.data_type),
                    boolean: info.data_type == "Boolean",
                    states: Vec::new(),
                };
                link.by_node.insert(info.node_id.clone(), id);
                link.points.push(Point {
                    node_id: info.node_id,
                    data_type: info.data_type,
                    info: point.clone(),
                });
                added.push(point);
                results.push((node.node_id.clone(), Ok(())));
            }
            Err(error) => results.push((node.node_id.clone(), Err(error))),
        }
    }
    let refused = results.iter().filter(|(_, result)| result.is_err()).count();
    // The server's limit of items per subscription splits them over more subscriptions.
    let parts = link
        .client
        .subscription_parts(link.subscription)
        .unwrap_or_default();
    let split = if parts.len() > 1 {
        format!(
            " · {} subscriptions ({} items)",
            parts.len(),
            parts
                .iter()
                .map(|(_, items)| items.to_string())
                .collect::<Vec<_>>()
                .join(" + ")
        )
    } else {
        String::new()
    };
    out.traffic(vec![traffic(
        Direction::Rx,
        "CreateMonitoredItemsResponse",
        format!("{} monitored · {refused} refused{split}", added.len()),
    )]);
    report_refusals(&results, out);
    in_order(&mut results, nodes);
    (added, results)
}

/// Put each node's outcome in the order the nodes were asked for.
fn in_order(results: &mut [(String, Result<(), String>)], nodes: &[OpcuaNode]) {
    results.sort_by_key(|(id, _)| {
        nodes
            .iter()
            .position(|node| node.node_id == *id)
            .unwrap_or(usize::MAX)
    });
}

fn report_refusals(results: &[(String, Result<(), String>)], out: &Emitter) {
    for (node_id, result) in results {
        if let Err(error) = result {
            out.log(LogLevel::Warn, format!("Not monitoring {node_id}: {error}"));
        }
    }
}

/// Read the points' values once, right after they are monitored, into `states`. Returns whether
/// it read them; when the read fails, the points wait for the subscription's first publish.
async fn initial_read(
    link: &Link,
    states: &mut [PointState],
    dirty: &mut [bool],
    out: &Emitter,
) -> bool {
    if link.points.is_empty() {
        return false;
    }
    let ids: Vec<String> = link
        .points
        .iter()
        .map(|point| point.node_id.clone())
        .collect();
    match tokio::time::timeout(REQUEST_WAIT, link.client.read_values(&ids)).await {
        Ok(Ok(read)) => {
            for ((state, dirty), value) in states.iter_mut().zip(dirty.iter_mut()).zip(read) {
                *state = PointState::from_read(value);
                *dirty = true;
            }
            true
        }
        Ok(Err(error)) => {
            out.log(
                LogLevel::Warn,
                format!("Reading the first values failed: {error}"),
            );
            false
        }
        Err(_) => false,
    }
}

fn frame(states: &[PointState], latency_us: u32) -> ValueFrame {
    ValueFrame {
        at_ms: now_ms(),
        latency_us,
        readings: states.iter().map(PointState::reading).collect(),
    }
}

fn scalar_json(value: OpcuaScalar) -> serde_json::Value {
    match value {
        OpcuaScalar::Boolean(on) => serde_json::Value::Bool(on),
        OpcuaScalar::Int(n) => serde_json::json!(n),
        OpcuaScalar::UInt(n) => serde_json::json!(n),
        OpcuaScalar::Float(n) => serde_json::json!(n),
        OpcuaScalar::Text(text) => serde_json::Value::String(text),
    }
}

/// Write `text`, parsed as the point's data type, and report the outcome.
async fn write(link: &Link, point: u32, text: &str, out: &Emitter, stats: &mut Stats) {
    let Some(target) = link
        .points
        .get(usize::try_from(point).unwrap_or(usize::MAX))
    else {
        out.written(point, Err(format!("No point {point}")));
        return;
    };
    if !target.info.writable {
        out.written(
            point,
            Err(format!("{} is read-only for this user", target.info.name)),
        );
        return;
    }
    let value = match parse_opcua_value(&target.data_type, text) {
        Ok(value) => scalar_json(value),
        Err(error) => {
            out.written(point, Err(error));
            return;
        }
    };
    out.traffic(vec![traffic(
        Direction::Tx,
        "Write",
        format!("{} = {value} ({})", target.node_id, target.data_type),
    )]);
    let started = Instant::now();
    let result = link
        .client
        .write_value(&target.node_id, &target.data_type, &value)
        .await;
    stats.last_latency_us = latency(started);
    out.traffic(vec![traffic(
        Direction::Rx,
        "WriteResponse",
        match &result {
            Ok(()) => "Good".to_owned(),
            Err(error) => error.clone(),
        },
    )]);
    match &result {
        Ok(()) => out.log(
            LogLevel::Info,
            format!("Wrote {} = {value}", target.info.name),
        ),
        Err(error) => {
            stats.errors += 1;
            out.log(LogLevel::Warn, format!("{}: {error}", target.info.name));
        }
    }
    out.written(point, result);
}

/// Serve one request of the app. Returns how many points joined.
async fn handle(
    link: &mut Link,
    spec: &OpcuaClientSpec,
    wanted: &mut Vec<OpcuaNode>,
    request: OpcuaRequest,
    out: &Emitter,
    stats: &mut Stats,
) -> usize {
    match request {
        OpcuaRequest::Browse { node_id } => {
            out.traffic(vec![traffic(Direction::Tx, "Browse", node_id.clone())]);
            let started = Instant::now();
            // `nsu=` ids and browse paths name the parent too.
            let parent = if mt_opcua::address::is_portable(&node_id) {
                match link
                    .client
                    .resolve_addresses(std::slice::from_ref(&node_id))
                    .await
                {
                    Ok(mut resolved) => resolved.pop().unwrap_or_else(|| Err("No result".into())),
                    Err(error) => Err(error),
                }
            } else {
                Ok(node_id.clone())
            };
            let result = match parent {
                Ok(parent) => link.client.browse_level(&parent).await,
                Err(error) => Err(error),
            };
            let result = result.map(|children| {
                children
                    .into_iter()
                    .map(|child| OpcuaBrowseNode {
                        node_id: child.node_id,
                        browse_name: child.browse_name,
                        display_name: child.display_name,
                        class: OpcuaNodeClass::from_name(&child.node_class),
                        data_type: child.data_type,
                        has_children: child.has_children,
                    })
                    .collect::<Vec<_>>()
            });
            stats.last_latency_us = latency(started);
            out.traffic(vec![traffic(
                Direction::Rx,
                "BrowseResponse",
                match &result {
                    Ok(children) => format!("{} references", children.len()),
                    Err(error) => error.clone(),
                },
            )]);
            if let Err(error) = &result {
                stats.errors += 1;
                out.log(LogLevel::Warn, format!("Browse {node_id}: {error}"));
            }
            out.opcua(OpcuaEvent::Children {
                parent: node_id,
                result,
            });
            0
        }
        OpcuaRequest::Attributes { node_id } => {
            out.traffic(vec![traffic(
                Direction::Tx,
                "Read",
                format!("attributes of {node_id}"),
            )]);
            let result = link.client.read_attributes(&node_id).await.map(|read| {
                read.into_iter()
                    .map(|attribute| OpcuaAttribute {
                        value: attribute_text(&attribute.attribute, &attribute.value),
                        name: attribute.attribute,
                        status: attribute.status,
                    })
                    .collect::<Vec<_>>()
            });
            out.traffic(vec![traffic(
                Direction::Rx,
                "ReadResponse",
                match &result {
                    Ok(attributes) => format!("{} attributes", attributes.len()),
                    Err(error) => error.clone(),
                },
            )]);
            out.opcua(OpcuaEvent::Attributes { node_id, result });
            0
        }
        OpcuaRequest::Monitor { nodes } => {
            let (added, results) = add(link, &nodes, spec.sampling_ms, out).await;
            for node in &nodes {
                let accepted = results
                    .iter()
                    .any(|(id, result)| id == &node.node_id && result.is_ok());
                if accepted {
                    wanted.push(node.clone());
                }
            }
            let count = added.len();
            if count > 0 {
                out.log(
                    LogLevel::Info,
                    format!(
                        "Monitoring {count} more variable{}",
                        if count == 1 { "" } else { "s" }
                    ),
                );
                out.points_added(added);
            }
            out.opcua(OpcuaEvent::Monitored(results));
            count
        }
        OpcuaRequest::Write { point, text } => {
            write(link, point, &text, out, stats).await;
            0
        }
        OpcuaRequest::Method { method_id } => {
            let result = link
                .client
                .method_arguments(&method_id)
                .await
                .map(|(inputs, outputs)| OpcuaMethodInfo {
                    inputs: inputs.into_iter().map(argument).collect(),
                    outputs: outputs.into_iter().map(argument).collect(),
                });
            out.opcua(OpcuaEvent::Method { method_id, result });
            0
        }
        OpcuaRequest::Call {
            object_id,
            method_id,
            arguments,
        } => {
            out.traffic(vec![traffic(
                Direction::Tx,
                "Call",
                format!("{method_id}({})", arguments.join(", ")),
            )]);
            let started = Instant::now();
            let result = call(link, &object_id, &method_id, &arguments).await;
            stats.last_latency_us = latency(started);
            out.traffic(vec![traffic(
                Direction::Rx,
                "CallResponse",
                match &result {
                    Ok(outputs) => format!("Good → {}", outputs.join(", ")),
                    Err(error) => error.clone(),
                },
            )]);
            match &result {
                Ok(outputs) => out.log(
                    LogLevel::Info,
                    format!("Called {method_id} → {}", outputs.join(", ")),
                ),
                Err(error) => {
                    stats.errors += 1;
                    out.log(LogLevel::Warn, format!("Call {method_id}: {error}"));
                }
            }
            out.opcua(OpcuaEvent::Called { method_id, result });
            0
        }
        OpcuaRequest::Addresses { node_id } => {
            let result =
                link.client
                    .node_addresses(&node_id)
                    .await
                    .map(|found| OpcuaNodeAddresses {
                        node_id: found.node_id,
                        node_id_nsu: found.node_id_nsu,
                        browse_path: found.browse_path,
                        browse_path_nsu: found.browse_path_nsu,
                    });
            out.opcua(OpcuaEvent::Addresses { node_id, result });
            0
        }
        // Discovery needs no session: the engine answers it.
        OpcuaRequest::Endpoints { .. } => 0,
    }
}

fn argument(argument: mt_opcua::ArgumentInfo) -> OpcuaArgument {
    OpcuaArgument {
        name: argument.name,
        data_type: argument.data_type,
        description: argument.description,
    }
}

/// Type each argument by the method's definition and call it.
async fn call(
    link: &Link,
    object_id: &str,
    method_id: &str,
    arguments: &[String],
) -> Result<Vec<String>, String> {
    let (inputs, _) = link.client.method_arguments(method_id).await?;
    if inputs.len() != arguments.len() {
        return Err(format!(
            "The method takes {} argument{}, not {}",
            inputs.len(),
            if inputs.len() == 1 { "" } else { "s" },
            arguments.len()
        ));
    }
    let typed = inputs
        .iter()
        .zip(arguments)
        .map(|(input, text)| {
            parse_opcua_value(&input.data_type, text)
                .map(|value| (input.data_type.clone(), scalar_json(value)))
                .map_err(|error| format!("{}: {error}", input.name))
        })
        .collect::<Result<Vec<_>, _>>()?;
    link.client.call_method(object_id, method_id, &typed).await
}

/// An attribute's value as text; access levels with what they allow.
fn attribute_text(name: &str, value: &serde_json::Value) -> String {
    match (name, value) {
        ("AccessLevel" | "UserAccessLevel", serde_json::Value::Number(level)) => {
            let level = level.as_u64().unwrap_or(0);
            let mut allows = Vec::new();
            if level & 0x01 != 0 {
                allows.push("read");
            }
            if level & 0x02 != 0 {
                allows.push("write");
            }
            if level & 0x04 != 0 {
                allows.push("history read");
            }
            format!(
                "{level} ({})",
                if allows.is_empty() {
                    "none".to_owned()
                } else {
                    allows.join(", ")
                }
            )
        }
        (_, serde_json::Value::Null) => String::new(),
        (_, serde_json::Value::String(text)) => text.clone(),
        // Lists of text (a method's arguments) read as a list.
        (_, serde_json::Value::Array(items)) if items.iter().all(serde_json::Value::is_string) => {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        }
        (_, other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_levels_read_as_words() {
        assert_eq!(
            attribute_text("AccessLevel", &serde_json::json!(3)),
            "3 (read, write)"
        );
        assert_eq!(
            attribute_text("UserAccessLevel", &serde_json::json!(1)),
            "1 (read)"
        );
        assert_eq!(
            attribute_text("AccessLevel", &serde_json::json!(0)),
            "0 (none)"
        );
        assert_eq!(
            attribute_text("DisplayName", &serde_json::json!("Level")),
            "Level"
        );
        assert_eq!(attribute_text("Value", &serde_json::Value::Null), "");
        assert_eq!(
            attribute_text(
                "InputArguments",
                &serde_json::json!(["Recipe: String", "Quantity: Double"])
            ),
            "Recipe: String, Quantity: Double"
        );
    }

    #[test]
    fn a_data_change_reads_at_once_and_gets_its_text_when_sent() {
        let mut state = PointState::default();
        state.set(DataValue::value_only(21.5f64));
        assert_eq!(state.reading().value, 21.5);
        assert_eq!(state.reading().quality, Quality::Good);
        assert!(state.text.is_empty(), "no text before the flush");
        state.format();
        assert_eq!(state.payload(), "21.5\nGood");
        let mut text = PointState::default();
        text.set(DataValue::value_only("Pale ale"));
        assert!(text.reading().value.is_nan());
        text.format();
        assert_eq!(text.payload(), "Pale ale\nGood");
        let mut empty = PointState::default();
        empty.set(DataValue::default());
        assert_eq!(empty.reading().quality, Quality::Bad);
    }

    #[test]
    fn uncertain_values_count_and_text_rides_in_the_payload() {
        let uncertain = PointState {
            number: Some(4.5),
            text: "4.5".into(),
            quality: Some(UaQuality::Uncertain),
            status: "UncertainLastUsableValue".into(),
            source_ms: 1_000,
            raw: None,
        };
        assert_eq!(uncertain.reading().quality, Quality::Good);
        assert_eq!(uncertain.reading().value, 4.5);
        assert_eq!(
            uncertain.payload(),
            "4.5\nUncertainLastUsableValue · source 00:00:01.000 UTC"
        );
        let text = PointState {
            number: None,
            text: "Pale ale".into(),
            quality: Some(UaQuality::Good),
            status: "Good".into(),
            source_ms: 0,
            raw: None,
        };
        assert!(text.reading().value.is_nan());
        assert_eq!(text.reading().quality, Quality::Good);
        assert_eq!(text.payload(), "Pale ale\nGood");
        let bad = PointState {
            quality: Some(UaQuality::Bad),
            ..uncertain
        };
        assert_eq!(bad.reading().quality, Quality::Bad);
        assert_eq!(PointState::default().reading().quality, Quality::Bad);
    }
}
