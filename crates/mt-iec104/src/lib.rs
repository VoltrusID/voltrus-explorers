//! IEC 60870-5-104 for the Voltrus tools: the APCI and ASDU codecs, the transport procedures of a
//! connection (k/w windows, t1-t3, STARTDT/STOPDT/TESTFR), a controlling station (master) and a
//! controlled station simulator (outstation).
//!
//! The ASDU layer takes the field sizes as parameters, so the same codec serves the application
//! layer of IEC 60870-5-101.
//!
//! ```no_run
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! use mt_iec104::{Master, MasterConfig, MasterEvent};
//! let (master, mut events) = Master::connect(MasterConfig::new("10.0.0.5", 2404), None).await?;
//! master.interrogation(1, mt_iec104::elements::qoi::STATION)?;
//! while let Some(event) = events.recv().await {
//!     if let MasterEvent::Asdu(asdu) = event {
//!         println!("{}", asdu.summary());
//!     }
//! }
//! # Ok(())
//! # }
//! ```

pub mod apci;
pub mod asdu;
pub mod elements;
pub mod master;
pub mod outstation;
pub mod session;
pub mod types;

pub use apci::{Apci, Apdu, FrameError, FrameReader, UFunction};
pub use asdu::{Asdu, AsduError, InfoObject, ObjectData, Sizes, describe_data};
pub use elements::{
    CommandQualifier, CounterQualifier, CounterReading, Cp56Time2a, Dpi, SetpointQualifier,
};
pub use master::{
    CommandKind, CommandMode, CommandOutcome, CommandPhase, CommandRequest, CommandStep, Master,
    MasterConfig, MasterError, MasterEvent, monitored_values, object_value,
};
pub use outstation::{
    ControlPoint, Outstation, OutstationConfig, OutstationEvent, OutstationHandle, Point,
    PointValue,
};
pub use session::{Action, Role, Session, SessionConfig, SessionState};
pub use types::{Cot, TypeId, cause};

/// One frame as seen on the wire, for a frame log.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameRecord {
    /// Sent by this side.
    pub sent: bool,
    /// The frame octets, start octet included.
    pub octets: Vec<u8>,
    /// Decoded control field, or `None` when the frame did not decode.
    pub apci: Option<Apci>,
    /// One line: format and sequence numbers, then the ASDU summary or the decode error.
    pub summary: String,
}

/// A channel that receives every frame a master or outstation sends and receives.
pub type FrameTap = tokio::sync::mpsc::UnboundedSender<FrameRecord>;

/// Describe one frame in one line: `I(5,1) M_ME_NC_1 (13) spont CA 1: IOA 101 = 20.4`,
/// `S(8)`, `U STARTDT act`, or the decode error.
pub fn describe_frame(frame: &[u8], sizes: Sizes) -> (Option<Apci>, String) {
    match Apdu::decode(frame) {
        Err(e) => (None, format!("undecodable frame: {e}")),
        Ok(apdu) => {
            let head = match apdu.apci {
                Apci::I { ns, nr } => format!("I({ns},{nr})"),
                Apci::S { nr } => format!("S({nr})"),
                Apci::U { function } => format!("U {}", function.name()),
            };
            let text = if apdu.asdu.is_empty() {
                head
            } else {
                match Asdu::decode(&apdu.asdu, sizes) {
                    Ok(asdu) => {
                        let mut s = format!("{head} {}", asdu.summary());
                        if asdu.type_id.not_used_in_104() {
                            s.push_str(" [type not allowed in 104]");
                        }
                        s
                    }
                    Err(e) => format!("{head} undecodable ASDU: {e}"),
                }
            };
            (Some(apdu.apci), text)
        }
    }
}

pub(crate) fn record(tap: &Option<FrameTap>, sent: bool, frame: &[u8], sizes: Sizes) {
    if let Some(tap) = tap {
        let (apci, summary) = describe_frame(frame, sizes);
        let _ = tap.send(FrameRecord {
            sent,
            octets: frame.to_vec(),
            apci,
            summary,
        });
    }
}

pub(crate) fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_describe_in_one_line() {
        let frame = [
            0x68, 0x12, 0x0A, 0x00, 0x02, 0x00, 0x0D, 0x01, 0x03, 0x00, 0x01, 0x00, 0x65, 0x00,
            0x00, 0x33, 0x33, 0xA3, 0x41, 0x00,
        ];
        assert_eq!(
            describe_frame(&frame, Sizes::IEC104).1,
            "I(5,1) M_ME_NC_1 (13) spont CA 1: IOA 101 = 20.4"
        );
        assert_eq!(
            describe_frame(&[0x68, 4, 7, 0, 0, 0], Sizes::IEC104).1,
            "U STARTDT act"
        );
        assert_eq!(
            describe_frame(&[0x68, 4, 1, 0, 0x10, 0], Sizes::IEC104).1,
            "S(8)"
        );
        assert!(
            describe_frame(&[0x68, 4, 0x47, 0, 0, 0], Sizes::IEC104)
                .1
                .starts_with("undecodable frame")
        );
        // A 101 type with CP24Time2a is flagged.
        let mut frame = vec![
            0x68, 0x0E, 0, 0, 0, 0, 2, 1, 3, 0, 1, 0, 1, 0, 0, 1, 0, 0, 0,
        ];
        frame[1] = (frame.len() - 2) as u8;
        assert!(
            describe_frame(&frame, Sizes::IEC104)
                .1
                .ends_with("[type not allowed in 104]")
        );
    }
}
