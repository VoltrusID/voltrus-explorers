//! Application protocol control information (APCI) of IEC 60870-5-104: the start octet 0x68, the
//! length of the APDU and four control octets in I, S or U format.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Start octet of every APDU.
pub const START: u8 = 0x68;
/// Largest APDU length (control field and ASDU), so an APDU is at most 255 octets.
pub const MAX_LENGTH: usize = 253;
/// Largest ASDU an I frame can carry.
pub const MAX_ASDU: usize = MAX_LENGTH - 4;
/// Sequence numbers count modulo 2^15.
pub const SEQ_MOD: u16 = 1 << 15;

/// U-format functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UFunction {
    StartDtAct,
    StartDtCon,
    StopDtAct,
    StopDtCon,
    TestFrAct,
    TestFrCon,
}

impl UFunction {
    pub fn octet(self) -> u8 {
        match self {
            Self::StartDtAct => 0x07,
            Self::StartDtCon => 0x0B,
            Self::StopDtAct => 0x13,
            Self::StopDtCon => 0x23,
            Self::TestFrAct => 0x43,
            Self::TestFrCon => 0x83,
        }
    }

    pub fn from_octet(b: u8) -> Option<Self> {
        Some(match b {
            0x07 => Self::StartDtAct,
            0x0B => Self::StartDtCon,
            0x13 => Self::StopDtAct,
            0x23 => Self::StopDtCon,
            0x43 => Self::TestFrAct,
            0x83 => Self::TestFrCon,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::StartDtAct => "STARTDT act",
            Self::StartDtCon => "STARTDT con",
            Self::StopDtAct => "STOPDT act",
            Self::StopDtCon => "STOPDT con",
            Self::TestFrAct => "TESTFR act",
            Self::TestFrCon => "TESTFR con",
        }
    }

    /// The confirmation of an activation, `None` for a confirmation.
    pub fn confirmation(self) -> Option<Self> {
        match self {
            Self::StartDtAct => Some(Self::StartDtCon),
            Self::StopDtAct => Some(Self::StopDtCon),
            Self::TestFrAct => Some(Self::TestFrCon),
            _ => None,
        }
    }
}

/// The control field of an APDU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "camelCase")]
pub enum Apci {
    /// Numbered information transfer: send and receive sequence numbers.
    I { ns: u16, nr: u16 },
    /// Numbered supervisory function: acknowledges up to `nr`.
    S { nr: u16 },
    /// Unnumbered control function.
    U { function: UFunction },
}

impl Apci {
    /// The four control octets.
    pub fn control(&self) -> [u8; 4] {
        match *self {
            Self::I { ns, nr } => {
                let ns = (ns % SEQ_MOD) << 1;
                let nr = (nr % SEQ_MOD) << 1;
                [ns as u8, (ns >> 8) as u8, nr as u8, (nr >> 8) as u8]
            }
            Self::S { nr } => {
                let nr = (nr % SEQ_MOD) << 1;
                [0x01, 0, nr as u8, (nr >> 8) as u8]
            }
            Self::U { function } => [function.octet(), 0, 0, 0],
        }
    }
}

/// An APDU: control field and, for I frames, the ASDU octets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Apdu {
    pub apci: Apci,
    pub asdu: Vec<u8>,
}

/// Why octets are not a valid APDU.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FrameError {
    #[error("expected start octet 0x68, got {0:#04x}")]
    BadStart(u8),
    #[error("APDU length {0} is outside 4-253")]
    BadLength(usize),
    #[error("{0} frame carries {1} octets of ASDU; only I frames carry an ASDU")]
    UnexpectedAsdu(&'static str, usize),
    #[error("I frame without an ASDU")]
    EmptyIFrame,
    #[error("unknown U-format function {0:#04x}")]
    BadUFunction(u8),
    #[error("reserved bits set in an {0} frame's control field")]
    ReservedBits(&'static str),
    #[error("ASDU of {0} octets does not fit an APDU (at most 249)")]
    AsduTooLong(usize),
}

impl Apdu {
    pub fn i(ns: u16, nr: u16, asdu: Vec<u8>) -> Self {
        Self {
            apci: Apci::I { ns, nr },
            asdu,
        }
    }

    pub fn s(nr: u16) -> Self {
        Self {
            apci: Apci::S { nr },
            asdu: Vec::new(),
        }
    }

    pub fn u(function: UFunction) -> Self {
        Self {
            apci: Apci::U { function },
            asdu: Vec::new(),
        }
    }

    /// The frame on the wire: start, length, control field, ASDU.
    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        if self.asdu.len() > MAX_ASDU {
            return Err(FrameError::AsduTooLong(self.asdu.len()));
        }
        let mut out = Vec::with_capacity(6 + self.asdu.len());
        out.push(START);
        out.push((4 + self.asdu.len()) as u8);
        out.extend_from_slice(&self.apci.control());
        out.extend_from_slice(&self.asdu);
        Ok(out)
    }

    /// Decode one complete frame (start octet through the end of the ASDU). Strict: reserved bits
    /// and an ASDU on an S or U frame are errors.
    pub fn decode(frame: &[u8]) -> Result<Self, FrameError> {
        let Some(&start) = frame.first() else {
            return Err(FrameError::BadLength(0));
        };
        if start != START {
            return Err(FrameError::BadStart(start));
        }
        let length = usize::from(*frame.get(1).ok_or(FrameError::BadLength(0))?);
        if !(4..=MAX_LENGTH).contains(&length) || frame.len() != length + 2 {
            return Err(FrameError::BadLength(length));
        }
        let c = &frame[2..6];
        let asdu = frame[6..].to_vec();
        let apci = if c[0] & 0x01 == 0 {
            if c[2] & 0x01 != 0 {
                return Err(FrameError::ReservedBits("I"));
            }
            if asdu.is_empty() {
                return Err(FrameError::EmptyIFrame);
            }
            let ns = (u16::from(c[0]) | (u16::from(c[1]) << 8)) >> 1;
            let nr = (u16::from(c[2]) | (u16::from(c[3]) << 8)) >> 1;
            Apci::I { ns, nr }
        } else if c[0] & 0x03 == 0x01 {
            if c[0] != 0x01 || c[1] != 0 || c[2] & 0x01 != 0 {
                return Err(FrameError::ReservedBits("S"));
            }
            if !asdu.is_empty() {
                return Err(FrameError::UnexpectedAsdu("S", asdu.len()));
            }
            Apci::S {
                nr: (u16::from(c[2]) | (u16::from(c[3]) << 8)) >> 1,
            }
        } else {
            let function = UFunction::from_octet(c[0]).ok_or(FrameError::BadUFunction(c[0]))?;
            if c[1..] != [0, 0, 0] {
                return Err(FrameError::ReservedBits("U"));
            }
            if !asdu.is_empty() {
                return Err(FrameError::UnexpectedAsdu("U", asdu.len()));
            }
            Apci::U { function }
        };
        Ok(Self { apci, asdu })
    }
}

/// Split a byte stream into frames. Octets are appended with [`Self::push`]; [`Self::next_frame`]
/// returns each complete frame (start octet included) or the error that makes the stream unusable
/// (a bad start octet or length: 104 has no way to resynchronise, so a station closes the
/// connection).
#[derive(Debug, Default)]
pub struct FrameReader {
    buf: Vec<u8>,
}

impl FrameReader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let Some(&start) = self.buf.first() else {
            return Ok(None);
        };
        if start != START {
            return Err(FrameError::BadStart(start));
        }
        let Some(&len) = self.buf.get(1) else {
            return Ok(None);
        };
        let len = usize::from(len);
        if !(4..=MAX_LENGTH).contains(&len) {
            return Err(FrameError::BadLength(len));
        }
        if self.buf.len() < len + 2 {
            return Ok(None);
        }
        let frame: Vec<u8> = self.buf.drain(..len + 2).collect();
        Ok(Some(frame))
    }
}

/// `(a - b) mod 2^15`: how far sequence number `a` is ahead of `b`.
pub fn seq_distance(a: u16, b: u16) -> u16 {
    (a.wrapping_sub(b)) % SEQ_MOD
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startdt_act_and_its_confirmation() {
        assert_eq!(
            Apdu::u(UFunction::StartDtAct).encode().unwrap(),
            [0x68, 0x04, 0x07, 0x00, 0x00, 0x00]
        );
        assert_eq!(
            Apdu::decode(&[0x68, 0x04, 0x0B, 0, 0, 0]).unwrap(),
            Apdu::u(UFunction::StartDtCon)
        );
        assert_eq!(
            UFunction::TestFrAct.confirmation(),
            Some(UFunction::TestFrCon)
        );
    }

    #[test]
    fn i_frame_sequence_numbers_from_the_grid_course_example() {
        // "68 12 0a 00 02 00 ...": send sequence 5, receive sequence 1.
        let mut frame = vec![0x68, 0x12, 0x0A, 0x00, 0x02, 0x00];
        frame.extend_from_slice(&[
            0x0D, 0x01, 0x03, 0x00, 0x01, 0x00, 0x65, 0x00, 0x00, 0x33, 0x33, 0xA3, 0x41, 0x00,
        ]);
        let apdu = Apdu::decode(&frame).unwrap();
        assert_eq!(apdu.apci, Apci::I { ns: 5, nr: 1 });
        assert_eq!(apdu.asdu.len(), 14);
        assert_eq!(apdu.encode().unwrap(), frame);
    }

    #[test]
    fn s_frame_and_sequence_wrap() {
        let s = Apdu::s(32_767).encode().unwrap();
        assert_eq!(s, [0x68, 0x04, 0x01, 0x00, 0xFE, 0xFF]);
        assert_eq!(Apdu::decode(&s).unwrap().apci, Apci::S { nr: 32_767 });
        assert_eq!(seq_distance(2, 32_766), 4);
        assert_eq!(seq_distance(5, 5), 0);
    }

    #[test]
    fn malformed_frames_are_refused() {
        assert_eq!(
            Apdu::decode(&[0x67, 4, 7, 0, 0, 0]),
            Err(FrameError::BadStart(0x67))
        );
        assert_eq!(
            Apdu::decode(&[0x68, 3, 7, 0, 0]),
            Err(FrameError::BadLength(3))
        );
        assert_eq!(
            Apdu::decode(&[0x68, 4, 0x02, 0, 0, 0]),
            Err(FrameError::EmptyIFrame)
        );
        assert_eq!(
            Apdu::decode(&[0x68, 4, 0x47, 0, 0, 0]),
            Err(FrameError::BadUFunction(0x47))
        );
        assert_eq!(
            Apdu::decode(&[0x68, 4, 0x07, 0, 1, 0]),
            Err(FrameError::ReservedBits("U"))
        );
        assert_eq!(
            Apdu::decode(&[0x68, 5, 0x01, 0, 0, 0, 9]),
            Err(FrameError::UnexpectedAsdu("S", 1))
        );
        assert!(Apdu::i(0, 0, vec![0; 250]).encode().is_err());
    }

    #[test]
    fn reader_splits_a_stream_across_reads() {
        let mut r = FrameReader::new();
        r.push(&[0x68, 0x04, 0x07]);
        assert_eq!(r.next_frame().unwrap(), None);
        r.push(&[0, 0, 0, 0x68, 0x04, 0x0B, 0, 0, 0, 0x68]);
        assert_eq!(r.next_frame().unwrap().unwrap(), [0x68, 4, 7, 0, 0, 0]);
        assert_eq!(r.next_frame().unwrap().unwrap(), [0x68, 4, 0x0B, 0, 0, 0]);
        assert_eq!(r.next_frame().unwrap(), None);
        r.push(&[0x02]);
        assert_eq!(r.next_frame(), Err(FrameError::BadLength(2)));
    }
}
