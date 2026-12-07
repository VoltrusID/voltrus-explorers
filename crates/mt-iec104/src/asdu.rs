//! Application service data units: the data unit identifier (type, variable structure qualifier,
//! cause of transmission, common address) and the information objects.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::elements::{CommandQualifier, CounterReading, Cp56Time2a, Dpi, SetpointQualifier};
use crate::types::{Cot, TypeId};

/// Field sizes of the data unit identifier and the information object address. IEC 60870-5-104
/// fixes them at 2, 2 and 3 octets; IEC 60870-5-101 lets a project choose (COT 1-2, CA 1-2,
/// IOA 1-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sizes {
    pub cot: u8,
    pub ca: u8,
    pub ioa: u8,
}

impl Sizes {
    pub const IEC104: Self = Self {
        cot: 2,
        ca: 2,
        ioa: 3,
    };
}

impl Default for Sizes {
    fn default() -> Self {
        Self::IEC104
    }
}

/// The data an information object carries (its information elements without the time tag).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ObjectData {
    /// Single point (1, 30): SIQ.
    Single {
        value: bool,
        quality: u8,
    },
    /// Double point (3, 31): DIQ.
    Double {
        value: Dpi,
        quality: u8,
    },
    /// Step position (5, 32): VTI (-64..63, transient bit) and QDS.
    Step {
        value: i8,
        transient: bool,
        quality: u8,
    },
    /// Bitstring of 32 bits (7, 33) with QDS.
    Bitstring {
        value: u32,
        quality: u8,
    },
    /// Measured value, normalised (9, 34) with QDS; (21) without quality: `quality` is `None`.
    Normalized {
        value: i16,
        quality: Option<u8>,
    },
    /// Measured value, scaled (11, 35) with QDS.
    Scaled {
        value: i16,
        quality: u8,
    },
    /// Measured value, short floating point (13, 36) with QDS.
    Float {
        value: f32,
        quality: u8,
    },
    /// Integrated totals (15, 37): BCR.
    Counter {
        reading: CounterReading,
    },
    /// Packed single points with status change detection (20): SCD and QDS.
    PackedSingle {
        status: u16,
        changed: u16,
        quality: u8,
    },
    /// Protection event (38): SEP (event state and quality) and the elapsed time CP16Time2a.
    ProtectionEvent {
        state: Dpi,
        quality: u8,
        elapsed_ms: u16,
    },
    /// Packed start events of protection equipment (39): SPE, QDP and the relay duration.
    ProtectionStart {
        events: u8,
        quality: u8,
        duration_ms: u16,
    },
    /// Packed output circuit information of protection equipment (40): OCI, QDP and the relay
    /// operating time.
    ProtectionOutput {
        circuits: u8,
        quality: u8,
        operating_ms: u16,
    },
    /// Single command (45, 58): SCO.
    SingleCommand {
        qualifier: CommandQualifier,
    },
    /// Double command (46, 59): DCO.
    DoubleCommand {
        qualifier: CommandQualifier,
    },
    /// Regulating step command (47, 60): RCO.
    StepCommand {
        qualifier: CommandQualifier,
    },
    /// Set point, normalised (48, 61): NVA and QOS.
    SetpointNormalized {
        value: i16,
        qualifier: SetpointQualifier,
    },
    /// Set point, scaled (49, 62): SVA and QOS.
    SetpointScaled {
        value: i16,
        qualifier: SetpointQualifier,
    },
    /// Set point, short floating point (50, 63): IEEE 754 and QOS.
    SetpointFloat {
        value: f32,
        qualifier: SetpointQualifier,
    },
    /// Bitstring command (51, 64).
    BitstringCommand {
        value: u32,
    },
    /// End of initialisation (70): COI (cause 0-2 in bits 1-7, bit 8 = after a change of local
    /// parameters).
    EndOfInit {
        coi: u8,
    },
    /// Interrogation command (100): QOI.
    Interrogation {
        qoi: u8,
    },
    /// Counter interrogation command (101): QCC.
    CounterInterrogation {
        qcc: u8,
    },
    /// Read command (102): no information element.
    Read,
    /// Clock synchronisation (103): the time is the object's time.
    ClockSync,
    /// Test command with time tag (107): TSC; the time is the object's time.
    TestCommand {
        counter: u16,
    },
    /// Reset process command (105): QRP.
    ResetProcess {
        qrp: u8,
    },
    /// Parameter of measured value, normalised (110), scaled (111), float (112): value and QPM.
    ParameterNormalized {
        value: i16,
        qpm: u8,
    },
    ParameterScaled {
        value: i16,
        qpm: u8,
    },
    ParameterFloat {
        value: f32,
        qpm: u8,
    },
    /// Parameter activation (113): QPA.
    ParameterActivation {
        qpa: u8,
    },
    /// Information elements this crate does not interpret (file transfer, the 101-only types
    /// with CP24Time2a), kept as sent.
    Raw {
        octets: Vec<u8>,
    },
}

/// One information object: its address, data and, for time-tagged types, the CP56Time2a.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InfoObject {
    pub ioa: u32,
    #[serde(flatten)]
    pub data: ObjectData,
    pub time: Option<Cp56Time2a>,
}

/// An application service data unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asdu {
    pub type_id: TypeId,
    /// SQ: the objects are consecutive elements from one address (only the first carries an IOA).
    pub sequence: bool,
    pub cot: Cot,
    /// Common address of the station (CA).
    pub ca: u16,
    pub objects: Vec<InfoObject>,
}

/// Why octets are not a valid ASDU, or an ASDU cannot be encoded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AsduError {
    #[error("ASDU of {0} octets is shorter than its data unit identifier")]
    TooShort(usize),
    #[error("{type_id}: {needed} octets of objects expected, {got} present")]
    Length {
        type_id: TypeId,
        needed: usize,
        got: usize,
    },
    #[error("{0}: information element size unknown, cannot decode")]
    UnknownType(TypeId),
    #[error("{0} objects do not fit the variable structure qualifier (at most 127)")]
    TooManyObjects(usize),
    #[error("object data {data} does not belong to {type_id}")]
    WrongData { type_id: TypeId, data: &'static str },
    #[error("{type_id} needs a time tag on every object")]
    MissingTime { type_id: TypeId },
    #[error("SQ = 1 needs consecutive addresses")]
    NotConsecutive,
}

/// Octets of the information elements of `type_id` (time tag included), or `None` when the type
/// is unknown or its size varies (F_SG_NA_1 segment).
pub fn element_size(type_id: TypeId) -> Option<usize> {
    let t = Cp56Time2a::LEN;
    Some(match type_id.0 {
        1 | 3 => 1,
        5 => 2,
        7 => 5,
        9 | 11 => 3,
        13 => 5,
        15 => 5,
        20 => 5,
        21 => 2,
        30 | 31 => 1 + t,
        32 => 2 + t,
        33 => 5 + t,
        34 | 35 => 3 + t,
        36 => 5 + t,
        37 => 5 + t,
        38 => 3 + t,
        39 | 40 => 4 + t,
        45..=47 => 1,
        48 | 49 => 3,
        50 => 5,
        51 => 4,
        58..=60 => 1 + t,
        61 | 62 => 3 + t,
        63 => 5 + t,
        64 => 4 + t,
        70 => 1,
        100 | 101 => 1,
        102 => 0,
        103 => t,
        104 => 2,
        105 => 1,
        106 => 2,
        107 => 2 + t,
        110 | 111 => 3,
        112 => 5,
        113 => 1,
        // 101-only types with CP24Time2a (three octets).
        2 | 4 => 1 + 3,
        6 => 2 + 3,
        8 => 5 + 3,
        10 | 12 => 3 + 3,
        14 | 16 => 5 + 3,
        17 => 3 + 3,
        18 | 19 => 4 + 3,
        // File transfer.
        120 => 6,
        121 => 7,
        122 => 4,
        123 => 5,
        124 => 4,
        126 => 13,
        127 => 16,
        _ => return None,
    })
}

fn le_u(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .rev()
        .fold(0u32, |acc, &b| (acc << 8) | u32::from(b))
}

fn decode_data(type_id: TypeId, e: &[u8]) -> (ObjectData, Option<Cp56Time2a>) {
    let i16_at = |i: usize| i16::from_le_bytes([e[i], e[i + 1]]);
    let u16_at = |i: usize| u16::from_le_bytes([e[i], e[i + 1]]);
    let f32_at = |i: usize| f32::from_le_bytes([e[i], e[i + 1], e[i + 2], e[i + 3]]);
    let u32_at = |i: usize| u32::from_le_bytes([e[i], e[i + 1], e[i + 2], e[i + 3]]);
    let time_at = |i: usize| Some(Cp56Time2a::decode(&e[i..]));
    let quality = |b: u8| b & 0xF0;
    use ObjectData::*;
    match type_id.0 {
        1 | 30 => (
            Single {
                value: e[0] & 1 != 0,
                quality: quality(e[0]),
            },
            (type_id.0 == 30).then(|| time_at(1)).flatten(),
        ),
        3 | 31 => (
            Double {
                value: Dpi::from_bits(e[0]),
                quality: quality(e[0]),
            },
            (type_id.0 == 31).then(|| time_at(1)).flatten(),
        ),
        5 | 32 => {
            // VTI: value in bits 1-7 as a 7-bit two's complement number, transient in bit 8.
            let raw = e[0] & 0x7F;
            let value = if raw & 0x40 != 0 {
                (raw | 0x80) as i8
            } else {
                raw as i8
            };
            (
                Step {
                    value,
                    transient: e[0] & 0x80 != 0,
                    quality: e[1],
                },
                (type_id.0 == 32).then(|| time_at(2)).flatten(),
            )
        }
        7 | 33 => (
            Bitstring {
                value: u32_at(0),
                quality: e[4],
            },
            (type_id.0 == 33).then(|| time_at(5)).flatten(),
        ),
        9 | 34 => (
            Normalized {
                value: i16_at(0),
                quality: Some(e[2]),
            },
            (type_id.0 == 34).then(|| time_at(3)).flatten(),
        ),
        21 => (
            Normalized {
                value: i16_at(0),
                quality: None,
            },
            None,
        ),
        11 | 35 => (
            Scaled {
                value: i16_at(0),
                quality: e[2],
            },
            (type_id.0 == 35).then(|| time_at(3)).flatten(),
        ),
        13 | 36 => (
            Float {
                value: f32_at(0),
                quality: e[4],
            },
            (type_id.0 == 36).then(|| time_at(5)).flatten(),
        ),
        15 | 37 => (
            Counter {
                reading: CounterReading::decode(e),
            },
            (type_id.0 == 37).then(|| time_at(5)).flatten(),
        ),
        20 => (
            PackedSingle {
                status: u16_at(0),
                changed: u16_at(2),
                quality: e[4],
            },
            None,
        ),
        38 => (
            ProtectionEvent {
                state: Dpi::from_bits(e[0]),
                quality: e[0] & 0xF8,
                elapsed_ms: u16_at(1),
            },
            time_at(3),
        ),
        39 => (
            ProtectionStart {
                events: e[0],
                quality: e[1],
                duration_ms: u16_at(2),
            },
            time_at(4),
        ),
        40 => (
            ProtectionOutput {
                circuits: e[0],
                quality: e[1],
                operating_ms: u16_at(2),
            },
            time_at(4),
        ),
        45 | 58 => (
            SingleCommand {
                qualifier: CommandQualifier::from_byte(e[0], 0x01),
            },
            (type_id.0 == 58).then(|| time_at(1)).flatten(),
        ),
        46 | 59 => (
            DoubleCommand {
                qualifier: CommandQualifier::from_byte(e[0], 0x03),
            },
            (type_id.0 == 59).then(|| time_at(1)).flatten(),
        ),
        47 | 60 => (
            StepCommand {
                qualifier: CommandQualifier::from_byte(e[0], 0x03),
            },
            (type_id.0 == 60).then(|| time_at(1)).flatten(),
        ),
        48 | 61 => (
            SetpointNormalized {
                value: i16_at(0),
                qualifier: SetpointQualifier::from_byte(e[2]),
            },
            (type_id.0 == 61).then(|| time_at(3)).flatten(),
        ),
        49 | 62 => (
            SetpointScaled {
                value: i16_at(0),
                qualifier: SetpointQualifier::from_byte(e[2]),
            },
            (type_id.0 == 62).then(|| time_at(3)).flatten(),
        ),
        50 | 63 => (
            SetpointFloat {
                value: f32_at(0),
                qualifier: SetpointQualifier::from_byte(e[4]),
            },
            (type_id.0 == 63).then(|| time_at(5)).flatten(),
        ),
        51 | 64 => (
            BitstringCommand { value: u32_at(0) },
            (type_id.0 == 64).then(|| time_at(4)).flatten(),
        ),
        70 => (EndOfInit { coi: e[0] }, None),
        100 => (Interrogation { qoi: e[0] }, None),
        101 => (CounterInterrogation { qcc: e[0] }, None),
        102 => (Read, None),
        103 => (ClockSync, time_at(0)),
        105 => (ResetProcess { qrp: e[0] }, None),
        107 => (TestCommand { counter: u16_at(0) }, time_at(2)),
        110 => (
            ParameterNormalized {
                value: i16_at(0),
                qpm: e[2],
            },
            None,
        ),
        111 => (
            ParameterScaled {
                value: i16_at(0),
                qpm: e[2],
            },
            None,
        ),
        112 => (
            ParameterFloat {
                value: f32_at(0),
                qpm: e[4],
            },
            None,
        ),
        113 => (ParameterActivation { qpa: e[0] }, None),
        _ => (Raw { octets: e.to_vec() }, None),
    }
}

fn data_name(d: &ObjectData) -> &'static str {
    use ObjectData::*;
    match d {
        Single { .. } => "single",
        Double { .. } => "double",
        Step { .. } => "step",
        Bitstring { .. } => "bitstring",
        Normalized { .. } => "normalized",
        Scaled { .. } => "scaled",
        Float { .. } => "float",
        Counter { .. } => "counter",
        PackedSingle { .. } => "packedSingle",
        ProtectionEvent { .. } => "protectionEvent",
        ProtectionStart { .. } => "protectionStart",
        ProtectionOutput { .. } => "protectionOutput",
        SingleCommand { .. } => "singleCommand",
        DoubleCommand { .. } => "doubleCommand",
        StepCommand { .. } => "stepCommand",
        SetpointNormalized { .. } => "setpointNormalized",
        SetpointScaled { .. } => "setpointScaled",
        SetpointFloat { .. } => "setpointFloat",
        BitstringCommand { .. } => "bitstringCommand",
        EndOfInit { .. } => "endOfInit",
        Interrogation { .. } => "interrogation",
        CounterInterrogation { .. } => "counterInterrogation",
        Read => "read",
        ClockSync => "clockSync",
        TestCommand { .. } => "testCommand",
        ResetProcess { .. } => "resetProcess",
        ParameterNormalized { .. } => "parameterNormalized",
        ParameterScaled { .. } => "parameterScaled",
        ParameterFloat { .. } => "parameterFloat",
        ParameterActivation { .. } => "parameterActivation",
        Raw { .. } => "raw",
    }
}

fn encode_data(type_id: TypeId, obj: &InfoObject, out: &mut Vec<u8>) -> Result<(), AsduError> {
    use ObjectData::*;
    let wrong = || AsduError::WrongData {
        type_id,
        data: data_name(&obj.data),
    };
    let t = type_id.0;
    match (&obj.data, t) {
        (Single { value, quality }, 1 | 30) => out.push((quality & 0xF0) | u8::from(*value)),
        (Double { value, quality }, 3 | 31) => out.push((quality & 0xF0) | value.bits()),
        (
            Step {
                value,
                transient,
                quality,
            },
            5 | 32,
        ) => {
            out.push((*value as u8 & 0x7F) | if *transient { 0x80 } else { 0 });
            out.push(*quality);
        }
        (Bitstring { value, quality }, 7 | 33) => {
            out.extend_from_slice(&value.to_le_bytes());
            out.push(*quality);
        }
        (Normalized { value, quality }, 9 | 34 | 21) => {
            out.extend_from_slice(&value.to_le_bytes());
            if t != 21 {
                out.push(quality.unwrap_or(0));
            }
        }
        (Scaled { value, quality }, 11 | 35) => {
            out.extend_from_slice(&value.to_le_bytes());
            out.push(*quality);
        }
        (Float { value, quality }, 13 | 36) => {
            out.extend_from_slice(&value.to_le_bytes());
            out.push(*quality);
        }
        (Counter { reading }, 15 | 37) => reading.encode(out),
        (
            PackedSingle {
                status,
                changed,
                quality,
            },
            20,
        ) => {
            out.extend_from_slice(&status.to_le_bytes());
            out.extend_from_slice(&changed.to_le_bytes());
            out.push(*quality);
        }
        (
            ProtectionEvent {
                state,
                quality,
                elapsed_ms,
            },
            38,
        ) => {
            out.push((quality & 0xF8) | state.bits());
            out.extend_from_slice(&elapsed_ms.to_le_bytes());
        }
        (
            ProtectionStart {
                events,
                quality,
                duration_ms,
            },
            39,
        ) => {
            out.extend_from_slice(&[*events, *quality]);
            out.extend_from_slice(&duration_ms.to_le_bytes());
        }
        (
            ProtectionOutput {
                circuits,
                quality,
                operating_ms,
            },
            40,
        ) => {
            out.extend_from_slice(&[*circuits, *quality]);
            out.extend_from_slice(&operating_ms.to_le_bytes());
        }
        (SingleCommand { qualifier }, 45 | 58) => out.push(qualifier.to_byte(0x01)),
        (DoubleCommand { qualifier }, 46 | 59) | (StepCommand { qualifier }, 47 | 60) => {
            out.push(qualifier.to_byte(0x03))
        }
        (SetpointNormalized { value, qualifier }, 48 | 61)
        | (SetpointScaled { value, qualifier }, 49 | 62) => {
            out.extend_from_slice(&value.to_le_bytes());
            out.push(qualifier.to_byte());
        }
        (SetpointFloat { value, qualifier }, 50 | 63) => {
            out.extend_from_slice(&value.to_le_bytes());
            out.push(qualifier.to_byte());
        }
        (BitstringCommand { value }, 51 | 64) => out.extend_from_slice(&value.to_le_bytes()),
        (EndOfInit { coi }, 70) => out.push(*coi),
        (Interrogation { qoi }, 100) => out.push(*qoi),
        (CounterInterrogation { qcc }, 101) => out.push(*qcc),
        (Read, 102) | (ClockSync, 103) => {}
        (ResetProcess { qrp }, 105) => out.push(*qrp),
        (TestCommand { counter }, 107) => out.extend_from_slice(&counter.to_le_bytes()),
        (ParameterNormalized { value, qpm }, 110) | (ParameterScaled { value, qpm }, 111) => {
            out.extend_from_slice(&value.to_le_bytes());
            out.push(*qpm);
        }
        (ParameterFloat { value, qpm }, 112) => {
            out.extend_from_slice(&value.to_le_bytes());
            out.push(*qpm);
        }
        (ParameterActivation { qpa }, 113) => out.push(*qpa),
        (Raw { octets }, _) => {
            out.extend_from_slice(octets);
            return Ok(()); // a raw object carries its own time octets, if any
        }
        _ => return Err(wrong()),
    }
    if type_id.has_time_tag() {
        obj.time
            .ok_or(AsduError::MissingTime { type_id })?
            .encode(out);
    }
    Ok(())
}

impl Asdu {
    /// A single-object ASDU.
    pub fn single(
        type_id: TypeId,
        cot: Cot,
        ca: u16,
        ioa: u32,
        data: ObjectData,
        time: Option<Cp56Time2a>,
    ) -> Self {
        Self {
            type_id,
            sequence: false,
            cot,
            ca,
            objects: vec![InfoObject { ioa, data, time }],
        }
    }

    /// Decode an ASDU with the given field sizes.
    pub fn decode(b: &[u8], sizes: Sizes) -> Result<Self, AsduError> {
        let head = 2 + usize::from(sizes.cot) + usize::from(sizes.ca);
        if b.len() < head {
            return Err(AsduError::TooShort(b.len()));
        }
        let type_id = TypeId(b[0]);
        let sequence = b[1] & 0x80 != 0;
        let count = usize::from(b[1] & 0x7F);
        let cot = Cot::from_octets(b[2], if sizes.cot == 2 { b[3] } else { 0 });
        let ca_at = 2 + usize::from(sizes.cot);
        let ca = le_u(&b[ca_at..ca_at + usize::from(sizes.ca)]) as u16;
        let body = &b[head..];
        let ioa_len = usize::from(sizes.ioa);

        let size = match element_size(type_id) {
            Some(size) => size,
            // Variable-size or unknown type: one object, the rest is its elements.
            None if count <= 1 && body.len() >= ioa_len => {
                let ioa = le_u(&body[..ioa_len]);
                let octets = body[ioa_len..].to_vec();
                return Ok(Self {
                    type_id,
                    sequence,
                    cot,
                    ca,
                    objects: vec![InfoObject {
                        ioa,
                        data: ObjectData::Raw { octets },
                        time: None,
                    }],
                });
            }
            None => return Err(AsduError::UnknownType(type_id)),
        };
        let needed = if count == 0 {
            0
        } else if sequence {
            ioa_len + count * size
        } else {
            count * (ioa_len + size)
        };
        if body.len() != needed {
            return Err(AsduError::Length {
                type_id,
                needed,
                got: body.len(),
            });
        }
        let mut objects = Vec::with_capacity(count);
        if sequence && count > 0 {
            let first = le_u(&body[..ioa_len]);
            for i in 0..count {
                let e = &body[ioa_len + i * size..ioa_len + (i + 1) * size];
                let (data, time) = decode_data(type_id, e);
                objects.push(InfoObject {
                    ioa: first + i as u32,
                    data,
                    time,
                });
            }
        } else {
            for i in 0..count {
                let o = &body[i * (ioa_len + size)..(i + 1) * (ioa_len + size)];
                let (data, time) = decode_data(type_id, &o[ioa_len..]);
                objects.push(InfoObject {
                    ioa: le_u(&o[..ioa_len]),
                    data,
                    time,
                });
            }
        }
        Ok(Self {
            type_id,
            sequence,
            cot,
            ca,
            objects,
        })
    }

    /// Encode with the given field sizes.
    pub fn encode(&self, sizes: Sizes) -> Result<Vec<u8>, AsduError> {
        if self.objects.len() > 127 {
            return Err(AsduError::TooManyObjects(self.objects.len()));
        }
        let mut out = vec![
            self.type_id.0,
            self.objects.len() as u8 | if self.sequence { 0x80 } else { 0 },
        ];
        out.push(self.cot.first_octet());
        if sizes.cot == 2 {
            out.push(self.cot.originator);
        }
        out.extend_from_slice(&self.ca.to_le_bytes()[..usize::from(sizes.ca)]);
        let ioa_len = usize::from(sizes.ioa);
        for (i, obj) in self.objects.iter().enumerate() {
            if !self.sequence || i == 0 {
                out.extend_from_slice(&obj.ioa.to_le_bytes()[..ioa_len]);
            } else if obj.ioa != self.objects[0].ioa + i as u32 {
                return Err(AsduError::NotConsecutive);
            }
            encode_data(self.type_id, obj, &mut out)?;
        }
        Ok(out)
    }

    /// One line: type, cause, CA and the objects, for example
    /// `M_ME_NC_1 (13) spont CA 1: IOA 101 = 20.4`.
    pub fn summary(&self) -> String {
        let mut s = format!("{} {} CA {}", self.type_id, self.cot, self.ca);
        if self.sequence {
            s.push_str(" SQ");
        }
        let shown: Vec<String> = self
            .objects
            .iter()
            .take(4)
            .map(|o| format!("IOA {} {}", o.ioa, describe_data(&o.data)))
            .collect();
        if !shown.is_empty() {
            s.push_str(": ");
            s.push_str(&shown.join(", "));
        }
        if self.objects.len() > 4 {
            s.push_str(&format!(", … ({} objects)", self.objects.len()));
        }
        s
    }
}

/// The value of an object as text, with quality names (for example `= 20.4 IV`).
pub fn describe_data(d: &ObjectData) -> String {
    use crate::elements::quality_names;
    use ObjectData::*;
    let q = |q: u8, ov: bool| {
        let names = quality_names(q, ov, false);
        if names.is_empty() {
            String::new()
        } else {
            format!(" {}", names.join(" "))
        }
    };
    let cmd = |c: &CommandQualifier| {
        format!(
            "{}{}",
            if c.select { "select" } else { "execute" },
            if c.qu != 0 {
                format!(" QU {}", c.qu)
            } else {
                String::new()
            }
        )
    };
    match d {
        Single { value, quality } => format!(
            "= {}{}",
            if *value { "ON" } else { "OFF" },
            q(*quality, false)
        ),
        Double { value, quality } => format!("= {value:?}{}", q(*quality, false)),
        Step {
            value,
            transient,
            quality,
        } => format!(
            "= {value}{}{}",
            if *transient { " transient" } else { "" },
            q(*quality, true)
        ),
        Bitstring { value, quality } => format!("= {value:#010x}{}", q(*quality, true)),
        Normalized { value, quality } => format!(
            "= {:.5}{}",
            crate::elements::normalized_to_f64(*value),
            quality.map(|x| q(x, true)).unwrap_or_default()
        ),
        Scaled { value, quality } => format!("= {value}{}", q(*quality, true)),
        Float { value, quality } => format!("= {value}{}", q(*quality, true)),
        Counter { reading } => format!(
            "= {} seq {}{}{}{}",
            reading.value,
            reading.sequence,
            if reading.carry { " CY" } else { "" },
            if reading.adjusted { " CA" } else { "" },
            if reading.invalid { " IV" } else { "" }
        ),
        PackedSingle {
            status, changed, ..
        } => format!("= {status:#06x} changed {changed:#06x}"),
        ProtectionEvent {
            state, elapsed_ms, ..
        } => format!("= {state:?} after {elapsed_ms} ms"),
        ProtectionStart {
            events,
            duration_ms,
            ..
        } => format!("= start {events:#04x} for {duration_ms} ms"),
        ProtectionOutput {
            circuits,
            operating_ms,
            ..
        } => format!("= output {circuits:#04x} in {operating_ms} ms"),
        SingleCommand { qualifier } => format!(
            "{} {}",
            if qualifier.state != 0 { "ON" } else { "OFF" },
            cmd(qualifier)
        ),
        DoubleCommand { qualifier } => format!(
            "{} {}",
            match qualifier.state {
                1 => "OFF",
                2 => "ON",
                _ => "not permitted",
            },
            cmd(qualifier)
        ),
        StepCommand { qualifier } => format!(
            "{} {}",
            match qualifier.state {
                1 => "LOWER",
                2 => "HIGHER",
                _ => "not permitted",
            },
            cmd(qualifier)
        ),
        SetpointNormalized { value, qualifier } => format!(
            "= {:.5} {}",
            crate::elements::normalized_to_f64(*value),
            if qualifier.select {
                "select"
            } else {
                "execute"
            }
        ),
        SetpointScaled { value, qualifier } => format!(
            "= {value} {}",
            if qualifier.select {
                "select"
            } else {
                "execute"
            }
        ),
        SetpointFloat { value, qualifier } => format!(
            "= {value} {}",
            if qualifier.select {
                "select"
            } else {
                "execute"
            }
        ),
        BitstringCommand { value } => format!("= {value:#010x}"),
        EndOfInit { coi } => format!("COI {coi}"),
        Interrogation { qoi } => {
            if *qoi == 20 {
                "station".into()
            } else {
                format!("QOI {qoi}")
            }
        }
        CounterInterrogation { qcc } => format!("QCC {qcc:#04x}"),
        Read => "read".into(),
        ClockSync => "clock".into(),
        TestCommand { counter } => format!("TSC {counter}"),
        ResetProcess { qrp } => format!("QRP {qrp}"),
        ParameterNormalized { value, qpm } => format!("= {value} QPM {qpm}"),
        ParameterScaled { value, qpm } => format!("= {value} QPM {qpm}"),
        ParameterFloat { value, qpm } => format!("= {value} QPM {qpm}"),
        ParameterActivation { qpa } => format!("QPA {qpa}"),
        Raw { octets } => format!("{} octets", octets.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::{CounterReading, Cp56Time2a, quality};
    use crate::types::cause;

    fn time() -> Cp56Time2a {
        Cp56Time2a::from_unix_ms(1_796_638_530_250, 0)
    }

    #[test]
    fn grid_course_float_measurement_decodes() {
        // M_ME_NC_1, 1 object, spontaneous, CA 1, IOA 101, 20.4, QDS 0.
        let b = [
            0x0D, 0x01, 0x03, 0x00, 0x01, 0x00, 0x65, 0x00, 0x00, 0x33, 0x33, 0xA3, 0x41, 0x00,
        ];
        let a = Asdu::decode(&b, Sizes::IEC104).unwrap();
        assert_eq!(
            (a.type_id, a.cot.cause, a.ca),
            (TypeId::M_ME_NC_1, cause::SPONTANEOUS, 1)
        );
        assert_eq!(a.objects[0].ioa, 101);
        assert_eq!(
            a.objects[0].data,
            ObjectData::Float {
                value: 20.4,
                quality: 0
            }
        );
        assert_eq!(a.encode(Sizes::IEC104).unwrap(), b);
        assert_eq!(a.summary(), "M_ME_NC_1 (13) spont CA 1: IOA 101 = 20.4");
    }

    /// Every supported type round-trips through encode and decode, with and without SQ.
    #[test]
    fn every_type_round_trips() {
        use ObjectData::*;
        let cq = |state, select| CommandQualifier {
            state,
            qu: 1,
            select,
        };
        let sq = SetpointQualifier {
            ql: 0,
            select: true,
        };
        let cases: Vec<(u8, ObjectData)> = vec![
            (
                1,
                Single {
                    value: true,
                    quality: quality::IV,
                },
            ),
            (
                3,
                Double {
                    value: Dpi::On,
                    quality: quality::NT,
                },
            ),
            (
                5,
                Step {
                    value: -3,
                    transient: true,
                    quality: quality::OV,
                },
            ),
            (
                7,
                Bitstring {
                    value: 0xDEAD_BEEF,
                    quality: 0,
                },
            ),
            (
                9,
                Normalized {
                    value: -16384,
                    quality: Some(quality::SB),
                },
            ),
            (
                11,
                Scaled {
                    value: 1234,
                    quality: quality::BL,
                },
            ),
            (
                13,
                Float {
                    value: -1.5,
                    quality: 0,
                },
            ),
            (
                15,
                Counter {
                    reading: CounterReading {
                        value: 99,
                        sequence: 3,
                        carry: false,
                        adjusted: true,
                        invalid: false,
                    },
                },
            ),
            (
                20,
                PackedSingle {
                    status: 0x00FF,
                    changed: 0x0001,
                    quality: 0,
                },
            ),
            (
                21,
                Normalized {
                    value: 100,
                    quality: None,
                },
            ),
            (
                30,
                Single {
                    value: false,
                    quality: 0,
                },
            ),
            (
                31,
                Double {
                    value: Dpi::Intermediate,
                    quality: 0,
                },
            ),
            (
                32,
                Step {
                    value: 63,
                    transient: false,
                    quality: 0,
                },
            ),
            (
                33,
                Bitstring {
                    value: 1,
                    quality: 0,
                },
            ),
            (
                34,
                Normalized {
                    value: 1,
                    quality: Some(0),
                },
            ),
            (
                35,
                Scaled {
                    value: -1,
                    quality: 0,
                },
            ),
            (
                36,
                Float {
                    value: 49.98,
                    quality: 0,
                },
            ),
            (
                37,
                Counter {
                    reading: CounterReading {
                        value: -1,
                        sequence: 0,
                        carry: true,
                        adjusted: false,
                        invalid: false,
                    },
                },
            ),
            (
                38,
                ProtectionEvent {
                    state: Dpi::On,
                    quality: quality::EI,
                    elapsed_ms: 120,
                },
            ),
            (
                39,
                ProtectionStart {
                    events: 0x05,
                    quality: 0,
                    duration_ms: 40,
                },
            ),
            (
                40,
                ProtectionOutput {
                    circuits: 0x01,
                    quality: 0,
                    operating_ms: 35,
                },
            ),
            (
                45,
                SingleCommand {
                    qualifier: cq(1, true),
                },
            ),
            (
                46,
                DoubleCommand {
                    qualifier: cq(2, false),
                },
            ),
            (
                47,
                StepCommand {
                    qualifier: cq(1, true),
                },
            ),
            (
                48,
                SetpointNormalized {
                    value: 100,
                    qualifier: sq,
                },
            ),
            (
                49,
                SetpointScaled {
                    value: -7,
                    qualifier: sq,
                },
            ),
            (
                50,
                SetpointFloat {
                    value: 12.5,
                    qualifier: sq,
                },
            ),
            (51, BitstringCommand { value: 7 }),
            (
                58,
                SingleCommand {
                    qualifier: cq(0, false),
                },
            ),
            (
                59,
                DoubleCommand {
                    qualifier: cq(1, true),
                },
            ),
            (
                60,
                StepCommand {
                    qualifier: cq(2, false),
                },
            ),
            (
                61,
                SetpointNormalized {
                    value: 1,
                    qualifier: sq,
                },
            ),
            (
                62,
                SetpointScaled {
                    value: 2,
                    qualifier: sq,
                },
            ),
            (
                63,
                SetpointFloat {
                    value: 3.0,
                    qualifier: sq,
                },
            ),
            (64, BitstringCommand { value: 9 }),
            (70, EndOfInit { coi: 0 }),
            (100, Interrogation { qoi: 20 }),
            (101, CounterInterrogation { qcc: 0x45 }),
            (102, Read),
            (103, ClockSync),
            (105, ResetProcess { qrp: 1 }),
            (107, TestCommand { counter: 0x55AA }),
            (110, ParameterNormalized { value: 10, qpm: 1 }),
            (111, ParameterScaled { value: 20, qpm: 2 }),
            (112, ParameterFloat { value: 0.5, qpm: 3 }),
            (113, ParameterActivation { qpa: 3 }),
            (
                120,
                Raw {
                    octets: vec![1, 0, 0, 1, 0, 0],
                },
            ),
        ];
        for (t, data) in cases {
            let type_id = TypeId(t);
            let time = if type_id.has_time_tag() {
                Some(time())
            } else {
                None
            };
            let objects = vec![
                InfoObject {
                    ioa: 0x01_0203,
                    data: data.clone(),
                    time,
                },
                InfoObject {
                    ioa: 0x01_0204,
                    data: data.clone(),
                    time,
                },
            ];
            for sequence in [false, true] {
                let a = Asdu {
                    type_id,
                    sequence,
                    cot: Cot::new(cause::ACTIVATION).with_originator(7),
                    ca: 0x1234,
                    objects: objects.clone(),
                };
                let bytes = a
                    .encode(Sizes::IEC104)
                    .unwrap_or_else(|e| panic!("{type_id}: {e}"));
                assert_eq!(
                    Asdu::decode(&bytes, Sizes::IEC104).unwrap(),
                    a,
                    "{type_id} SQ={sequence}"
                );
            }
        }
    }

    #[test]
    fn field_sizes_follow_the_profile() {
        let a = Asdu::single(
            TypeId::M_SP_NA_1,
            Cot::new(cause::SPONTANEOUS),
            5,
            300,
            ObjectData::Single {
                value: true,
                quality: 0,
            },
            None,
        );
        // 101 with COT 1, CA 1, IOA 2.
        let sizes = Sizes {
            cot: 1,
            ca: 1,
            ioa: 2,
        };
        let b = a.encode(sizes).unwrap();
        assert_eq!(b, [1, 1, 3, 5, 0x2C, 0x01, 0x01]);
        assert_eq!(Asdu::decode(&b, sizes).unwrap(), a);
    }

    #[test]
    fn malformed_asdus_are_refused() {
        assert_eq!(
            Asdu::decode(&[13, 1, 3], Sizes::IEC104),
            Err(AsduError::TooShort(3))
        );
        let short = [
            0x0D, 0x01, 0x03, 0x00, 0x01, 0x00, 0x65, 0x00, 0x00, 0x33, 0x33,
        ];
        assert!(matches!(
            Asdu::decode(&short, Sizes::IEC104),
            Err(AsduError::Length {
                needed: 8,
                got: 5,
                ..
            })
        ));
        // Unknown type with two objects cannot be split.
        assert_eq!(
            Asdu::decode(&[99, 2, 3, 0, 1, 0, 1, 0, 0, 1, 2, 0, 0], Sizes::IEC104),
            Err(AsduError::UnknownType(TypeId(99)))
        );
        // A single object of an unknown type is kept raw.
        let raw = Asdu::decode(&[99, 1, 3, 0, 1, 0, 1, 0, 0, 0xAA], Sizes::IEC104).unwrap();
        assert_eq!(raw.objects[0].data, ObjectData::Raw { octets: vec![0xAA] });
        let wrong = Asdu::single(
            TypeId::M_SP_NA_1,
            Cot::new(3),
            1,
            1,
            ObjectData::Float {
                value: 1.0,
                quality: 0,
            },
            None,
        );
        assert!(matches!(
            wrong.encode(Sizes::IEC104),
            Err(AsduError::WrongData { .. })
        ));
        let untimed = Asdu::single(
            TypeId::M_SP_TB_1,
            Cot::new(3),
            1,
            1,
            ObjectData::Single {
                value: true,
                quality: 0,
            },
            None,
        );
        assert!(matches!(
            untimed.encode(Sizes::IEC104),
            Err(AsduError::MissingTime { .. })
        ));
    }

    #[test]
    fn negative_step_positions_and_quality_masks() {
        // VTI 0x7D = -3 (7-bit two's complement), transient clear.
        let b = [5, 1, 3, 0, 1, 0, 1, 0, 0, 0x7D, 0x00];
        let a = Asdu::decode(&b, Sizes::IEC104).unwrap();
        assert_eq!(
            a.objects[0].data,
            ObjectData::Step {
                value: -3,
                transient: false,
                quality: 0
            }
        );
        // SIQ: value in bit 1, quality in the high nibble; reserved bits 2-4 are not quality.
        let b = [1, 1, 3, 0, 1, 0, 1, 0, 0, 0x8F];
        let a = Asdu::decode(&b, Sizes::IEC104).unwrap();
        assert_eq!(
            a.objects[0].data,
            ObjectData::Single {
                value: true,
                quality: quality::IV
            }
        );
    }
}
