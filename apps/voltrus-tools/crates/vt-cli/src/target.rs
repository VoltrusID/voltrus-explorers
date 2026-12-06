//! Addresses typed on the command line: `tcp://host:502`, `host:502`,
//! `rtu:///dev/ttyUSB0?baud=19200&parity=E`, register ranges and S7 tags.

use vt_protocol::{Area, DataType, ModbusLink, Parity, S7Address, S7Type, SerialLink, WordOrder};

/// The Modbus TCP port.
pub const MODBUS_PORT: u16 = 502;

/// Split `host[:port]` (IPv6 in brackets) into host and port.
pub fn host_port(text: &str, default_port: u16) -> Result<(String, u16), String> {
    let text = text.trim().trim_end_matches('/');
    if text.is_empty() {
        return Err("Enter a host, e.g. 192.168.1.10 or plc.local:502".into());
    }
    if let Some(rest) = text.strip_prefix('[') {
        let (host, after) = rest
            .split_once(']')
            .ok_or_else(|| format!("“{text}”: an IPv6 address needs its closing ]"))?;
        let port = match after.strip_prefix(':') {
            Some(port) => parse_port(port, text)?,
            None if after.is_empty() => default_port,
            None => return Err(format!("“{text}” is not host:port")),
        };
        return Ok((host.to_owned(), port));
    }
    match text.rsplit_once(':') {
        // More than one colon and no brackets: a bare IPv6 address.
        Some((host, _)) if host.contains(':') => Ok((text.to_owned(), default_port)),
        Some((host, port)) if !host.is_empty() => Ok((host.to_owned(), parse_port(port, text)?)),
        Some(_) => Err(format!("“{text}” has no host")),
        None => Ok((text.to_owned(), default_port)),
    }
}

fn parse_port(port: &str, text: &str) -> Result<u16, String> {
    match port.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(format!("“{text}”: the port must be 1 to 65535")),
    }
}

/// A Modbus device: `tcp://host[:port]`, `host[:port]`, or
/// `rtu://<serial port>?baud=9600&parity=N&stop=1&data=8`.
pub fn modbus_link(text: &str) -> Result<ModbusLink, String> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("rtu://") {
        let (port, query) = rest.split_once('?').unwrap_or((rest, ""));
        if port.is_empty() {
            return Err("rtu:// needs a serial port, e.g. rtu:///dev/ttyUSB0 or rtu://COM3".into());
        }
        let mut link = SerialLink {
            port: port.to_owned(),
            ..SerialLink::default()
        };
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| format!("“{pair}”: write key=value"))?;
            match key {
                "baud" => {
                    link.baud = value
                        .parse()
                        .map_err(|_| format!("baud “{value}” is not a number"))?;
                }
                "parity" => {
                    link.parity = match value.to_ascii_uppercase().as_str() {
                        "N" | "NONE" => Parity::None,
                        "E" | "EVEN" => Parity::Even,
                        "O" | "ODD" => Parity::Odd,
                        _ => return Err(format!("parity “{value}”: use N, E or O")),
                    };
                }
                "stop" => {
                    link.stop_bits = match value {
                        "1" => 1,
                        "2" => 2,
                        _ => return Err(format!("stop bits “{value}”: use 1 or 2")),
                    };
                }
                "data" => {
                    link.data_bits = match value {
                        "7" => 7,
                        "8" => 8,
                        _ => return Err(format!("data bits “{value}”: use 7 or 8")),
                    };
                }
                _ => {
                    return Err(format!(
                        "unknown rtu:// option “{key}” (baud, parity, stop, data)"
                    ));
                }
            }
        }
        return Ok(ModbusLink::Rtu(link));
    }
    let rest = text.strip_prefix("tcp://").unwrap_or(text);
    if rest.contains("://") {
        return Err(format!(
            "“{text}”: Modbus addresses are tcp://host:port or rtu://port"
        ));
    }
    let (host, port) = host_port(rest, MODBUS_PORT)?;
    Ok(ModbusLink::Tcp { host, port })
}

/// A run of addresses: `3000` (one value), `3000..3010` (registers 3000 to
/// 3009), `3000..=3009` (the same), or `3000+5` (five values).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    /// Addresses from `start`, `end` excluded.
    Addresses { start: u16, end: u32 },
    /// `count` values from `start`.
    Values { start: u16, count: u16 },
}

impl Range {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let number = |part: &str| -> Result<u32, String> {
            part.trim()
                .parse::<u32>()
                .map_err(|_| format!("“{text}”: “{part}” is not an address"))
        };
        let start_of = |part: &str| -> Result<u16, String> {
            u16::try_from(number(part)?).map_err(|_| format!("“{text}”: addresses go up to 65535"))
        };
        if let Some((start, end)) = text.split_once("..=") {
            let start = start_of(start)?;
            let end = number(end)? + 1;
            return Self::addresses(start, end, text);
        }
        if let Some((start, end)) = text.split_once("..") {
            return Self::addresses(start_of(start)?, number(end)?, text);
        }
        if let Some((start, count)) = text.split_once('+') {
            let count = u16::try_from(number(count)?)
                .ok()
                .filter(|count| *count > 0)
                .ok_or_else(|| format!("“{text}”: the count must be 1 to 65535"))?;
            return Ok(Self::Values {
                start: start_of(start)?,
                count,
            });
        }
        Ok(Self::Values {
            start: start_of(text)?,
            count: 1,
        })
    }

    fn addresses(start: u16, end: u32, text: &str) -> Result<Self, String> {
        if end <= u32::from(start) || end > 65_536 {
            return Err(format!(
                "“{text}”: the end must come after the start, up to 65535"
            ));
        }
        Ok(Self::Addresses { start, end })
    }

    /// First address and number of values of `width` registers each.
    pub fn values(self, width: u16, text: &str) -> Result<(u16, u16), String> {
        match self {
            Self::Values { start, count } => Ok((start, count)),
            Self::Addresses { start, end } => {
                let span = end - u32::from(start);
                if span % u32::from(width) != 0 {
                    return Err(format!(
                        "“{text}” spans {span} registers, not a whole number of {width}-register values"
                    ));
                }
                Ok((
                    start,
                    u16::try_from(span / u32::from(width)).unwrap_or(u16::MAX),
                ))
            }
        }
    }
}

/// `u16`, `i16`, `u32`, `i32`, `u64`, `i64`, `f32` or `f64` (also `uint16`,
/// `int16`, `uint32`, `int32`, `uint64`, `int64`, `float32`, `float`,
/// `float64`, `double`).
pub fn data_type(text: &str) -> Result<DataType, String> {
    Ok(match text.trim().to_ascii_lowercase().as_str() {
        "u16" | "uint16" | "word" => DataType::U16,
        "i16" | "int16" | "short" => DataType::I16,
        "u32" | "uint32" | "udint" | "dword" => DataType::U32,
        "i32" | "int32" | "dint" => DataType::I32,
        "u64" | "uint64" | "ulint" => DataType::U64,
        "i64" | "int64" | "lint" => DataType::I64,
        "f32" | "float32" | "float" | "real" => DataType::F32,
        "f64" | "float64" | "double" => DataType::F64,
        other => {
            return Err(format!(
                "type “{other}”: use u16, i16, u32, i32, u64, i64, f32 or f64"
            ));
        }
    })
}

/// swap) or `dcba` (both). Also `big`, `little`, `swapped`, `reversed`.
/// swap). Also `big`, `little`, `swapped`.
pub fn word_order(text: &str) -> Result<WordOrder, String> {
    Ok(match text.trim().to_ascii_lowercase().as_str() {
        "abcd" | "big" | "be" => WordOrder::Big,
        "cdab" | "little" | "le" | "wordswap" => WordOrder::Little,
        "badc" | "swapped" | "byteswap" => WordOrder::Swapped,
        "dcba" | "reversed" => WordOrder::Reversed,
        other => return Err(format!("order “{other}”: use abcd, cdab, badc or dcba")),
    })
}

/// The area of a register flag name.
pub fn area_name(area: Area) -> &'static str {
    match area {
        Area::Holding => "hr",
        Area::Input => "ir",
        Area::Coil => "coil",
        Area::Discrete => "di",
    }
}

/// An S7 tag: `DB1.DBD0`, `MW20:int`, `I0.3`. The type after the colon is
/// optional (the address's usual type otherwise).
pub fn s7_tag(text: &str) -> Result<(S7Address, S7Type), String> {
    let (address, kind) = match text.rsplit_once(':') {
        Some((address, kind)) => (address, Some(kind)),
        None => (text, None),
    };
    let address: S7Address = address.parse()?;
    let types = address.types();
    let data_type = match kind {
        None => types
            .first()
            .copied()
            .ok_or_else(|| format!("“{text}” has no data type"))?,
        Some(kind) => {
            let wanted = match kind.trim().to_ascii_lowercase().as_str() {
                "bool" => S7Type::Bool,
                "byte" => S7Type::Byte,
                "word" => S7Type::Word,
                "int" => S7Type::Int,
                "dword" => S7Type::DWord,
                "dint" => S7Type::DInt,
                "real" => S7Type::Real,
                "string" => S7Type::String,
                "timer" => S7Type::Timer,
                "counter" => S7Type::Counter,
                other => return Err(format!("S7 type “{other}” is not one Tools reads")),
            };
            if !types.contains(&wanted) {
                return Err(format!("“{address}” can't be read as {kind}"));
            }
            wanted
        }
    };
    Ok((address, data_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modbus_tcp_addresses_take_the_default_port() {
        assert_eq!(
            modbus_link("tcp://10.0.0.5").unwrap(),
            ModbusLink::Tcp {
                host: "10.0.0.5".into(),
                port: 502
            }
        );
        assert_eq!(
            modbus_link("plc.local:1502").unwrap(),
            ModbusLink::Tcp {
                host: "plc.local".into(),
                port: 1502
            }
        );
        assert_eq!(
            modbus_link("tcp://[fe80::1]:5020").unwrap(),
            ModbusLink::Tcp {
                host: "fe80::1".into(),
                port: 5020
            }
        );
        assert!(modbus_link("opc.tcp://x:4840").is_err());
        assert!(modbus_link("tcp://host:0").is_err());
    }

    #[test]
    fn modbus_rtu_addresses_carry_their_line_settings() {
        let ModbusLink::Rtu(link) =
            modbus_link("rtu:///dev/ttyUSB0?baud=19200&parity=E&stop=1").unwrap()
        else {
            panic!("not RTU");
        };
        assert_eq!(link.port, "/dev/ttyUSB0");
        assert_eq!(link.baud, 19_200);
        assert_eq!(link.parity, Parity::Even);
        assert!(modbus_link("rtu://COM3?parity=X").is_err());
    }

    #[test]
    fn ranges_count_registers_or_values() {
        let range = Range::parse("3000..3010").unwrap();
        assert_eq!(range.values(2, "").unwrap(), (3000, 5));
        assert_eq!(range.values(1, "").unwrap(), (3000, 10));
        assert!(range.values(4, "").is_err());
        assert_eq!(
            Range::parse("3000..=3009").unwrap().values(1, "").unwrap(),
            (3000, 10)
        );
        assert_eq!(
            Range::parse("100+4").unwrap().values(2, "").unwrap(),
            (100, 4)
        );
        assert_eq!(Range::parse("7").unwrap().values(4, "").unwrap(), (7, 1));
        assert!(Range::parse("10..5").is_err());
        assert!(Range::parse("70000").is_err());
        assert!(Range::parse("1+0").is_err());
    }

    #[test]
    fn types_and_orders_read_as_engineers_write_them() {
        assert_eq!(data_type("float32").unwrap(), DataType::F32);
        assert_eq!(data_type("U16").unwrap(), DataType::U16);
        assert!(data_type("u128").is_err());
        assert_eq!(word_order("abcd").unwrap(), WordOrder::Big);
        assert_eq!(word_order("CDAB").unwrap(), WordOrder::Little);
        assert_eq!(word_order("badc").unwrap(), WordOrder::Swapped);
        assert_eq!(word_order("dcba"), Ok(WordOrder::Reversed));
        assert_eq!(data_type("uint32"), Ok(DataType::U32));
        assert_eq!(data_type("i64"), Ok(DataType::I64));
    }

    #[test]
    fn s7_tags_take_an_optional_type() {
        let (address, kind) = s7_tag("DB1.DBD0").unwrap();
        assert_eq!(address.to_string(), "DB1.DBD0");
        assert_eq!(kind, S7Type::Real);
        assert_eq!(s7_tag("MW20:int").unwrap().1, S7Type::Int);
        assert_eq!(s7_tag("I0.3").unwrap().1, S7Type::Bool);
        assert!(s7_tag("MW20:real").is_err());
    }
}
