//! The one-command demo ("Try demo" in the app, `voltrus demo` on the
//! command line): simulators of a small line on this computer and clients
//! reading them, with the points worth watching picked.
//!
//! The Modbus PLC is a point list in the register page's format
//! (`modbus-point-list.csv`, [`crate::point_list`]): the built-in
//! [`LINE_3_POINT_LIST`], or the person's own file, so their device's
//! registers come alive in the simulator, the client and the watch list.
//! Every simulator listens on 127.0.0.1 only.

use std::net::TcpListener;

use vt_protocol::{
    Area, DataType, ModbusLink, ModbusMasterSpec, ModbusSimPoint, ModbusSlaveSpec, MqttBrokerSpec,
    OpcuaNode, OpcuaServerSpec, RegisterBlock, S7ClientSpec, S7ServerSpec, SessionSpec, WordOrder,
};

use crate::point_list;

/// Where the demo's simulators listen.
pub const HOST: &str = "127.0.0.1";

/// Every connection the demo saves starts with this, so a second run finds
/// the first one's connections instead of adding more.
pub const PREFIX: &str = "Demo · ";

/// Line 3's PLC as the register page writes a point list.
pub const LINE_3_POINT_LIST: &str = "\
device,unit_id,name,description,area,function_code,offset,manual_number,data_type,word_order,scale,value_offset,unit,access,poll_ms,verified_with,verified_value,notes
line-3-plc,1,Line 3 count,Good parts since the shift started,holding,3,0,40001,u32,ABCD,1,0,pcs,r,1000,,,
line-3-plc,1,Line 3 speed,Conveyor speed,holding,3,2,40003,u16,n/a,0.1,0,m/min,r,1000,,,
line-3-plc,1,Motor current,Main drive current,holding,3,4,40005,f32,ABCD,1,0,A,r,1000,,,
line-3-plc,1,Oven temperature,Shrink tunnel,holding,3,6,40007,i16,n/a,0.1,0,°C,r,1000,,,
line-3-plc,1,Air pressure,Compressed air header,holding,3,7,40008,u16,n/a,0.01,0,bar,r,1000,,,
line-3-plc,1,Energy,Line 3 energy meter,holding,3,8,40009,u32,ABCD,0.1,0,kWh,r,1000,,,
";

/// The OPC UA plant's variables the demo's client monitors: (node key,
/// name). The simulator's plant namespace is index 2.
const OPCUA_NODES: [(&str, &str); 4] = [
    ("Plant.Reactor.Temperature", "Reactor › Temperature"),
    ("Plant.Reactor.Pressure", "Reactor › Pressure"),
    ("Plant.Reactor.Level", "Reactor › Level"),
    ("Plant.Utilities.PowerDemand", "Utilities › Power demand"),
];
const OPCUA_NAMESPACE: u16 = 2;

/// The MQTT gateway's topic prefix and the topics worth watching.
pub const MQTT_PREFIX: &str = "line3/gateway";
const MQTT_WATCH: [&str; 2] = ["/ac_power", "/dc_power"];
/// The Modbus template the gateway's broker publishes.
const MQTT_TEMPLATE: &str = "sma-inverter";

/// The scripted fault: this long after the demo starts, the gateway stops
/// publishing [`FAULT_TOPIC`] while its other topics and the other
/// protocols keep flowing, so the watch list flags that one row as stale.
pub const FAULT_AFTER_S: u64 = 60;
/// The gateway topic the scripted fault silences (a pick, as in
/// [`picks`]). One of the watched topics, so the watch list shows it.
pub const FAULT_TOPIC: &str = MQTT_WATCH[0];

/// What the demo says before the scripted fault fires: `at` is the time it
/// fires, `HH:MM`.
pub fn fault_label(at: &str) -> String {
    format!("Scripted fault: the MQTT gateway stops at {at}")
}

/// What the demo says once the scripted fault fired at `at` (`HH:MM`).
pub fn fault_fired_label(at: &str) -> String {
    format!(
        "Scripted fault: the MQTT gateway stopped at {at} ({MQTT_PREFIX}{FAULT_TOPIC} went quiet)"
    )
}

/// Whether `spec` is the demo's gateway broker, the session the scripted
/// fault mutes a topic of.
pub fn is_gateway(spec: &SessionSpec) -> bool {
    matches!(spec, SessionSpec::MqttBroker(broker) if broker.prefix == MQTT_PREFIX)
}

/// The S7 template the demo plays, and its tags worth watching.
pub const S7_TEMPLATE: &str = "line";
const S7_WATCH: [&str; 2] = ["Good count", "Line speed"];

/// Points of the point list pinned to the watch list.
const MODBUS_WATCH: usize = 3;

/// The ports the simulators listen on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub modbus: u16,
    pub opcua: u16,
    pub mqtt: u16,
    pub s7: u16,
}

impl Ports {
    /// Free loopback ports, each the first free one of its range (the
    /// protocol's usual test ports), skipping `taken`.
    pub fn free(taken: &[u16]) -> Result<Self, String> {
        Self::free_from(taken, 0)
    }

    /// [`free`](Self::free), with each range searched from `offset` ports
    /// past its start (wrapping round). Demos started together all find the
    /// same first free ports; ones that lost that race search again from
    /// different offsets so they do not pick the same next ports.
    pub fn free_from(taken: &[u16], offset: u16) -> Result<Self, String> {
        let mut used: Vec<u16> = taken.to_vec();
        let mut pick = |range: std::ops::Range<u16>, what: &str| {
            let (first, last) = (range.start, range.end - 1);
            let skip = usize::from(offset) % range.len();
            let port = range
                .clone()
                .cycle()
                .skip(skip)
                .take(range.len())
                .find(|port| !used.contains(port) && TcpListener::bind((HOST, *port)).is_ok())
                .ok_or_else(|| format!("No free port between {first} and {last} for the {what}"))?;
            used.push(port);
            Ok::<u16, String>(port)
        };
        Ok(Self {
            modbus: pick(5020..5100, "Modbus simulator")?,
            opcua: pick(4840..4940, "OPC UA server")?,
            mqtt: pick(1883..1984, "MQTT broker")?,
            s7: pick(1102..1200, "S7 simulator")?,
        })
    }
}

/// One connection the demo saves and starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub name: String,
    pub spec: SessionSpec,
    /// Point names to pin to the watch list (a point's name equal to one,
    /// or ending with it: MQTT topics carry their prefix).
    pub watch: Vec<String>,
}

/// Whether `spec` is one the demo runs: a simulator listening on, or a
/// client of, this computer only. A demo connection edited to reach a
/// device elsewhere is no longer free.
pub fn on_loopback(spec: &SessionSpec) -> bool {
    let local = |host: &str| matches!(host, "127.0.0.1" | "localhost" | "::1");
    match spec {
        SessionSpec::ModbusSlave(spec) => spec.serial.is_none() && local(&spec.bind),
        SessionSpec::ModbusMaster(spec) => {
            matches!(&spec.link, ModbusLink::Tcp { host, .. } if local(host))
        }
        SessionSpec::OpcuaServer(spec) => local(&spec.bind),
        SessionSpec::OpcuaClient(spec) => spec
            .endpoint
            .strip_prefix("opc.tcp://")
            .and_then(|rest| rest.rsplit_once(':'))
            .is_some_and(|(host, _)| local(host.trim_matches(['[', ']']))),
        SessionSpec::MqttBroker(spec) => local(&spec.bind),
        SessionSpec::MqttClient(spec) => local(&spec.host),
        SessionSpec::S7Server(spec) => local(&spec.bind),
        SessionSpec::S7Client(spec) => local(&spec.host),
        _ => false,
    }
}

/// Whether point `name` is the pick `pick`.
pub fn picks(pick: &str, name: &str) -> bool {
    name == pick || (pick.starts_with('/') && name.ends_with(pick))
}

/// The point name a pick stands for before its session lists its points:
/// the watch list shows its rows under it from the start. The gateway's
/// topic picks (`/ac_power`) carry its prefix.
pub fn pick_name(pick: &str) -> String {
    if pick.starts_with('/') {
        format!("{MQTT_PREFIX}{pick}")
    } else {
        pick.to_owned()
    }
}

/// The demo's connections: simulators first, then the clients reading them.
#[derive(Debug, Clone, PartialEq)]
pub struct Tour {
    pub devices: Vec<Device>,
    /// What the point list left out.
    pub warnings: Vec<String>,
}

/// The demo on `ports`. `point_list`: a register page's CSV for the Modbus
/// PLC (the built-in line 3 PLC when `None`). `s7`: the S7 simulator and its
/// client (the engine's templates make them), if wanted.
pub fn tour(
    ports: Ports,
    point_list: Option<&str>,
    s7: Option<(S7ServerSpec, S7ClientSpec)>,
) -> Result<Tour, String> {
    let list = modbus(point_list.unwrap_or(LINE_3_POINT_LIST), ports.modbus)?;
    let mut devices = Vec::new();
    let mut clients = Vec::new();

    devices.push(Device {
        name: format!("{PREFIX}{} simulator", list.device),
        spec: SessionSpec::ModbusSlave(list.simulator),
        watch: Vec::new(),
    });
    clients.push(Device {
        name: format!("{PREFIX}{} (Modbus)", list.device),
        spec: SessionSpec::ModbusMaster(list.client),
        watch: list.watch,
    });

    let server = OpcuaServerSpec {
        bind: HOST.into(),
        port: ports.opcua,
        ..OpcuaServerSpec::default()
    };
    let nodes = OPCUA_NODES
        .iter()
        .map(|(key, name)| OpcuaNode::new(format!("ns={OPCUA_NAMESPACE};s={key}"), *name))
        .collect();
    clients.push(Device {
        name: format!("{PREFIX}Plant (OPC UA)"),
        spec: SessionSpec::OpcuaClient(server.client(nodes)),
        watch: OPCUA_NODES[..2]
            .iter()
            .map(|(_, name)| (*name).to_owned())
            .collect(),
    });
    devices.push(Device {
        name: format!("{PREFIX}OPC UA server"),
        spec: SessionSpec::OpcuaServer(server),
        watch: Vec::new(),
    });

    let broker = MqttBrokerSpec {
        bind: HOST.into(),
        port: ports.mqtt,
        template: Some(MQTT_TEMPLATE.into()),
        prefix: MQTT_PREFIX.into(),
        sparkplug: false,
        ..MqttBrokerSpec::default()
    };
    clients.push(Device {
        name: format!("{PREFIX}Gateway (MQTT)"),
        spec: SessionSpec::MqttClient(broker.client()),
        watch: MQTT_WATCH.iter().map(|topic| (*topic).to_owned()).collect(),
    });
    devices.push(Device {
        name: format!("{PREFIX}MQTT broker"),
        spec: SessionSpec::MqttBroker(broker),
        watch: Vec::new(),
    });

    if let Some((server, client)) = s7 {
        devices.push(Device {
            name: format!("{PREFIX}S7 simulator"),
            spec: SessionSpec::S7Server(S7ServerSpec {
                bind: HOST.into(),
                port: ports.s7,
                ..server
            }),
            watch: Vec::new(),
        });
        clients.push(Device {
            name: format!("{PREFIX}Packaging line (S7)"),
            spec: SessionSpec::S7Client(S7ClientSpec {
                host: HOST.into(),
                port: ports.s7,
                ..client
            }),
            watch: S7_WATCH.iter().map(|tag| (*tag).to_owned()).collect(),
        });
    }
    devices.extend(clients);
    Ok(Tour {
        devices,
        warnings: list.warnings,
    })
}

/// A point list as a simulator serving it and a client reading it.
#[derive(Debug, Clone, PartialEq)]
pub struct PointListDevice {
    /// The list's device name, readable (`line 3 plc` → `Line 3 PLC` stays
    /// as written, dashes become spaces).
    pub device: String,
    pub simulator: ModbusSlaveSpec,
    pub client: ModbusMasterSpec,
    /// The first few point names, for the watch list.
    pub watch: Vec<String>,
    pub warnings: Vec<String>,
}

/// A register page's point list served by a simulator on `port` and read by
/// a client. Coils and discrete inputs are left out: the simulator serves
/// registers.
pub fn modbus(csv: &str, port: u16) -> Result<PointListDevice, String> {
    let imported = point_list::import(csv)?;
    let mut warnings = imported.warnings.clone();
    let order = imported.word_order.unwrap_or(WordOrder::Big);
    let unit_id = imported.unit_id.unwrap_or(1);
    let mut blocks = Vec::new();
    let mut points: Vec<ModbusSimPoint> = Vec::new();
    let mut bits = 0;
    for block in &imported.blocks {
        if block.area.is_bit() {
            bits += 1;
            continue;
        }
        let Ok(start) = block.start.parse::<u16>() else {
            continue;
        };
        let sim = sim_point(
            &block.name,
            block.area,
            start,
            block.data_type,
            order,
            block,
        );
        // Holding and input registers share the simulator's image: a second
        // value on the same registers is left out.
        if points
            .iter()
            .any(|other| u32::from(start) < other.end() && sim.end() > u32::from(other.start))
        {
            warnings.push(format!(
                "{} shares registers with another point, left out of the demo",
                block.name
            ));
            continue;
        }
        points.push(sim);
        blocks.push(RegisterBlock {
            name: block.name.clone(),
            area: block.area,
            start,
            count: 1,
            data_type: block.data_type,
            unit: block.unit.clone(),
            scale: block.scale,
            offset: block.offset,
        });
    }
    if bits > 0 {
        warnings.push(format!(
            "{bits} coil or discrete input {} left out: the demo's simulator serves registers",
            if bits == 1 { "point" } else { "points" }
        ));
    }
    if points.is_empty() {
        return Err("The point list has no register points for the demo to simulate".into());
    }
    let device = readable(&imported.device);
    let watch = blocks
        .iter()
        .take(MODBUS_WATCH)
        .map(|block| block.name.clone())
        .collect();
    Ok(PointListDevice {
        device,
        simulator: ModbusSlaveSpec {
            bind: HOST.into(),
            port,
            unit_id,
            template: None,
            registers: 1,
            serial: None,
            points,
        },
        client: ModbusMasterSpec {
            link: ModbusLink::Tcp {
                host: HOST.into(),
                port,
            },
            unit_id,
            poll_ms: imported.poll_ms.unwrap_or(1000).clamp(100, 10_000),
            timeout_ms: 2000,
            word_order: order,
            blocks,
        },
        watch,
        warnings,
    })
}

/// `line-3-plc` → `Line 3 PLC`: dashes to spaces, short words capitalised.
fn readable(slug: &str) -> String {
    let words: Vec<String> = slug
        .split(['-', '_', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            if word.len() <= 3 && word.chars().all(|c| c.is_ascii_alphabetic()) {
                word.to_ascii_uppercase()
            } else {
                let mut chars = word.chars();
                chars
                    .next()
                    .map(|first| first.to_uppercase().chain(chars).collect())
                    .unwrap_or_default()
            }
        })
        .collect();
    if words.is_empty() {
        "Modbus device".into()
    } else {
        words.join(" ")
    }
}

/// How a point moves in the simulator: counters (by name) count up, the
/// rest wander inside a range its unit makes plausible.
fn sim_point(
    name: &str,
    area: Area,
    start: u16,
    data_type: DataType,
    word_order: WordOrder,
    block: &crate::forms::BlockForm,
) -> ModbusSimPoint {
    let lower = name.to_lowercase();
    let unit = block.unit.trim();
    let counter = [
        "count", "counter", "total", "energy", "kwh", "hours", "runtime", "parts",
    ]
    .iter()
    .any(|word| lower.contains(word))
        || matches!(
            unit.to_lowercase().as_str(),
            "kwh" | "mwh" | "wh" | "h" | "pcs"
        );
    let (min, max): (f64, f64) = if counter {
        (1000.0, 1.0e9)
    } else {
        match unit.to_lowercase().as_str() {
            "v" => (225.0, 236.0),
            "kv" => (10.8, 11.2),
            "a" => (12.0, 38.0),
            "hz" => (49.9, 50.1),
            "°c" | "c" | "degc" | "°f" => (55.0, 75.0),
            "%" => (35.0, 85.0),
            "bar" => (5.5, 6.8),
            "psi" => (80.0, 100.0),
            "kw" => (20.0, 80.0),
            "w" => (2_000.0, 8_000.0),
            "m/min" => (40.0, 60.0),
            "rpm" | "1/min" => (1_420.0, 1_490.0),
            "m3/h" | "m³/h" | "l/min" => (10.0, 30.0),
            _ if lower.contains("factor") => (0.9, 0.99),
            _ => (20.0, 80.0),
        }
    };
    // Unsigned registers can't go below their offset.
    let unsigned = matches!(data_type, DataType::U16 | DataType::U32 | DataType::U64);
    let (min, max) = if unsigned && min < block.offset {
        (block.offset, max.max(block.offset + 1.0))
    } else {
        (min, max)
    };
    // A 16-bit register holds at most 65535 steps of its scale.
    let ceiling = match data_type {
        DataType::U16 => 65_535.0 * block.scale.abs() + block.offset,
        DataType::I16 => 32_767.0 * block.scale.abs() + block.offset,
        _ => f64::MAX,
    };
    ModbusSimPoint {
        name: name.to_owned(),
        area,
        start,
        data_type,
        word_order,
        unit: block.unit.clone(),
        scale: block.scale,
        offset: block.offset,
        min: min.min(ceiling),
        max: max.min(ceiling),
        counter,
        rate: if counter { 1.0 } else { 0.0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ports() -> Ports {
        Ports {
            modbus: 5020,
            opcua: 4840,
            mqtt: 1883,
            s7: 1102,
        }
    }

    #[test]
    fn the_built_in_plc_is_a_register_page_point_list() {
        let device = modbus(LINE_3_POINT_LIST, 5021).unwrap();
        assert_eq!(device.device, "Line 3 PLC");
        assert!(device.warnings.is_empty(), "{:?}", device.warnings);
        assert_eq!(device.simulator.points.len(), 6);
        assert_eq!(device.client.blocks.len(), 6);
        assert_eq!(device.simulator.port, 5021);
        assert_eq!(device.simulator.bind, "127.0.0.1");
        assert_eq!(
            device.client.link,
            ModbusLink::Tcp {
                host: "127.0.0.1".into(),
                port: 5021
            }
        );
        assert_eq!(
            device.watch,
            ["Line 3 count", "Line 3 speed", "Motor current"]
        );
        let count = &device.simulator.points[0];
        assert!(count.counter);
        assert_eq!(count.data_type, DataType::U32);
        let speed = &device.client.blocks[1];
        assert_eq!(
            (speed.start, speed.scale, speed.unit.as_str()),
            (2, 0.1, "m/min")
        );
    }

    #[test]
    fn simulated_values_stay_in_range_and_decode_back() {
        let device = modbus(LINE_3_POINT_LIST, 5020).unwrap();
        for point in &device.simulator.points {
            for at in (0..600_000).step_by(7_919) {
                let value = point.value_at(at);
                if !point.counter {
                    assert!(
                        (point.min - 1e-6..=point.max + 1e-6).contains(&value),
                        "{} {value}",
                        point.name
                    );
                }
                let words = point.encode(value);
                let back = vt_protocol::decode_registers(&words, point.data_type, point.word_order)
                    .unwrap()
                    * point.scale
                    + point.offset;
                assert!(
                    (back - value).abs() <= point.scale.abs() + 1e-3,
                    "{} {value} {back}",
                    point.name
                );
            }
        }
        // A counter counts once a second.
        let count = &device.simulator.points[0];
        assert_eq!(count.value_at(10_000) + 1.0, count.value_at(11_000));
    }

    #[test]
    fn a_users_point_list_drives_the_demo() {
        // A register page's CSV with a coil, an input register overlapping a
        // holding one, and another device's row.
        let csv = "\
device,unit_id,name,area,offset,data_type,word_order,scale,unit
meter-a,3,Voltage L1,input,0,float32,CDAB,1,V
meter-a,3,Frequency,input,2,uint16,,0.01,Hz
meter-a,3,Breaker closed,coil,0,bool,,1,
meter-a,3,Shadow,holding,1,uint16,,1,
meter-b,1,Other,holding,0,uint16,,1,
";
        let device = modbus(csv, 5030).unwrap();
        assert_eq!(device.device, "Meter A");
        assert_eq!(device.simulator.unit_id, 3);
        assert_eq!(device.client.word_order, WordOrder::Little);
        let names: Vec<&str> = device
            .simulator
            .points
            .iter()
            .map(|point| point.name.as_str())
            .collect();
        assert_eq!(names, ["Voltage L1", "Frequency"]);
        assert_eq!(device.client.blocks.len(), 2);
        assert!((225.0..=236.0).contains(&device.simulator.points[0].value_at(1_000)));
        let warnings = device.warnings.join("\n");
        assert!(warnings.contains("Shadow shares registers"), "{warnings}");
        assert!(
            warnings.contains("1 coil or discrete input point"),
            "{warnings}"
        );
        assert!(warnings.contains("meter-b"), "{warnings}");
        assert!(modbus("device,name,area,offset\nx,Run,coil,0\n", 5020).is_err());
    }

    #[test]
    fn the_tour_runs_on_loopback_and_picks_points_to_watch() {
        let tour = tour(ports(), None, None).unwrap();
        let names: Vec<&str> = tour
            .devices
            .iter()
            .map(|device| device.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "Demo · Line 3 PLC simulator",
                "Demo · OPC UA server",
                "Demo · MQTT broker",
                "Demo · Line 3 PLC (Modbus)",
                "Demo · Plant (OPC UA)",
                "Demo · Gateway (MQTT)",
            ]
        );
        for device in &tour.devices {
            assert!(
                device.spec.endpoint().contains("127.0.0.1"),
                "{}",
                device.spec.endpoint()
            );
            assert!(device.name.starts_with(PREFIX));
        }
        let watched: usize = tour.devices.iter().map(|device| device.watch.len()).sum();
        assert_eq!(watched, 3 + 2 + 2);
        assert!(picks("/ac_power", "line3/gateway/ac_power"));
        assert!(!picks("ac_power", "line3/gateway/ac_power"));
        assert_eq!(pick_name("/ac_power"), "line3/gateway/ac_power");
        assert!(picks("/ac_power", &pick_name("/ac_power")));
        assert_eq!(pick_name("Good count"), "Good count");
        assert!(picks("Line 3 count", "Line 3 count"));
        // The scripted fault silences a watched gateway topic, of the broker.
        let gateway = tour
            .devices
            .iter()
            .find(|device| device.name == "Demo · Gateway (MQTT)")
            .unwrap();
        assert!(gateway.watch.iter().any(|pick| pick == FAULT_TOPIC));
        let brokers: Vec<&str> = tour
            .devices
            .iter()
            .filter(|device| is_gateway(&device.spec))
            .map(|device| device.name.as_str())
            .collect();
        assert_eq!(brokers, ["Demo · MQTT broker"]);
        assert_eq!(
            fault_label("10:42"),
            "Scripted fault: the MQTT gateway stops at 10:42"
        );
        assert!(tour.devices.iter().all(|device| on_loopback(&device.spec)));
        let mut elsewhere = tour.devices[3].spec.clone();
        if let SessionSpec::ModbusMaster(spec) = &mut elsewhere {
            spec.link = ModbusLink::Tcp {
                host: "192.168.1.10".into(),
                port: 502,
            };
        }
        assert!(!on_loopback(&elsewhere));
    }

    #[test]
    fn free_ports_skip_taken_and_busy_ones() {
        let ports = Ports::free(&[5020, 4840]).unwrap();
        assert_ne!(ports.modbus, 5020);
        assert_ne!(ports.opcua, 4840);
        let all = [ports.modbus, ports.opcua, ports.mqtt, ports.s7];
        for port in all {
            assert!(TcpListener::bind((HOST, port)).is_ok());
        }
    }

    #[test]
    fn an_offset_search_starts_past_the_first_ports_and_wraps() {
        let ports = Ports::free_from(&[], 40).unwrap();
        assert!((5060..5100).contains(&ports.modbus), "{ports:?}");
        assert!((4880..4940).contains(&ports.opcua), "{ports:?}");
        // The Modbus search starts at its range's last port, taken, so wraps to the start.
        let ports = Ports::free_from(&[5099], 79).unwrap();
        assert!((5020..5099).contains(&ports.modbus), "{ports:?}");
    }
}
