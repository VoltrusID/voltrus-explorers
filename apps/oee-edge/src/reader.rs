//! Reading tags from one device over its protocol, through the mt-* crates. A read returns one value per
//! tag (None when that tag could not be read); a connection error drops the connection, and the next
//! read connects again.

use crate::config::{Device, Protocol, Tag};
use anyhow::{Context, anyhow, bail};
use mt_enip::{CipDataType, CipTag, EnipClient, EnipConfig};
use mt_modbus::{
    Endianness, ModbusClient, ModbusConfig, ModbusTag, RegisterType, RtuParity, RtuSerialConfig,
};
use mt_opcua::opcua_client::OpcUaProtocolClient;
use mt_opcua::types::{OpcUaConfig, OpcUaNode};
use mt_protocol::ProtocolClient;
use mt_s7::{S7Client, S7Config, S7ConnectOptions, S7Tag};
use std::time::Duration;

/// A tag ready for its protocol (parsed once, at start).
#[derive(Debug, Clone)]
pub enum DeviceTag {
    Modbus(ModbusTag),
    S7(S7Tag),
    Enip(CipTag),
    Opcua(OpcUaNode),
}

/// Parses a configured tag for the device's protocol; errors name the tag.
pub fn parse_tag(protocol: &Protocol, tag: &Tag) -> anyhow::Result<DeviceTag> {
    let addr = tag.address.trim();
    Ok(match protocol {
        Protocol::ModbusTcp { .. } | Protocol::ModbusRtu { .. } => {
            let (area, n) = addr.split_once(':').ok_or_else(|| {
                anyhow!("Modbus address {addr:?}: use hr:<n>, ir:<n>, coil:<n> or di:<n>")
            })?;
            let register_area = match area.to_ascii_lowercase().as_str() {
                "hr" | "holding" => "holding",
                "ir" | "input" => "input",
                "coil" | "co" => "coil",
                "di" | "discrete" => "discrete",
                other => bail!("Modbus address {addr:?}: unknown area {other:?}"),
            };
            let address: u16 = n
                .parse()
                .with_context(|| format!("Modbus address {addr:?}: bad number"))?;
            let reg_type = match tag
                .data_type
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                None | Some("uint16") | Some("u16") | Some("word") => RegisterType::Uint16,
                Some("int16") | Some("i16") => RegisterType::Int16,
                Some("uint32") | Some("u32") | Some("dword") => RegisterType::Uint32,
                Some("int32") | Some("i32") => RegisterType::Int32,
                Some("float32") | Some("real") => RegisterType::Float32,
                Some("float64") => RegisterType::Float64,
                Some(other) => bail!("Modbus address {addr:?}: unknown type {other:?}"),
            };
            DeviceTag::Modbus(ModbusTag {
                name: addr.to_string(),
                address,
                reg_type,
                scale: 1.0,
                register_area: register_area.to_string(),
            })
        }
        Protocol::S7 { .. } => DeviceTag::S7(
            S7Tag::parse_address(addr).map_err(|e| anyhow!("S7 address {addr:?}: {e}"))?,
        ),
        Protocol::Enip { .. } => {
            let data_type = match tag.data_type.as_deref() {
                None => CipDataType::Dint,
                Some(t) => {
                    serde_json::from_value(serde_json::Value::String(t.to_ascii_lowercase()))
                        .map_err(|_| anyhow!("EtherNet/IP tag {addr:?}: unknown type {t:?}"))?
                }
            };
            DeviceTag::Enip(CipTag {
                name: addr.to_string(),
                data_type,
                element_count: 1,
                template_id: None,
            })
        }
        Protocol::Opcua { .. } => DeviceTag::Opcua(OpcUaNode {
            node_id: addr.to_string(),
            name: addr.to_string(),
            data_type: tag.data_type.clone().unwrap_or_default(),
        }),
    })
}

enum Conn {
    Modbus(ModbusClient),
    S7(S7Client),
    Enip(EnipClient),
    Opcua(OpcUaProtocolClient),
}

pub struct Reader {
    device: Device,
    conn: Option<Conn>,
}

fn word_order(s: &Option<String>) -> anyhow::Result<Endianness> {
    Ok(match s.as_deref() {
        None | Some("big") => Endianness::Big,
        Some("little") => Endianness::Little,
        Some("swapped") => Endianness::Swapped,
        Some("reversed") => Endianness::Reversed,
        Some(other) => bail!("word_order {other:?}: use big, little, swapped or reversed"),
    })
}

fn json_number(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

impl Reader {
    pub fn new(device: Device) -> Self {
        Self { device, conn: None }
    }

    pub fn name(&self) -> &str {
        &self.device.name
    }

    async fn connect(&self) -> anyhow::Result<Conn> {
        let timeout = Duration::from_millis(self.device.timeout_ms);
        Ok(match &self.device.protocol {
            Protocol::ModbusTcp {
                host,
                port,
                unit_id,
                word_order: wo,
            } => Conn::Modbus(
                ModbusClient::connect(ModbusConfig {
                    ip: host.clone(),
                    port: *port,
                    unit_id: *unit_id,
                    interval_ms: 1000,
                    timeout_ms: self.device.timeout_ms,
                    endianness: word_order(wo)?,
                })
                .await?,
            ),
            Protocol::ModbusRtu {
                port,
                baud_rate,
                parity,
                unit_id,
                word_order: wo,
            } => {
                let parity = match parity.as_deref() {
                    None | Some("none") => RtuParity::None,
                    Some("even") => RtuParity::Even,
                    Some("odd") => RtuParity::Odd,
                    Some(other) => bail!("parity {other:?}: use none, even or odd"),
                };
                Conn::Modbus(
                    ModbusClient::connect_rtu(
                        RtuSerialConfig {
                            port_name: port.clone(),
                            baud_rate: *baud_rate,
                            data_bits: 8,
                            stop_bits: 1,
                            parity,
                        },
                        *unit_id,
                        word_order(wo)?,
                        timeout,
                    )
                    .await?,
                )
            }
            Protocol::S7 {
                host,
                port,
                rack,
                slot,
            } => Conn::S7(
                S7Client::connect_with_options(
                    S7Config {
                        id: self.device.name.clone(),
                        host: host.clone(),
                        port: *port,
                        rack: *rack,
                        slot: *slot,
                        poll_interval_ms: 1000,
                    },
                    S7ConnectOptions {
                        timeout,
                        ..Default::default()
                    },
                )
                .await?,
            ),
            Protocol::Enip {
                host,
                port,
                route_path,
            } => Conn::Enip(
                EnipClient::connect(EnipConfig {
                    id: self.device.name.clone(),
                    host: host.clone(),
                    port: *port,
                    poll_interval_ms: 1000,
                    route_path: route_path.clone(),
                })
                .await?,
            ),
            Protocol::Opcua {
                endpoint_url,
                username,
                password,
            } => {
                let mut client = OpcUaProtocolClient::new();
                client
                    .connect(OpcUaConfig {
                        endpoint_url: endpoint_url.clone(),
                        security_policy: String::new(),
                        security_mode: String::new(),
                        username: username.clone(),
                        password: password.clone(),
                        poll_interval_ms: 1000,
                    })
                    .await
                    .map_err(|e| anyhow!(e))?;
                Conn::Opcua(client)
            }
        })
    }

    /// Reads `tags` (all of this device's protocol). Err = no connection or the request failed as a whole;
    /// the connection is dropped and made again on the next call.
    pub async fn read(&mut self, tags: &[DeviceTag]) -> anyhow::Result<Vec<Option<f64>>> {
        if self.conn.is_none() {
            self.conn = Some(
                self.connect()
                    .await
                    .with_context(|| format!("connect {}", self.device.name))?,
            );
        }
        let result = self.read_connected(tags).await;
        if result.is_err() {
            self.conn = None;
        }
        result
    }

    async fn read_connected(&self, tags: &[DeviceTag]) -> anyhow::Result<Vec<Option<f64>>> {
        let finite = |v: f64| v.is_finite().then_some(v);
        match self.conn.as_ref().expect("connected") {
            Conn::Modbus(c) => {
                let t: Vec<ModbusTag> = tags
                    .iter()
                    .filter_map(|t| {
                        if let DeviceTag::Modbus(x) = t {
                            Some(x.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                Ok(c.read(&t)
                    .await?
                    .iter()
                    .map(|v| finite(v.as_f64()))
                    .collect())
            }
            Conn::S7(c) => {
                let t: Vec<S7Tag> = tags
                    .iter()
                    .filter_map(|t| {
                        if let DeviceTag::S7(x) = t {
                            Some(x.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                Ok(c.read(&t)
                    .await?
                    .iter()
                    .map(|v| finite(v.to_f64()))
                    .collect())
            }
            Conn::Enip(c) => {
                let t: Vec<CipTag> = tags
                    .iter()
                    .filter_map(|t| {
                        if let DeviceTag::Enip(x) = t {
                            Some(x.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                Ok(c.read(&t)
                    .await?
                    .iter()
                    .map(|v| v.to_f64().and_then(finite))
                    .collect())
            }
            Conn::Opcua(c) => {
                let t: Vec<OpcUaNode> = tags
                    .iter()
                    .filter_map(|t| {
                        if let DeviceTag::Opcua(x) = t {
                            Some(x.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                let values = c.read_tags(&t).await.map_err(|e| anyhow!(e))?;
                Ok(values
                    .iter()
                    .map(|v| json_number(&v.value).and_then(finite))
                    .collect())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modbus() -> Protocol {
        Protocol::ModbusTcp {
            host: "x".into(),
            port: 502,
            unit_id: 1,
            word_order: None,
        }
    }

    #[test]
    fn parses_modbus_addresses_and_types() {
        let t = Tag {
            address: "hr:100".into(),
            data_type: Some("uint32".into()),
        };
        let DeviceTag::Modbus(m) = parse_tag(&modbus(), &t).unwrap() else {
            panic!()
        };
        assert_eq!(
            (m.address, m.reg_type, m.register_area.as_str()),
            (100, RegisterType::Uint32, "holding")
        );
        let t = Tag {
            address: "coil:3".into(),
            data_type: None,
        };
        let DeviceTag::Modbus(m) = parse_tag(&modbus(), &t).unwrap() else {
            panic!()
        };
        assert!(m.is_bit_area());
        for bad in ["100", "xx:1", "hr:-1"] {
            assert!(
                parse_tag(
                    &modbus(),
                    &Tag {
                        address: bad.into(),
                        data_type: None
                    }
                )
                .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn parses_s7_and_enip_tags() {
        let s7 = Protocol::S7 {
            host: "x".into(),
            port: 102,
            rack: 0,
            slot: 1,
        };
        assert!(matches!(
            parse_tag(
                &s7,
                &Tag {
                    address: "DB1.DBD4".into(),
                    data_type: None
                }
            )
            .unwrap(),
            DeviceTag::S7(_)
        ));
        assert!(
            parse_tag(
                &s7,
                &Tag {
                    address: "nonsense".into(),
                    data_type: None
                }
            )
            .is_err()
        );
        let enip = Protocol::Enip {
            host: "x".into(),
            port: 44818,
            route_path: None,
        };
        let DeviceTag::Enip(c) = parse_tag(
            &enip,
            &Tag {
                address: "Press1.Shots".into(),
                data_type: Some("DINT".into()),
            },
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(c.data_type, CipDataType::Dint);
    }
}
