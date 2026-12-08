//! Against a real RabbitMQ 4 broker (AMQP 1.0, plain and TLS): `interop/broker/broker.sh up <dir>` starts one and
//! prints the variables these tests read. Without `CFX_BROKER_URL` they are skipped (and say so), so the normal
//! test run needs no Docker.

use std::time::Duration;

use mt_cfx::Envelope;
use mt_cfx::amqp::{Client, Codec, ConnectOptions, Error, Subscription};
use mt_cfx::sim::{Line, LineOptions};
use tokio::sync::mpsc;

struct Broker {
    plain: String,
    tls: String,
    ca: String,
    user: String,
    password: String,
}

fn broker() -> Option<Broker> {
    let var = |name: &str| std::env::var(name).ok();
    match var("CFX_BROKER_URL") {
        Some(plain) => Some(Broker {
            plain,
            tls: var("CFX_BROKER_TLS_URL").unwrap_or_default(),
            ca: var("CFX_BROKER_CA").unwrap_or_default(),
            user: var("CFX_BROKER_USER").unwrap_or_else(|| "cfx".into()),
            password: var("CFX_BROKER_PASSWORD").unwrap_or_default(),
        }),
        None => {
            eprintln!(
                "skipped: no CFX_BROKER_URL (interop/broker/broker.sh up <dir> starts a broker)"
            );
            None
        }
    }
}

impl Broker {
    fn options(&self, url: &str) -> ConnectOptions {
        let mut options = ConnectOptions::new(url);
        options.username = Some(self.user.clone());
        options.password = Some(self.password.clone());
        options.timeout = Duration::from_secs(5);
        options
    }

    fn tls_options(&self) -> ConnectOptions {
        let mut options = self.options(&self.tls);
        options.tls.ca_pem = std::fs::read_to_string(&self.ca).ok();
        options
    }
}

/// A few boards' worth of line messages with a unique prefix, so runs and tests do not see each other's.
fn line_messages(prefix: &str) -> Vec<Envelope> {
    let mut line = Line::new(LineOptions {
        prefix: prefix.to_owned(),
        ..LineOptions::default()
    });
    let start = 1_765_000_000_000;
    let mut out = line.start(start);
    for step in 1..=40 {
        out.extend(line.tick(start + step * 500));
    }
    out
}

/// Receive from `rx` until `want` envelopes from `prefix` arrived (others are skipped).
async fn receive(
    rx: &mut mpsc::UnboundedReceiver<Subscription>,
    prefix: &str,
    want: usize,
) -> Vec<Envelope> {
    let mut got = Vec::new();
    while got.len() < want {
        match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await {
            Ok(Some(Subscription::Message(incoming))) => {
                for decoded in incoming.decoded {
                    assert!(decoded.issues.is_empty(), "{:?}", decoded.issues);
                    let envelope = decoded.envelope.expect("typed");
                    if envelope
                        .source
                        .as_deref()
                        .is_some_and(|s| s.starts_with(prefix))
                    {
                        got.push(envelope);
                    }
                }
            }
            other => panic!("after {} of {want}: {other:?}", got.len()),
        }
    }
    got
}

#[tokio::test]
async fn publish_to_the_exchange_and_receive_from_a_bound_queue_over_plain_amqp() {
    let Some(broker) = broker() else { return };
    let prefix = format!("PLAIN{}", std::process::id());
    let messages = line_messages(&prefix);
    let mut consumer = Client::connect(&broker.options(&broker.plain))
        .await
        .expect("connect");
    let (tx, mut rx) = mpsc::unbounded_channel();
    consumer
        .subscribe("/queues/cfx.voltrus", tx)
        .await
        .expect("subscribe");
    let mut producer = Client::connect(&broker.options(&broker.plain))
        .await
        .expect("connect");
    for envelope in &messages {
        producer
            .publish("/exchanges/cfx", envelope, Codec::Raw)
            .await
            .expect("published");
    }
    let got = receive(&mut rx, &prefix, messages.len()).await;
    assert_eq!(
        got, messages,
        "the broker kept every message, in order, unchanged"
    );
    producer.close().await;
    consumer.close().await;
}

#[tokio::test]
async fn tls_with_the_lab_ca_works_and_without_it_is_refused_with_a_reason() {
    let Some(broker) = broker() else { return };
    let prefix = format!("TLS{}", std::process::id());
    let messages = line_messages(&prefix);
    let mut client = Client::connect(&broker.tls_options())
        .await
        .expect("TLS connect");
    let (tx, mut rx) = mpsc::unbounded_channel();
    client
        .subscribe("/queues/cfx.tls", tx)
        .await
        .expect("subscribe over TLS");
    // Gzip, as the SDK sends by default.
    for envelope in &messages {
        client
            .publish("/exchanges/cfx", envelope, Codec::Gzip)
            .await
            .expect("published");
    }
    let got = receive(&mut rx, &prefix, messages.len()).await;
    assert_eq!(got, messages);
    client.close().await;

    let mut untrusted = broker.options(&broker.tls);
    untrusted.tls.ca_pem = None;
    let err = Client::connect(&untrusted)
        .await
        .expect_err("an unknown CA");
    assert!(
        matches!(&err, Error::Tls(text) if text.contains("does not trust")),
        "{err:?}"
    );

    let mut wrong_name = broker.tls_options();
    wrong_name.tls.server_name = Some("broker.example".into());
    let err = Client::connect(&wrong_name)
        .await
        .expect_err("a certificate for another name");
    assert!(
        matches!(&err, Error::Tls(text) if text.contains("another name")),
        "{err:?}"
    );

    let mut lab = broker.options(&broker.tls);
    lab.tls.accept_invalid_certs = true;
    Client::connect(&lab)
        .await
        .expect("accept any certificate")
        .close()
        .await;
}

#[tokio::test]
async fn a_wrong_password_is_an_auth_error_over_plain_and_tls() {
    let Some(broker) = broker() else { return };
    let mut options = broker.options(&broker.plain);
    options.password = Some("not-the-password".into());
    let err = Client::connect(&options).await.expect_err("refused");
    assert!(matches!(err, Error::Auth(_)), "{err:?}");
    let mut options = broker.tls_options();
    options.password = Some("not-the-password".into());
    let err = Client::connect(&options).await.expect_err("refused");
    assert!(matches!(err, Error::Auth(_)), "{err:?}");
    let mut anonymous = ConnectOptions::new(&broker.plain);
    anonymous.timeout = Duration::from_secs(5);
    let err = Client::connect(&anonymous)
        .await
        .expect_err("RabbitMQ does not let anonymous in");
    assert!(matches!(err, Error::Auth(_)), "{err:?}");
}

#[tokio::test]
async fn a_queue_bound_by_topic_only_gets_the_messages_it_matches() {
    let Some(broker) = broker() else { return };
    let prefix = format!("TOPIC{}", std::process::id());
    let messages = line_messages(&prefix);
    let mut client = Client::connect(&broker.options(&broker.plain))
        .await
        .expect("connect");
    let (tx, mut rx) = mpsc::unbounded_channel();
    // cfx.performance is bound to the cfx exchange with `#.CFX.ResourcePerformance.#` (definitions.json): the
    // subject `<handle>.<MessageName>` is the routing key.
    client
        .subscribe("/queues/cfx.performance", tx)
        .await
        .expect("subscribe");
    for envelope in &messages {
        client
            .publish("/exchanges/cfx", envelope, Codec::Raw)
            .await
            .expect("published");
    }
    let expected: Vec<Envelope> = messages
        .iter()
        .filter(|e| e.message_name().starts_with("CFX.ResourcePerformance."))
        .cloned()
        .collect();
    assert!(expected.len() > 5);
    let got = receive(&mut rx, &prefix, expected.len()).await;
    assert_eq!(got, expected);
    // Nothing else of ours arrives.
    while let Ok(Some(Subscription::Message(incoming))) =
        tokio::time::timeout(Duration::from_millis(500), rx.recv()).await
    {
        for decoded in incoming.decoded {
            assert!(
                !decoded.source.is_some_and(|s| s.starts_with(&prefix)),
                "unmatched message routed"
            );
        }
    }
    client.close().await;
}

#[tokio::test]
async fn refused_addresses_say_what_the_broker_said() {
    let Some(broker) = broker() else { return };
    let mut client = Client::connect(&broker.options(&broker.plain))
        .await
        .expect("connect");
    let (tx, _rx) = mpsc::unbounded_channel();
    let err = client
        .subscribe("/queues/no-such-queue", tx.clone())
        .await
        .expect_err("no queue");
    assert!(err.to_string().contains("no-such-queue"), "{err}");
    let mut client = Client::connect(&broker.options(&broker.plain))
        .await
        .expect("connect");
    let err = client
        .subscribe("/exchange/cfx/#", tx)
        .await
        .expect_err("v1 addresses are off in RabbitMQ 4");
    assert!(err.to_string().contains("refused"), "{err}");
    client.close().await;
}
