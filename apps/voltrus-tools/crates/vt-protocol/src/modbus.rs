use std::fmt;

use serde::{Deserialize, Serialize};

/// Poll a Modbus device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModbusMasterSpec {
    pub link: ModbusLink,
    pub unit_id: u8,
    pub poll_ms: u64,
    pub timeout_ms: u64,
    pub word_order: WordOrder,
    pub blocks: Vec<RegisterBlock>,
}

impl Default for ModbusMasterSpec {
    fn default() -> Self {
        Self {
            link: ModbusLink::Tcp {
                host: "127.0.0.1".into(),
                port: 502,
            },
            unit_id: 1,
            poll_ms: 1000,
            timeout_ms: 2000,
            word_order: WordOrder::Big,
            blocks: vec![RegisterBlock {
                name: "Holding".into(),
                area: Area::Holding,
                start: 0,
                count: 10,
                data_type: DataType::U16,
                unit: String::new(),
                scale: 1.0,
                offset: 0.0,
            }],
        }
    }
}

impl ModbusMasterSpec {
    /// Number of values the blocks produce, one point per value.
    pub fn point_count(&self) -> usize {
        self.blocks
            .iter()
            .map(|block| usize::from(block.count))
            .sum()
    }

    /// The block point `point` (numbered as the engine numbers them, block
    /// by block) belongs to.
    pub fn block_of_point(&self, point: u32) -> Option<&RegisterBlock> {
        let mut first = 0usize;
        let point = usize::try_from(point).ok()?;
        for block in &self.blocks {
            let count = usize::from(block.count);
            if point < first + count {
                return Some(block);
            }
            first += count;
        }
        None
    }
}

/// How the master reaches the device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub enum ModbusLink {
    Tcp { host: String, port: u16 },
    Rtu(SerialLink),
}

impl fmt::Display for ModbusLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp { host, port } => write!(f, "{host}:{port}"),
            Self::Rtu(serial) => write!(
                f,
                "{} {} {}{}{}",
                serial.port,
                serial.baud,
                serial.data_bits,
                serial.parity.letter(),
                serial.stop_bits
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerialLink {
    pub port: String,
    pub baud: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
}

impl Default for SerialLink {
    fn default() -> Self {
        Self {
            port: String::new(),
            baud: 9600,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Parity {
    #[default]
    None,
    Odd,
    Even,
}

impl Parity {
    pub const ALL: [Parity; 3] = [Parity::None, Parity::Even, Parity::Odd];

    pub fn letter(self) -> char {
        match self {
            Self::None => 'N',
            Self::Odd => 'O',
            Self::Even => 'E',
        }
    }
}

/// A run of consecutive values of one type in one area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegisterBlock {
    pub name: String,
    pub area: Area,
    /// 0-based protocol address of the first value.
    pub start: u16,
    /// Number of values (not registers) in the block.
    pub count: u16,
    pub data_type: DataType,
    /// Engineering unit of every value, e.g. from a device template.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    /// Engineering value = register value x `scale` (registers only; 1 for
    /// none), e.g. 0.1 from a register map.
    #[serde(default = "unit_scale", skip_serializing_if = "is_unit_scale")]
    pub scale: f64,
    /// Added after scaling: engineering value = register value x `scale` +
    /// `offset` (registers only; 0 for none), e.g. -40 for a temperature
    /// sent as °C + 40.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offset: f64,
}

#[allow(clippy::trivially_copy_pass_by_ref, clippy::float_cmp)]
fn is_zero(offset: &f64) -> bool {
    *offset == 0.0
}

fn unit_scale() -> f64 {
    1.0
}

#[allow(clippy::trivially_copy_pass_by_ref, clippy::float_cmp)]
fn is_unit_scale(scale: &f64) -> bool {
    *scale == 1.0
}

impl RegisterBlock {
    /// Protocol address of the `index`-th value in the block, if it fits in
    /// the 16-bit address space.
    pub fn address_of(&self, index: u16) -> Option<u16> {
        let step = if self.area.is_bit() {
            1
        } else {
            self.data_type.words()
        };
        index
            .checked_mul(step)
            .and_then(|offset| self.start.checked_add(offset))
    }

    /// Whether its values span several registers, so the word order
    /// matters.
    pub fn multi_word(&self) -> bool {
        !self.area.is_bit() && self.data_type.words() > 1
    }

    /// The engineering value of a register value: x `scale` + `offset`.
    pub fn engineering(&self, raw: f64) -> f64 {
        if self.area.is_bit() {
            raw
        } else {
            raw * self.scale + self.offset
        }
    }

    /// What `words` (one value's registers as they came off the wire) read
    /// as in each of the four word orders, in engineering units: for a
    /// point whose order the manual doesn't confirm.
    pub fn decode_all(&self, words: &[u16]) -> Vec<(WordOrder, f64)> {
        WordOrder::ALL
            .into_iter()
            .filter_map(|order| {
                decode_registers(words, self.data_type, order)
                    .map(|raw| (order, self.engineering(raw)))
            })
            .collect()
    }

    /// Last protocol address the block touches, or `None` when it runs past
    /// 65535.
    pub fn end_address(&self) -> Option<u16> {
        if self.count == 0 {
            return Some(self.start);
        }
        let last = self.address_of(self.count - 1)?;
        let width = if self.area.is_bit() {
            1
        } else {
            self.data_type.words()
        };
        last.checked_add(width - 1)
    }
}

/// The four Modbus data areas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    Coil,
    Discrete,
    Input,
    Holding,
}

impl Area {
    pub const ALL: [Area; 4] = [Area::Holding, Area::Input, Area::Coil, Area::Discrete];

    pub fn name(self) -> &'static str {
        match self {
            Self::Coil => "Coils",
            Self::Discrete => "Discrete inputs",
            Self::Input => "Input registers",
            Self::Holding => "Holding registers",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Coil => "Coil",
            Self::Discrete => "DI",
            Self::Input => "IR",
            Self::Holding => "HR",
        }
    }

    /// Single-bit areas hold booleans, not registers.
    pub fn is_bit(self) -> bool {
        matches!(self, Self::Coil | Self::Discrete)
    }

    pub fn writable(self) -> bool {
        matches!(self, Self::Coil | Self::Holding)
    }

    /// The conventional 1-based "Modicon" number of a protocol address, e.g.
    /// holding register 0 is 40001. Addresses past 9998 use the six-digit
    /// form (holding register 30770 is 430771), as five digits would collide
    /// with the next area.
    pub fn modicon(self, address: u16) -> u32 {
        let prefix = match self {
            Self::Coil => 0,
            Self::Discrete => 1,
            Self::Input => 3,
            Self::Holding => 4,
        };
        let scale = if address < 9_999 { 10_000 } else { 100_000 };
        prefix * scale + 1 + u32::from(address)
    }

    /// [`Self::modicon`] as shown to the user. Coils always use the six-digit
    /// form (coil 0 is 000001), so a coil never reads like a discrete input.
    pub fn modicon_label(self, address: u16) -> String {
        match self {
            Self::Coil => format!("{:06}", self.modicon(address)),
            _ => self.modicon(address).to_string(),
        }
    }
}

/// How the words of a register value are interpreted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataType {
    U16,
    I16,
    U32,
    I32,
    /// 64-bit integers (energy counters), shown as f64: exact up to 2^53.
    U64,
    I64,
    F32,
    F64,
}

impl DataType {
    pub const ALL: [DataType; 8] = [
        DataType::U16,
        DataType::I16,
        DataType::U32,
        DataType::I32,
        DataType::U64,
        DataType::I64,
        DataType::F32,
        DataType::F64,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::U16 => "UInt16",
            Self::I16 => "Int16",
            Self::U32 => "UInt32",
            Self::I32 => "Int32",
            Self::U64 => "UInt64",
            Self::I64 => "Int64",
            Self::F32 => "Float32",
            Self::F64 => "Float64",
        }
    }

    /// The short name in point lists (`modbus-point-list.csv`): `u16`, `f32`.
    pub fn short(self) -> &'static str {
        match self {
            Self::U16 => "u16",
            Self::I16 => "i16",
            Self::U32 => "u32",
            Self::I32 => "i32",
            Self::U64 => "u64",
            Self::I64 => "i64",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    /// The compact label in the editor's type picker: `U16`, `F32`.
    pub fn code(self) -> &'static str {
        match self {
            Self::U16 => "U16",
            Self::I16 => "I16",
            Self::U32 => "U32",
            Self::I32 => "I32",
            Self::U64 => "U64",
            Self::I64 => "I64",
            Self::F32 => "F32",
            Self::F64 => "F64",
        }
    }

    /// Reads `u16`, `uint16`, `UInt16`, `float32`, `real`, `dword` and the
    /// like, as point lists and register maps write them.
    pub fn parse(text: &str) -> Option<Self> {
        Some(
            match text
                .trim()
                .to_ascii_lowercase()
                .replace(['_', ' '], "")
                .as_str()
            {
                "u16" | "uint16" | "word" | "unsigned" | "bitfield16" | "bool" | "bit" => Self::U16,
                "i16" | "int16" | "int" | "signed" | "short" => Self::I16,
                "u32" | "uint32" | "dword" | "udint" => Self::U32,
                "i32" | "int32" | "dint" | "long" => Self::I32,
                "u64" | "uint64" | "lword" | "ulint" => Self::U64,
                "i64" | "int64" | "lint" => Self::I64,
                "f32" | "float32" | "float" | "real" => Self::F32,
                "f64" | "float64" | "double" | "lreal" => Self::F64,
                _ => return None,
            },
        )
    }

    /// Registers one value spans.
    pub fn words(self) -> u16 {
        match self {
            Self::U16 | Self::I16 => 1,
            Self::U32 | Self::I32 | Self::F32 => 2,
            Self::U64 | Self::I64 | Self::F64 => 4,
        }
    }

    pub fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }
}

/// Order of the words (and bytes) of multi-register values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WordOrder {
    /// AB CD: most significant word first.
    #[default]
    Big,
    /// CD AB: least significant word first.
    Little,
    /// BA DC: bytes swapped inside each register.
    Swapped,
    /// DC BA: words reversed and bytes swapped, least significant byte
    /// first.
    Reversed,
}

impl WordOrder {
    pub const ALL: [WordOrder; 4] = [
        WordOrder::Big,
        WordOrder::Little,
        WordOrder::Swapped,
        WordOrder::Reversed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Big => "AB CD",
            Self::Little => "CD AB",
            Self::Swapped => "BA DC",
            Self::Reversed => "DC BA",
        }
    }

    /// The point list's spelling: `ABCD`, `CDAB`, `BADC`, `DCBA`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Big => "ABCD",
            Self::Little => "CDAB",
            Self::Swapped => "BADC",
            Self::Reversed => "DCBA",
        }
    }

    /// Reads `ABCD`, `AB CD`, `big`, `CDAB`, `little`, `word swap`, `BADC`,
    /// `byte swap`, `DCBA`, `reversed` and the like.
    pub fn parse(text: &str) -> Option<Self> {
        Some(
            match text
                .trim()
                .to_ascii_lowercase()
                .replace([' ', '-', '_'], "")
                .as_str()
            {
                "abcd" | "big" | "bigendian" | "msw" | "highwordfirst" => Self::Big,
                "cdab" | "little" | "wordswap" | "wordswapped" | "lowwordfirst" => Self::Little,
                "badc" | "swapped" | "byteswap" | "byteswapped" => Self::Swapped,
                "dcba" | "reversed" | "littleendian" | "bothswapped" => Self::Reversed,
                _ => return None,
            },
        )
    }

    /// The `N` registers as they arrive, most significant first.
    fn canonical<const N: usize>(self, words: &[u16]) -> [u16; N] {
        let mut out = [0u16; N];
        for (index, slot) in out.iter_mut().enumerate() {
            *slot = match self {
                Self::Big => words[index],
                Self::Little => words[N - 1 - index],
                Self::Swapped => words[index].swap_bytes(),
                Self::Reversed => words[N - 1 - index].swap_bytes(),
            };
        }
        out
    }

    /// Most significant first registers laid out on the wire.
    fn wire<const N: usize>(self, canonical: [u16; N]) -> Vec<u16> {
        // Every order is its own inverse.
        self.canonical::<N>(&canonical).to_vec()
    }
}

/// The value `words` (as they came off the wire) hold as `data_type` in
/// `order`; `None` when there are too few. Single registers ignore the order.
pub fn decode_registers(words: &[u16], data_type: DataType, order: WordOrder) -> Option<f64> {
    if words.len() < usize::from(data_type.words()) {
        return None;
    }
    let join32 = |c: [u16; 2]| (u32::from(c[0]) << 16) | u32::from(c[1]);
    let join64 = |c: [u16; 4]| {
        c.iter()
            .fold(0u64, |acc, word| (acc << 16) | u64::from(*word))
    };
    #[allow(clippy::cast_possible_wrap, clippy::cast_precision_loss)]
    Some(match data_type {
        DataType::U16 => f64::from(words[0]),
        DataType::I16 => f64::from(words[0] as i16),
        DataType::U32 => f64::from(join32(order.canonical(words))),
        DataType::I32 => f64::from(join32(order.canonical(words)) as i32),
        DataType::F32 => f64::from(f32::from_bits(join32(order.canonical(words)))),
        DataType::U64 => join64(order.canonical(words)) as f64,
        DataType::I64 => join64(order.canonical(words)) as i64 as f64,
        DataType::F64 => f64::from_bits(join64(order.canonical(words))),
    })
}

/// The registers that carry `value` as `data_type` in `order`, as they go on
/// the wire. Integers are rounded and saturate at the type's range.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]
pub fn encode_registers(value: f64, data_type: DataType, order: WordOrder) -> Vec<u16> {
    let split32 = |raw: u32| [(raw >> 16) as u16, raw as u16];
    let split64 = |raw: u64| {
        [
            (raw >> 48) as u16,
            (raw >> 32) as u16,
            (raw >> 16) as u16,
            raw as u16,
        ]
    };
    let whole = value.round();
    match data_type {
        DataType::U16 => vec![whole as u16],
        DataType::I16 => vec![(whole as i16) as u16],
        DataType::U32 => order.wire(split32(whole as u32)),
        DataType::I32 => order.wire(split32((whole as i32) as u32)),
        DataType::F32 => order.wire(split32((value as f32).to_bits())),
        DataType::U64 => order.wire(split64(whole as u64)),
        DataType::I64 => order.wire(split64((whole as i64) as u64)),
        DataType::F64 => order.wire(split64(value.to_bits())),
    }
}

/// A value a Modbus simulator serves from a point list (the register page's
/// `modbus-point-list.csv`) instead of a device template: it moves within
/// its range, or counts up, on the clock, so two simulators of one list agree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModbusSimPoint {
    pub name: String,
    /// Holding or input: the simulator serves both from one image.
    pub area: Area,
    pub start: u16,
    pub data_type: DataType,
    #[serde(default)]
    pub word_order: WordOrder,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    /// Engineering value = register value x `scale` + `offset`.
    #[serde(default = "unit_scale")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
    /// The engineering range it moves within.
    pub min: f64,
    pub max: f64,
    /// Counts up `rate` per second from `min`, wrapping past `max`, instead
    /// of wandering.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub counter: bool,
    #[serde(default = "unit_scale")]
    pub rate: f64,
}

impl ModbusSimPoint {
    /// Registers it spans.
    pub fn end(&self) -> u32 {
        u32::from(self.start) + u32::from(self.data_type.words())
    }

    /// Its engineering value at `at_ms` (Unix-epoch milliseconds): a counter
    /// steps once per `1 / rate` seconds since midnight UTC (a shift's
    /// count, not the epoch's); any other value follows a slow
    /// wave inside its range, its period and phase taken from its name and
    /// address.
    pub fn value_at(&self, at_ms: u64) -> f64 {
        let (low, high) = if self.max >= self.min {
            (self.min, self.max)
        } else {
            (self.max, self.min)
        };
        #[allow(clippy::cast_precision_loss)]
        let seconds = at_ms as f64 / 1000.0;
        if self.counter {
            let span = (high - low).floor() + 1.0;
            let steps = (seconds.rem_euclid(86_400.0) * self.rate.abs().max(1e-6)).floor();
            return low + steps.rem_euclid(span.max(1.0));
        }
        let seed = self.name.bytes().fold(u32::from(self.start), |hash, byte| {
            hash.wrapping_mul(31).wrapping_add(u32::from(byte))
        });
        let period = 45.0 + f64::from(seed % 90);
        let phase = f64::from(seed % 628) / 100.0;
        let wave = (std::f64::consts::TAU * seconds / period + phase).sin()
            + 0.25 * (std::f64::consts::TAU * seconds / (period / 7.0) + phase * 2.0).sin();
        let middle = (low + high) / 2.0;
        let value = middle + (high - low) / 2.0 * 0.8 * wave / 1.25;
        if self.data_type.is_float() {
            value
        } else {
            // Integer registers carry whole steps of the scale.
            let step = if self.scale == 0.0 {
                1.0
            } else {
                self.scale.abs()
            };
            ((value - self.offset) / step).round() * step + self.offset
        }
    }

    /// The registers carrying `value` (engineering units), on the wire.
    pub fn encode(&self, value: f64) -> Vec<u16> {
        let scale = if self.scale == 0.0 { 1.0 } else { self.scale };
        encode_registers(
            (value - self.offset) / scale,
            self.data_type,
            self.word_order,
        )
    }
}

/// Serve a register image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModbusSlaveSpec {
    pub bind: String,
    pub port: u16,
    pub unit_id: u8,
    /// Device template driving the registers; `None` serves a plain image.
    pub template: Option<String>,
    /// Registers in the image when no template sets the size, at most
    /// [`Self::MAX_PLAIN_REGISTERS`].
    pub registers: u16,
    /// Answer Modbus RTU as a slave on this serial port (a USB-RS485
    /// adapter on a bus with a real master) instead of listening on TCP;
    /// `bind` and `port` are kept for switching back. Always 8 data bits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<SerialLink>,
    /// Values from a point list, driven on the clock, when no template is
    /// set (`template` wins). The image grows to hold them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<ModbusSimPoint>,
}

impl ModbusSlaveSpec {
    /// Largest plain register image: every register becomes a point with its
    /// own history, so the image stays a size the app can chart.
    pub const MAX_PLAIN_REGISTERS: u16 = 2_000;

    /// The TCP port it listens on; `None` on a serial port.
    pub fn tcp_port(&self) -> Option<u16> {
        self.serial.is_none().then_some(self.port)
    }

    /// Where masters reach it: `127.0.0.1:5020`, or `/dev/ttyUSB0 9600 8N1`.
    pub fn address(&self) -> String {
        match &self.serial {
            Some(serial) => ModbusLink::Rtu(serial.clone()).to_string(),
            None => crate::host_port(&self.bind, self.port),
        }
    }
}

impl Default for ModbusSlaveSpec {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1".into(),
            port: 5020,
            unit_id: 1,
            template: None,
            registers: 200,
            serial: None,
            points: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(area: Area, start: u16, count: u16, data_type: DataType) -> RegisterBlock {
        RegisterBlock {
            name: String::new(),
            area,
            start,
            count,
            data_type,
            unit: String::new(),
            scale: 1.0,
            offset: 0.0,
        }
    }

    #[test]
    fn values_step_by_their_register_width() {
        let floats = block(Area::Holding, 100, 3, DataType::F32);
        assert_eq!(floats.address_of(2), Some(104));
        assert_eq!(floats.end_address(), Some(105));
        // Bit areas ignore the data type: one address per value.
        let coils = block(Area::Coil, 0, 8, DataType::F64);
        assert_eq!(coils.end_address(), Some(7));
    }

    #[test]
    fn blocks_past_the_address_space_have_no_end() {
        let tail = block(Area::Holding, 65_534, 2, DataType::F32);
        assert_eq!(tail.end_address(), None);
        assert_eq!(
            block(Area::Holding, 65_535, 1, DataType::U16).end_address(),
            Some(65_535)
        );
    }

    #[test]
    fn a_scale_of_one_is_not_saved_and_old_blocks_read_as_unscaled() {
        let plain = block(Area::Holding, 0, 1, DataType::U16);
        let json = serde_json::to_value(&plain).unwrap();
        assert!(json.get("scale").is_none());
        let back: RegisterBlock = serde_json::from_value(json).unwrap();
        assert!((back.scale - 1.0).abs() < f64::EPSILON);
        let scaled = RegisterBlock {
            scale: 0.01,
            ..plain
        };
        let back: RegisterBlock =
            serde_json::from_value(serde_json::to_value(&scaled).unwrap()).unwrap();
        assert_eq!(back, scaled);
    }

    #[test]
    fn every_type_round_trips_in_every_word_order() {
        let cases = [
            (DataType::U16, 51_234.0),
            (DataType::I16, -1_234.0),
            (DataType::U32, 4_000_000_000.0),
            (DataType::I32, -2_000_000_000.0),
            (DataType::U64, 5_000_000_123.0),
            (DataType::I64, -5_000_000_123.0),
            (DataType::F32, 229.5),
            (DataType::F64, std::f64::consts::PI),
        ];
        for (data_type, value) in cases {
            for order in WordOrder::ALL {
                let words = encode_registers(value, data_type, order);
                assert_eq!(words.len(), usize::from(data_type.words()));
                assert_eq!(
                    decode_registers(&words, data_type, order),
                    Some(value),
                    "{data_type:?} {order:?}"
                );
            }
        }
        assert_eq!(decode_registers(&[1], DataType::F32, WordOrder::Big), None);
    }

    #[test]
    fn the_four_orders_lay_out_bytes_as_named() {
        // 0x11223344: A=11 B=22 C=33 D=44.
        let value = f64::from(0x1122_3344u32);
        let layout = |order| encode_registers(value, DataType::U32, order);
        assert_eq!(layout(WordOrder::Big), [0x1122, 0x3344]);
        assert_eq!(layout(WordOrder::Little), [0x3344, 0x1122]);
        assert_eq!(layout(WordOrder::Swapped), [0x2211, 0x4433]);
        assert_eq!(layout(WordOrder::Reversed), [0x4433, 0x2211]);
        // A float read in the wrong order is a different number.
        let words = encode_registers(229.8, DataType::F32, WordOrder::Big);
        let other = decode_registers(&words, DataType::F32, WordOrder::Little).unwrap();
        assert!((other - 229.8).abs() > 1.0);
    }

    #[test]
    fn point_list_spellings_parse() {
        for order in WordOrder::ALL {
            assert_eq!(WordOrder::parse(order.code()), Some(order));
            assert_eq!(WordOrder::parse(order.name()), Some(order));
        }
        assert_eq!(WordOrder::parse("n/a"), None);
        for data_type in DataType::ALL {
            assert_eq!(DataType::parse(data_type.short()), Some(data_type));
            assert_eq!(DataType::parse(data_type.name()), Some(data_type));
        }
        assert_eq!(DataType::parse("float32"), Some(DataType::F32));
        assert_eq!(DataType::parse("string"), None);
        // New variants serialise as their short names.
        assert_eq!(serde_json::to_string(&DataType::U64).unwrap(), "\"u64\"");
        assert_eq!(
            serde_json::to_string(&WordOrder::Reversed).unwrap(),
            "\"reversed\""
        );
    }

    #[test]
    fn decode_all_shows_a_value_in_every_order_and_finds_its_block() {
        let spec = ModbusMasterSpec {
            word_order: WordOrder::Little,
            blocks: vec![
                block(Area::Holding, 0, 3, DataType::U16),
                RegisterBlock {
                    scale: 0.1,
                    offset: 1.0,
                    ..block(Area::Holding, 10, 2, DataType::F32)
                },
            ],
            ..ModbusMasterSpec::default()
        };
        assert_eq!(spec.block_of_point(2).map(|b| b.start), Some(0));
        assert_eq!(spec.block_of_point(4).map(|b| b.start), Some(10));
        assert!(spec.block_of_point(5).is_none());
        let floats = spec.block_of_point(3).unwrap();
        assert!(floats.multi_word());
        // The device sends 2290.0 low word first.
        let words = encode_registers(2290.0, DataType::F32, WordOrder::Little);
        let all = floats.decode_all(&words);
        assert_eq!(all.len(), 4);
        let (order, value) = all[1];
        assert_eq!(order, WordOrder::Little);
        assert!((value - 230.0).abs() < 1e-9);
        assert!(all.iter().filter(|(_, v)| (v - 230.0).abs() < 1e-9).count() == 1);
    }

    #[test]
    fn an_offset_of_zero_is_not_saved() {
        let plain = block(Area::Holding, 0, 1, DataType::I16);
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("offset")
                .is_none()
        );
        let shifted = RegisterBlock {
            offset: -40.0,
            ..plain
        };
        let json = serde_json::to_value(&shifted).unwrap();
        assert_eq!(json["offset"], -40.0);
        let back: RegisterBlock = serde_json::from_value(json).unwrap();
        assert_eq!(back, shifted);
    }

    #[test]
    fn modicon_numbers_switch_to_six_digits_past_9998() {
        assert_eq!(Area::Holding.modicon(0), 40_001);
        assert_eq!(Area::Holding.modicon(9_998), 49_999);
        assert_eq!(Area::Holding.modicon(30_769), 430_770);
        assert_eq!(Area::Input.modicon(12_000), 312_001);
        assert_eq!(Area::Coil.modicon(20_000), 20_001);
    }

    #[test]
    fn coil_labels_never_collide_with_discrete_inputs() {
        assert_eq!(Area::Coil.modicon_label(0), "000001");
        assert_eq!(Area::Coil.modicon_label(9_999), "010000");
        assert_eq!(Area::Coil.modicon_label(65_535), "065536");
        assert_eq!(Area::Discrete.modicon_label(0), "10001");
        assert_eq!(Area::Holding.modicon_label(30_769), "430770");
    }
}
