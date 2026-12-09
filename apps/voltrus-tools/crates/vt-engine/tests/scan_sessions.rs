//! The network scan against the engine's own simulators on loopback, the way the app's scan sheet
//! drives it: every protocol found with its identity, nothing found where nothing listens, a range
//! too big refused before anything is sent, and Close stopping a scan. Only 127.0.0.1 is scanned.

mod common;
use common::free_port;

use std::path::PathBuf;
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use vt_protocol::{
    BacnetDeviceSpec, Command, EnipAdapterSpec, Event, EventKind, ModbusSlaveSpec, MqttBrokerSpec,
    OpcuaServerSpec, S7ServerSpec, ScanDetail, ScanEvent, ScanHit, ScanProbe, ScanProtocol,
    ScanSpec, SessionId, SessionSpec, SessionState,
};

static PKI: Once = Once::new();

fn pki_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!("vt-engine-scan-{}", std::process::id()));
    PKI.call_once(|| {
        let _ = std::fs::remove_dir_all(&root);
        vt_engine::opcua::set_pki_root(root.clone());
    });
    root
}

fn next(events: &async_channel::Receiver<Event>, deadline: Instant) -> Event {
    loop {
        match events.try_recv() {
            Ok(event) => return event,
            Err(_) => {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for the engine"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

/// Opens every simulator and waits until each listens.
fn start(
    engine: &vt_engine::EngineHandle,
    events: &async_channel::Receiver<Event>,
    sims: &[(SessionId, SessionSpec)],
) {
    for (session, spec) in sims {
        engine.send(Command::Open {
            session: *session,
            spec: spec.clone(),
        });
    }
    let mut waiting: Vec<SessionId> = sims.iter().map(|(session, _)| *session).collect();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !waiting.is_empty() {
        let event = next(events, deadline);
        match event.kind {
            EventKind::State(SessionState::Listening { .. }) => {
                waiting.retain(|session| *session != event.session);
            }
            EventKind::State(SessionState::Closed { error }) => {
                panic!("simulator {} did not start: {error:?}", event.session)
            }
            _ => {}
        }
    }
}

/// What a scan reported: its hits, its last progress and how it ended.
struct Outcome {
    hits: Vec<ScanHit>,
    progress: Option<(u32, u32)>,
    result: Result<(), String>,
    cancelled: bool,
}

fn finish(events: &async_channel::Receiver<Event>, scan: SessionId) -> Outcome {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut hits = Vec::new();
    let mut progress = None;
    loop {
        let event = next(events, deadline);
        if event.session != scan {
            continue;
        }
        match event.kind {
            EventKind::Scan(ScanEvent::Found(hit)) => hits.push(hit),
            EventKind::Scan(ScanEvent::Progress { done, total }) => {
                if let Some((before, _)) = progress {
                    assert!(done >= before, "progress went back");
                }
                progress = Some((done, total));
            }
            EventKind::Scan(ScanEvent::Done { result, cancelled }) => {
                return Outcome {
                    hits,
                    progress,
                    result,
                    cancelled,
                };
            }
            other => panic!("a scan sent {other:?}"),
        }
    }
}

/// A TLS front on loopback for the broker simulator (which speaks plain MQTT), with a
/// self-signed certificate: what an MQTTS broker looks like to the scan.
fn tls_front(broker: u16) -> u16 {
    let port = free_port();
    let key = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).expect("cert");
    let cert = key.cert.der().clone();
    let private = rustls::pki_types::PrivateKeyDer::Pkcs8(key.signing_key.serialize_der().into());
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(vec![cert], private)
        .expect("server config");
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("runtime");
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind(("127.0.0.1", port)))
        .expect("the TLS front binds");
    std::thread::spawn(move || {
        runtime.block_on(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(socket).await else {
                        return;
                    };
                    let Ok(mut plain) = tokio::net::TcpStream::connect(("127.0.0.1", broker)).await
                    else {
                        return;
                    };
                    let _ = tokio::io::copy_bidirectional(&mut tls, &mut plain).await;
                });
            }
        });
    });
    port
}

fn found(hits: &[ScanHit], protocol: ScanProtocol, port: u16) -> &ScanHit {
    hits.iter()
        .find(|hit| hit.protocol() == protocol && hit.port == port)
        .unwrap_or_else(|| panic!("no {protocol:?} on {port}; found {hits:#?}"))
}

#[test]
fn a_loopback_scan_finds_every_simulator_and_who_it_is() {
    pki_root();
    let (engine, events) = vt_engine::start().expect("the engine starts");
    let modbus = free_port();
    let s7 = free_port();
    let opcua = free_port();
    let mqtt = free_port();
    let enip = free_port();
    let bacnet = free_port();
    let closed = free_port();
    start(
        &engine,
        &events,
        &[
            (
                SessionId(1),
                SessionSpec::ModbusSlave(ModbusSlaveSpec {
                    port: modbus,
                    ..ModbusSlaveSpec::default()
                }),
            ),
            (
                SessionId(2),
                SessionSpec::S7Server(S7ServerSpec {
                    port: s7,
                    ..S7ServerSpec::default()
                }),
            ),
            (
                SessionId(3),
                SessionSpec::OpcuaServer(OpcuaServerSpec {
                    port: opcua,
                    ..OpcuaServerSpec::default()
                }),
            ),
            (
                SessionId(4),
                SessionSpec::MqttBroker(MqttBrokerSpec {
                    port: mqtt,
                    ..MqttBrokerSpec::default()
                }),
            ),
            (
                SessionId(5),
                SessionSpec::EnipAdapter(EnipAdapterSpec {
                    port: enip,
                    ..EnipAdapterSpec::default()
                }),
            ),
            (
                SessionId(6),
                SessionSpec::BacnetDevice(BacnetDeviceSpec {
                    port: bacnet,
                    device_instance: 4321,
                    ..BacnetDeviceSpec::default()
                }),
            ),
        ],
    );
    let mqtts = tls_front(mqtt);

    let probes = vec![
        ScanProbe {
            protocol: ScanProtocol::Modbus,
            port: modbus,
        },
        ScanProbe {
            protocol: ScanProtocol::S7,
            port: s7,
        },
        ScanProbe {
            protocol: ScanProtocol::Opcua,
            port: opcua,
        },
        ScanProbe {
            protocol: ScanProtocol::Mqtt,
            port: mqtt,
        },
        ScanProbe {
            protocol: ScanProtocol::MqttTls,
            port: mqtts,
        },
        ScanProbe {
            protocol: ScanProtocol::Enip,
            port: enip,
        },
        ScanProbe {
            protocol: ScanProtocol::Bacnet,
            port: bacnet,
        },
        // Nothing listens here, and the other protocols' ports answer only their own.
        ScanProbe {
            protocol: ScanProtocol::Modbus,
            port: closed,
        },
        ScanProbe {
            protocol: ScanProtocol::Modbus,
            port: mqtt,
        },
        ScanProbe {
            protocol: ScanProtocol::Opcua,
            port: s7,
        },
        ScanProbe {
            protocol: ScanProtocol::Mqtt,
            port: opcua,
        },
    ];
    let total = u32::try_from(probes.len()).expect("few");
    let scan = SessionId(100);
    engine.send(Command::ScanNetwork {
        session: scan,
        spec: ScanSpec {
            range: "localhost".into(),
            probes,
            rate_per_s: 100,
            timeout_ms: 1500,
        },
    });
    let outcome = finish(&events, scan);
    assert_eq!(outcome.result, Ok(()));
    assert!(!outcome.cancelled);
    assert_eq!(outcome.progress, Some((total, total)));
    let hits = outcome.hits;
    assert_eq!(hits.len(), 7, "{hits:#?}");
    assert!(
        hits.iter().all(|hit| hit.address == "127.0.0.1"),
        "{hits:#?}"
    );

    let hit = found(&hits, ScanProtocol::Modbus, modbus);
    assert!(matches!(hit.detail, ScanDetail::Modbus { unit: 1, .. }));

    let hit = found(&hits, ScanProtocol::S7, s7);
    assert!(matches!(hit.detail, ScanDetail::S7 { rack: 0, slot: 1 }));
    assert!(
        !hit.model.is_empty(),
        "the CPU's module identification: {hit:?}"
    );

    let hit = found(&hits, ScanProtocol::Opcua, opcua);
    assert_eq!(
        hit.detail,
        ScanDetail::Opcua {
            endpoint: format!("opc.tcp://127.0.0.1:{opcua}")
        }
    );
    assert!(
        !hit.name.is_empty(),
        "the server's application name: {hit:?}"
    );

    let hit = found(&hits, ScanProtocol::Mqtt, mqtt);
    assert_eq!(
        hit.detail,
        ScanDetail::Mqtt {
            tls: false,
            login_needed: false
        }
    );
    let hit = found(&hits, ScanProtocol::MqttTls, mqtts);
    assert_eq!(
        hit.detail,
        ScanDetail::Mqtt {
            tls: true,
            login_needed: false
        }
    );

    let hit = found(&hits, ScanProtocol::Enip, enip);
    assert!(!hit.vendor.is_empty() && !hit.model.is_empty(), "{hit:?}");

    let hit = found(&hits, ScanProtocol::Bacnet, bacnet);
    assert_eq!(hit.detail, ScanDetail::Bacnet { instance: 4321 });

    engine.send(Command::Shutdown);
}

#[test]
fn big_ranges_are_refused_and_close_stops_a_scan() {
    let (engine, events) = vt_engine::start().expect("the engine starts");
    let refused = SessionId(1);
    engine.send(Command::ScanNetwork {
        session: refused,
        spec: ScanSpec {
            range: "10.0.0.0/16".into(),
            probes: vec![ScanProbe::standard(ScanProtocol::Modbus)],
            rate_per_s: 50,
            timeout_ms: 800,
        },
    });
    let outcome = finish(&events, refused);
    let error = outcome.result.expect_err("a /16 is refused");
    assert!(error.contains("at most 1024"), "{error}");
    assert!(outcome.hits.is_empty() && outcome.progress.is_none());

    // Many closed ports on loopback, slowly: the scan is still going when it is stopped.
    let slow = SessionId(2);
    let first = free_port();
    engine.send(Command::ScanNetwork {
        session: slow,
        spec: ScanSpec {
            range: "127.0.0.1".into(),
            probes: (0..100)
                .map(|offset| ScanProbe {
                    protocol: ScanProtocol::Modbus,
                    port: first + offset,
                })
                .collect(),
            rate_per_s: 10,
            timeout_ms: 300,
        },
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let event = next(&events, deadline);
        if event.session == slow
            && matches!(event.kind, EventKind::Scan(ScanEvent::Progress { done, .. }) if done >= 2)
        {
            break;
        }
    }
    engine.send(Command::Close { session: slow });
    let outcome = finish(&events, slow);
    assert!(outcome.cancelled);
    let (done, total) = outcome.progress.unwrap_or((0, 100));
    assert!(done < total, "stopped early: {done} of {total}");
    // Nothing more from it.
    std::thread::sleep(Duration::from_millis(400));
    while let Ok(event) = events.try_recv() {
        assert_ne!(event.session, slow, "{event:?} after the scan stopped");
    }
    engine.send(Command::Shutdown);
}
