//! The public BACnet/IP endpoint: the data hall's building management view (chiller CH-01,
//! CRAC/AHU, rack temperatures and humidity, incomer, IT load, PUE), values from the plant's MDP-01
//! meters. One read-only device (the Explorers' BACnet device model, mt-bacnet, as a `Responder`):
//! Who-Is, ReadProperty and ReadPropertyMultiple answered; WriteProperty answers
//! write-access-denied and SubscribeCOV service-request-denied.
//!
//! UDP from the internet can carry a forged source address, so: answers go only to the datagram's
//! source (Forwarded-NPDU and BBMD functions are dropped), answers are at most 480 octets
//! (Max_APDU 480, no segmentation), at most one I-Am per address every 2 s, and every answer is
//! charged to a per-address and a total budget.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use mt_bacnet::{DeviceIdentity, Responder, SimPointDef};
use tokio::net::UdpSocket;

use crate::guard::{UdpLimiter, UdpLimits};
use crate::sites;

pub const DEVICE_ID: u32 = 3101;
/// No ASHRAE vendor id is registered for Voltrus; 999 is what many test devices use.
pub const VENDOR_ID: u16 = 999;
pub const MAX_APDU: usize = 480;

/// (object type, instance, key in MDP-01 or a status key, name, unit).
pub const POINTS: &[(&str, u32, &str, &str, &str)] = &[
    ("analogInput", 1, "em_f3_kw", "CH-01 Chiller Power", "kW"),
    ("analogInput", 2, "em_f3_kwh", "CH-01 Chiller Energy", "kWh"),
    ("analogInput", 3, "em_f3_i", "CH-01 Chiller Current", "A"),
    (
        "analogInput",
        4,
        "em_f3_pf",
        "CH-01 Chiller Power Factor",
        "",
    ),
    ("analogInput", 5, "em_f4_kw", "CRAC-AHU Power", "kW"),
    ("analogInput", 6, "em_f4_kwh", "CRAC-AHU Energy", "kWh"),
    ("analogInput", 7, "em_f4_i", "CRAC-AHU Current", "A"),
    (
        "analogInput",
        8,
        "em_pdu1_temp",
        "Rack A01 Inlet Temperature",
        "°C",
    ),
    ("analogInput", 9, "em_pdu1_rh", "Rack A01 Humidity", "%RH"),
    (
        "analogInput",
        10,
        "em_pdu2_temp",
        "Rack A02 Inlet Temperature",
        "°C",
    ),
    ("analogInput", 11, "em_pdu2_rh", "Rack A02 Humidity", "%RH"),
    ("analogInput", 12, "em_it_kw", "IT Load (UPS Output)", "kW"),
    ("analogInput", 13, "em_pue", "PUE", ""),
    ("analogInput", 14, "em_in_kw", "Incomer Active Power", "kW"),
    (
        "analogInput",
        15,
        "em_in_dmd",
        "Incomer Demand 15 min",
        "kW",
    ),
    ("analogInput", 16, "em_in_hz", "Incomer Frequency", "Hz"),
    (
        "analogInput",
        17,
        "em_in_kwh",
        "Incomer Energy Import",
        "kWh",
    ),
    ("analogValue", 100, "heartbeat", "Server Heartbeat", ""),
    ("binaryValue", 100, "live", "Values From Demo Plant", ""),
];

pub fn responder(version: &str) -> Result<Responder> {
    let defs: Vec<SimPointDef> = POINTS
        .iter()
        .map(|(ot, instance, key, name, unit)| SimPointDef {
            key: (*key).into(),
            label: (*name).into(),
            object_type: (*ot).into(),
            object_instance: *instance,
            base: 0.0,
            variance: 0.0,
            noise: 0.0,
            period: 1,
            min: None,
            max: None,
            decimals: 2,
            unit: (!unit.is_empty()).then(|| (*unit).into()),
            is_bool: ot.starts_with("binary"),
            writable: false,
            state_text: Vec::new(),
        })
        .collect();
    Responder::new(
        DEVICE_ID,
        VENDOR_ID,
        DeviceIdentity {
            name: "Voltrus Demo Data Hall BMS".into(),
            description: "Public read-only test device: data hall chiller, CRAC/AHU, racks and energy (voltrus.id/test-servers)".into(),
            vendor_name: "Voltrus".into(),
            model_name: "voltrus-test-servers".into(),
            firmware: version.into(),
        },
        MAX_APDU,
        &defs,
    )
    .map_err(|e| anyhow!("BACnet device: {e}"))
}

pub fn update(dev: &Mutex<Responder>, sites: &sites::Shared) {
    let s = sites.read().unwrap();
    let mut d = dev.lock().unwrap();
    for (_, _, key, _, _) in POINTS {
        let v = match *key {
            "heartbeat" => s.heartbeat as f64,
            "live" => s.mdp_live as u8 as f64,
            k => s.mdp(k) as f64,
        };
        d.set_value(key, v);
    }
}

pub fn udp_limits() -> UdpLimits {
    UdpLimits {
        per_ip_packets: (10.0, 20.0),
        per_ip_bytes: (4096.0, 8192.0),
        total_packets: 200.0,
        total_bytes: 65_536.0,
    }
}

/// A Who-Is (unconfirmed request, service 8) in any BVLC/NPDU wrapping: find `10 08`.
fn is_who_is(frame: &[u8]) -> bool {
    frame.len() <= 32 && frame.windows(2).any(|w| w == [0x10, 0x08])
}

pub async fn serve(socket: UdpSocket, dev: Arc<Mutex<Responder>>) {
    let mut limiter = UdpLimiter::new(udp_limits());
    let mut last_iam: HashMap<IpAddr, Instant> = HashMap::new();
    let mut buf = [0u8; 1500];
    loop {
        let Ok((n, peer)) = socket.recv_from(&mut buf).await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let frame = &buf[..n];
        let Some((to, reply)) = dev.lock().unwrap().handle(frame, peer) else {
            continue;
        };
        let now = Instant::now();
        // I-Am answers: one per address every 2 s.
        if reply.len() > 7 && reply[6..8] == [0x10, 0x00] && is_who_is(frame) {
            if last_iam
                .get(&peer.ip())
                .is_some_and(|at| now.duration_since(*at) < Duration::from_secs(2))
            {
                continue;
            }
            if last_iam.len() > 4096 {
                last_iam.retain(|_, at| now.duration_since(*at) < Duration::from_secs(2));
            }
            last_iam.insert(peer.ip(), now);
        }
        if to == peer && limiter.allow(peer.ip(), reply.len(), now) {
            let _ = socket.send_to(&reply, to).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bvlc_unicast(apdu: &[u8]) -> Vec<u8> {
        let len = (6 + apdu.len()) as u16;
        let mut f = vec![0x81, 0x0A, (len >> 8) as u8, len as u8, 0x01, 0x00];
        f.extend_from_slice(apdu);
        f
    }

    #[test]
    fn points_are_mdp_tags_or_status() {
        for (_, _, key, _, _) in POINTS {
            assert!(
                sites::MDP_TAGS.contains(key) || ["heartbeat", "live"].contains(key),
                "{key}"
            );
        }
        responder("0.0.0").unwrap();
    }

    #[tokio::test]
    async fn serves_values_refuses_writes_and_limits_who_is() {
        let dev = Arc::new(Mutex::new(responder("0.3.0").unwrap()));
        let sites = sites::shared();
        {
            let mut s = sites.write().unwrap();
            let i = sites::MDP_TAGS
                .iter()
                .position(|k| *k == "em_f3_kw")
                .unwrap();
            s.mdp[i] = 96.5;
            s.mdp_live = true;
        }
        update(&dev, &sites);
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        tokio::spawn(serve(sock, dev.clone()));
        let c = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut buf = [0u8; 1500];
        // ReadProperty AI1 presentValue: 96.5 = 42 C1 00 00.
        c.send_to(
            &bvlc_unicast(&[
                0x00, 0x05, 0x01, 0x0C, 0x0C, 0x00, 0x00, 0x00, 0x01, 0x19, 0x55,
            ]),
            addr,
        )
        .await
        .unwrap();
        let n = tokio::time::timeout(Duration::from_secs(2), c.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&buf[n - 7..n], &[0x3E, 0x44, 0x42, 0xC1, 0x00, 0x00, 0x3F]);
        // WriteProperty AI1 -> Error write-access-denied.
        let wp = bvlc_unicast(&[
            0x00, 0x05, 0x02, 0x0F, 0x0C, 0x00, 0x00, 0x00, 0x01, 0x19, 0x55, 0x3E, 0x44, 0, 0, 0,
            0, 0x3F,
        ]);
        c.send_to(&wp, addr).await.unwrap();
        let n = tokio::time::timeout(Duration::from_secs(2), c.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&buf[6..n], &[0x50, 0x02, 0x0F, 0x91, 0x02, 0x91, 0x28]);
        // Who-Is twice: one I-Am.
        let who_is = vec![0x81, 0x0A, 0x00, 0x08, 0x01, 0x00, 0x10, 0x08];
        c.send_to(&who_is.clone(), addr).await.unwrap();
        c.send_to(&who_is, addr).await.unwrap();
        let n = tokio::time::timeout(Duration::from_secs(2), c.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&buf[6..8], &[0x10, 0x00]);
        assert!(n < 32);
        assert!(
            tokio::time::timeout(Duration::from_millis(300), c.recv(&mut buf))
                .await
                .is_err(),
            "second I-Am within 2 s"
        );
    }
}
