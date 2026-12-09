//! The network scan behind the app's "Scan network" sheet: every address of a
//! range the user chose, asked by each protocol picked who it is.
//!
//! Every probe is a handshake or an identity read and nothing else:
//! - Modbus TCP: FC 43/14 (read device identification, basic), else one
//!   holding register read (FC 03, address 0); an exception answer still
//!   counts.
//! - Siemens S7: a TCP connect, COTP and S7 setup, then the SZL module
//!   identification (`mt-s7`'s `read_cpu_info`). Never a download, write,
//!   start or stop.
//! - OPC UA: Hello, answered by Acknowledge (or Error, still OPC UA), then
//!   FindServers for the application's name.
//! - MQTT (and MQTT over TLS): CONNECT without credentials, CONNACK, then
//!   DISCONNECT when it was accepted. TLS skips certificate checks: it only
//!   identifies, and sends nothing secret.
//! - EtherNet/IP: a directed ListIdentity (`enip::discover`).
//! - BACnet/IP: a directed Who-Is (`bacnet::discover`).
//!
//! Connection attempts are paced at the spec's rate (at most
//! [`SCAN_MAX_RATE`] a second, never in bursts), at most
//! [`SCAN_MAX_IN_FLIGHT`] wait at once, and each gives up after the spec's
//! timeout. The engine stops a scan by aborting its task: every probe in
//! flight is dropped with it.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use mt_protocol::ProtocolClient;
use mt_s7::{S7Client, S7Config, S7ConnectOptions};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::{MissedTickBehavior, timeout};
use vt_protocol::{
    BacnetDiscoverSpec, EnipDiscoverSpec, SCAN_MAX_IN_FLIGHT, SCAN_MAX_RATE, SCAN_MAX_TIMEOUT_MS,
    ScanDetail, ScanEvent, ScanHit, ScanProbe, ScanProtocol, ScanRange, ScanSpec,
};

use crate::emit::Emitter;

/// The Modbus unit a probe addresses: the default of most TCP devices and
/// gateways.
const MODBUS_UNIT: u8 = 1;
/// Slots an S7 probe tries, in order: S7-1200/1500, S7-300, then 0 (some
/// S7-1500 and soft PLCs).
const S7_SLOTS: [u8; 3] = [1, 2, 0];
/// How long FindServers may take once a server said Hello.
const OPCUA_NAME_WAIT: Duration = Duration::from_secs(3);

/// Answer a [`vt_protocol::Command::ScanNetwork`] through `out`, ending with
/// [`ScanEvent::Done`] unless the task is aborted first.
pub(crate) async fn run(spec: ScanSpec, out: Emitter) {
    let range = match ScanRange::parse(&spec.range) {
        Ok(range) => range,
        Err(error) => return out.scan(done(Err(error))),
    };
    let mut probes = spec.probes;
    probes.sort();
    probes.dedup();
    if probes.is_empty() {
        return out.scan(done(Err("Pick at least one protocol to look for".into())));
    }
    let rate = spec.rate_per_s.clamp(1, SCAN_MAX_RATE);
    let wait = Duration::from_millis(spec.timeout_ms.clamp(100, SCAN_MAX_TIMEOUT_MS));
    let total = range
        .len()
        .saturating_mul(u32::try_from(probes.len()).unwrap_or(u32::MAX));
    out.scan(ScanEvent::Progress { done: 0, total });

    let mut pace = tokio::time::interval(Duration::from_secs(1) / rate);
    // A slow probe never makes up for lost time with a burst.
    pace.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let slots = Arc::new(Semaphore::new(SCAN_MAX_IN_FLIGHT));
    let mut running = JoinSet::new();
    let mut finished = 0u32;
    let report = |result: Result<Vec<ScanHit>, tokio::task::JoinError>, finished: &mut u32| {
        *finished += 1;
        for hit in result.unwrap_or_default() {
            out.scan(ScanEvent::Found(hit));
        }
        out.scan(ScanEvent::Progress {
            done: *finished,
            total,
        });
    };
    for host in range.hosts() {
        for probe in &probes {
            let Ok(slot) = Arc::clone(&slots).acquire_owned().await else {
                return;
            };
            pace.tick().await;
            while let Some(result) = running.try_join_next() {
                report(result, &mut finished);
            }
            let probe = *probe;
            running.spawn(async move {
                let hits = probe_one(host, probe, wait).await;
                drop(slot);
                hits
            });
        }
    }
    while let Some(result) = running.join_next().await {
        report(result, &mut finished);
    }
    out.scan(done(Ok(())));
}

fn done(result: Result<(), String>) -> ScanEvent {
    ScanEvent::Done {
        result,
        cancelled: false,
    }
}

async fn probe_one(host: Ipv4Addr, probe: ScanProbe, wait: Duration) -> Vec<ScanHit> {
    let target = SocketAddr::from((host, probe.port));
    match probe.protocol {
        ScanProtocol::Modbus => modbus(target, wait).await.into_iter().collect(),
        ScanProtocol::S7 => s7(target, wait).await.into_iter().collect(),
        ScanProtocol::Opcua => opcua(target, wait).await.into_iter().collect(),
        ScanProtocol::Mqtt => mqtt(target, false, wait).await.into_iter().collect(),
        ScanProtocol::MqttTls => mqtt(target, true, wait).await.into_iter().collect(),
        ScanProtocol::Enip => enip(target, wait).await,
        ScanProtocol::Bacnet => bacnet(target, wait).await,
    }
}

fn hit(target: SocketAddr, detail: ScanDetail) -> ScanHit {
    ScanHit {
        address: target.ip().to_string(),
        port: target.port(),
        vendor: String::new(),
        model: String::new(),
        name: String::new(),
        detail,
    }
}

async fn connect(target: SocketAddr, wait: Duration) -> Option<TcpStream> {
    let stream = timeout(wait, TcpStream::connect(target)).await.ok()?.ok()?;
    let _ = stream.set_nodelay(true);
    Some(stream)
}

/// Send `request` and read up to `want` bytes of the answer (at least one),
/// within `wait`.
async fn ask<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    request: &[u8],
    want: usize,
    wait: Duration,
) -> Option<Vec<u8>> {
    timeout(wait, async {
        stream.write_all(request).await.ok()?;
        stream.flush().await.ok()?;
        let mut answer = vec![0u8; want];
        let mut filled = 0;
        while filled < want {
            match stream.read(&mut answer[filled..]).await {
                Ok(0) | Err(_) => break,
                Ok(read) => filled += read,
            }
        }
        answer.truncate(filled);
        (filled > 0).then_some(answer)
    })
    .await
    .ok()
    .flatten()
}

// ── Modbus TCP ────────────────────────────────────────────────────────────

async fn modbus(target: SocketAddr, wait: Duration) -> Option<ScanHit> {
    let mut stream = connect(target, wait).await?;
    // FC 43 / MEI 14: read device identification, basic objects from 0.
    let identify = mbap(1, &[0x2B, 0x0E, 0x01, 0x00]);
    let answer = modbus_exchange(&mut stream, 1, &identify, wait).await;
    if let Some(pdu) = &answer
        && pdu.first() == Some(&0x2B)
    {
        let mut found = hit(
            target,
            ScanDetail::Modbus {
                unit: MODBUS_UNIT,
                identified: true,
            },
        );
        let objects = device_identification(pdu);
        for (id, value) in objects {
            match id {
                0 => found.vendor = value,
                1 => found.model = value,
                _ => {}
            }
        }
        return Some(found);
    }
    // No identification: one holding register read, on a new connection if
    // the device dropped the first. An exception still says Modbus.
    if answer.is_none() {
        stream = connect(target, wait).await?;
    }
    let read = mbap(2, &[0x03, 0x00, 0x00, 0x00, 0x01]);
    modbus_exchange(&mut stream, 2, &read, wait).await?;
    Some(hit(
        target,
        ScanDetail::Modbus {
            unit: MODBUS_UNIT,
            identified: false,
        },
    ))
}

fn mbap(transaction: u16, pdu: &[u8]) -> Vec<u8> {
    let length = u16::try_from(pdu.len() + 1).unwrap_or(u16::MAX);
    let mut frame = Vec::with_capacity(7 + pdu.len());
    frame.extend_from_slice(&transaction.to_be_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.push(MODBUS_UNIT);
    frame.extend_from_slice(pdu);
    frame
}

/// The PDU of a well-framed answer to `transaction`, normal or exception.
async fn modbus_exchange(
    stream: &mut TcpStream,
    transaction: u16,
    request: &[u8],
    wait: Duration,
) -> Option<Vec<u8>> {
    timeout(wait, async {
        stream.write_all(request).await.ok()?;
        let mut header = [0u8; 7];
        stream.read_exact(&mut header).await.ok()?;
        let length = usize::from(u16::from_be_bytes([header[4], header[5]]));
        if header[0..2] != transaction.to_be_bytes() || header[2..4] != [0, 0] {
            return None;
        }
        if !(2..=254).contains(&length) {
            return None;
        }
        let mut pdu = vec![0u8; length - 1];
        stream.read_exact(&mut pdu).await.ok()?;
        Some(pdu)
    })
    .await
    .ok()
    .flatten()
}

/// The objects of an FC 43/14 answer: (object id, text).
fn device_identification(pdu: &[u8]) -> Vec<(u8, String)> {
    // 2B 0E code conformity more next count, then id len value...
    let mut objects = Vec::new();
    let Some(&count) = pdu.get(6) else {
        return objects;
    };
    let mut at = 7;
    for _ in 0..count {
        let (Some(&id), Some(&len)) = (pdu.get(at), pdu.get(at + 1)) else {
            break;
        };
        let Some(value) = pdu.get(at + 2..at + 2 + usize::from(len)) else {
            break;
        };
        objects.push((id, String::from_utf8_lossy(value).trim().to_owned()));
        at += 2 + usize::from(len);
    }
    objects
}

// ── Siemens S7 ────────────────────────────────────────────────────────────

async fn s7(target: SocketAddr, wait: Duration) -> Option<ScanHit> {
    // The paced connection: nothing more is tried on a closed port.
    drop(connect(target, wait).await?);
    for slot in S7_SLOTS {
        let config = S7Config {
            id: String::new(),
            host: target.ip().to_string(),
            port: target.port(),
            rack: 0,
            slot,
            poll_interval_ms: 1000,
        };
        let options = S7ConnectOptions {
            timeout: wait,
            ..S7ConnectOptions::default()
        };
        let Ok(Ok(client)) = timeout(
            wait.saturating_mul(3),
            S7Client::connect_with_options(config, options),
        )
        .await
        else {
            continue;
        };
        let info = timeout(wait.saturating_mul(3), client.read_cpu_info())
            .await
            .ok()
            .and_then(Result::ok);
        let _ = client.disconnect().await;
        let mut found = hit(target, ScanDetail::S7 { rack: 0, slot });
        if let Some(info) = info {
            found.model = if info.module_type.is_empty() {
                info.order_code.clone()
            } else {
                info.module_type.clone()
            };
            if info.order_code.starts_with("6ES7") || info.order_code.starts_with("6AV") {
                found.vendor = "Siemens".into();
            }
            found.name = [info.as_name, info.module_name]
                .into_iter()
                .find(|name| !name.is_empty())
                .unwrap_or_default();
        }
        return Some(found);
    }
    None
}

// ── OPC UA ────────────────────────────────────────────────────────────────

async fn opcua(target: SocketAddr, wait: Duration) -> Option<ScanHit> {
    let mut stream = connect(target, wait).await?;
    let endpoint = format!("opc.tcp://{target}");
    let answer = ask(&mut stream, &opcua_hello(&endpoint), 8, wait).await?;
    // Acknowledge, or an Error (a bad URL, too many sessions): either way OPC UA.
    if !(answer.starts_with(b"ACKF") || answer.starts_with(b"ERRF")) {
        return None;
    }
    drop(stream);
    let mut found = hit(
        target,
        ScanDetail::Opcua {
            endpoint: endpoint.clone(),
        },
    );
    if let Some(name) = crate::opcua::server_name(&endpoint, OPCUA_NAME_WAIT).await {
        found.name = name;
    }
    Some(found)
}

fn opcua_hello(endpoint: &str) -> Vec<u8> {
    let url = endpoint.as_bytes();
    let size = u32::try_from(8 + 20 + 4 + url.len()).unwrap_or(u32::MAX);
    let mut hello = Vec::with_capacity(size as usize);
    hello.extend_from_slice(b"HELF");
    hello.extend_from_slice(&size.to_le_bytes());
    hello.extend_from_slice(&0u32.to_le_bytes()); // protocol version
    hello.extend_from_slice(&65_535u32.to_le_bytes()); // receive buffer
    hello.extend_from_slice(&65_535u32.to_le_bytes()); // send buffer
    hello.extend_from_slice(&0u32.to_le_bytes()); // max message size: any
    hello.extend_from_slice(&0u32.to_le_bytes()); // max chunk count: any
    hello.extend_from_slice(&i32::try_from(url.len()).unwrap_or(0).to_le_bytes());
    hello.extend_from_slice(url);
    hello
}

// ── MQTT ──────────────────────────────────────────────────────────────────

async fn mqtt(target: SocketAddr, tls: bool, wait: Duration) -> Option<ScanHit> {
    let stream = connect(target, wait).await?;
    let rc = if tls {
        let connector = tokio_rustls::TlsConnector::from(no_verify_tls()?);
        let name = rustls::pki_types::ServerName::IpAddress(target.ip().into());
        let mut stream = timeout(wait, connector.connect(name, stream))
            .await
            .ok()?
            .ok()?;
        mqtt_hello(&mut stream, wait).await?
    } else {
        let mut stream = stream;
        mqtt_hello(&mut stream, wait).await?
    };
    Some(hit(
        target,
        ScanDetail::Mqtt {
            tls,
            // 3.1.1: bad user name or password, not authorised; 5.0: the same as reason codes.
            login_needed: matches!(rc, 4 | 5 | 0x86 | 0x87),
        },
    ))
}

/// CONNECT without credentials; the CONNACK's return code. DISCONNECT
/// follows an accepted one.
async fn mqtt_hello<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    wait: Duration,
) -> Option<u8> {
    const CLIENT_ID: &[u8] = b"voltrus-tools-scan";
    let mut connect = vec![0x10, 0];
    connect.extend_from_slice(&[0, 4, b'M', b'Q', b'T', b'T', 4, 0x02, 0, 10]);
    connect.extend_from_slice(&u16::try_from(CLIENT_ID.len()).unwrap_or(0).to_be_bytes());
    connect.extend_from_slice(CLIENT_ID);
    connect[1] = u8::try_from(connect.len() - 2).unwrap_or(0);
    let answer = ask(stream, &connect, 4, wait).await?;
    // CONNACK: 0x20, remaining length, flags, return code.
    if answer.first() != Some(&0x20) || answer.len() < 4 {
        return None;
    }
    let rc = answer[3];
    if rc == 0 {
        let _ = timeout(wait, async {
            let _ = stream.write_all(&[0xE0, 0x00]).await;
            let _ = stream.flush().await;
            let _ = stream.shutdown().await;
        })
        .await;
    }
    Some(rc)
}

/// TLS that accepts any certificate: the probe only identifies the broker.
fn no_verify_tls() -> Option<Arc<rustls::ClientConfig>> {
    // ring's provider, as mt-cfx uses it: post-quantum key exchange matters
    // nothing to a probe that sends no secret.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
        .with_no_client_auth();
    Some(Arc::new(config))
}

#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

// ── EtherNet/IP and BACnet/IP ─────────────────────────────────────────────

async fn enip(target: SocketAddr, wait: Duration) -> Vec<ScanHit> {
    let spec = EnipDiscoverSpec {
        broadcast_port: None,
        directed: vec![target.to_string()],
        wait_ms: millis(wait),
    };
    let Ok(found) = crate::enip::discover(spec).await else {
        return Vec::new();
    };
    found
        .into_iter()
        .take(1)
        .map(|device| {
            let port = if device.port == 0 {
                target.port()
            } else {
                device.port
            };
            ScanHit {
                address: target.ip().to_string(),
                port,
                vendor: device.vendor,
                model: device.product,
                name: String::new(),
                detail: ScanDetail::Enip {
                    device_type: device.device_type,
                    revision: device.revision,
                },
            }
        })
        .collect()
}

async fn bacnet(target: SocketAddr, wait: Duration) -> Vec<ScanHit> {
    let spec = BacnetDiscoverSpec {
        bind: IpAddr::from(Ipv4Addr::UNSPECIFIED).to_string(),
        broadcast_port: None,
        directed: vec![target.to_string()],
        wait_ms: millis(wait),
    };
    let Ok(found) = crate::bacnet::discover(spec).await else {
        return Vec::new();
    };
    found
        .into_iter()
        .map(|device| ScanHit {
            address: target.ip().to_string(),
            port: target.port(),
            vendor: device.vendor,
            model: String::new(),
            name: String::new(),
            detail: ScanDetail::Bacnet {
                instance: device.instance,
            },
        })
        .collect()
}

fn millis(wait: Duration) -> u64 {
    u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_identification_objects_are_read() {
        // 2B 0E 01 01 00 00 03, then VendorName, ProductCode, Revision.
        let mut pdu = vec![0x2B, 0x0E, 0x01, 0x01, 0x00, 0x00, 0x03];
        for (id, text) in [(0u8, "Acme"), (1, "PM-55"), (2, "v1.2")] {
            pdu.push(id);
            pdu.push(u8::try_from(text.len()).expect("short"));
            pdu.extend_from_slice(text.as_bytes());
        }
        assert_eq!(
            device_identification(&pdu),
            [
                (0, "Acme".to_owned()),
                (1, "PM-55".to_owned()),
                (2, "v1.2".to_owned())
            ]
        );
        // A truncated answer keeps what was whole.
        assert_eq!(device_identification(&pdu[..13]).len(), 1);
    }

    #[test]
    fn hello_is_framed() {
        let hello = opcua_hello("opc.tcp://127.0.0.1:4840");
        assert_eq!(&hello[..4], b"HELF");
        let size = u32::from_le_bytes(hello[4..8].try_into().expect("4 bytes"));
        assert_eq!(size as usize, hello.len());
    }
}
