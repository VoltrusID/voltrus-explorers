//! Built-in device templates: the Modbus simulator's register maps (the same
//! ones the Modbus Poll app ships, converted from its `templates.ts`) and the
//! BACnet device simulator's plants (from the BACnet Explorer app).

use std::sync::LazyLock;

use mt_bacnet::SimPointDef;

pub use crate::enip::plants::{EnipTemplate, assembly_layout, enip, enip_client_for, find_enip};
use mt_modbus::SimDeviceProfile;
use serde::Deserialize;
use vt_protocol::{
    Area, BacnetClientSpec, DataType, Dnp3MasterSpec, Dnp3PointKind, Dnp3PointName, ModbusLink,
    ModbusMasterSpec, RegisterBlock, WordOrder,
};

const MODBUS: &str = include_str!("../templates/modbus.json");
const BACNET: &str = include_str!("../templates/bacnet.json");

pub use crate::s7::template::{S7SimPoint, S7Template, find_s7, s7, s7_client_for};

static TEMPLATES: LazyLock<Vec<SimDeviceProfile>> =
    LazyLock::new(|| match serde_json::from_str(MODBUS) {
        Ok(templates) => templates,
        Err(error) => {
            tracing::error!("built-in Modbus templates are invalid: {error}");
            Vec::new()
        }
    });

/// Every built-in Modbus device template.
pub fn modbus() -> &'static [SimDeviceProfile] {
    &TEMPLATES
}

pub fn find_modbus(id: &str) -> Option<&'static SimDeviceProfile> {
    modbus()
        .iter()
        .find(|profile| profile.id == id)
        .or_else(|| hidden_modbus().iter().find(|profile| profile.id == id))
}

/// The demo line's PLC: the pump pressure and tank level the built-in demo historian stores,
/// served live, so comparing the two shows a historian that stores what the PLC says. Not in the
/// template list; the historian demo starts it.
pub const HISTORIAN_DEMO_LINE: &str = "historian-demo-line";

/// A three-phase energy meter with the Eastron SDM630's input register map (float32 at its
/// documented addresses): what the assistant's bundled sample register list reads. Not in the
/// template list; "Try with a sample" starts it.
pub const SAMPLE_METER: &str = "sample-sdm630";

/// The sample meter's values: (address, name, unit, initial, min, max, drift). Gaps between
/// addresses are padded with reserved registers that stay 0.
const SAMPLE_METER_MAP: [(u16, &str, &str, f64, f64, f64, f64); 14] = [
    (
        0x00,
        "Phase 1 line to neutral voltage",
        "V",
        230.1,
        225.0,
        236.0,
        0.4,
    ),
    (
        0x02,
        "Phase 2 line to neutral voltage",
        "V",
        229.6,
        225.0,
        236.0,
        0.4,
    ),
    (
        0x04,
        "Phase 3 line to neutral voltage",
        "V",
        230.8,
        225.0,
        236.0,
        0.4,
    ),
    (0x06, "Phase 1 current", "A", 12.4, 2.0, 30.0, 0.3),
    (0x08, "Phase 2 current", "A", 11.8, 2.0, 30.0, 0.3),
    (0x0A, "Phase 3 current", "A", 13.1, 2.0, 30.0, 0.3),
    (
        0x34,
        "Total system power",
        "W",
        8_350.0,
        1_000.0,
        20_000.0,
        60.0,
    ),
    (
        0x3E,
        "Total system power factor",
        "",
        0.95,
        0.85,
        1.0,
        0.005,
    ),
    (
        0x46,
        "Frequency of supply voltages",
        "Hz",
        50.0,
        49.9,
        50.1,
        0.01,
    ),
    (
        0x48,
        "Import active energy",
        "kWh",
        15_204.7,
        15_000.0,
        16_000.0,
        0.05,
    ),
    (0x4A, "Export active energy", "kWh", 12.3, 0.0, 50.0, 0.0),
    (
        0xC8,
        "Line 1 to Line 2 voltage",
        "V",
        398.4,
        390.0,
        409.0,
        0.6,
    ),
    (
        0xCA,
        "Line 2 to Line 3 voltage",
        "V",
        399.1,
        390.0,
        409.0,
        0.6,
    ),
    (
        0xCC,
        "Line 3 to Line 1 voltage",
        "V",
        398.9,
        390.0,
        409.0,
        0.6,
    ),
];

fn sample_meter() -> SimDeviceProfile {
    let mut registers = Vec::new();
    let mut next = 0u16;
    for (address, name, unit, initial, min, max, drift) in SAMPLE_METER_MAP {
        while next < address {
            registers.push(mt_modbus::SimRegisterDef {
                name: format!("Reserved {next}"),
                unit: String::new(),
                description: "Not used by the meter".into(),
                initial: 0.0,
                min: 0.0,
                max: 0.0,
                drift: 0.0,
                is_counter: false,
                counter_rate: 0.0,
                locked: true,
            });
            next += 2;
        }
        registers.push(mt_modbus::SimRegisterDef {
            name: name.into(),
            unit: unit.into(),
            description: format!("Input register 3{:04}", address + 1),
            initial,
            min,
            max,
            drift,
            is_counter: false,
            counter_rate: 0.0,
            locked: false,
        });
        next = address + 2;
    }
    SimDeviceProfile {
        id: SAMPLE_METER.into(),
        manufacturer: "Sample".into(),
        model: "SDM630-style meter".into(),
        description: "Three-phase energy meter for the assistant's sample register list".into(),
        base_address: 0,
        registers,
    }
}

/// Templates the simulator runs for the demos but doesn't offer.
fn hidden_modbus() -> &'static [SimDeviceProfile] {
    static HIDDEN: LazyLock<Vec<SimDeviceProfile>> = LazyLock::new(|| {
        let register = |name: &str, unit: &str, description: &str, initial: f64, max: f64| {
            mt_modbus::SimRegisterDef {
                name: name.into(),
                unit: unit.into(),
                description: description.into(),
                initial,
                min: 0.0,
                max,
                drift: 0.0,
                is_counter: false,
                counter_rate: 0.0,
                locked: false,
            }
        };
        vec![
            SimDeviceProfile {
                id: HISTORIAN_DEMO_LINE.into(),
                manufacturer: "Demo".into(),
                model: "Line 1 PLC".into(),
                description: "The pump and tank the demo historian stores, live".into(),
                base_address: 0,
                registers: vec![
                    register("Pump1_Pressure", "bar", "Line1/Pump1/Pressure", 4.0, 10.0),
                    register("Tank1_Level", "%", "Line1/Tank1/Level", 50.0, 100.0),
                ],
            },
            sample_meter(),
        ]
    });
    &HIDDEN
}

/// Moves a template's values when they follow something other than the simulation's drift: the
/// demo line's PLC reads the demo historian's signals at `at_ms`. Locked values stay.
pub(crate) fn drive(simulation: &mut mt_modbus::Simulation, at_ms: i64) {
    #[cfg(feature = "historian")]
    if simulation.profile.id == HISTORIAN_DEMO_LINE {
        let signals: [fn(i64) -> f64; 2] = [
            mt_historian::demo::pump_pressure,
            mt_historian::demo::tank_level,
        ];
        for (index, signal) in signals.into_iter().enumerate() {
            if !simulation.locks.is_locked(index)
                && let Some(value) = simulation.values.get_mut(index)
            {
                *value = signal(at_ms);
            }
        }
    }
    #[cfg(not(feature = "historian"))]
    let _ = (simulation, at_ms);
}

/// A plant the BACnet device simulator plays: its objects and how their
/// values move.
#[derive(Debug, Clone, Deserialize)]
pub struct BacnetTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub points: Vec<SimPointDef>,
}

static BACNET_TEMPLATES: LazyLock<Vec<BacnetTemplate>> =
    LazyLock::new(|| match serde_json::from_str(BACNET) {
        Ok(templates) => templates,
        Err(error) => {
            tracing::error!("built-in BACnet templates are invalid: {error}");
            Vec::new()
        }
    });

/// Every built-in BACnet plant.
pub fn bacnet() -> &'static [BacnetTemplate] {
    &BACNET_TEMPLATES
}

pub fn find_bacnet(id: &str) -> Option<&'static BacnetTemplate> {
    bacnet().iter().find(|template| template.id == id)
}

/// A client of a simulated BACnet device on this computer, subscribing to
/// its changes.
pub fn bacnet_client_for(host: &str, port: u16, device_instance: u32) -> BacnetClientSpec {
    BacnetClientSpec {
        host: host.into(),
        port,
        device_instance: Some(device_instance),
        ..BacnetClientSpec::default()
    }
}

/// Registers a template occupies after its base address: measurements are
/// float32 (2 registers), counters float64 (4 registers).
pub fn register_span(profile: &SimDeviceProfile) -> u32 {
    profile
        .registers
        .iter()
        .map(|register| if register.is_counter { 4 } else { 2 })
        .sum()
}

/// A master that polls a simulated template device the way the simulator lays
/// it out: one named block per register (holding area, big-endian) carrying
/// the register's unit. The client merges adjacent blocks into bulk reads.
pub fn master_for(
    profile: &SimDeviceProfile,
    host: &str,
    port: u16,
    unit_id: u8,
) -> ModbusMasterSpec {
    let mut blocks: Vec<RegisterBlock> = Vec::with_capacity(profile.registers.len());
    let mut address = u32::from(profile.base_address);
    for register in &profile.registers {
        let Ok(start) = u16::try_from(address) else {
            break;
        };
        blocks.push(RegisterBlock {
            name: register.name.replace('_', " "),
            area: Area::Holding,
            start,
            count: 1,
            data_type: if register.is_counter {
                DataType::F64
            } else {
                DataType::F32
            },
            unit: register.unit.clone(),
            scale: 1.0,
            offset: 0.0,
        });
        address += if register.is_counter { 4 } else { 2 };
    }
    ModbusMasterSpec {
        link: ModbusLink::Tcp {
            host: host.into(),
            port,
        },
        unit_id,
        poll_ms: 1000,
        timeout_ms: 2000,
        word_order: WordOrder::Big,
        blocks,
    }
}

const DNP3: &str = include_str!("../templates/dnp3.json");

/// One point of a DNP3 plant and how its value moves.
#[derive(Debug, Clone, Deserialize)]
pub struct Dnp3PlantPoint {
    pub key: String,
    pub label: String,
    pub kind: Dnp3PointKind,
    pub index: u16,
    /// Starting value (0 or 1 for binary points).
    pub base: f64,
    #[serde(default)]
    pub variance: f64,
    #[serde(default)]
    pub noise: f64,
    #[serde(default = "default_period")]
    pub period_ms: u64,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub unit: String,
    /// An input that reports an output: a binary input the state of a
    /// binary output, an analog input an analog output's setpoint.
    #[serde(default)]
    pub follows: Option<String>,
    /// A binary point that must be on for this value to flow: while it is
    /// off, an analog input reads 0 and a counter stops.
    #[serde(default)]
    pub gate: Option<String>,
}

fn default_period() -> u64 {
    60_000
}

/// A plant the DNP3 outstation simulator plays.
#[derive(Debug, Clone, Deserialize)]
pub struct Dnp3Plant {
    pub id: String,
    pub name: String,
    pub description: String,
    pub points: Vec<Dnp3PlantPoint>,
}

static DNP3_PLANTS: LazyLock<Vec<Dnp3Plant>> = LazyLock::new(|| match serde_json::from_str(DNP3) {
    Ok(plants) => plants,
    Err(error) => {
        tracing::error!("built-in DNP3 plants are invalid: {error}");
        Vec::new()
    }
});

/// Every built-in DNP3 plant.
pub fn dnp3() -> &'static [Dnp3Plant] {
    &DNP3_PLANTS
}

pub fn find_dnp3(id: &str) -> Option<&'static Dnp3Plant> {
    dnp3().iter().find(|plant| plant.id == id)
}

/// A master of a simulated DNP3 plant on this computer, its points named
/// and given units the way the plant defines them.
pub fn dnp3_master_for(
    plant: &Dnp3Plant,
    host: &str,
    port: u16,
    outstation_address: u16,
    master_address: u16,
) -> Dnp3MasterSpec {
    Dnp3MasterSpec {
        host: host.into(),
        port,
        master_address,
        outstation_address,
        points: plant
            .points
            .iter()
            .map(|point| Dnp3PointName {
                kind: point.kind,
                index: point.index,
                name: point.label.clone(),
                unit: point.unit.clone(),
            })
            .collect(),
        ..Dnp3MasterSpec::default()
    }
}

/// The machines the MTConnect agent simulator plays.
pub fn mtconnect() -> &'static [vt_protocol::MtconnectTemplate] {
    vt_protocol::MtconnectTemplate::ALL
}

/// A client of a simulated MTConnect agent on this computer.
pub fn mtconnect_client_for(host: &str, port: u16) -> vt_protocol::MtconnectClientSpec {
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    vt_protocol::MtconnectClientSpec {
        url: format!("http://{host}:{port}"),
        ..vt_protocol::MtconnectClientSpec::default()
    }
}

/// The controller families the FANUC simulator presents itself as.
pub fn focas() -> &'static [vt_protocol::FocasProfile] {
    vt_protocol::FocasProfile::ALL
}

/// A client of a simulated FANUC controller on this computer: its status,
/// axes, spindle and program, and the part counter macro.
pub fn focas_client_for(host: &str, port: u16) -> vt_protocol::FocasClientSpec {
    vt_protocol::FocasClientSpec {
        host: host.into(),
        port,
        ..vt_protocol::FocasClientSpec::default()
    }
}

/// A host of the simulated chamber on this computer: every status variable
/// and equipment constant, the process and alarm events, and
/// the alarm reports.
pub fn secsgem_client_for(host: &str, port: u16, device_id: u16) -> vt_protocol::SecsGemClientSpec {
    vt_protocol::SecsGemClientSpec {
        host: host.into(),
        port,
        device_id,
        events: vec![100, 101, 102, 103, 104, 300, 301],
        ..vt_protocol::SecsGemClientSpec::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_template_loads_and_fits_the_address_space() {
        let templates = modbus();
        assert!(templates.len() >= 6, "templates: {}", templates.len());
        for profile in templates {
            let end = u32::from(profile.base_address) + register_span(profile);
            assert!(end <= 65_536, "{} runs past 65535", profile.id);
        }
    }

    #[test]
    fn the_sample_meter_serves_its_documented_addresses() {
        let profile = find_modbus(SAMPLE_METER).expect("the sample meter");
        assert!(modbus().iter().all(|p| p.id != SAMPLE_METER));
        for (address, name, ..) in SAMPLE_METER_MAP {
            let index = profile
                .registers
                .iter()
                .position(|register| register.name == name)
                .expect(name);
            let offset: u32 = profile.registers[..index]
                .iter()
                .map(|register| if register.is_counter { 4 } else { 2 })
                .sum();
            assert_eq!(offset, u32::from(address), "{name}");
        }
    }

    #[test]
    fn the_demo_line_is_found_but_not_listed() {
        let profile = find_modbus(HISTORIAN_DEMO_LINE).expect("the demo line");
        assert!(modbus().iter().all(|p| p.id != HISTORIAN_DEMO_LINE));
        assert_eq!(profile.registers.len(), 2);
    }

    #[cfg(feature = "historian")]
    #[test]
    fn the_demo_line_serves_what_the_demo_historian_stores() {
        let profile = find_modbus(HISTORIAN_DEMO_LINE).expect("the demo line");
        let mut simulation = mt_modbus::Simulation::new(profile.clone());
        let at = 1_796_126_400_000; // 2026-12-01 12:00 UTC
        drive(&mut simulation, at);
        assert_eq!(simulation.values[0], mt_historian::demo::pump_pressure(at));
        assert_eq!(simulation.values[1], mt_historian::demo::tank_level(at));
        // A held value stays.
        simulation.locks.set(0, true);
        simulation.values[0] = 7.5;
        drive(&mut simulation, at + 60_000);
        assert_eq!(simulation.values[0], 7.5);
        assert_eq!(
            simulation.values[1],
            mt_historian::demo::tank_level(at + 60_000)
        );
    }

    #[test]
    fn master_blocks_cover_the_template_registers_in_order() {
        for profile in modbus() {
            let spec = master_for(profile, "127.0.0.1", 5020, 1);
            assert_eq!(
                spec.point_count(),
                profile.registers.len(),
                "{}",
                profile.id
            );
            let mut expected = u32::from(profile.base_address);
            for block in &spec.blocks {
                assert_eq!(u32::from(block.start), expected, "{}", profile.id);
                expected += u32::from(block.count) * u32::from(block.data_type.words());
            }
            for (block, register) in spec.blocks.iter().zip(&profile.registers) {
                assert_eq!(block.unit, register.unit, "{}", profile.id);
                assert!(!block.name.contains('_'), "{}", block.name);
            }
        }
    }

    #[test]
    fn every_bacnet_template_is_a_device_the_simulator_accepts() {
        let templates = bacnet();
        assert!(templates.len() >= 3, "templates: {}", templates.len());
        for template in templates {
            // The simulator validates the objects (types, binary flags,
            // writable inputs, duplicates) before it binds.
            let device = mt_bacnet::device::start(
                std::net::Ipv4Addr::LOCALHOST.into(),
                1,
                0,
                0,
                template.points.clone(),
                Box::new(|_| {}),
                Box::new(|_, _| {}),
            )
            .unwrap_or_else(|error| panic!("{}: {error}", template.id));
            device.stop();
            assert!(
                template.points.iter().any(|point| point.writable),
                "{} has nothing to command",
                template.id
            );
        }
    }

    #[test]
    fn every_dnp3_plant_is_one_the_outstation_serves() {
        let plants = dnp3();
        assert!(plants.len() >= 3, "plants: {}", plants.len());
        for plant in plants {
            let mut seen = std::collections::HashSet::new();
            for point in &plant.points {
                // The outstation serves single-bit inputs and outputs, counters and analogs.
                assert!(
                    !matches!(
                        point.kind,
                        Dnp3PointKind::DoubleBitInput | Dnp3PointKind::FrozenCounter
                    ),
                    "{} {}",
                    plant.id,
                    point.key
                );
                assert!(
                    seen.insert((point.kind, point.index)),
                    "{} {}",
                    plant.id,
                    point.key
                );
                let key_of = |key: &str| plant.points.iter().find(|other| other.key == key);
                if let Some(follows) = &point.follows {
                    let source = key_of(follows).expect("follows a point of the plant");
                    assert!(source.kind.writable(), "{} follows an output", point.key);
                    assert_eq!(
                        source.kind.is_binary(),
                        point.kind.is_binary(),
                        "{}",
                        point.key
                    );
                }
                if let Some(gate) = &point.gate {
                    assert!(key_of(gate).expect("gated by a point").kind.is_binary());
                }
            }
            assert!(
                plant
                    .points
                    .iter()
                    .any(|point| point.kind == Dnp3PointKind::BinaryOutput),
                "{} has nothing to command",
                plant.id
            );
            // Controls address one-octet indices.
            assert!(
                plant
                    .points
                    .iter()
                    .all(|point| point.index <= vt_protocol::DNP3_MAX_CONTROL_INDEX)
            );
            let master = dnp3_master_for(plant, "127.0.0.1", 20000, 10, 1);
            assert_eq!(master.points.len(), plant.points.len());
        }
    }
}
