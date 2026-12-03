//! The YAML configuration: where events go, which PLCs to read, and which tags of each machine carry the
//! run signal, the shot and reject counters and the fault code. See README.md for a full example.

use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub output: Output,
    #[serde(default)]
    pub outbox: OutboxConfig,
    /// Seconds between full reports of a machine when nothing changed (also after a restart).
    #[serde(default = "default_heartbeat")]
    pub heartbeat_sec: u64,
    pub devices: Vec<Device>,
    pub machines: Vec<Machine>,
}

fn default_heartbeat() -> u64 {
    60
}

/// Where ingest events go: OEE Line's HTTP ingest (cloud or self-hosted) or an MQTT broker that a
/// self-hosted OEE Line subscribes to.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Output {
    Http {
        /// Base address of OEE Line, e.g. `https://oee.voltrus.id` or `http://oee.plant.local:8080`.
        url: String,
        /// An ingest key (`vlk_...`) from Setup, Connect a PLC.
        api_key: String,
        #[serde(default = "default_http_timeout")]
        timeout_ms: u64,
    },
    Mqtt {
        /// `mqtt://host:1883` (or `mqtts://host:8883`).
        url: String,
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        password: Option<String>,
        /// Events go to `<topic_prefix>/<machine>/event`.
        #[serde(default = "default_topic_prefix")]
        topic_prefix: String,
    },
}

fn default_http_timeout() -> u64 {
    10_000
}
fn default_topic_prefix() -> String {
    "voltrus/oee".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboxConfig {
    /// Events kept in memory while the server or broker cannot be reached. When full, the oldest are
    /// dropped (counters are cumulative, so the next total still carries every part).
    #[serde(default = "default_outbox_max")]
    pub max_events: usize,
}

impl Default for OutboxConfig {
    fn default() -> Self {
        Self {
            max_events: default_outbox_max(),
        }
    }
}

fn default_outbox_max() -> usize {
    50_000
}

#[derive(Debug, Clone, Deserialize)]
// No deny_unknown_fields: serde does not support it together with `flatten`.
pub struct Device {
    pub name: String,
    #[serde(flatten)]
    pub protocol: Protocol,
    /// Connect and request timeout.
    #[serde(default = "default_device_timeout")]
    pub timeout_ms: u64,
}

fn default_device_timeout() -> u64 {
    3000
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "protocol", rename_all = "snake_case")]
pub enum Protocol {
    ModbusTcp {
        host: String,
        #[serde(default = "default_modbus_port")]
        port: u16,
        #[serde(default = "default_unit")]
        unit_id: u8,
        /// Word order of 32-bit values: `big` (default), `little`, `swapped`, `reversed` (mt-modbus Endianness).
        #[serde(default)]
        word_order: Option<String>,
    },
    ModbusRtu {
        /// Serial port, e.g. `/dev/ttyUSB0`.
        port: String,
        #[serde(default = "default_baud")]
        baud_rate: u32,
        /// `none`, `even` or `odd`.
        #[serde(default)]
        parity: Option<String>,
        #[serde(default = "default_unit")]
        unit_id: u8,
        #[serde(default)]
        word_order: Option<String>,
    },
    S7 {
        host: String,
        #[serde(default = "default_s7_port")]
        port: u16,
        #[serde(default)]
        rack: u8,
        /// 1 for S7-300/400, 0 for S7-1200/1500.
        #[serde(default)]
        slot: u8,
    },
    Enip {
        host: String,
        #[serde(default = "default_enip_port")]
        port: u16,
        /// CIP route path, e.g. `1,0` (backplane, slot 0).
        #[serde(default)]
        route_path: Option<String>,
    },
    Opcua {
        /// `opc.tcp://host:4840`
        endpoint_url: String,
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        password: Option<String>,
    },
}

fn default_modbus_port() -> u16 {
    502
}
fn default_unit() -> u8 {
    1
}
fn default_baud() -> u32 {
    9600
}
fn default_s7_port() -> u16 {
    102
}
fn default_enip_port() -> u16 {
    44818
}

/// One tag. `address` is in the device's notation:
/// - Modbus: `hr:100` (holding register), `ir:5` (input register), `coil:3`, `di:7`; 0-based.
/// - S7: `DB1.DBX0.0`, `DB1.DBD4`, `M10.0`, `I0.1`, `MW20` (as in TIA Portal).
/// - EtherNet/IP: the tag name, e.g. `Press1.Running` or `Program:Main.ShotCount`.
/// - OPC UA: the node id, e.g. `ns=3;s="DB_OEE"."Shots"`.
///
/// `type` matters for Modbus registers (`uint16` default, `int16`, `uint32`, `int32`, `float32`) and
/// EtherNet/IP (`bool`, `int`, `dint` default, `real`...); S7 takes it from the address.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tag {
    pub address: String,
    #[serde(default, rename = "type")]
    pub data_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    /// The machine code in OEE Line (Setup, Machines).
    pub code: String,
    /// `name` of the device the tags are read from.
    pub device: String,
    #[serde(default = "default_poll_ms")]
    pub poll_ms: u64,
    #[serde(default)]
    pub run: Option<RunSignal>,
    /// Cumulative shot (cycle) counter; OEE Line multiplies by the cavities.
    #[serde(default)]
    pub shots_total: Option<Tag>,
    /// Cumulative reject counter (rejected parts out of the shot output).
    #[serde(default)]
    pub reject_total: Option<Tag>,
    #[serde(default)]
    pub fault: Option<FaultSignal>,
}

fn default_poll_ms() -> u64 {
    1000
}

#[derive(Debug, Clone, Deserialize)]
// No deny_unknown_fields: serde does not support it together with `flatten`.
pub struct RunSignal {
    #[serde(flatten)]
    pub tag: Tag,
    /// Running when the value is above this (default 0, so a bit or a non-zero word means running).
    #[serde(default)]
    pub above: Option<f64>,
    /// Running when the value equals this instead (e.g. a state word where 3 = automatic cycle).
    #[serde(default)]
    pub equals: Option<f64>,
    /// Swap the meaning (e.g. a "stopped" bit).
    #[serde(default)]
    pub invert: bool,
}

impl RunSignal {
    pub fn is_running(&self, value: f64) -> bool {
        let on = match self.equals {
            Some(eq) => (value - eq).abs() < 1e-9,
            None => value > self.above.unwrap_or(0.0),
        };
        on != self.invert
    }
}

#[derive(Debug, Clone, Deserialize)]
// No deny_unknown_fields: serde does not support it together with `flatten`.
pub struct FaultSignal {
    #[serde(flatten)]
    pub tag: Tag,
    /// Fault value -> OEE Line reason code. A value of 0 means no fault.
    #[serde(default)]
    pub reasons: BTreeMap<String, String>,
    /// Reason code for a fault value that is not in `reasons` (none = the stop is sent without a reason).
    #[serde(default)]
    pub other: Option<String>,
}

impl FaultSignal {
    /// The active fault for a raw value: None when there is no fault (value 0), else the reason code
    /// (possibly empty when the value has no mapping and `other` is not set).
    pub fn reason_for(&self, value: f64) -> Option<String> {
        if value == 0.0 || value.is_nan() {
            return None;
        }
        let key = if value.fract() == 0.0 {
            format!("{}", value as i64)
        } else {
            value.to_string()
        };
        Some(
            self.reasons
                .get(&key)
                .cloned()
                .or_else(|| self.other.clone())
                .unwrap_or_default(),
        )
    }
}

impl Config {
    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", path.display()))?;
        let cfg: Config = serde_yaml::from_str(&text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        use anyhow::bail;
        let mut names = std::collections::HashSet::new();
        for d in &self.devices {
            if !names.insert(d.name.as_str()) {
                bail!("device name {:?} is used twice", d.name);
            }
        }
        let mut codes = std::collections::HashSet::new();
        for m in &self.machines {
            if !codes.insert(m.code.as_str()) {
                bail!("machine code {:?} is used twice", m.code);
            }
            if !names.contains(m.device.as_str()) {
                bail!(
                    "machine {:?} names device {:?}, which is not in devices",
                    m.code,
                    m.device
                );
            }
            if m.run.is_none()
                && m.shots_total.is_none()
                && m.reject_total.is_none()
                && m.fault.is_none()
            {
                bail!("machine {:?} has no tag to read", m.code);
            }
            if m.poll_ms < 100 {
                bail!("machine {:?}: poll_ms must be at least 100", m.code);
            }
        }
        if self.heartbeat_sec == 0 {
            bail!("heartbeat_sec must be at least 1");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_file_is_valid() {
        let cfg: Config = serde_yaml::from_str(include_str!("../oee-edge.example.yaml")).unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.machines.len(), 3);
        let f = cfg.machines[0].fault.as_ref().unwrap();
        assert_eq!(f.reason_for(31.0).as_deref(), Some("material"));
        assert_eq!(f.reason_for(99.0).as_deref(), Some("breakdown"));
        assert_eq!(f.reason_for(0.0), None);
        assert!(cfg.machines[1].run.as_ref().unwrap().is_running(3.0));
        assert!(!cfg.machines[1].run.as_ref().unwrap().is_running(2.0));
    }

    #[test]
    fn refuses_unknown_devices_and_duplicate_codes() {
        let base = include_str!("../oee-edge.example.yaml");
        let cfg: Config =
            serde_yaml::from_str(&base.replace("device: press-s7", "device: nowhere")).unwrap();
        assert!(cfg.validate().unwrap_err().to_string().contains("nowhere"));
        let cfg: Config =
            serde_yaml::from_str(&base.replace("code: IMM-02", "code: IMM-01")).unwrap();
        assert!(cfg.validate().is_err());
    }
}
