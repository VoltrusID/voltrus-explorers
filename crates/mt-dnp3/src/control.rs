//! Control requests: SELECT, OPERATE and DIRECT OPERATE with CROBs (Group 12 Var 1) or analog
//! output blocks (Group 41 Var 1-4), and the echoed objects with their control status.

use anyhow::Result;

use crate::application::{FunctionCode, Iin, build_request, build_response};

/// Qualifier 0x17: 1-byte count, 1-byte index prefix on each object.
const PREFIX8_COUNT8: u8 = 0x17;
/// Qualifier 0x28: 2-byte count, 2-byte index prefix on each object, for indexes above 255.
const PREFIX16_COUNT16: u8 = 0x28;

/// CROB control code bits: operation type in the low nibble, queue/clear in bits 4 and 5,
/// trip/close code in bits 6 and 7.
pub mod crob_code {
    pub const PULSE_ON: u8 = 0x01;
    pub const PULSE_OFF: u8 = 0x02;
    pub const LATCH_ON: u8 = 0x03;
    pub const LATCH_OFF: u8 = 0x04;
    /// Trip/close code CLOSE (bit 6). Combine with an operation, for example `CLOSE | PULSE_ON`.
    pub const CLOSE: u8 = 0x40;
    /// Trip/close code TRIP (bit 7).
    pub const TRIP: u8 = 0x80;
}

/// Largest point index a control request can carry. Indexes up to 255 are sent with the 1-byte
/// prefix qualifier (0x17), higher ones with the 2-byte prefix qualifier (0x28).
pub const MAX_CONTROL_INDEX: u16 = u16::MAX;

/// Control relay output block (Group 12 Var 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crob {
    pub code: u8,
    pub count: u8,
    pub on_time_ms: u32,
    pub off_time_ms: u32,
}

impl Crob {
    /// One 1000 ms pulse on or off.
    pub fn pulse(on: bool) -> Self {
        Self {
            code: if on { crob_code::PULSE_ON } else { crob_code::PULSE_OFF },
            count: 1,
            on_time_ms: 1000,
            off_time_ms: 0,
        }
    }

    /// True when the operation drives the output on: close, or pulse/latch on. When the code
    /// carries a trip/close pair, the trip/close bits decide.
    pub fn drives_on(&self) -> bool {
        match self.code & 0xC0 {
            crob_code::CLOSE => true,
            crob_code::TRIP => false,
            _ => matches!(self.code & 0x0F, crob_code::PULSE_ON | crob_code::LATCH_ON),
        }
    }
}

/// The object carried by a control request: a CROB (Group 12 Var 1) or an analog output block
/// (Group 41: Var 1 int32, Var 2 int16, Var 3 float32, Var 4 float64).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlObject {
    Crob(Crob),
    /// g41v3, float32.
    AnalogOutput(f32),
    /// g41v1, int32.
    AnalogOutputInt32(i32),
    /// g41v2, int16.
    AnalogOutputInt16(i16),
    /// g41v4, float64.
    AnalogOutputDouble(f64),
}

impl ControlObject {
    /// The value an analog output block commands; `None` for a CROB.
    pub fn analog_value(&self) -> Option<f64> {
        match *self {
            Self::Crob(_) => None,
            Self::AnalogOutput(v) => Some(f64::from(v)),
            Self::AnalogOutputInt32(v) => Some(f64::from(v)),
            Self::AnalogOutputInt16(v) => Some(f64::from(v)),
            Self::AnalogOutputDouble(v) => Some(v),
        }
    }
}

/// One control point with the value to command (SELECT, OPERATE or DIRECT OPERATE).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlRequest {
    pub index: u16,
    pub object: ControlObject,
}

/// Control status carried in the last byte of an echoed control object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlStatus {
    Success,
    Timeout,
    NoSelect,
    FormatError,
    NotSupported,
    AlreadyActive,
    HardwareError,
    Local,
    TooManyObjs,
    NotAuthorized,
    AutomationInhibit,
    ProcessingLimited,
    OutOfRange,
    NonParticipating,
    Undefined,
    Other(u8),
}

impl ControlStatus {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Success,
            1 => Self::Timeout,
            2 => Self::NoSelect,
            3 => Self::FormatError,
            4 => Self::NotSupported,
            5 => Self::AlreadyActive,
            6 => Self::HardwareError,
            7 => Self::Local,
            8 => Self::TooManyObjs,
            9 => Self::NotAuthorized,
            10 => Self::AutomationInhibit,
            11 => Self::ProcessingLimited,
            12 => Self::OutOfRange,
            126 => Self::NonParticipating,
            127 => Self::Undefined,
            other => Self::Other(other),
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Timeout => 1,
            Self::NoSelect => 2,
            Self::FormatError => 3,
            Self::NotSupported => 4,
            Self::AlreadyActive => 5,
            Self::HardwareError => 6,
            Self::Local => 7,
            Self::TooManyObjs => 8,
            Self::NotAuthorized => 9,
            Self::AutomationInhibit => 10,
            Self::ProcessingLimited => 11,
            Self::OutOfRange => 12,
            Self::NonParticipating => 126,
            Self::Undefined => 127,
            Self::Other(v) => v,
        }
    }
}

impl std::fmt::Display for ControlStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Success => "SUCCESS",
            Self::Timeout => "TIMEOUT (the select expired before the operate)",
            Self::NoSelect => "NO_SELECT (no matching select)",
            Self::FormatError => "FORMAT_ERROR",
            Self::NotSupported => "NOT_SUPPORTED",
            Self::AlreadyActive => "ALREADY_ACTIVE",
            Self::HardwareError => "HARDWARE_ERROR",
            Self::Local => "LOCAL (point is under local control)",
            Self::TooManyObjs => "TOO_MANY_OBJS",
            Self::NotAuthorized => "NOT_AUTHORIZED",
            Self::AutomationInhibit => "AUTOMATION_INHIBIT",
            Self::ProcessingLimited => "PROCESSING_LIMITED",
            Self::OutOfRange => "OUT_OF_RANGE",
            Self::NonParticipating => "NON_PARTICIPATING",
            Self::Undefined => "UNDEFINED",
            Self::Other(v) => return write!(f, "status {v}"),
        };
        f.write_str(text)
    }
}

impl ControlRequest {
    pub fn group(&self) -> u8 {
        match self.object {
            ControlObject::Crob(_) => 12,
            _ => 41,
        }
    }

    pub fn variation(&self) -> u8 {
        match self.object {
            ControlObject::Crob(_) => 1,
            ControlObject::AnalogOutputInt32(_) => 1,
            ControlObject::AnalogOutputInt16(_) => 2,
            ControlObject::AnalogOutput(_) => 3,
            ControlObject::AnalogOutputDouble(_) => 4,
        }
    }

    /// Reject requests that cannot be encoded on the wire.
    pub fn validate(&self) -> Result<()> {
        match self.object {
            ControlObject::Crob(c) => {
                if !matches!(c.code & 0x0F, 1..=4) || c.code & 0xC0 == 0xC0 {
                    anyhow::bail!("CROB control code {:#04x} is not a valid pulse or latch operation", c.code);
                }
                if c.count == 0 {
                    anyhow::bail!("CROB count must be at least 1");
                }
            }
            ControlObject::AnalogOutput(v) if !v.is_finite() => {
                anyhow::bail!("Analog output value must be a finite number");
            }
            ControlObject::AnalogOutputDouble(v) if !v.is_finite() => {
                anyhow::bail!("Analog output value must be a finite number");
            }
            _ => {}
        }
        Ok(())
    }

    /// The object octets without index prefix, with `status` in the last byte.
    fn encode_object(&self, status: ControlStatus, out: &mut Vec<u8>) {
        match self.object {
            ControlObject::Crob(c) => {
                out.push(c.code);
                out.push(c.count);
                out.extend_from_slice(&c.on_time_ms.to_le_bytes());
                out.extend_from_slice(&c.off_time_ms.to_le_bytes());
            }
            ControlObject::AnalogOutput(v) => out.extend_from_slice(&v.to_le_bytes()),
            ControlObject::AnalogOutputInt32(v) => out.extend_from_slice(&v.to_le_bytes()),
            ControlObject::AnalogOutputInt16(v) => out.extend_from_slice(&v.to_le_bytes()),
            ControlObject::AnalogOutputDouble(v) => out.extend_from_slice(&v.to_le_bytes()),
        }
        out.push(status.as_u8());
    }

    /// Object header and the single prefixed object, with `status` in its last byte.
    /// Requests carry status 0; the outstation echoes the object with the result.
    pub fn encode_objects(&self, status: ControlStatus) -> Vec<u8> {
        encode_control_objects(&[(*self, status)])
    }
}

/// Object headers and objects for several controls, each with its status. Consecutive objects of
/// the same group and variation share one header. The 1-byte index qualifier (0x17) is used when
/// every index of a header fits in a byte and the count is at most 255, the 2-byte one (0x28)
/// otherwise.
pub fn encode_control_objects(objects: &[(ControlRequest, ControlStatus)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < objects.len() {
        let (g, v) = (objects[i].0.group(), objects[i].0.variation());
        let run = objects[i..]
            .iter()
            .take_while(|(r, _)| r.group() == g && r.variation() == v)
            .count()
            .min(u16::MAX as usize);
        let part = &objects[i..i + run];
        let wide = run > 255 || part.iter().any(|(r, _)| r.index > 255);
        if wide {
            out.extend_from_slice(&[g, v, PREFIX16_COUNT16]);
            out.extend_from_slice(&(run as u16).to_le_bytes());
        } else {
            out.extend_from_slice(&[g, v, PREFIX8_COUNT8, run as u8]);
        }
        for (request, status) in part {
            if wide {
                out.extend_from_slice(&request.index.to_le_bytes());
            } else {
                out.push(request.index as u8);
            }
            request.encode_object(*status, &mut out);
        }
        i += run;
    }
    out
}

/// Build a SELECT, OPERATE or DIRECT OPERATE request ASDU for one control point.
pub fn build_control_request(
    function: FunctionCode,
    sequence: u8,
    request: &ControlRequest,
) -> Result<Vec<u8>> {
    build_control_request_multi(function, sequence, std::slice::from_ref(request))
}

/// Build a SELECT, OPERATE or DIRECT OPERATE request ASDU for several control points, which the
/// outstation executes together and echoes with one status each.
pub fn build_control_request_multi(
    function: FunctionCode,
    sequence: u8,
    requests: &[ControlRequest],
) -> Result<Vec<u8>> {
    if requests.is_empty() {
        anyhow::bail!("A control request needs at least one object");
    }
    for request in requests {
        request.validate()?;
    }
    let objects: Vec<_> = requests.iter().map(|r| (*r, ControlStatus::Success)).collect();
    Ok(build_request(function, sequence, &encode_control_objects(&objects)))
}

/// Build the response to a control request: the request object echoed with `status`.
pub fn build_control_response(
    sequence: u8,
    iin: &Iin,
    request: &ControlRequest,
    status: ControlStatus,
) -> Vec<u8> {
    build_response(sequence, iin, &request.encode_objects(status))
}

/// Build the response to a multi-object control request: every object echoed with its status.
pub fn build_control_response_multi(
    sequence: u8,
    iin: &Iin,
    echoes: &[(ControlRequest, ControlStatus)],
) -> Vec<u8> {
    build_response(sequence, iin, &encode_control_objects(echoes))
}

/// The object bytes of a control request echoed with one status per object, in request order:
/// the request's own headers, qualifiers and prefixes, byte for byte, with only each object's
/// status octet replaced (IEEE 1815 requires the echo to match the request). `None` when the
/// request cannot be walked or `statuses` does not have one entry per object.
pub fn echo_control_objects(objects: &[u8], statuses: &[ControlStatus]) -> Option<Vec<u8>> {
    let mut out = objects.to_vec();
    let mut pos = 0;
    let mut n = 0;
    while pos < out.len() {
        let (group, variation, qualifier) = (*out.get(pos)?, *out.get(pos + 1)?, *out.get(pos + 2)?);
        let (count, index_width, header) = match qualifier {
            PREFIX8_COUNT8 => (usize::from(*out.get(pos + 3)?), 1, 4),
            PREFIX16_COUNT16 => (usize::from(u16::from_le_bytes([*out.get(pos + 3)?, *out.get(pos + 4)?])), 2, 5),
            _ => return None,
        };
        let size = match (group, variation) {
            (12, 1) => 11,
            (41, 1) => 5,
            (41, 2) => 3,
            (41, 3) => 5,
            (41, 4) => 9,
            _ => return None,
        };
        pos += header;
        for _ in 0..count {
            let status = pos + index_width + size - 1;
            *out.get_mut(status)? = statuses.get(n)?.as_u8();
            n += 1;
            pos += index_width + size;
        }
    }
    (n == statuses.len()).then_some(out)
}

/// A control object read back from a request or response.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlEcho {
    pub request: ControlRequest,
    pub status: ControlStatus,
}

/// Parse the first control object (CROB or analog output block) from the object bytes of a
/// request or response (everything after the application header).
/// Returns `Ok(None)` when there are no objects.
pub fn parse_control_objects(objects: &[u8]) -> Result<Option<ControlEcho>> {
    Ok(parse_all_control_objects(objects)?.into_iter().next())
}

/// Parse every control object (CROBs and analog output blocks) from the object bytes of a request
/// or response, in order. Empty when there are no objects.
pub fn parse_all_control_objects(mut objects: &[u8]) -> Result<Vec<ControlEcho>> {
    let mut out = Vec::new();
    while !objects.is_empty() {
        if objects.len() < 4 {
            anyhow::bail!("Control object truncated ({} bytes)", objects.len());
        }
        let (group, variation, qualifier) = (objects[0], objects[1], objects[2]);
        let (count, index_width, mut rest) = match qualifier {
            PREFIX8_COUNT8 => (usize::from(objects[3]), 1, &objects[4..]),
            PREFIX16_COUNT16 => {
                if objects.len() < 5 {
                    anyhow::bail!("Control object truncated ({} bytes)", objects.len());
                }
                (usize::from(u16::from_le_bytes([objects[3], objects[4]])), 2, &objects[5..])
            }
            _ => anyhow::bail!("Unsupported control qualifier {qualifier:#04x}"),
        };
        if count == 0 {
            anyhow::bail!("Control object count is 0");
        }
        let size = match (group, variation) {
            (12, 1) => 11,
            (41, 1) => 5,
            (41, 2) => 3,
            (41, 3) => 5,
            (41, 4) => 9,
            _ => anyhow::bail!("Unexpected object g{group}v{variation} in a control message"),
        };
        for _ in 0..count {
            if rest.len() < index_width + size {
                anyhow::bail!(
                    "Control object g{group}v{variation} truncated ({} of {} bytes)",
                    rest.len(),
                    index_width + size
                );
            }
            let index = if index_width == 1 {
                u16::from(rest[0])
            } else {
                u16::from_le_bytes([rest[0], rest[1]])
            };
            let body = &rest[index_width..index_width + size];
            let object = match (group, variation) {
                (12, _) => ControlObject::Crob(Crob {
                    code: body[0],
                    count: body[1],
                    on_time_ms: u32::from_le_bytes([body[2], body[3], body[4], body[5]]),
                    off_time_ms: u32::from_le_bytes([body[6], body[7], body[8], body[9]]),
                }),
                (41, 1) => ControlObject::AnalogOutputInt32(i32::from_le_bytes([body[0], body[1], body[2], body[3]])),
                (41, 2) => ControlObject::AnalogOutputInt16(i16::from_le_bytes([body[0], body[1]])),
                (41, 3) => ControlObject::AnalogOutput(f32::from_le_bytes([body[0], body[1], body[2], body[3]])),
                _ => ControlObject::AnalogOutputDouble(f64::from_le_bytes(body[..8].try_into().expect("8 bytes"))),
            };
            out.push(ControlEcho {
                request: ControlRequest { index, object },
                status: ControlStatus::from_u8(body[size - 1]),
            });
            rest = &rest[index_width + size..];
        }
        objects = rest;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crob(index: u16) -> ControlRequest {
        ControlRequest {
            index,
            object: ControlObject::Crob(Crob {
                code: crob_code::LATCH_OFF,
                count: 2,
                on_time_ms: 300,
                off_time_ms: 700,
            }),
        }
    }

    #[test]
    fn select_and_operate_use_function_codes_3_and_4() {
        let select = build_control_request(FunctionCode::Select, 6, &crob(5)).unwrap();
        let operate = build_control_request(FunctionCode::Operate, 7, &crob(5)).unwrap();
        // Request header is two octets: application control, function code.
        assert_eq!(select[..2], [0xC6, 0x03]);
        assert_eq!(operate[..2], [0xC7, 0x04]);
        assert_eq!(select[2..], operate[2..]);
    }

    #[test]
    fn crob_wire_layout() {
        let asdu = build_control_request(FunctionCode::Select, 0, &crob(5)).unwrap();
        let mut expected = vec![12, 1, 0x17, 1, 5, crob_code::LATCH_OFF, 2];
        expected.extend_from_slice(&300u32.to_le_bytes());
        expected.extend_from_slice(&700u32.to_le_bytes());
        expected.push(0); // status in a request
        assert_eq!(asdu[2..], expected[..]);
    }

    #[test]
    fn analog_output_wire_layout() {
        let req = ControlRequest { index: 7, object: ControlObject::AnalogOutput(-2.5) };
        let asdu = build_control_request(FunctionCode::Operate, 0, &req).unwrap();
        let mut expected = vec![41, 3, 0x17, 1, 7];
        expected.extend_from_slice(&(-2.5f32).to_le_bytes());
        expected.push(0);
        assert_eq!(asdu[2..], expected[..]);
    }

    #[test]
    fn response_round_trips_with_status() {
        for req in [crob(3), ControlRequest { index: 9, object: ControlObject::AnalogOutput(10.25) }] {
            let reply = build_control_response(4, &Iin::default(), &req, ControlStatus::NoSelect);
            // Response header is four octets: control, function, IIN1, IIN2.
            assert_eq!(reply[..4], [0xC4, 0x81, 0x00, 0x00]);
            let echo = parse_control_objects(&reply[4..]).unwrap().unwrap();
            assert_eq!(echo.request, req);
            assert_eq!(echo.status, ControlStatus::NoSelect);
        }
    }

    #[test]
    fn empty_and_truncated_objects() {
        assert_eq!(parse_control_objects(&[]).unwrap(), None);
        let objects = crob(1).encode_objects(ControlStatus::Success);
        assert!(parse_control_objects(&objects[..objects.len() - 3]).is_err());
        assert!(parse_control_objects(&objects[..3]).is_err());
    }

    #[test]
    fn validation_rejects_unencodable_requests() {
        assert!(crob(256).validate().is_ok());
        assert!(crob(u16::MAX).validate().is_ok());
        let mut bad_code = crob(0);
        bad_code.object = ControlObject::Crob(Crob { code: 0x00, count: 1, on_time_ms: 0, off_time_ms: 0 });
        assert!(bad_code.validate().is_err());
        let both_tcc = Crob { code: 0xC1, count: 1, on_time_ms: 0, off_time_ms: 0 };
        assert!(ControlRequest { index: 0, object: ControlObject::Crob(both_tcc) }.validate().is_err());
        let nan = ControlRequest { index: 0, object: ControlObject::AnalogOutput(f32::NAN) };
        assert!(build_control_request(FunctionCode::Select, 0, &nan).is_err());
    }

    #[test]
    fn trip_close_bits_decide_direction() {
        let close = Crob { code: crob_code::CLOSE | crob_code::PULSE_ON, count: 1, on_time_ms: 100, off_time_ms: 100 };
        let trip = Crob { code: crob_code::TRIP | crob_code::PULSE_ON, ..close };
        assert!(close.drives_on());
        assert!(!trip.drives_on());
        assert!(Crob::pulse(true).drives_on());
        assert!(Crob { code: crob_code::LATCH_ON, ..Crob::pulse(true) }.drives_on());
        assert!(!Crob { code: crob_code::LATCH_OFF, ..Crob::pulse(true) }.drives_on());
    }

    #[test]
    fn the_echo_keeps_the_request_qualifier() {
        // A master that sends index 0 with the 2-byte prefix (0x28) gets 0x28 back.
        let mut request = vec![12, 1, 0x28, 1, 0, 0, 0];
        request.extend_from_slice(&[crob_code::LATCH_ON, 1, 0xE8, 3, 0, 0, 0xE8, 3, 0, 0, 0]);
        let echo = echo_control_objects(&request, &[ControlStatus::NoSelect]).unwrap();
        assert_eq!(echo[..request.len() - 1], request[..request.len() - 1]);
        assert_eq!(*echo.last().unwrap(), ControlStatus::NoSelect.as_u8());
        assert!(echo_control_objects(&request, &[]).is_none());
        assert!(echo_control_objects(&request[..9], &[ControlStatus::Success]).is_none());
    }

    #[test]
    fn indexes_above_255_use_the_two_byte_prefix_qualifier() {
        let asdu = build_control_request(FunctionCode::Select, 0, &crob(300)).unwrap();
        assert_eq!(asdu[2..9], [12, 1, 0x28, 1, 0, 0x2C, 0x01]);
        let echo = parse_control_objects(&asdu[2..]).unwrap().unwrap();
        assert_eq!(echo.request, crob(300));
        // At 255 the 1-byte form is still used.
        let asdu = build_control_request(FunctionCode::Select, 0, &crob(255)).unwrap();
        assert_eq!(asdu[2..6], [12, 1, 0x17, 1]);
    }

    #[test]
    fn several_objects_in_one_request_round_trip_with_their_statuses() {
        let set = |index, object| ControlRequest { index, object };
        let requests = [
            crob(1),
            crob(2),
            set(3, ControlObject::AnalogOutputInt32(-70_000)),
            set(4, ControlObject::AnalogOutputInt16(-12)),
            set(5, ControlObject::AnalogOutput(1.5)),
            set(600, ControlObject::AnalogOutputDouble(2.25)),
        ];
        let asdu = build_control_request_multi(FunctionCode::DirectOperate, 3, &requests).unwrap();
        // Two CROBs share a header; each analog variation gets its own; index 600 is 2-byte.
        assert_eq!(asdu[2..6], [12, 1, 0x17, 2]);
        let echoes = parse_all_control_objects(&asdu[2..]).unwrap();
        assert_eq!(echoes.iter().map(|e| e.request).collect::<Vec<_>>(), requests);
        let statuses = [
            ControlStatus::Success,
            ControlStatus::NotSupported,
            ControlStatus::Success,
            ControlStatus::Local,
            ControlStatus::Success,
            ControlStatus::OutOfRange,
        ];
        let pairs: Vec<_> = requests.iter().copied().zip(statuses).collect();
        let reply = build_control_response_multi(3, &Iin::default(), &pairs);
        let echoes = parse_all_control_objects(&reply[4..]).unwrap();
        assert_eq!(echoes.iter().map(|e| e.status).collect::<Vec<_>>(), statuses);
        assert!(build_control_request_multi(FunctionCode::Select, 0, &[]).is_err());
    }

    #[test]
    fn analog_output_variations_wire_layout() {
        let enc = |object| {
            let asdu = build_control_request(FunctionCode::Operate, 0, &ControlRequest { index: 1, object }).unwrap();
            asdu[2..].to_vec()
        };
        assert_eq!(enc(ControlObject::AnalogOutputInt32(-2)), [41, 1, 0x17, 1, 1, 0xFE, 0xFF, 0xFF, 0xFF, 0]);
        assert_eq!(enc(ControlObject::AnalogOutputInt16(258)), [41, 2, 0x17, 1, 1, 0x02, 0x01, 0]);
        let mut double = vec![41, 4, 0x17, 1, 1];
        double.extend_from_slice(&0.5f64.to_le_bytes());
        double.push(0);
        assert_eq!(enc(ControlObject::AnalogOutputDouble(0.5)), double);
        let inf = ControlRequest { index: 0, object: ControlObject::AnalogOutputDouble(f64::INFINITY) };
        assert!(inf.validate().is_err());
    }

    #[test]
    fn status_codes_round_trip() {
        for v in 0..=255u8 {
            assert_eq!(ControlStatus::from_u8(v).as_u8(), v);
        }
        assert_eq!(ControlStatus::from_u8(2), ControlStatus::NoSelect);
    }
}
