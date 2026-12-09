//! Session specs from command-line arguments. No I/O: what will be opened
//! is decided here and tested on its own.

use vt_protocol::{
    Area, BacnetDiscoverSpec, DataType, EnipDiscoverSpec, ModbusMasterSpec, ModbusSlaveSpec,
    MqttBrokerSpec, MqttClientSpec, MqttSubscription, OpcuaAuth, OpcuaClientSpec, OpcuaNode,
    OpcuaSecurityMode, OpcuaSecurityPolicy, OpcuaServerSpec, RegisterBlock, S7ClientSpec,
    S7ServerSpec, S7TagSpec,
};

use crate::args::{ModbusArgs, OpcuaArgs, S7Args, ScanArgs};
use crate::target::{self, Range};

/// Most values one read asks for: every value is a point.
pub const MAX_VALUES: usize = 2000;
pub const BACNET_PORT: u16 = 47_808;
pub const ENIP_PORT: u16 = 44_818;
pub const MQTT_PORT: u16 = 1883;
pub const MQTTS_PORT: u16 = 8883;

/// One block per value, named by its 0-based address (`HR 3000`); the
/// client merges neighbours into bulk reads.
pub fn modbus_master(
    args: &ModbusArgs,
    interval_ms: u64,
    timeout_ms: u64,
) -> Result<ModbusMasterSpec, String> {
    let link = target::modbus_link(&args.target)?;
    let data_type = target::data_type(&args.data_type)?;
    let word_order = target::word_order(&args.order)?;
    if !args.scale.is_finite() || args.scale == 0.0 {
        return Err("--scale must be a number other than 0".into());
    }
    let mut blocks = Vec::new();
    let areas = [
        (Area::Holding, &args.holding),
        (Area::Input, &args.input),
        (Area::Coil, &args.coil),
        (Area::Discrete, &args.discrete),
    ];
    for (area, ranges) in areas {
        for text in ranges {
            let width = if area.is_bit() { 1 } else { data_type.words() };
            let (start, count) = Range::parse(text)?.values(width, text)?;
            for index in 0..count {
                let address = u32::from(start) + u32::from(index) * u32::from(width);
                let last = address + u32::from(width) - 1;
                let Ok(address) = u16::try_from(address) else {
                    return Err(format!("“{text}” runs past address 65535"));
                };
                if last > 65_535 {
                    return Err(format!("“{text}” runs past address 65535"));
                }
                blocks.push(RegisterBlock {
                    name: format!("{} {address}", target::area_name(area).to_ascii_uppercase()),
                    area,
                    start: address,
                    count: 1,
                    data_type: if area.is_bit() {
                        DataType::U16
                    } else {
                        data_type
                    },
                    unit: String::new(),
                    scale: if area.is_bit() { 1.0 } else { args.scale },
                    offset: 0.0,
                });
                if blocks.len() > MAX_VALUES {
                    return Err(format!("Read at most {MAX_VALUES} values at a time"));
                }
            }
        }
    }
    if blocks.is_empty() {
        return Err("Say what to read: --hr, --ir, --coil or --di, e.g. --hr 0..10".into());
    }
    Ok(ModbusMasterSpec {
        link,
        unit_id: args.unit,
        poll_ms: interval_ms.max(50),
        timeout_ms: timeout_ms.clamp(100, 60_000),
        word_order,
        blocks,
    })
}

pub fn opcua_client(
    server: &OpcuaArgs,
    nodes: &[String],
    interval_ms: u64,
) -> Result<OpcuaClientSpec, String> {
    let endpoint = server.endpoint.trim();
    if vt_protocol::opcua_host_port(endpoint).is_none() {
        return Err(format!(
            "“{endpoint}” is not an opc.tcp://host:port address"
        ));
    }
    let policy = OpcuaSecurityPolicy::ALL
        .into_iter()
        .find(|policy| {
            policy.name().eq_ignore_ascii_case(&server.policy)
                || policy
                    .name()
                    .replace('_', "")
                    .eq_ignore_ascii_case(&server.policy)
        })
        .ok_or_else(|| {
            format!(
                "Security policy “{}” is not one Tools speaks",
                server.policy
            )
        })?;
    let mode = OpcuaSecurityMode::ALL
        .into_iter()
        .find(|mode| mode.key().eq_ignore_ascii_case(&server.mode))
        .ok_or_else(|| {
            format!(
                "Security mode “{}”: use None, Sign or SignAndEncrypt",
                server.mode
            )
        })?;
    if (policy == OpcuaSecurityPolicy::None) != (mode == OpcuaSecurityMode::None) {
        return Err("Security policy None goes with mode None, and only with it".into());
    }
    let auth = match &server.user {
        None => OpcuaAuth::Anonymous,
        Some(user) => OpcuaAuth::UserName {
            username: user.clone(),
            password: std::env::var(&server.password_env).unwrap_or_default(),
        },
    };
    let interval = u32::try_from(interval_ms.clamp(50, 60_000)).unwrap_or(1000);
    Ok(OpcuaClientSpec {
        endpoint: endpoint.to_owned(),
        policy,
        mode,
        auth,
        publishing_ms: interval,
        sampling_ms: interval.min(250),
        nodes: nodes
            .iter()
            .map(|node| OpcuaNode::new(node.trim(), String::new()))
            .collect(),
    })
}

pub fn s7_client(
    plc: &S7Args,
    tags: &[String],
    interval_ms: u64,
    timeout_ms: u64,
) -> Result<S7ClientSpec, String> {
    let (host, port) = target::host_port(&plc.host, vt_protocol::S7_PORT)?;
    let tags = tags
        .iter()
        .map(|text| {
            let (address, data_type) = target::s7_tag(text)?;
            Ok(S7TagSpec {
                name: address.to_string(),
                address,
                data_type,
                unit: String::new(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(S7ClientSpec {
        host,
        port,
        rack: plc.rack,
        slot: plc.slot,
        poll_ms: interval_ms.max(50),
        timeout_ms: timeout_ms.clamp(100, 60_000),
        tags,
        ..S7ClientSpec::default()
    })
}

/// `host[:port]`, `mqtt://host:port` or `mqtts://host:port`.
pub fn mqtt_client(
    broker: &str,
    topics: &[String],
    user: Option<&str>,
    password_env: &str,
) -> Result<MqttClientSpec, String> {
    let (rest, tls) = if let Some(rest) = broker.trim().strip_prefix("mqtts://") {
        (rest, true)
    } else {
        (
            broker
                .trim()
                .strip_prefix("mqtt://")
                .unwrap_or(broker.trim()),
            false,
        )
    };
    let (host, port) = target::host_port(rest, if tls { MQTTS_PORT } else { MQTT_PORT })?;
    let subscriptions: Vec<MqttSubscription> = topics
        .iter()
        .map(|topic| MqttSubscription::new(topic.trim()))
        .collect();
    if subscriptions.iter().any(|sub| sub.filter.is_empty()) {
        return Err("A topic filter can't be empty".into());
    }
    Ok(MqttClientSpec {
        host,
        port,
        tls,
        username: user.unwrap_or_default().to_owned(),
        password: user
            .map(|_| std::env::var(password_env).unwrap_or_default())
            .unwrap_or_default(),
        subscriptions,
        ..MqttClientSpec::default()
    })
}

pub fn bacnet_discover(scan: &ScanArgs) -> Result<BacnetDiscoverSpec, String> {
    Ok(BacnetDiscoverSpec {
        bind: "0.0.0.0".into(),
        broadcast_port: (!scan.no_broadcast).then_some(scan.port.unwrap_or(BACNET_PORT)),
        directed: directed(&scan.target, BACNET_PORT)?,
        wait_ms: scan.wait.clamp(200, 60_000),
    })
}

pub fn enip_discover(scan: &ScanArgs) -> Result<EnipDiscoverSpec, String> {
    Ok(EnipDiscoverSpec {
        broadcast_port: (!scan.no_broadcast).then_some(scan.port.unwrap_or(ENIP_PORT)),
        directed: directed(&scan.target, ENIP_PORT)?,
        wait_ms: scan.wait.clamp(200, 60_000),
    })
}

/// `host:port`, an IPv6 host in brackets.
pub fn host_with_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn directed(targets: &[String], port: u16) -> Result<Vec<String>, String> {
    targets
        .iter()
        .map(|text| {
            let (host, port) = target::host_port(text, port)?;
            Ok(host_with_port(&host, port))
        })
        .collect()
}

pub fn modbus_slave(
    template: Option<&str>,
    bind: &str,
    port: u16,
    unit: u8,
    registers: u16,
) -> Result<ModbusSlaveSpec, String> {
    if let Some(id) = template
        && vt_engine::templates::find_modbus(id).is_none()
    {
        return Err(format!(
            "No Modbus template “{id}”. `voltrus sim list` shows them."
        ));
    }
    if registers == 0 || registers > ModbusSlaveSpec::MAX_PLAIN_REGISTERS {
        return Err(format!(
            "--registers must be 1 to {}",
            ModbusSlaveSpec::MAX_PLAIN_REGISTERS
        ));
    }
    Ok(ModbusSlaveSpec {
        bind: bind.to_owned(),
        port,
        unit_id: unit,
        template: template.map(str::to_owned),
        registers,
        serial: None,
        points: Vec::new(),
    })
}

pub fn opcua_server(bind: &str, port: u16) -> OpcuaServerSpec {
    OpcuaServerSpec {
        bind: bind.to_owned(),
        port,
        ..OpcuaServerSpec::default()
    }
}

pub fn mqtt_broker(
    bind: &str,
    port: u16,
    template: &str,
    prefix: &str,
) -> Result<MqttBrokerSpec, String> {
    let template = match template {
        "none" | "" => None,
        id if vt_engine::templates::find_modbus(id).is_some() => Some(id.to_owned()),
        id => {
            return Err(format!(
                "No device template “{id}”. `voltrus sim list` shows them."
            ));
        }
    };
    Ok(MqttBrokerSpec {
        bind: bind.to_owned(),
        port,
        template,
        prefix: prefix.trim_matches('/').to_owned(),
        ..MqttBrokerSpec::default()
    })
}

pub fn s7_server(template: Option<&str>, bind: &str, port: u16) -> Result<S7ServerSpec, String> {
    let template = match template {
        Some(id) => vt_engine::templates::find_s7(id)
            .ok_or_else(|| format!("No S7 template “{id}”. `voltrus sim list` shows them."))?,
        None => vt_engine::templates::s7()
            .first()
            .ok_or("No S7 templates are built in")?,
    };
    Ok(S7ServerSpec {
        bind: bind.to_owned(),
        port,
        template: template.id.clone(),
        ..S7ServerSpec::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vt_protocol::{ModbusLink, WordOrder};

    fn modbus(target: &str) -> ModbusArgs {
        ModbusArgs {
            target: target.into(),
            unit: 3,
            holding: Vec::new(),
            input: Vec::new(),
            coil: Vec::new(),
            discrete: Vec::new(),
            data_type: "f32".into(),
            order: "cdab".into(),
            scale: 1.0,
        }
    }

    #[test]
    fn a_modbus_read_names_each_value_by_its_address() {
        let mut args = modbus("tcp://10.0.0.5");
        args.holding = vec!["3000..3010".into()];
        args.coil = vec!["0+3".into()];
        let spec = modbus_master(&args, 500, 2000).unwrap();
        assert_eq!(
            spec.link,
            ModbusLink::Tcp {
                host: "10.0.0.5".into(),
                port: 502
            }
        );
        assert_eq!(spec.unit_id, 3);
        assert_eq!(spec.word_order, WordOrder::Little);
        let names: Vec<&str> = spec.blocks.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "HR 3000", "HR 3002", "HR 3004", "HR 3006", "HR 3008", "COIL 0", "COIL 1", "COIL 2"
            ]
        );
        assert_eq!(spec.blocks[0].data_type, DataType::F32);
        assert_eq!(spec.blocks[5].area, Area::Coil);
    }

    #[test]
    fn a_modbus_read_needs_something_to_read_inside_the_address_space() {
        assert!(modbus_master(&modbus("h"), 1000, 1000).is_err());
        let mut args = modbus("h");
        args.holding = vec!["65535".into()];
        assert!(modbus_master(&args, 1000, 1000).is_err());
        args.holding = vec!["0+3000".into()];
        assert!(
            modbus_master(&args, 1000, 1000)
                .unwrap_err()
                .contains("at most")
        );
    }

    #[test]
    fn opcua_security_and_users_are_checked() {
        let mut server = OpcuaArgs {
            endpoint: "opc.tcp://plc:4840".into(),
            user: None,
            password_env: "VOLTRUS_TEST_UNSET_PASSWORD".into(),
            policy: "None".into(),
            mode: "None".into(),
        };
        let spec = opcua_client(&server, &["ns=2;s=A".into()], 1000).unwrap();
        assert_eq!(spec.nodes[0].node_id, "ns=2;s=A");
        assert_eq!(spec.auth, OpcuaAuth::Anonymous);
        server.mode = "Sign".into();
        assert!(opcua_client(&server, &[], 1000).is_err());
        server.policy = "basic256sha256".into();
        assert_eq!(
            opcua_client(&server, &[], 1000).unwrap().policy,
            OpcuaSecurityPolicy::Basic256Sha256
        );
        server.endpoint = "tcp://plc".into();
        assert!(opcua_client(&server, &[], 1000).is_err());
    }

    #[test]
    fn s7_tags_are_named_by_their_address() {
        let plc = S7Args {
            host: "10.0.0.9".into(),
            rack: 0,
            slot: 1,
        };
        let spec = s7_client(&plc, &["db1.dbd0".into(), "MW20:int".into()], 1000, 3000).unwrap();
        assert_eq!(spec.port, 102);
        assert_eq!(spec.tags[0].name, "DB1.DBD0");
        assert_eq!(spec.tags[1].name, "MW20");
    }

    #[test]
    fn mqtt_brokers_take_a_scheme_and_default_port() {
        let spec = mqtt_client("mqtts://broker.example", &["plant/#".into()], None, "X").unwrap();
        assert!(spec.tls);
        assert_eq!(spec.port, 8883);
        let spec = mqtt_client("10.0.0.2", &["#".into()], None, "X").unwrap();
        assert_eq!(
            (spec.host.as_str(), spec.port, spec.tls),
            ("10.0.0.2", 1883, false)
        );
    }

    #[test]
    fn scans_broadcast_unless_told_not_to() {
        let mut scan = ScanArgs {
            target: vec!["127.0.0.1:47809".into(), "10.0.0.3".into()],
            port: None,
            no_broadcast: false,
            wait: 1000,
        };
        let spec = bacnet_discover(&scan).unwrap();
        assert_eq!(spec.broadcast_port, Some(47_808));
        assert_eq!(spec.directed, ["127.0.0.1:47809", "10.0.0.3:47808"]);
        scan.no_broadcast = true;
        assert_eq!(enip_discover(&scan).unwrap().broadcast_port, None);
        assert_eq!(enip_discover(&scan).unwrap().directed[1], "10.0.0.3:44818");
    }

    #[test]
    fn simulators_check_their_templates() {
        assert!(modbus_slave(Some("pm5560"), "127.0.0.1", 5020, 1, 200).is_ok());
        assert!(modbus_slave(Some("nope"), "127.0.0.1", 5020, 1, 200).is_err());
        assert!(modbus_slave(None, "127.0.0.1", 5020, 1, 0).is_err());
        assert!(
            mqtt_broker("127.0.0.1", 1883, "none", "x")
                .unwrap()
                .template
                .is_none()
        );
        assert!(s7_server(None, "127.0.0.1", 1102).is_ok());
    }
}
