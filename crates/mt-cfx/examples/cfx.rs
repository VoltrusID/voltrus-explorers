//! A small command-line peer for interop runs (`interop/run.sh`); one JSON object per line on stdout.
//!
//! ```text
//! cfx serve <bind> <seconds> [user pass]       the simulated line as an endpoint: publishes to subscribers, answers requests
//! cfx request <url> <target> <kind>            GetEndpointInformation | AreYouThere | IdentifyUnits, the SDK's way
//! cfx subscribe <url> <address> <seconds>      print every message that arrives
//! cfx publish <url> <address> <boards>         run the line for <boards> boards and publish what it says
//! ```
//!
//! `<url>` takes user info (`amqp://user:pass@host:port`); `CFX_CA` names a CA certificate file for `amqps://`;
//! `CFX_CLIENT_CERT` and `CFX_CLIENT_KEY` (PEM) or `CFX_CLIENT_P12` (with `CFX_CLIENT_PASSWORD`) a client
//! certificate, which signs in with SASL EXTERNAL when the URL has no user.
//!
//! `serve` listens with TLS (AMQPS) when `CFX_SERVE_TLS` names a directory: it makes the simulator's own CA there
//! (`ca.pem`, its SHA-256 fingerprint in `ca.sha256`), a server certificate from it, and a client certificate
//! `client.pem` / `client.key` (CN
//! `cfx-client`); `CFX_SERVE_REQUIRE_CLIENT_CERT=1` then refuses clients without one.

use std::time::Duration;

use mt_cfx::amqp::certs::listener_names;
use mt_cfx::amqp::{
    CertificateSource, Client, Codec, ConnectOptions, Endpoint, EndpointOptions, LocalCa,
    PeerEvent, ServerTls, Subscription, request,
};
use mt_cfx::messages::{AreYouThereRequest, GetEndpointInformationRequest, IdentifyUnitsRequest};
use mt_cfx::sim::{Line, LineOptions};
use mt_cfx::{Body, Envelope};
use serde_json::{Value, json};

fn emit(value: Value) {
    println!("{value}");
}

fn options(url: &str) -> ConnectOptions {
    let mut options = ConnectOptions::new(url);
    if let Ok(path) = std::env::var("CFX_CA") {
        options.tls.ca_pem = std::fs::read_to_string(path).ok();
    }
    let password = std::env::var("CFX_CLIENT_PASSWORD").unwrap_or_default();
    if let Ok(path) = std::env::var("CFX_CLIENT_P12") {
        options.tls.client_certificate = Some(CertificateSource::Pkcs12 {
            der: std::fs::read(path).unwrap_or_default(),
            password,
        });
    } else if let Ok(cert) = std::env::var("CFX_CLIENT_CERT") {
        let key = std::env::var("CFX_CLIENT_KEY").unwrap_or_default();
        options.tls.client_certificate = Some(CertificateSource::Pem {
            cert_pem: std::fs::read_to_string(cert).unwrap_or_default(),
            key_pem: std::fs::read_to_string(key).unwrap_or_default(),
            password,
        });
    }
    options
}

/// The TLS of `serve`, from `CFX_SERVE_TLS` (see the top of the file).
fn serve_tls() -> Result<Option<ServerTls>, String> {
    let Ok(dir) = std::env::var("CFX_SERVE_TLS") else {
        return Ok(None);
    };
    let dir = std::path::PathBuf::from(dir);
    let ca = LocalCa::generate("CFX interop simulator").map_err(|e| e.to_string())?;
    let (client_pem, client_key) = ca.issue_client("cfx-client").map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for (name, text) in [
        ("ca.pem", &ca.cert_pem),
        ("client.pem", &client_pem),
        ("client.key", &client_key),
    ] {
        std::fs::write(dir.join(name), text).map_err(|e| e.to_string())?;
    }
    std::fs::write(dir.join("ca.sha256"), ca.fingerprint()).map_err(|e| e.to_string())?;
    let identity = ca
        .server_identity(&listener_names("127.0.0.1"))
        .map_err(|e| e.to_string())?;
    let require = std::env::var("CFX_SERVE_REQUIRE_CLIENT_CERT").is_ok_and(|v| v == "1");
    ServerTls::new(&identity, std::slice::from_ref(&ca.cert_pem), require)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn issues(decoded: &mt_cfx::Decoded) -> Value {
    json!(
        decoded
            .issues
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    )
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let code = match arg(0).as_str() {
        "serve" => {
            serve(
                &arg(1),
                arg(2).parse().unwrap_or(30),
                args.get(3).zip(args.get(4)),
            )
            .await
        }
        "request" => run_request(&arg(1), &arg(2), &arg(3)).await,
        "subscribe" => subscribe(&arg(1), &arg(2), arg(3).parse().unwrap_or(10)).await,
        "publish" => publish(&arg(1), &arg(2), arg(3).parse().unwrap_or(3)).await,
        _ => {
            eprintln!("usage: cfx serve|request|subscribe|publish …");
            2
        }
    };
    std::process::exit(code);
}

async fn serve(bind: &str, seconds: u64, credentials: Option<(&String, &String)>) -> i32 {
    let Ok(bind) = bind.parse() else {
        emit(json!({"event": "error", "error": format!("{bind} is not host:port")}));
        return 2;
    };
    let tls = match serve_tls() {
        Ok(tls) => tls,
        Err(err) => {
            emit(json!({"event": "error", "error": err}));
            return 1;
        }
    };
    let mut line = Line::new(LineOptions {
        request_uri: format!("{}://{bind}", if tls.is_some() { "amqps" } else { "amqp" }),
        ..LineOptions::default()
    });
    let (endpoint, mut events) = match Endpoint::bind(EndpointOptions {
        bind,
        handles: line.handles(),
        credentials: credentials.map(|(u, p)| (u.clone(), p.clone())),
        container_id: "voltrus-cfx-sim".into(),
        tls,
    })
    .await
    {
        Ok(bound) => bound,
        Err(err) => {
            emit(json!({"event": "error", "error": err.to_string()}));
            return 1;
        }
    };
    emit(
        json!({"event": "listening", "address": endpoint.local_addr().to_string(), "handles": line.handles()}),
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            _ = tick.tick() => {
                for envelope in line.tick(now_ms()) {
                    endpoint.publish(&envelope);
                }
            }
            Some(event) = events.recv() => match event {
                PeerEvent::Request(request) => {
                    emit(json!({
                        "event": "request",
                        "messageName": request.decoded.message_name,
                        "source": request.decoded.source,
                        "requestId": request.decoded.request_id,
                        "contentEncoding": request.info.content_encoding,
                        "issues": issues(&request.decoded),
                    }));
                    if let Some(envelope) = &request.decoded.envelope {
                        let _ = request.reply.send(line.respond(envelope, now_ms()));
                    }
                }
                PeerEvent::Refused { peer, reason } => emit(json!({"event": "refused", "peer": peer.to_string(), "reason": reason})),
                PeerEvent::Attached { source, reply_link, .. } => emit(json!({"event": "attached", "source": source, "replyLink": reply_link})),
                PeerEvent::Connected { peer, certificate } => emit(json!({"event": "connected", "peer": peer.to_string(), "certificate": certificate})),
                _ => {}
            }
        }
    }
    for envelope in line.shutdown(now_ms()) {
        endpoint.publish(&envelope);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    0
}

async fn run_request(url: &str, target: &str, kind: &str) -> i32 {
    let body: Body = match kind {
        "GetEndpointInformation" => GetEndpointInformationRequest {
            cfx_handle: Some(target.to_owned()),
        }
        .into(),
        "AreYouThere" => AreYouThereRequest {
            cfx_handle: Some(target.to_owned()),
        }
        .into(),
        "IdentifyUnits" => IdentifyUnitsRequest {}.into(),
        other => Body::Other {
            name: format!("CFX.{other}"),
            body: json!({}),
        },
    };
    let envelope = Envelope::request("VOLTRUS.INTEROP", target, body);
    match request(
        &options(url),
        &envelope,
        Duration::from_secs(10),
        Codec::Gzip,
    )
    .await
    {
        Ok(outcome) => {
            let decoded = &outcome.decoded[0];
            let ok = decoded.is_valid() && decoded.request_id == envelope.request_id;
            emit(json!({
                "event": "response",
                "ok": ok,
                "messageName": decoded.message_name,
                "source": decoded.source,
                "requestIdMatches": decoded.request_id == envelope.request_id,
                "issues": issues(decoded),
                "contentEncoding": outcome.info.content_encoding,
                "roundTripMs": outcome.round_trip.as_millis() as u64,
                "json": decoded.raw,
            }));
            if ok { 0 } else { 1 }
        }
        Err(err) => {
            emit(json!({"event": "response", "ok": false, "error": err.to_string()}));
            1
        }
    }
}

async fn subscribe(url: &str, address: &str, seconds: u64) -> i32 {
    let mut client = match Client::connect(&options(url)).await {
        Ok(client) => client,
        Err(err) => {
            emit(json!({"event": "error", "error": err.to_string()}));
            return 1;
        }
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    if let Err(err) = client.subscribe(address, tx).await {
        emit(json!({"event": "error", "error": err.to_string()}));
        return 1;
    }
    emit(json!({"event": "subscribed", "address": address}));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            message = rx.recv() => match message {
                Some(Subscription::Message(incoming)) => {
                    for decoded in incoming.decoded {
                        emit(json!({
                            "event": "received",
                            "messageName": decoded.message_name,
                            "source": decoded.source,
                            "valid": decoded.is_valid(),
                            "issues": issues(&decoded),
                            "contentEncoding": incoming.info.content_encoding,
                            "subject": incoming.info.subject,
                        }));
                    }
                }
                Some(Subscription::Ended { error, .. }) => {
                    emit(json!({"event": "ended", "error": error.to_string()}));
                    return 1;
                }
                None => break,
            }
        }
    }
    client.close().await;
    0
}

async fn publish(url: &str, address: &str, boards: u64) -> i32 {
    let mut client = match Client::connect(&options(url)).await {
        Ok(client) => client,
        Err(err) => {
            emit(json!({"event": "error", "error": err.to_string()}));
            return 1;
        }
    };
    let mut line = Line::new(LineOptions::default());
    let start = now_ms();
    let mut envelopes = line.start(start);
    let mut at = start;
    while line.boards() < boards + 3 {
        at += 500;
        envelopes.extend(line.tick(at));
    }
    let mut sent = 0;
    for envelope in &envelopes {
        if let Err(err) = client.publish(address, envelope, Codec::Raw).await {
            emit(json!({"event": "error", "error": err.to_string(), "sent": sent}));
            return 1;
        }
        sent += 1;
    }
    emit(json!({"event": "published", "count": sent}));
    client.close().await;
    0
}
