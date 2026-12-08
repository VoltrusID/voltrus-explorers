//! Watches CFX messages on a broker or an endpoint through `mt-cfx`'s AMQP client.
//!
//! Every message that arrives is decoded and checked and goes to the app in batches every [`TICK`]
//! ([`CfxEvent::Messages`], and a traffic line each). Valid messages feed the stations: each source handle
//! becomes seven points (state, completed, failed, cycle, availability, OEE, open faults) and a
//! [`CfxEvent::Stations`] snapshot. Requests run on their own connection to the endpoint (as the SDK's
//! `ExecuteRequest` does) beside the subscriptions, so a slow endpoint never holds up the stream.

use std::time::Duration;

use mt_cfx::amqp::{
    Client, Codec, ConnectOptions, Error as AmqpError, Subscription, TlsOptions, request,
};
use mt_cfx::messages::{AreYouThereRequest, GetEndpointInformationRequest, IdentifyUnitsRequest};
use mt_cfx::station::Stations;
use mt_cfx::{Body, Envelope};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use vt_protocol::{
    CfxClientSpec, CfxEvent, CfxMessage, CfxReply, CfxRequest, CfxRequestKind, Direction, LogLevel,
    SessionState, Stats, ValueFrame,
};

use super::{STATION_POINTS, message, sent, snapshot, station_points};
use crate::Control;
use crate::cnc::{retry, until_closed};
use crate::emit::{Emitter, now_ms};

/// How often the app sees what arrived.
pub(crate) const TICK: Duration = Duration::from_millis(250);
/// Stations one session tracks at most; later sources still show in the stream.
const MAX_STATIONS: usize = 500;
/// Longest a request may wait.
pub const MAX_REQUEST_MS: u64 = 60_000;

/// A request's outcome, back from its task.
struct Answered {
    target: String,
    kind: CfxRequestKind,
    request: CfxMessage,
    result: Result<(mt_cfx::Decoded, CfxMessage, Duration), String>,
}

pub(crate) fn options(spec: &CfxClientSpec, url: &str) -> ConnectOptions {
    let mut options = ConnectOptions::new(url);
    if !spec.username.trim().is_empty() {
        options.username = Some(spec.username.trim().to_owned());
        options.password = Some(spec.password.clone());
    }
    options.tls = TlsOptions {
        ca_pem: (!spec.ca_pem.trim().is_empty()).then(|| spec.ca_pem.clone()),
        accept_invalid_certs: spec.accept_invalid_certs,
        server_name: None,
        client_certificate: super::tls::client_certificate(spec),
    };
    options.virtual_host = spec.virtual_host.trim().to_owned();
    options.timeout = Duration::from_secs(10);
    options
}

pub(crate) async fn run(
    spec: CfxClientSpec,
    mut control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    let url = spec.url.trim().to_owned();
    let shown_url =
        mt_cfx::amqp::parse_url(&url).map_or_else(|_| url.clone(), |parsed| parsed.display());
    let handle = if spec.handle.trim().is_empty() {
        vt_protocol::CFX_DEFAULT_HANDLE.to_owned()
    } else {
        spec.handle.trim().to_owned()
    };
    let addresses: Vec<String> = spec
        .subscriptions
        .iter()
        .map(|address| address.trim().to_owned())
        .filter(|address| !address.is_empty())
        .collect();

    // Stations seen in an earlier connection of this session keep their points.
    out.points(Vec::new());
    let mut stations = Stations::default();
    let mut order: Vec<String> = Vec::new();
    let mut stats = Stats::default();
    let mut reported = Stats::default();
    let mut pending: Vec<CfxMessage> = Vec::new();
    let mut changed = false;
    let mut attempt: u32 = 0;
    let (answers_tx, mut answers) = mpsc::unbounded_channel::<Answered>();

    'session: loop {
        out.state(SessionState::Connecting);
        let connect = options(&spec, &url);
        let connected = tokio::select! {
            result = Client::connect(&connect) => result,
            () = until_closed(&mut control, out, "IPC-CFX points are read-only") => break 'session,
        };
        let mut client = match connected {
            Ok(client) => client,
            Err(error) => {
                attempt += 1;
                stats.errors += 1;
                out.log(LogLevel::Error, format!("{shown_url}: {error}"));
                out.stats(stats);
                // A refused sign-in or a TLS mistake will not fix itself by retrying fast.
                let reason = error.to_string();
                if !retry(
                    &mut control,
                    attempt.max(if matches!(error, AmqpError::Auth(_) | AmqpError::Tls(_)) {
                        4
                    } else {
                        1
                    }),
                    &reason,
                    out,
                )
                .await
                {
                    break 'session;
                }
                continue 'session;
            }
        };
        attempt = 0;
        out.state(SessionState::Connected);
        out.log(
            LogLevel::Info,
            format!(
                "Connected to {shown_url}{}",
                if spec.tls() { " over TLS" } else { "" }
            ),
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut attached = 0;
        for address in &addresses {
            match client.subscribe(address, tx.clone()).await {
                Ok(()) => {
                    attached += 1;
                    out.log(LogLevel::Info, format!("Receiving from {address}"));
                    out.traffic(vec![vt_protocol::TrafficFrame {
                        at_ms: now_ms(),
                        direction: Direction::Tx,
                        summary: format!("ATTACH {address}"),
                        detail: "receiver link".into(),
                        bytes: 0,
                    }]);
                }
                Err(error) => {
                    stats.errors += 1;
                    out.log(LogLevel::Warn, format!("{address}: {error}"));
                }
            }
        }
        if addresses.is_empty() {
            out.log(
                LogLevel::Info,
                "No addresses to receive from: requests and publishing only",
            );
        } else if attached == 0 {
            out.log(
                LogLevel::Error,
                "No address could be received from; check the addresses and the user's rights",
            );
        }
        drop(tx);

        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let lost = loop {
            tokio::select! {
                incoming = rx.recv(), if attached > 0 => match incoming {
                    Some(Subscription::Message(incoming)) => {
                        for decoded in &incoming.decoded {
                            stats.frames += 1;
                            let shown = message(decoded, &incoming.info, Direction::Rx, &incoming.address);
                            if !shown.valid {
                                stats.errors += 1;
                            }
                            if let Some(envelope) = &decoded.envelope {
                                changed |= track(&mut stations, &mut order, envelope, &spec, out);
                            }
                            pending.push(shown);
                        }
                    }
                    Some(Subscription::Ended { address, error }) => {
                        stats.errors += 1;
                        out.log(LogLevel::Error, format!("{address}: {error}"));
                        break format!("Lost {address}: {error}");
                    }
                    None => break format!("Lost the connection to {shown_url}"),
                },
                Some(answer) = answers.recv() => {
                    changed |= answered(answer, &mut stations, &mut order, &mut pending, &spec, out);
                }
                _ = ticker.tick() => {
                    flush(&mut pending, &stations, &order, &mut changed, out);
                    if stats != reported {
                        out.stats(stats);
                        reported = stats;
                    }
                }
                command = control.recv() => match command {
                    None | Some(Control::Close) => {
                        flush(&mut pending, &stations, &order, &mut changed, out);
                        client.close().await;
                        out.stats(stats);
                        out.state(SessionState::Closed { error: None });
                        return;
                    }
                    Some(Control::Write { point, .. }) => {
                        out.written(point, Err("IPC-CFX points are read-only".into()));
                    }
                    Some(Control::Cfx(CfxRequest::Request { uri, target, kind, timeout_ms })) => {
                        start_request(&spec, &url, &handle, &stations, uri, target, kind, timeout_ms, &answers_tx, &mut pending, out);
                    }
                    Some(Control::Cfx(CfxRequest::Publish { address, json })) => {
                        let result = publish(&mut client, &address, &json, &mut pending).await;
                        if result.is_err() {
                            stats.errors += 1;
                        }
                        out.published(address, result);
                    }
                    Some(_) => {}
                },
            }
        };
        flush(&mut pending, &stations, &order, &mut changed, out);
        client.close().await;
        attempt += 1;
        if !retry(&mut control, attempt, &lost, out).await {
            break 'session;
        }
    }
    out.stats(stats);
    out.state(SessionState::Closed { error: None });
}

/// Take a valid message into the stations; a new source gets its points. Returns whether a station changed.
fn track(
    stations: &mut Stations,
    order: &mut Vec<String>,
    envelope: &Envelope,
    spec: &CfxClientSpec,
    out: &Emitter,
) -> bool {
    let Some(source) = envelope
        .source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    if !order.iter().any(|known| known == source) {
        if order.len() >= MAX_STATIONS {
            return false;
        }
        let first = u32::try_from(order.len() * STATION_POINTS.len()).unwrap_or(u32::MAX);
        order.push(source.to_owned());
        out.points_added(station_points(source, first));
    }
    stations.apply(envelope);
    if let Some(station) = stations.stations.get_mut(source)
        && station.ideal_cycle_ms.is_none()
    {
        station.ideal_cycle_ms = spec
            .ideal_cycles
            .iter()
            .find(|ideal| ideal.handle.eq_ignore_ascii_case(source))
            .map(|ideal| ideal.cycle_ms);
    }
    true
}

fn flush(
    pending: &mut Vec<CfxMessage>,
    stations: &Stations,
    order: &[String],
    changed: &mut bool,
    out: &Emitter,
) {
    if !pending.is_empty() {
        out.traffic(pending.iter().map(super::traffic).collect());
        out.cfx(CfxEvent::Messages(std::mem::take(pending)));
    }
    // Values every tick: durations and OEE move with the clock even without messages.
    if !order.is_empty() {
        let now = now_ms();
        let (shown, readings) = snapshot(stations, order, i64::try_from(now).unwrap_or(i64::MAX));
        out.values(ValueFrame {
            at_ms: now,
            latency_us: 0,
            readings,
        });
        if std::mem::take(changed) {
            out.cfx(CfxEvent::Stations(shown));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn start_request(
    spec: &CfxClientSpec,
    url: &str,
    handle: &str,
    stations: &Stations,
    uri: String,
    target: String,
    kind: CfxRequestKind,
    timeout_ms: u64,
    answers: &mpsc::UnboundedSender<Answered>,
    pending: &mut Vec<CfxMessage>,
    out: &Emitter,
) {
    let target = target.trim().to_owned();
    if target.is_empty() {
        out.cfx(CfxEvent::Reply {
            target,
            kind,
            result: Err("Name the endpoint (its CFX handle)".into()),
        });
        return;
    }
    // Where to send it: the URI given, else where the station said it takes requests, else this connection's.
    let uri = Some(uri.trim().to_owned())
        .filter(|uri| !uri.is_empty())
        .or_else(|| {
            stations
                .get(&target)
                .and_then(|station| station.request_uri.clone())
                .filter(|uri| !uri.trim().is_empty())
        })
        .unwrap_or_else(|| url.to_owned());
    let body: Body = match kind {
        CfxRequestKind::GetEndpointInformation => GetEndpointInformationRequest {
            cfx_handle: Some(target.clone()),
        }
        .into(),
        CfxRequestKind::AreYouThere => AreYouThereRequest {
            cfx_handle: Some(target.clone()),
        }
        .into(),
        CfxRequestKind::IdentifyUnits => IdentifyUnitsRequest {}.into(),
    };
    let envelope = Envelope::request(handle, target.clone(), body);
    let shown = sent(&envelope, &format!("{uri} → {target}"));
    pending.push(shown.clone());
    let timeout = Duration::from_millis(timeout_ms.clamp(100, MAX_REQUEST_MS));
    let mut plain = options(spec, &uri);
    if !uri.trim().to_ascii_lowercase().starts_with("amqps://") {
        // A station's plain request address: the connection's certificate is for TLS only.
        plain.tls.client_certificate = None;
    }
    let answers = answers.clone();
    let out = out.clone();
    out.log(
        LogLevel::Info,
        format!("{} to {target} at {uri}", kind.name()),
    );
    tokio::spawn(async move {
        // Endpoints usually take requests anonymously; the connection's user is tried when one is refused.
        let mut anonymous = plain.clone();
        let has_user_in_uri =
            mt_cfx::amqp::parse_url(&uri).is_ok_and(|parsed| parsed.username.is_some());
        if !has_user_in_uri {
            anonymous.username = None;
            anonymous.password = None;
        }
        let mut result = request(&anonymous, &envelope, timeout, Codec::Raw).await;
        if matches!(result, Err(AmqpError::Auth(_))) && plain.username.is_some() && !has_user_in_uri
        {
            result = request(&plain, &envelope, timeout, Codec::Raw).await;
        }
        let result = match result {
            Ok(outcome) => match outcome.decoded.into_iter().next() {
                Some(decoded) => {
                    let shown = message(
                        &decoded,
                        &outcome.info,
                        Direction::Rx,
                        &format!("{uri} ← {target}"),
                    );
                    Ok((decoded, shown, outcome.round_trip))
                }
                None => Err("The endpoint answered with an empty message".to_owned()),
            },
            Err(error) => Err(error.to_string()),
        };
        let _ = answers.send(Answered {
            target,
            kind,
            request: shown,
            result,
        });
    });
}

/// Report a request's outcome; a valid response feeds its station (endpoint information above all).
fn answered(
    answer: Answered,
    stations: &mut Stations,
    order: &mut Vec<String>,
    pending: &mut Vec<CfxMessage>,
    spec: &CfxClientSpec,
    out: &Emitter,
) -> bool {
    let _ = answer.request;
    match answer.result {
        Ok((decoded, shown, round_trip)) => {
            let mut changed = false;
            if let Some(envelope) = &decoded.envelope {
                changed = track(stations, order, envelope, spec, out);
            }
            if decoded.request_id.is_none() {
                out.log(
                    LogLevel::Warn,
                    format!("{} answered without a RequestID", answer.target),
                );
            }
            pending.push(shown.clone());
            out.cfx(CfxEvent::Reply {
                target: answer.target,
                kind: answer.kind,
                result: Ok(Box::new(CfxReply {
                    response: shown,
                    round_trip_us: u64::try_from(round_trip.as_micros()).unwrap_or(u64::MAX),
                })),
            });
            changed
        }
        Err(error) => {
            out.log(
                LogLevel::Warn,
                format!("{} to {}: {error}", answer.kind.name(), answer.target),
            );
            out.cfx(CfxEvent::Reply {
                target: answer.target,
                kind: answer.kind,
                result: Err(error),
            });
            false
        }
    }
}

/// Publish an envelope after checking it: a message with errors is not sent.
async fn publish(
    client: &mut Client,
    address: &str,
    json: &str,
    pending: &mut Vec<CfxMessage>,
) -> Result<(), String> {
    let address = address.trim();
    if address.is_empty() {
        return Err("Enter the address to publish to".into());
    }
    let decoded = mt_cfx::decode(json);
    let [decoded] = decoded.as_slice() else {
        return Err("Publish one envelope at a time".into());
    };
    let Some(envelope) = &decoded.envelope else {
        let first = decoded
            .errors()
            .next()
            .map(|issue| issue.to_string())
            .unwrap_or_default();
        return Err(format!(
            "Not sent: {} error{} ({first})",
            decoded.errors().count(),
            if decoded.errors().count() == 1 {
                ""
            } else {
                "s"
            }
        ));
    };
    client
        .publish(address, envelope, Codec::Raw)
        .await
        .map_err(|error| error.to_string())?;
    pending.push(sent(envelope, address));
    Ok(())
}
