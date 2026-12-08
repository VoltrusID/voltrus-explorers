//! The client against the crate's own endpoint over TLS, as the simulator listens with AMQPS: server-side TLS
//! trusted through the endpoint's own CA, mutual TLS with SASL EXTERNAL, and every way it is refused.

use std::time::Duration;

use mt_cfx::amqp::certs::listener_names;
use mt_cfx::amqp::{
    CertificateSource, Client, ConnectOptions, Endpoint, EndpointOptions, Error, LocalCa,
    PeerEvent, ServerTls,
};
use mt_cfx::sim::{Line, LineOptions};
use tokio::sync::mpsc;

struct Served {
    endpoint: Endpoint,
    events: mpsc::UnboundedReceiver<PeerEvent>,
    url: String,
}

async fn serve(ca: &LocalCa, client_cas: &[String], require: bool) -> Served {
    serve_with(ca, client_cas, require, None).await
}

async fn serve_with(
    ca: &LocalCa,
    client_cas: &[String],
    require: bool,
    credentials: Option<(String, String)>,
) -> Served {
    let identity = ca
        .server_identity(&listener_names("127.0.0.1"))
        .expect("server certificate");
    let tls = ServerTls::new(&identity, client_cas, require).expect("server TLS");
    let line = Line::new(LineOptions::default());
    let (endpoint, events) = Endpoint::bind(EndpointOptions {
        bind: "127.0.0.1:0".parse().expect("address"),
        handles: line.handles(),
        credentials,
        container_id: "voltrus-sim-tls".into(),
        tls: Some(tls),
    })
    .await
    .expect("bind");
    let url = format!("amqps://localhost:{}", endpoint.local_addr().port());
    Served {
        endpoint,
        events,
        url,
    }
}

fn trusting(url: &str, ca: &LocalCa) -> ConnectOptions {
    let mut options = ConnectOptions::new(url);
    options.tls.ca_pem = Some(ca.cert_pem.clone());
    options.timeout = Duration::from_secs(5);
    options
}

fn client_cert(ca: &LocalCa, name: &str) -> CertificateSource {
    let (cert_pem, key_pem) = ca.issue_client(name).expect("client certificate");
    CertificateSource::Pem {
        cert_pem,
        key_pem,
        password: String::new(),
    }
}

/// Connect and prove the connection works by subscribing to the line's events.
async fn connect_and_subscribe(options: &ConnectOptions, served: &Served) -> Result<(), Error> {
    let mut client = Client::connect(options).await?;
    let (tx, _rx) = mpsc::unbounded_channel();
    client.subscribe("cfx", tx).await?;
    for _ in 0..100 {
        if served.endpoint.subscribers() > 0 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the subscriber never attached");
}

async fn next_connected(events: &mut mpsc::UnboundedReceiver<PeerEvent>) -> Option<String> {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
            Ok(Some(PeerEvent::Connected { certificate, .. })) => return certificate,
            Ok(Some(PeerEvent::Refused { reason, .. })) => panic!("refused: {reason}"),
            Ok(Some(_)) => {}
            _ => panic!("no connection event"),
        }
    }
}

async fn next_refused(events: &mut mpsc::UnboundedReceiver<PeerEvent>) -> String {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
            Ok(Some(PeerEvent::Refused { reason, .. })) => return reason,
            Ok(Some(PeerEvent::Connected { .. })) => panic!("connected, expected a refusal"),
            Ok(Some(_)) => {}
            _ => panic!("no refusal event"),
        }
    }
}

#[tokio::test]
async fn plain_tls_trusting_the_simulators_ca() {
    let ca = LocalCa::generate("Loopback").expect("CA");
    let mut served = serve(&ca, &[], false).await;
    connect_and_subscribe(&trusting(&served.url, &ca), &served)
        .await
        .expect("connects over TLS");
    assert_eq!(next_connected(&mut served.events).await, None);
}

#[tokio::test]
async fn tls_without_trusting_the_ca_is_refused_with_the_reason() {
    let ca = LocalCa::generate("Loopback").expect("CA");
    let served = serve(&ca, &[], false).await;
    let mut options = ConnectOptions::new(&served.url);
    options.timeout = Duration::from_secs(5);
    let err = Client::connect(&options).await.unwrap_err();
    assert!(
        matches!(&err, Error::Tls(text) if text.contains("CA this computer does not trust")),
        "{err}"
    );
    // Trusting another simulator's CA is no better.
    let other = LocalCa::generate("Other line").expect("CA");
    let err = Client::connect(&trusting(&served.url, &other))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Tls(_)), "{err}");
}

#[tokio::test]
async fn mutual_tls_signs_in_with_external_as_the_certificate() {
    let ca = LocalCa::generate("Loopback").expect("CA");
    let mut served = serve(&ca, std::slice::from_ref(&ca.cert_pem), true).await;
    let mut options = trusting(&served.url, &ca);
    options.tls.client_certificate = Some(client_cert(&ca, "line-client"));
    connect_and_subscribe(&options, &served)
        .await
        .expect("mTLS + EXTERNAL");
    assert_eq!(
        next_connected(&mut served.events).await.as_deref(),
        Some("line-client")
    );
}

#[tokio::test]
async fn mutual_tls_with_a_password_listener_still_takes_external() {
    let ca = LocalCa::generate("Loopback").expect("CA");
    let served = serve_with(
        &ca,
        std::slice::from_ref(&ca.cert_pem),
        true,
        Some(("cfx".into(), "pw".into())),
    )
    .await;
    let mut options = trusting(&served.url, &ca);
    options.tls.client_certificate = Some(client_cert(&ca, "line-client"));
    connect_and_subscribe(&options, &served)
        .await
        .expect("EXTERNAL over a listener that also takes PLAIN");
    // A user name over the same mutual TLS signs in with PLAIN instead.
    options.username = Some("cfx".into());
    options.password = Some("wrong".into());
    let err = Client::connect(&options).await.unwrap_err();
    assert!(matches!(err, Error::Auth(_)), "{err}");
}

#[tokio::test]
async fn a_required_client_certificate_refuses_a_client_without_one() {
    let ca = LocalCa::generate("Loopback").expect("CA");
    let mut served = serve(&ca, std::slice::from_ref(&ca.cert_pem), true).await;
    let err = Client::connect(&trusting(&served.url, &ca))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, Error::Tls(text) if text.contains("requires a client certificate")),
        "{err}"
    );
    let reason = next_refused(&mut served.events).await;
    assert!(reason.contains("sent no certificate"), "{reason}");
}

#[tokio::test]
async fn a_client_certificate_from_another_ca_is_refused() {
    let ca = LocalCa::generate("Loopback").expect("CA");
    let stranger = LocalCa::generate("Somewhere else").expect("CA");
    let mut served = serve(&ca, std::slice::from_ref(&ca.cert_pem), true).await;
    let mut options = trusting(&served.url, &ca);
    options.tls.client_certificate = Some(client_cert(&stranger, "intruder"));
    let err = Client::connect(&options).await.unwrap_err();
    assert!(
        matches!(&err, Error::Tls(text) if text.contains("CA the server does not trust")),
        "{err}"
    );
    let reason = next_refused(&mut served.events).await;
    assert!(
        reason.contains("CA this endpoint does not trust"),
        "{reason}"
    );
}

#[tokio::test]
async fn an_optional_client_certificate_lets_both_kinds_of_client_in() {
    let ca = LocalCa::generate("Loopback").expect("CA");
    let mut served = serve(&ca, std::slice::from_ref(&ca.cert_pem), false).await;
    connect_and_subscribe(&trusting(&served.url, &ca), &served)
        .await
        .expect("anonymous over TLS");
    assert_eq!(next_connected(&mut served.events).await, None);
    let mut options = trusting(&served.url, &ca);
    options.tls.client_certificate = Some(client_cert(&ca, "with-cert"));
    let client = Client::connect(&options).await.expect("EXTERNAL");
    assert_eq!(
        next_connected(&mut served.events).await.as_deref(),
        Some("with-cert")
    );
    client.close().await;
}

#[tokio::test]
async fn a_client_certificate_over_plain_amqp_is_refused_before_connecting() {
    let ca = LocalCa::generate("Loopback").expect("CA");
    let mut options = ConnectOptions::new("amqp://127.0.0.1:1");
    options.tls.client_certificate = Some(client_cert(&ca, "x"));
    let err = Client::connect(&options).await.unwrap_err();
    assert!(
        matches!(&err, Error::Address(text) if text.contains("needs TLS")),
        "{err}"
    );
}

#[tokio::test]
async fn a_bad_key_is_reported_before_the_network() {
    let ca = LocalCa::generate("Loopback").expect("CA");
    let (cert_pem, _) = ca.issue_client("one").expect("client");
    let (_, other_key) = ca.issue_client("two").expect("client");
    let mut options = ConnectOptions::new("amqps://127.0.0.1:1");
    options.tls.client_certificate = Some(CertificateSource::Pem {
        cert_pem,
        key_pem: other_key,
        password: String::new(),
    });
    let err = Client::connect(&options).await.unwrap_err();
    assert!(
        matches!(&err, Error::Certificate(text) if text.contains("does not belong")),
        "{err}"
    );
}
