//! UDS diagnostics (ISO 14229) over [`crate::obd::Client`]: finding control units, reading their data identifiers and
//! trouble codes, and values taken out of any answer. The functions here only read; [`changes_the_unit`] says which raw
//! requests can do more.

use std::collections::HashSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::CanError;
use crate::obd::{Client, Route};
use crate::protocols::{nrc_name, obd_dtc};

/// Time a unit gets to react while looking for units. Gateways take a few tens of ms.
const KNOCK: Duration = Duration::from_millis(50);

/// Looks for control units by sending "tester present" (3E 00), which changes nothing, to the diagnostic identifiers:
/// 700-7FF, or 18DAxxF1 with 29-bit ones. `busy` are identifiers already on the bus: they belong to someone and are left
/// alone. `step` hears of progress (0 to 1) and stops the search by returning false.
pub async fn find_units(c: &mut Client, ext: bool, busy: &HashSet<u32>, mut step: impl FnMut(f64) -> bool) -> Result<Vec<Route>, CanError> {
    let ids: Vec<u32> = if ext { (0..=0xFFu32).filter(|u| *u != 0xF1).map(|u| 0x18DA_00F1 | u << 8).collect() } else { (0x700..=0x7FF).filter(|i| *i != 0x7DF).collect() };
    let mut found: Vec<Route> = Vec::new();
    for (n, &tx) in ids.iter().enumerate() {
        if !step(n as f64 / ids.len() as f64) {
            break;
        }
        // The identifiers units answer on are not for asking.
        if busy.contains(&tx) || found.iter().any(|r| r.rx == tx) {
            continue;
        }
        for rx in c.knock(tx, ext, KNOCK).await? {
            if busy.contains(&rx) || found.iter().any(|r| r.rx == rx) {
                continue;
            }
            // Ask again to be sure who answers: a slow unit may have been the one asked just before.
            for tx in [Some(tx), n.checked_sub(1).map(|p| ids[p])].into_iter().flatten() {
                let route = Route { tx, rx, ext };
                if c.request(route, &[0x3E, 0]).await?.is_some() {
                    found.push(route);
                    break;
                }
            }
        }
    }
    step(1.0);
    Ok(found)
}

/// Data identifiers every unit may have (ISO 14229-1, F180-F19E).
pub const IDENTIFICATION: [(u16, &str); 15] = [
    (0xF190, "VIN"),
    (0xF197, "System name"),
    (0xF187, "Spare part number"),
    (0xF18A, "System supplier"),
    (0xF18B, "Manufacturing date"),
    (0xF18C, "Serial number"),
    (0xF191, "Hardware number"),
    (0xF192, "Supplier hardware number"),
    (0xF193, "Supplier hardware version"),
    (0xF188, "Software number"),
    (0xF189, "Software version"),
    (0xF194, "Supplier software number"),
    (0xF195, "Supplier software version"),
    (0xF199, "Programming date"),
    (0xF186, "Active session"),
];

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataValue {
    pub did: u16,
    pub name: Option<&'static str>,
    pub data: Vec<u8>,
    /// The data as text, when it is text.
    pub text: Option<String>,
    /// The unit has it but does not give it out now: why.
    pub refused: Option<String>,
}

/// Text when every byte is printable, apart from padding at the end.
fn as_text(d: &[u8]) -> Option<String> {
    let end = d.iter().rposition(|b| !matches!(b, 0 | 0xFF | b' ')).map_or(0, |i| i + 1);
    let d = &d[..end];
    (d.len() >= 3 && d.iter().all(|b| (0x20..0x7F).contains(b))).then(|| d.iter().map(|b| *b as char).collect())
}

enum Read {
    Value(DataValue),
    /// The unit does not have it.
    Absent,
    /// The unit does not know the service at all.
    NoService(u8),
    Silent,
}

async fn read_did(c: &mut Client, r: Route, did: u16) -> Result<Read, CanError> {
    let [h, l] = did.to_be_bytes();
    let name = IDENTIFICATION.iter().find(|i| i.0 == did).map(|i| i.1);
    Ok(match c.request(r, &[0x22, h, l]).await? {
        None => Read::Silent,
        Some(Ok(p)) => {
            let data = p.get(3..).unwrap_or(&[]).to_vec();
            Read::Value(DataValue { did, name, text: as_text(&data), data, refused: None })
        }
        Some(Err(code @ (0x11 | 0x7F))) => Read::NoService(code),
        Some(Err(code @ (0x21 | 0x22 | 0x33 | 0x7E))) => Read::Value(DataValue { did, name, data: Vec::new(), text: None, refused: Some(nrc_name(code).into()) }),
        Some(Err(_)) => Read::Absent,
    })
}

fn no_service(code: u8) -> CanError {
    CanError::Unsupported(format!("The control unit does not offer reading data (service 22): {}.", nrc_name(code)))
}

/// Unanswered requests in a row before a unit counts as gone.
const GONE: u32 = 5;

/// Reads data identifiers one after the other; the ones the unit does not have are left out. `step` gets the progress
/// and each value found, and stops by returning false.
pub async fn read_data(c: &mut Client, r: Route, dids: impl ExactSizeIterator<Item = u16>, mut step: impl FnMut(f64, Option<&DataValue>) -> bool) -> Result<Vec<DataValue>, CanError> {
    let (mut out, mut silent, total) = (Vec::new(), 0, dids.len());
    for (n, did) in dids.enumerate() {
        let mut found = None;
        match read_did(c, r, did).await? {
            Read::Value(v) => {
                silent = 0;
                out.push(v);
                found = out.last();
            }
            Read::Absent => silent = 0,
            Read::NoService(code) => return Err(no_service(code)),
            Read::Silent => {
                silent += 1;
                if silent >= GONE {
                    return Err(CanError::Unsupported(format!("The control unit stopped answering at {did:04X}. Is the ignition still on?")));
                }
            }
        }
        if !step((n + 1) as f64 / total as f64, found) {
            break;
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fault {
    /// `P0A7E-00`: the code and its failure type.
    pub code: String,
    /// Failing right now.
    pub active: bool,
    pub pending: bool,
    pub confirmed: bool,
}

/// Reads the trouble codes that are failing, pending or confirmed (19 02). `None` when the unit does not answer.
pub async fn faults(c: &mut Client, r: Route) -> Result<Option<Vec<Fault>>, CanError> {
    match c.request(r, &[0x19, 2, 0x0D]).await? {
        None => Ok(None),
        Some(Err(code)) => Err(CanError::Unsupported(format!("The control unit refused to list trouble codes: {}.", nrc_name(code)))),
        Some(Ok(p)) => Ok(Some(
            p.get(3..)
                .unwrap_or(&[])
                .chunks_exact(4)
                .map(|d| Fault { code: format!("{}-{:02X}", obd_dtc(d[0], d[1]), d[2]), active: d[3] & 1 != 0, pending: d[3] & 4 != 0, confirmed: d[3] & 8 != 0 })
                .collect(),
        )),
    }
}

/// Whether a raw request can do more than read: everything but the services known to only read.
pub fn changes_the_unit(request: &[u8]) -> bool {
    match request {
        [0x01 | 0x02 | 0x03 | 0x06 | 0x07 | 0x09 | 0x0A | 0x19 | 0x1A | 0x21 | 0x22 | 0x23 | 0x24 | 0x2A | 0x3E, ..] => false,
        // The default session is where a unit is anyway; the extended one unlocks functions but changes nothing itself.
        [0x10, s] => !matches!(s & 0x7F, 1 | 3),
        _ => true,
    }
}

// ── Values the user describes ──

/// A number taken out of the answer to a request: `raw * scale + offset`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Custom {
    pub key: String,
    pub route: Route,
    pub request: Vec<u8>,
    /// First byte, counted from 0 after the service and identifier the answer repeats.
    pub byte: usize,
    /// 1 to 4 bytes.
    pub length: usize,
    pub little_endian: bool,
    pub signed: bool,
    pub scale: f64,
    pub offset: f64,
}

/// Bytes an answer repeats from the request before the data starts.
fn header(service: u8) -> usize {
    match service {
        0x22 => 3,
        0x01 | 0x02 | 0x09 | 0x21 | 0x1A => 2,
        _ => 1,
    }
}

impl Custom {
    pub fn check(&self) -> Result<(), String> {
        if self.request.is_empty() {
            return Err("The request is empty.".into());
        }
        if changes_the_unit(&self.request) {
            return Err(format!("Service {:02X} can change the control unit, so it cannot be asked over and over.", self.request[0]));
        }
        if !(1..=4).contains(&self.length) {
            return Err("A value has 1 to 4 bytes.".into());
        }
        if !self.scale.is_finite() || !self.offset.is_finite() {
            return Err("Scale and offset must be numbers.".into());
        }
        Ok(())
    }

    pub fn decode(&self, answer: &[u8]) -> Option<f64> {
        let at = header(*self.request.first()?) + self.byte;
        let d = answer.get(at..at + self.length)?;
        let push = |v: u64, b: &u8| v << 8 | *b as u64;
        let raw = if self.little_endian { d.iter().rev().fold(0, push) } else { d.iter().fold(0, push) };
        let bits = self.length as u32 * 8;
        let raw = if self.signed && raw >> (bits - 1) & 1 == 1 { raw as f64 - (1u64 << bits) as f64 } else { raw as f64 };
        Some(raw * self.scale + self.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{BusEvent, VirtualBus};
    use crate::frame::{CanFrame, Direction};
    use crate::obd::tests::client;
    use crate::sim::{SimAction, Simulator};

    const BATTERY: Route = Route { tx: 0x7E4, rx: 0x7EC, ext: false };

    #[tokio::test(start_paused = true)]
    async fn the_simulated_battery_unit() {
        let bus = VirtualBus::new();
        let sim = Simulator::start(&bus);
        let (mut c, _h) = client(&bus);
        // 711 is the heartbeat of the CANopen node on this bus.
        let mut steps = 0;
        let units = find_units(&mut c, false, &HashSet::from([0x711]), |_| { steps += 1; true }).await.unwrap();
        assert_eq!(units, vec![Route { tx: 0x7E0, rx: 0x7E8, ext: false }, BATTERY]);
        assert!(steps > 200);
        assert!(find_units(&mut c, false, &HashSet::new(), |p| p < 0.1).await.unwrap().is_empty(), "can be stopped");

        let ids = read_data(&mut c, BATTERY, IDENTIFICATION.iter().map(|i| i.0), |_, _| true).await.unwrap();
        assert_eq!(ids.iter().map(|v| (v.name.unwrap(), v.text.as_deref().unwrap())).collect::<Vec<_>>(), vec![("Serial number", "BMS-SIM-0042"), ("Supplier software version", "1.4.2")]);
        let all = read_data(&mut c, BATTERY, 0x00F0..0x0110, |_, _| true).await.unwrap();
        assert_eq!((all.len(), all[0].did, all[0].data.len()), (1, 0x0101, 6));

        assert_eq!(faults(&mut c, BATTERY).await.unwrap(), Some(vec![]));
        sim.apply(SimAction::SetFault { active: true }).await;
        assert_eq!(faults(&mut c, BATTERY).await.unwrap(), Some(vec![Fault { code: "P0A7E-00".into(), active: true, pending: true, confirmed: true }]));

        let soc = Custom { key: "soc".into(), route: BATTERY, request: vec![0x22, 1, 1], byte: 0, length: 1, little_endian: false, signed: false, scale: 0.5, offset: 0.0 };
        let p = c.request(BATTERY, &soc.request).await.unwrap().unwrap().unwrap();
        assert!((40.0..80.0).contains(&soc.decode(&p).unwrap()));
        assert!((200.0..1000.0).contains(&Custom { byte: 1, length: 2, scale: 0.1, ..soc.clone() }.decode(&p).unwrap()));
        // The engine unit does not know UDS reads.
        assert!(faults(&mut c, Route { tx: 0x7E0, rx: 0x7E8, ext: false }).await.unwrap().is_none());
        let gone = read_data(&mut c, Route { tx: 0x7A0, rx: 0x7A8, ext: false }, 0..100u16, |_, _| true).await.unwrap_err();
        assert!(gone.to_string().contains("stopped answering"), "{gone}");
        sim.stop().await;
    }

    /// A unit that takes a long request two frames at a time, with a "wait" in between.
    #[tokio::test]
    async fn long_requests() {
        let bus = VirtualBus::new();
        let mut unit = bus.attach();
        let mut ev = unit.take_events().unwrap();
        let tx = unit.sender();
        tokio::spawn(async move {
            let say = |d: &[u8]| tx.send(CanFrame::with_ext(0x18DA_F140, true, d).unwrap());
            let (mut got, mut total, mut frames) = (Vec::new(), 0, 0);
            while let Some(e) = ev.recv().await {
                let BusEvent::Frame(f) = e else { continue };
                if f.dir == Direction::Tx || f.frame.id != 0x18DA_40F1 {
                    continue;
                }
                let d = f.frame.data;
                match d[0] >> 4 {
                    1 => {
                        total = ((d[0] & 15) as usize) << 8 | d[1] as usize;
                        got = d[2..].to_vec();
                        say(&[0x31, 0, 0]).await.unwrap();
                        say(&[0x30, 2, 1]).await.unwrap();
                    }
                    2 => {
                        frames += 1;
                        assert_eq!(d[0] & 15, (frames % 16) as u8);
                        got.extend(&d[1..]);
                        if got.len() >= total {
                            got.truncate(total);
                            let sum = got.iter().fold(0u8, |a, b| a.wrapping_add(*b));
                            say(&[4, 0x6E, got[1], got[2], sum]).await.unwrap();
                        } else if frames % 2 == 0 {
                            say(&[0x30, 2, 0xF5]).await.unwrap();
                        }
                    }
                    _ => {}
                }
            }
        });
        let (mut c, _h) = client(&bus);
        let r = Route { tx: 0x18DA_40F1, rx: 0x18DA_F140, ext: true };
        let mut q = vec![0x2E, 0x12, 0x34];
        q.extend((0..150).map(|i| i as u8));
        let sum = q.iter().fold(0u8, |a, b| a.wrapping_add(*b));
        assert_eq!(c.request(r, &q).await.unwrap(), Some(Ok(vec![0x6E, 0x12, 0x34, sum])));
        assert_eq!(c.request(Route { tx: 1, ..r }, &q).await.unwrap(), None, "nobody there");
        assert!(c.request(r, &[]).await.is_err() && c.request(r, &[0; 4096]).await.is_err());
    }

    #[test]
    fn what_only_reads() {
        for r in [&[0x22, 0xF1, 0x90][..], &[0x19, 2, 0xFF], &[0x3E, 0], &[0x10, 3], &[0x10, 0x81], &[0x21, 1], &[9, 2]] {
            assert!(!changes_the_unit(r), "{r:02X?}");
        }
        for r in [&[0x10, 2][..], &[0x10], &[0x11, 1], &[0x14, 0xFF, 0xFF, 0xFF], &[0x04], &[0x27, 1], &[0x2E, 0, 1, 2], &[0x2F], &[0x31, 1], &[0x34], &[0x08], &[0xBA], &[]] {
            assert!(changes_the_unit(r), "{r:02X?}");
        }
    }

    #[test]
    fn custom_values() {
        let v = Custom { key: "x".into(), route: BATTERY, request: vec![0x21, 1], byte: 1, length: 2, little_endian: false, signed: true, scale: 0.1, offset: 5.0 };
        assert!((v.decode(&[0x61, 1, 9, 0xFF, 0x9C]).unwrap() + 5.0).abs() < 1e-9);
        assert!((Custom { little_endian: true, signed: false, offset: 0.0, ..v.clone() }.decode(&[0x61, 1, 9, 0x10, 0x01]).unwrap() - 27.2).abs() < 1e-9);
        assert_eq!(v.decode(&[0x61, 1, 9, 0xFF]), None);
        assert!(v.check().is_ok());
        assert!(Custom { request: vec![0x2E, 0, 1], ..v.clone() }.check().unwrap_err().contains("2E"));
        assert!(Custom { length: 5, ..v }.check().is_err());
    }
}
