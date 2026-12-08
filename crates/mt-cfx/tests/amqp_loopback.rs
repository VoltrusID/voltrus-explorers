//! The client against the crate's own endpoint over real TCP, no broker: subscribe to the simulated line,
//! request/response the SDK's way, and sign-in refused with wrong credentials.

use std::time::Duration;

use mt_cfx::amqp::{
    Client, Codec, ConnectOptions, Endpoint, EndpointOptions, Error, PeerEvent, Subscription,
    request,
};
use mt_cfx::messages::{AreYouThereRequest, GetEndpointInformationRequest};
use mt_cfx::sim::{Line, LineOptions};
use mt_cfx::{Body, Envelope};
use tokio::sync::mpsc;

async fn serve(
    credentials: Option<(String, String)>,
) -> (Endpoint, Line, mpsc::UnboundedReceiver<PeerEvent>) {
    let line = Line::new(LineOptions::default());
    let (endpoint, events) = Endpoint::bind(EndpointOptions {
        bind: "127.0.0.1:0".parse().expect("address"),
        handles: line.handles(),
        credentials,
        container_id: "voltrus-sim".into(),
        tls: None,
    })
    .await
    .expect("bind");
    (endpoint, line, events)
}

/// Answer requests on the endpoint from the line, in the background.
fn answer(
    mut line: Line,
    mut events: mpsc::UnboundedReceiver<PeerEvent>,
) -> tokio::task::JoinHandle<Vec<String>> {
    tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(event) = events.recv().await {
            match event {
                PeerEvent::Request(request) => {
                    seen.push(request.decoded.short_name().to_owned());
                    if let Some(envelope) = &request.decoded.envelope {
                        let _ = request
                            .reply
                            .send(line.respond(envelope, 1_765_000_000_000));
                    }
                }
                PeerEvent::Refused { reason, .. } => seen.push(format!("refused: {reason}")),
                _ => {}
            }
        }
        seen
    })
}

#[tokio::test]
async fn a_subscriber_gets_what_the_endpoint_publishes_and_requests_are_answered() {
    let (endpoint, mut line, events) = serve(None).await;
    let url = format!("amqp://{}", endpoint.local_addr());
    let mut client = Client::connect(&ConnectOptions::new(&url))
        .await
        .expect("connect");
    let (tx, mut rx) = mpsc::unbounded_channel();
    client.subscribe("events", tx).await.expect("subscribe");
    for _ in 0..50 {
        if endpoint.subscribers() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let start = 1_765_000_000_000;
    let mut sent = line.start(start);
    sent.extend(line.tick(start + 20_000));
    for envelope in &sent {
        endpoint.publish(envelope);
    }
    let mut received = Vec::new();
    while received.len() < sent.len() {
        match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            Ok(Some(Subscription::Message(incoming))) => {
                assert_eq!(incoming.address, "events");
                assert_eq!(
                    incoming.info.content_type.as_deref(),
                    Some("application/json; charset=\"utf-8\"")
                );
                let decoded = incoming.decoded.into_iter().next().expect("one envelope");
                assert!(decoded.issues.is_empty(), "{:?}", decoded.issues);
                assert_eq!(
                    incoming.info.subject.as_deref(),
                    Some(
                        format!(
                            "{}.{}",
                            decoded.source.clone().unwrap_or_default(),
                            decoded.message_name.clone().unwrap_or_default()
                        )
                        .as_str()
                    )
                );
                assert_eq!(
                    incoming.info.property("cfx-handle"),
                    decoded.source.as_deref()
                );
                received.push(decoded.envelope.expect("typed"));
            }
            other => panic!("after {} of {}: {other:?}", received.len(), sent.len()),
        }
    }
    assert_eq!(received, sent, "every message, in order, unchanged");

    let answers = answer(line, events);
    let options = ConnectOptions::new(&url);
    let request_envelope = Envelope::request(
        "VOLTRUS.TOOLS",
        "LINE1.SMT.REFLOW01",
        GetEndpointInformationRequest {
            cfx_handle: Some("LINE1.SMT.REFLOW01".into()),
        },
    );
    let outcome = request(
        &options,
        &request_envelope,
        Duration::from_secs(5),
        Codec::Gzip,
    )
    .await
    .expect("answered");
    let response = outcome.decoded[0].envelope.clone().expect("typed response");
    assert_eq!(response.request_id, request_envelope.request_id);
    assert_eq!(response.source.as_deref(), Some("LINE1.SMT.REFLOW01"));
    let Body::GetEndpointInformationResponse(info) = &response.body else {
        panic!("{response:?}");
    };
    assert_eq!(
        info.endpoint_information
            .as_ref()
            .and_then(|e| e.friendly_name.as_deref()),
        Some("Reflow oven (simulated)")
    );
    let there = request(
        &options,
        &Envelope::request(
            "VOLTRUS.TOOLS",
            "LINE1.SMT.AOI01",
            AreYouThereRequest { cfx_handle: None },
        ),
        Duration::from_secs(5),
        Codec::Raw,
    )
    .await
    .expect("answered");
    assert_eq!(there.decoded[0].short_name(), "AreYouThereResponse");
    // A handle the endpoint does not have: the link is refused or nobody answers.
    let missing = request(
        &options,
        &Envelope::request(
            "VOLTRUS.TOOLS",
            "NO.SUCH.HANDLE",
            AreYouThereRequest { cfx_handle: None },
        ),
        Duration::from_secs(1),
        Codec::Raw,
    )
    .await;
    assert!(missing.is_err(), "{missing:?}");
    client.close().await;
    drop(endpoint);
    let seen = answers.await.expect("answers");
    assert!(
        seen.contains(&"GetEndpointInformationRequest".to_owned()),
        "{seen:?}"
    );
}

#[tokio::test]
async fn wrong_credentials_are_refused_and_right_ones_get_in() {
    let (endpoint, _line, events) = serve(Some(("cfx".into(), "s3cret".into()))).await;
    let _answers = answer(Line::new(LineOptions::default()), events);
    let url = format!("amqp://{}", endpoint.local_addr());
    let mut options = ConnectOptions::new(&url);
    options.username = Some("cfx".into());
    options.password = Some("wrong".into());
    let err = Client::connect(&options).await.expect_err("refused");
    assert!(matches!(err, Error::Auth(_)), "{err:?}");
    let anonymous = Client::connect(&ConnectOptions::new(&url))
        .await
        .expect_err("refused");
    assert!(matches!(anonymous, Error::Auth(_)), "{anonymous:?}");
    options.password = Some("s3cret".into());
    let client = Client::connect(&options).await.expect("signed in");
    client.close().await;
    // User info in the URL works too.
    let client = Client::connect(&ConnectOptions::new(format!(
        "amqp://cfx:s3cret@{}",
        endpoint.local_addr()
    )))
    .await
    .expect("signed in from the URL");
    client.close().await;
}

#[tokio::test]
async fn nothing_listening_and_tls_to_a_plain_port_are_clear_errors() {
    let free = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("port")
        .local_addr()
        .expect("addr");
    let err = Client::connect(&ConnectOptions::new(format!("amqp://{free}")))
        .await
        .expect_err("nothing there");
    assert!(matches!(err, Error::Connect(_)), "{err:?}");
    let (endpoint, _line, _events) = serve(None).await;
    let mut options = ConnectOptions::new(format!("amqps://{}", endpoint.local_addr()));
    options.timeout = Duration::from_secs(3);
    let err = Client::connect(&options).await.expect_err("not TLS");
    assert!(matches!(err, Error::Tls(_)), "{err:?}");
}
