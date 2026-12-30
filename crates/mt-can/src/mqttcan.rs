//! CAN frames through an MQTT broker, in the form SavvyCAN and EVTV devices use: a frame arrives on `topic/<identifier>`
//! (decimal) and goes out on `topic/s/<identifier>`. The payload is the time in µs (8 bytes, low byte first), a byte of
//! flags and the data.

use std::time::Duration;

use rumqttc::{AsyncClient, Event, EventLoop, MqttOptions, Packet, QoS, SubscribeReasonCode, Transport};
use tokio::time::timeout;

use crate::bus::{BusEvent, CanHandle, channels};
use crate::error::CanError;
use crate::frame::{CanFrame, Direction, TimedFrame, now_us};

const EXTENDED: u8 = 1;
const REMOTE: u8 = 2;
const FD: u8 = 4;
const ERROR: u8 = 8;
const BRS: u8 = 0x10;
const ESI: u8 = 0x20;

fn encode(f: &CanFrame, ts_us: u64) -> Vec<u8> {
    let flag = |on: bool, bit: u8| if on { bit } else { 0 };
    let flags = flag(f.extended, EXTENDED) | flag(f.rtr, REMOTE) | flag(f.fd, FD) | flag(f.brs, BRS) | flag(f.esi, ESI);
    [&ts_us.to_le_bytes()[..], &[flags], &f.data].concat()
}

enum Incoming {
    Frame(CanFrame),
    ErrorFrame,
    Bad,
}

fn decode(topic: &str, payload: &[u8]) -> Incoming {
    let Some((id, (flags, data))) = topic.rsplit('/').next().and_then(|t| t.parse::<u32>().ok()).zip(payload.get(8..).and_then(<[u8]>::split_first)) else { return Incoming::Bad };
    if flags & ERROR != 0 {
        return Incoming::ErrorFrame;
    }
    let extended = flags & EXTENDED != 0;
    let frame = if flags & REMOTE != 0 {
        CanFrame::remote(id, extended, 0)
    } else if flags & FD != 0 {
        CanFrame::fd(id, extended, flags & BRS != 0, data).map(|f| CanFrame { esi: flags & ESI != 0, ..f })
    } else {
        CanFrame::with_ext(id, extended, data)
    };
    frame.map_or(Incoming::Bad, Incoming::Frame)
}

/// Host and port of `host`, `host:port` or `[v6]:port`.
fn host_port(address: &str, port: u16) -> (String, u16) {
    let a = address.trim();
    match a.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && (!h.contains(':') || h.ends_with(']')) && p.parse::<u16>().is_ok() => (h.trim_matches(['[', ']']).to_string(), p.parse().unwrap_or(port)),
        _ => (a.trim_matches(['[', ']']).to_string(), port),
    }
}

/// Runs the event loop until the subscription stands.
async fn greet(client: &AsyncClient, events: &mut EventLoop, topic: &str) -> Result<(), String> {
    loop {
        match events.poll().await.map_err(|e| why(&e))? {
            Event::Incoming(Packet::ConnAck(_)) => client.subscribe(format!("{topic}/+"), QoS::AtMostOnce).await.map_err(|e| e.to_string())?,
            Event::Incoming(Packet::SubAck(a)) => {
                return if a.return_codes.contains(&SubscribeReasonCode::Failure) { Err(format!("the broker does not let this user read {topic}")) } else { Ok(()) };
            }
            _ => {}
        }
    }
}

fn why(e: &rumqttc::ConnectionError) -> String {
    use rumqttc::{ConnectReturnCode as C, ConnectionError as E};
    match e {
        E::ConnectionRefused(C::BadUserNamePassword | C::NotAuthorized) => "the user name or password is wrong".into(),
        E::ConnectionRefused(c) => format!("the broker refused the connection ({c:?})"),
        E::Io(e) => e.to_string(),
        e => e.to_string(),
    }
}

pub(crate) async fn open(address: &str, tls: bool, topic: &str, user: &str, password: &str) -> Result<CanHandle, CanError> {
    let topic = topic.trim().trim_end_matches('/').to_string();
    if topic.is_empty() || topic.contains(['+', '#']) {
        return Err(CanError::Adapter("enter the topic the frames are under, without + or #".into()));
    }
    let (host, port) = host_port(address, if tls { 8883 } else { 1883 });
    if host.is_empty() {
        return Err(CanError::Adapter("enter the address of the broker".into()));
    }
    let name = format!("{host}:{port}");
    // Two clients with one name throw each other out.
    let mut options = MqttOptions::new(format!("canexp{:x}{:x}", std::process::id(), now_us()), host, port);
    options.set_keep_alive(Duration::from_secs(20)).set_clean_session(true);
    if !user.trim().is_empty() {
        options.set_credentials(user.trim(), password);
    }
    if tls {
        options.set_transport(Transport::tls_with_default_config());
    }
    let (client, mut events) = AsyncClient::new(options, 256);
    timeout(Duration::from_secs(10), greet(&client, &mut events, &topic))
        .await
        .map_err(|_| CanError::Adapter(format!("the MQTT broker at {name} did not answer")))?
        .map_err(|e| CanError::Adapter(format!("cannot connect to the MQTT broker at {name}: {e}")))?;

    let (mut d, make) = channels(format!("MQTT {name} {topic}"), true);
    // The event loop also carries what is sent, so it runs by itself and is never cut off in the middle.
    let out = d.events.clone();
    let mut pump = tokio::spawn(async move {
        loop {
            match events.poll().await {
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    let _ = out.send(match decode(&p.topic, &p.payload) {
                        Incoming::Frame(frame) => BusEvent::Frame(TimedFrame { ts_us: now_us(), dir: Direction::Rx, frame }),
                        Incoming::ErrorFrame => BusEvent::Error("error frame reported by the other end".into()),
                        Incoming::Bad => BusEvent::Error(format!("a message on {} is not a CAN frame", p.topic)),
                    });
                }
                Ok(Event::Incoming(Packet::Disconnect)) => return "the broker closed the connection".to_string(),
                Ok(_) => {}
                Err(e) => return format!("the connection to the broker was lost: {}", why(&e)),
            }
        }
    });
    Ok(make(tokio::spawn(async move {
        let reason = loop {
            tokio::select! {
                _ = &mut d.stop => break None,
                r = &mut pump => break Some(r.unwrap_or_else(|e| e.to_string())),
                q = d.requests.recv() => {
                    let Some((f, done)) = q else { break None };
                    let ts_us = now_us();
                    let sent = client.publish(format!("{topic}/s/{}", f.id), QoS::AtMostOnce, false, encode(&f, ts_us)).await.map_err(|e| CanError::Adapter(format!("sending failed: {e}")));
                    if sent.is_ok() {
                        let _ = d.events.send(BusEvent::Frame(TimedFrame { ts_us, dir: Direction::Tx, frame: f }));
                    }
                    let _ = done.send(sent);
                }
            }
        };
        if reason.is_none() {
            // Lets what was just sent leave, then says goodbye.
            let _ = client.disconnect().await;
            let _ = timeout(Duration::from_millis(500), &mut pump).await;
        }
        pump.abort();
        let _ = d.events.send(BusEvent::Closed(reason));
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_mqtt::broker::{MqttBrokerState, start_broker};
    use mt_mqtt::types::{MqttAuthConfig, MqttBrokerConfig, MqttUser};

    #[test]
    fn messages() {
        let f = CanFrame { esi: true, ..CanFrame::fd(0x18DA_F110, true, true, &[7; 12]).unwrap() };
        let m = encode(&f, 0x0102_0304);
        assert_eq!(m[..9], [4, 3, 2, 1, 0, 0, 0, 0, EXTENDED | FD | BRS | ESI]);
        assert!(matches!(decode("car/417001744", &m), Incoming::Frame(g) if g == f));
        assert!(matches!(decode("a/b/2015", &[0, 0, 0, 0, 0, 0, 0, 0, REMOTE]), Incoming::Frame(g) if g.rtr && g.id == 2015));
        assert!(matches!(decode("a/1", &[0; 8]), Incoming::Bad));
        assert!(matches!(decode("a/x", &[0; 9]), Incoming::Bad));
        assert!(matches!(decode("a/4000", &[0; 9]), Incoming::Bad), "too large for 11 bits");
        assert_eq!(host_port("broker.local:1884", 1883), ("broker.local".into(), 1884));
        assert_eq!((host_port("::1", 1883), host_port("[::1]:99", 1883)), (("::1".into(), 1883), ("::1".into(), 99)));
    }

    #[test]
    fn through_a_broker() {
        // The broker has threads of its own that do not end: leave them behind.
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async { timeout(Duration::from_secs(40), broker_round_trip()).await.unwrap() });
        rt.shutdown_background();
    }

    async fn broker_round_trip() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let state = MqttBrokerState::new();
        let auth = MqttAuthConfig { mode: "password".into(), users: vec![MqttUser { username: "me".into(), password: "secret".into() }] };
        start_broker(state, MqttBrokerConfig { enabled: true, port, auth, ..Default::default() }, None).await.unwrap();
        let addr = format!("127.0.0.1:{port}");
        for _ in 0..50 {
            if tokio::net::TcpStream::connect(&addr).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(open(&addr, false, "car", "me", "wrong").await.is_err());
        assert!(open(&addr, false, "car/#", "me", "secret").await.is_err());
        // What one sends under `car`, another sees when it listens to `car/s`, and the other way round.
        let mut a = open(&addr, false, "car", "me", "secret").await.unwrap();
        let mut b = open(&addr, false, "car/s", "me", "secret").await.unwrap();
        let mut seen = b.take_events().unwrap();
        let mut own = a.take_events().unwrap();
        let frames = [CanFrame::new(0x7DF, &[2, 1, 0]).unwrap(), CanFrame::with_ext(0x18FE_F100, true, &[]).unwrap(), CanFrame::fd(0x55, false, true, &[3; 64]).unwrap()];
        for f in &frames {
            a.send(f.clone()).await.unwrap();
        }
        for f in &frames {
            loop {
                match timeout(Duration::from_secs(5), seen.recv()).await.unwrap() {
                    Some(BusEvent::Frame(g)) => {
                        assert_eq!((g.dir, &g.frame), (Direction::Rx, f));
                        break;
                    }
                    Some(_) => {}
                    None => panic!("closed"),
                }
            }
        }
        assert!(matches!(timeout(Duration::from_secs(5), own.recv()).await.unwrap(), Some(BusEvent::Frame(g)) if g.dir == Direction::Tx));
        a.close().await;
        b.close().await;
    }
}
