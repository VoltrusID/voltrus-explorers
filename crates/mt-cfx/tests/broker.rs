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

/// The mutual-TLS broker (`CFX_BROKER_MTLS_URL`) and the client certificates `broker.sh` made for it.
struct MtlsBroker {
    url: String,
    ca: String,
    dir: std::path::PathBuf,
}

fn mtls_broker() -> Option<MtlsBroker> {
    let url = std::env::var("CFX_BROKER_MTLS_URL")
        .ok()
        .filter(|u| !u.is_empty());
    let Some(url) = url else {
        eprintln!("skipped: no CFX_BROKER_MTLS_URL (interop/broker/broker.sh up <dir> starts one)");
        return None;
    };
    Some(MtlsBroker {
        url,
        ca: std::env::var("CFX_BROKER_CA").unwrap_or_default(),
        dir: std::env::var("CFX_BROKER_CLIENT_DIR")
            .unwrap_or_default()
            .into(),
    })
}

impl MtlsBroker {
    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_else(|err| panic!("{name}: {err}"))
    }

    fn options(&self, certificate: Option<mt_cfx::amqp::CertificateSource>) -> ConnectOptions {
        let mut options = ConnectOptions::new(&self.url);
        options.tls.ca_pem = std::fs::read_to_string(&self.ca).ok();
        options.tls.client_certificate = certificate;
        options.timeout = Duration::from_secs(5);
        options
    }

    fn pem(&self, cert: &str, key: &str, password: &str) -> mt_cfx::amqp::CertificateSource {
        mt_cfx::amqp::CertificateSource::Pem {
            cert_pem: self.read(cert),
            key_pem: self.read(key),
            password: password.into(),
        }
    }
}

/// Publish a few line messages over `options` and receive them back from `queue` (one per test: tests run in
/// parallel, and consumers of one queue share its messages).
async fn round_trip(options: &ConnectOptions, queue: &str, prefix: &str) {
    let mut client = Client::connect(options).await.expect("signed in");
    let (tx, mut rx) = mpsc::unbounded_channel();
    client.subscribe(queue, tx).await.expect("subscribe");
    let sent = line_messages(prefix);
    for envelope in sent.iter().take(5) {
        client
            .publish("/exchanges/cfx", envelope, Codec::Raw)
            .await
            .expect("publish");
    }
    let got = receive(&mut rx, prefix, 5).await;
    assert_eq!(got.len(), 5);
    client.close().await;
}

#[tokio::test]
async fn mutual_tls_with_sasl_external_signs_in_as_the_certificates_common_name() {
    let Some(broker) = mtls_broker() else { return };
    // PEM certificate and key.
    round_trip(
        &broker.options(Some(broker.pem("client.pem", "client.key", ""))),
        "/queues/cfx.mtls",
        "MTLS.PEM",
    )
    .await;
    // The same key, encrypted (OpenSSL's PKCS#8 with AES-256-CBC).
    round_trip(
        &broker.options(Some(broker.pem(
            "client.pem",
            "client-encrypted.key",
            "key-secret",
        ))),
        "/queues/cfx.mtls",
        "MTLS.ENC",
    )
    .await;
    // A PKCS#12 bundle as OpenSSL 3 writes it.
    let p12 = std::fs::read(broker.dir.join("client.p12")).expect("client.p12");
    round_trip(
        &broker.options(Some(mt_cfx::amqp::CertificateSource::Pkcs12 {
            der: p12,
            password: "p12-secret".into(),
        })),
        "/queues/cfx.mtls",
        "MTLS.P12",
    )
    .await;
}

#[tokio::test]
async fn a_client_certificate_from_an_unknown_ca_is_refused() {
    let Some(broker) = mtls_broker() else { return };
    let err =
        Client::connect(&broker.options(Some(broker.pem("stranger.pem", "stranger.key", ""))))
            .await
            .unwrap_err();
    eprintln!("unknown CA: {err}");
    assert!(
        matches!(&err, Error::Tls(text) if text.contains("refused the client certificate")),
        "{err}"
    );
}

#[tokio::test]
async fn a_certificate_for_a_user_the_broker_does_not_have_is_refused_at_sign_in() {
    let Some(broker) = mtls_broker() else { return };
    let err = Client::connect(&broker.options(Some(broker.pem("nobody.pem", "nobody.key", ""))))
        .await
        .unwrap_err();
    eprintln!("unknown user: {err}");
    assert!(
        matches!(&err, Error::Auth(text) if text.contains("“nobody”")),
        "{err}"
    );
}

#[tokio::test]
async fn no_client_certificate_is_refused_when_the_broker_requires_one() {
    let Some(broker) = mtls_broker() else { return };
    let mut options = broker.options(None);
    options.username = Some("cfx".into());
    options.password = Some("cfx-interop".into());
    let err = Client::connect(&options).await.unwrap_err();
    eprintln!("no certificate: {err}");
    assert!(
        matches!(&err, Error::Tls(text) if text.contains("requires a client certificate")),
        "{err}"
    );
}

#[tokio::test]
async fn a_user_name_over_mutual_tls_signs_in_with_plain() {
    let Some(broker) = mtls_broker() else { return };
    let mut options = broker.options(Some(broker.pem("client.pem", "client.key", "")));
    options.username = Some("cfx".into());
    options.password = Some("cfx-interop".into());
    round_trip(&options, "/queues/cfx.mtls-plain", "MTLS.PLAIN").await;
}
