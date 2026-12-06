//! The register library: device maps from voltrus.id/registers/ (format
//! `voltrus-register-library/1`), searched by manufacturer and model and
//! turned into a Modbus connection's blocks.
//!
//! The site is the one source of truth: `/registers/library.json` lists every
//! map with a revision, and each map is
//! `/registers/<vendor>/<model>/voltrus-tools.json`. The app ships a snapshot
//! of both ([`Library::bundled`], refreshed with
//! `scripts/update-register-library.py`) and keeps the last download beside
//! the workspace ([`CACHE_FILE`]), so the library works offline.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use vt_protocol::{Area, DataType, ModbusLink, ModbusMasterSpec, Parity, SerialLink, WordOrder};

use crate::forms::{BlockForm, MasterForm};

pub const FORMAT: &str = "voltrus-register-library";
pub const MAP_FORMAT: &str = "voltrus-register-map";
/// The newest format version this build reads.
pub const VERSION: u32 = 1;
pub const SITE: &str = "https://voltrus.id";
pub const INDEX_URL: &str = "https://voltrus.id/registers/library.json";
/// The last downloaded library, beside the workspace.
pub const CACHE_FILE: &str = "register-library.json";

/// How far a map has been checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Every register read against the cited manufacturer document.
    Checked,
    /// Contributed, not checked yet.
    Community,
    /// A simulator's test layout, not a manufacturer map.
    Simulator,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Checked => "Checked",
            Self::Community => "Community",
            Self::Simulator => "Simulator",
        }
    }

    /// What the badge means, in a sentence.
    pub fn meaning(self) -> &'static str {
        match self {
            Self::Checked => {
                "Every register was read against the manufacturer's document, with page \
                 references. Confirm one known value on the device before relying on it."
            }
            Self::Community => {
                "Contributed and not checked against the manufacturer's document yet. Confirm \
                 values on the device."
            }
            Self::Simulator => {
                "The layout a Voltrus simulator serves, for testing without hardware; not the \
                 manufacturer's map."
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexEntry {
    pub id: String,
    pub manufacturer: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    pub category: String,
    pub protocol: String,
    pub status: Status,
    /// Registers in the map.
    pub registers: usize,
    /// Path of the map on the site.
    pub map: String,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub site: String,
    pub devices: Vec<IndexEntry>,
}

impl Index {
    pub fn parse(json: &str) -> Result<Self, String> {
        let index: Self = serde_json::from_str(json).map_err(|error| error.to_string())?;
        if index.format != FORMAT {
            return Err(format!("not a register library ({})", index.format));
        }
        if index.version > VERSION {
            return Err(format!(
                "register library version {} needs a newer Voltrus Tools",
                index.version
            ));
        }
        Ok(index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Rtu,
    Tcp,
}

/// The connection settings the manual states as factory defaults; missing
/// ones are not stated.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub transport: Transport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_id: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baud: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parity: Option<Parity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_bits: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_bits: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp_port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub document: String,
    #[serde(default)]
    pub fetched: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Addressing {
    /// `zero-based`, `one-based` or `modicon`: how the manual prints them.
    pub printed: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapRegister {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `holding`, `input`, `coil` or `discrete`.
    pub area: String,
    /// 0-based wire address.
    pub address: u32,
    /// The number as the manual prints it.
    pub printed: u32,
    /// `uint16`, `int32`, `float32`, `string`, `bitfield16`, `bool` ...
    #[serde(rename = "type")]
    pub data_type: String,
    #[serde(default)]
    pub words: u16,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// `R`, `RW` or `W`.
    #[serde(default)]
    pub access: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Where in the source document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cite: Option<String>,
}

fn one() -> f64 {
    1.0
}

impl MapRegister {
    pub fn area(&self) -> Option<Area> {
        Some(match self.area.as_str() {
            "holding" => Area::Holding,
            "input" => Area::Input,
            "coil" => Area::Coil,
            "discrete" => Area::Discrete,
            _ => return None,
        })
    }

    /// The type Voltrus Tools reads it as; `None` for strings, which it
    /// can't show. Bits and bit fields are single registers.
    pub fn tools_type(&self) -> Option<DataType> {
        if self.area().is_some_and(Area::is_bit) {
            return Some(DataType::U16);
        }
        match self.data_type.as_str() {
            "string" => None,
            other => DataType::parse(other),
        }
    }

    /// Whether Voltrus Tools can poll it: a known area and type, inside the
    /// 16-bit address space.
    pub fn readable(&self) -> bool {
        self.tools_type().is_some() && self.area().is_some() && u16::try_from(self.address).is_ok()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceMap {
    pub format: String,
    pub version: u32,
    pub id: String,
    pub manufacturer: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    pub category: String,
    #[serde(default)]
    pub category_label: String,
    #[serde(default)]
    pub summary: String,
    pub protocol: String,
    pub status: Status,
    /// The map's page on voltrus.id.
    pub page: String,
    pub connection: Connection,
    /// The manual's own words about the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<String>,
    pub addressing: Addressing,
    /// `big`, `little`, `swapped`, `reversed` or `unspecified`.
    pub word_order: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_order_note: Option<String>,
    pub source: Source,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_sources: Vec<Source>,
    pub registers: Vec<MapRegister>,
}

impl DeviceMap {
    pub fn parse(json: &str) -> Result<Self, String> {
        let map: Self = serde_json::from_str(json).map_err(|error| error.to_string())?;
        if map.format != MAP_FORMAT {
            return Err(format!("not a register map ({})", map.format));
        }
        if map.version > VERSION {
            return Err(format!(
                "register map version {} needs a newer Voltrus Tools",
                map.version
            ));
        }
        Ok(map)
    }

    /// "Eastron SDM630-Modbus V2".
    pub fn title(&self) -> String {
        format!("{} {}", self.manufacturer, self.model)
    }

    /// The word order the manual states; `None` when it doesn't.
    pub fn word_order(&self) -> Option<WordOrder> {
        match self.word_order.as_str() {
            "unspecified" | "" => None,
            other => WordOrder::parse(other),
        }
    }

    /// Whether any register spans more than one word: then the word order
    /// matters.
    pub fn has_multi_word(&self) -> bool {
        self.registers.iter().any(|register| {
            register.readable()
                && !register.area().is_some_and(Area::is_bit)
                && register.tools_type().is_some_and(|t| t.words() > 1)
        })
    }

    /// Registers Voltrus Tools can't poll (strings, addresses past 65535).
    pub fn skipped(&self) -> usize {
        self.registers.iter().filter(|r| !r.readable()).count()
    }

    /// The editor's blocks for the chosen registers (`chosen[i]` for
    /// register `i`; missing means chosen): one named point each, at its
    /// wire address, with its type, scale, offset and unit.
    pub fn block_forms(&self, chosen: &[bool]) -> Vec<BlockForm> {
        self.registers
            .iter()
            .enumerate()
            .filter(|(index, register)| {
                chosen.get(*index).copied().unwrap_or(true) && register.readable()
            })
            .filter_map(|(_, register)| {
                let area = register.area()?;
                let data_type = register.tools_type()?;
                let bit = area.is_bit();
                let scale = if bit || !register.scale.is_finite() || register.scale == 0.0 {
                    1.0
                } else {
                    register.scale
                };
                let offset = if bit || !register.offset.is_finite() {
                    0.0
                } else {
                    register.offset
                };
                Some(BlockForm {
                    name: register.name.chars().take(80).collect(),
                    area,
                    start: register.address.to_string(),
                    count: "1".into(),
                    data_type,
                    unit: register.unit.clone().unwrap_or_default(),
                    scale,
                    offset,
                })
            })
            .collect()
    }

    /// The connection spec the map's defaults give: RTU with the stated
    /// serial settings, or TCP with the stated port and an empty host for
    /// the user to fill in. The blocks are `blocks`.
    pub fn master_form(&self, blocks: Vec<BlockForm>) -> MasterForm {
        let defaults = &self.connection;
        let link = match defaults.transport {
            Transport::Tcp => ModbusLink::Tcp {
                host: String::new(),
                port: defaults.tcp_port.unwrap_or(502),
            },
            Transport::Rtu => {
                let base = SerialLink::default();
                ModbusLink::Rtu(SerialLink {
                    port: String::new(),
                    baud: defaults.baud.unwrap_or(base.baud),
                    data_bits: defaults.data_bits.unwrap_or(base.data_bits),
                    parity: defaults.parity.unwrap_or(base.parity),
                    stop_bits: defaults.stop_bits.unwrap_or(base.stop_bits),
                })
            }
        };
        let base = ModbusMasterSpec::default();
        let spec = ModbusMasterSpec {
            link,
            // Unit 0 is the serial broadcast: never a device's address.
            unit_id: defaults
                .unit_id
                .filter(|unit| *unit > 0 || defaults.transport == Transport::Tcp)
                .unwrap_or(base.unit_id),
            word_order: self.word_order().unwrap_or(WordOrder::Big),
            blocks: Vec::new(),
            ..base
        };
        let mut form = MasterForm::from_spec(&self.title(), &spec);
        if defaults.transport == Transport::Tcp {
            form.host = String::new();
        }
        form.blocks = blocks;
        form
    }

    /// "Unit 1 · 9600 8N1" or "TCP port 502 · unit 71": what the defaults
    /// set, for the preview.
    pub fn connection_line(&self) -> String {
        let c = &self.connection;
        let mut parts = Vec::new();
        match c.transport {
            Transport::Rtu => {
                parts.push("Modbus RTU".to_owned());
                let mut serial = String::new();
                if let Some(baud) = c.baud {
                    serial.push_str(&baud.to_string());
                }
                if let (Some(parity), Some(stop)) = (c.parity, c.stop_bits) {
                    if !serial.is_empty() {
                        serial.push(' ');
                    }
                    serial.push_str(&format!(
                        "{}{}{stop}",
                        c.data_bits.unwrap_or(8),
                        parity.letter()
                    ));
                } else if let Some(parity) = c.parity {
                    serial.push_str(&format!(
                        "{}parity {}",
                        if serial.is_empty() { "" } else { ", " },
                        match parity {
                            Parity::None => "none",
                            Parity::Even => "even",
                            Parity::Odd => "odd",
                        }
                    ));
                }
                if !serial.is_empty() {
                    parts.push(serial);
                }
                if c.tcp_port.is_some() {
                    parts.push(format!("also TCP port {}", c.tcp_port.unwrap_or(502)));
                }
            }
            Transport::Tcp => parts.push(format!("Modbus TCP port {}", c.tcp_port.unwrap_or(502))),
        }
        if let Some(unit) = c.unit_id {
            parts.push(format!("unit {unit}"));
        }
        parts.join(" · ")
    }
}

/// The index plus every map it lists: the bundled snapshot and the cache
/// share this shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub index: Index,
    pub maps: HashMap<String, DeviceMap>,
}

impl Library {
    pub fn parse(json: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Raw {
            index: serde_json::Value,
            maps: HashMap<String, serde_json::Value>,
        }
        let raw: Raw = serde_json::from_str(json).map_err(|error| error.to_string())?;
        let index = Index::parse(&raw.index.to_string())?;
        // A map this build can't read is left out, not the whole library.
        let maps = raw
            .maps
            .into_iter()
            .filter_map(|(id, map)| Some((id, DeviceMap::parse(&map.to_string()).ok()?)))
            .collect();
        Ok(Self { index, maps })
    }

    /// The snapshot built into this copy.
    pub fn bundled() -> &'static Library {
        static BUNDLED: OnceLock<Library> = OnceLock::new();
        BUNDLED.get_or_init(|| {
            Self::parse(include_str!("../data/register-library.json"))
                .expect("the bundled register library parses")
        })
    }

    /// The last download in `dir`, if it is there and parses.
    pub fn load_cache(dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(dir.join(CACHE_FILE)).ok()?;
        Self::parse(&text).ok()
    }

    pub fn save_cache(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let json = serde_json::to_string(self).map_err(std::io::Error::other)?;
        let path = dir.join(CACHE_FILE);
        let temp = dir.join(format!("{CACHE_FILE}.tmp"));
        std::fs::write(&temp, json)?;
        std::fs::rename(temp, path)
    }

    /// Entries whose map is missing or has another revision than `index`
    /// gives: what a refresh downloads.
    pub fn stale<'a>(&self, index: &'a Index) -> Vec<&'a IndexEntry> {
        index
            .devices
            .iter()
            .filter(|entry| {
                self.index
                    .devices
                    .iter()
                    .find(|known| known.id == entry.id)
                    .is_none_or(|known| known.revision != entry.revision)
                    || !self.maps.contains_key(&entry.id)
            })
            .collect()
    }

    /// This library brought up to `index` with the `fetched` maps: maps no
    /// longer listed are dropped, unchanged ones kept. Entries whose map
    /// failed to download keep the old map (and revision) when there is one,
    /// else they are left out.
    pub fn updated(&self, index: Index, fetched: Vec<DeviceMap>) -> Library {
        let mut fresh: HashMap<String, DeviceMap> = fetched
            .into_iter()
            .map(|map| (map.id.clone(), map))
            .collect();
        let mut maps = HashMap::new();
        let mut devices = Vec::new();
        for entry in index.devices {
            if let Some(map) = fresh.remove(&entry.id) {
                maps.insert(entry.id.clone(), map);
                devices.push(entry);
                continue;
            }
            let known = self.index.devices.iter().find(|known| known.id == entry.id);
            if let (Some(known), Some(map)) = (known, self.maps.get(&entry.id)) {
                maps.insert(entry.id.clone(), map.clone());
                devices.push(if known.revision == entry.revision {
                    entry
                } else {
                    known.clone()
                });
            }
        }
        Library {
            index: Index { devices, ..index },
            maps,
        }
    }

    pub fn map(&self, id: &str) -> Option<&DeviceMap> {
        self.maps.get(id)
    }

    /// Entries matching every word of `query` in the manufacturer, model,
    /// series, category or id, best first: model and manufacturer matches
    /// before the rest, then alphabetical. An empty query lists everything.
    pub fn search(&self, query: &str) -> Vec<&IndexEntry> {
        let words: Vec<String> = query
            .split(|c: char| c.is_whitespace() || c == ',' || c == '/')
            .filter(|word| !word.is_empty())
            .map(normalize)
            .collect();
        let mut hits: Vec<(u32, &IndexEntry)> = self
            .index
            .devices
            .iter()
            .filter(|entry| self.maps.contains_key(&entry.id))
            .filter_map(|entry| {
                let model = normalize(&entry.model);
                let maker = normalize(&entry.manufacturer);
                let rest = normalize(&format!(
                    "{} {} {} {}",
                    entry.series.as_deref().unwrap_or_default(),
                    entry.category,
                    entry.id,
                    entry.protocol
                ));
                let mut score = 0;
                for word in &words {
                    score += if model.starts_with(word.as_str()) {
                        8
                    } else if model.contains(word.as_str()) {
                        5
                    } else if maker.starts_with(word.as_str()) {
                        4
                    } else if maker.contains(word.as_str()) {
                        3
                    } else if rest.contains(word.as_str()) {
                        1
                    } else {
                        return None;
                    };
                }
                Some((score, entry))
            })
            .collect();
        hits.sort_by(|(a_score, a), (b_score, b)| {
            b_score
                .cmp(a_score)
                .then_with(|| a.manufacturer.cmp(&b.manufacturer))
                .then_with(|| a.model.cmp(&b.model))
        });
        hits.into_iter().map(|(_, entry)| entry).collect()
    }
}

/// Lowercase letters and digits only: "SDM-630" finds "SDM630".
fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(' ', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> &'static Library {
        Library::bundled()
    }

    #[test]
    fn the_bundled_snapshot_parses_with_every_map() {
        let library = library();
        assert_eq!(library.index.format, FORMAT);
        assert!(library.index.devices.len() >= 60);
        for entry in &library.index.devices {
            let map = library.map(&entry.id).expect("every listed map is bundled");
            assert_eq!(map.registers.len(), entry.registers, "{}", entry.id);
            assert!(map.source.url.starts_with("https://"), "{}", entry.id);
            assert!(map.page.starts_with("https://voltrus.id/registers/"));
        }
        assert!(
            library
                .index
                .devices
                .iter()
                .any(|entry| entry.status == Status::Simulator)
        );
    }

    #[test]
    fn search_finds_models_and_manufacturers_loosely() {
        let library = library();
        let hits = library.search("sdm 630");
        assert_eq!(hits[0].id, "eastron/sdm630");
        assert_eq!(library.search("SDM-630")[0].id, "eastron/sdm630");
        let schneider = library.search("schneider pm5560");
        assert_eq!(schneider[0].id, "schneider-electric/pm5560");
        assert!(
            library
                .search("schneider")
                .iter()
                .all(|entry| entry.manufacturer == "Schneider Electric")
        );
        assert!(library.search("no such device anywhere").is_empty());
        assert_eq!(library.search("").len(), library.index.devices.len());
        // Categories and series match too.
        assert!(!library.search("vfd").is_empty());
    }

    #[test]
    fn a_map_becomes_named_points_with_type_scale_and_unit() {
        let map = library().map("eastron/sdm630").unwrap();
        assert_eq!(map.word_order(), Some(WordOrder::Big));
        let blocks = map.block_forms(&[]);
        assert_eq!(blocks.len(), map.registers.len() - map.skipped());
        let voltage = &blocks[0];
        assert_eq!(voltage.name, "Voltage_L1N");
        assert_eq!((voltage.area, voltage.start.as_str()), (Area::Input, "0"));
        assert_eq!(voltage.data_type, DataType::F32);
        assert_eq!(voltage.unit, "V");
        // Only the chosen ones.
        let mut chosen = vec![false; map.registers.len()];
        chosen[2] = true;
        let one = map.block_forms(&chosen);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].name, map.registers[2].name);

        let mut form = map.master_form(blocks);
        assert_eq!(form.name, "Eastron SDM630-Modbus V2");
        // RTU needs the serial port, which the map can't know.
        assert_eq!(
            form.build().unwrap_err().field,
            crate::forms::Field::SerialPort
        );
        form.serial.port = "/dev/ttyUSB0".into();
        let (_, spec) = form.build().unwrap();
        assert_eq!(spec.unit_id, 1);
        let ModbusLink::Rtu(serial) = &spec.link else {
            panic!("RTU");
        };
        assert_eq!(
            (serial.baud, serial.parity, serial.stop_bits),
            (9600, Parity::None, 1)
        );
        assert_eq!(spec.blocks[0].address_of(0), Some(0));
        assert_eq!(map.connection_line(), "Modbus RTU · 9600 8N1 · unit 1");
    }

    #[test]
    fn tcp_maps_leave_the_host_for_the_user_and_keep_the_port() {
        let map = library().map("kostal/plenticore-piko-iq").unwrap();
        let form = map.master_form(map.block_forms(&[]));
        assert_eq!(form.host, "");
        assert_eq!(form.port, "1502");
        assert_eq!(form.unit_id, "71");
        assert_eq!(form.word_order, WordOrder::Little);
        let error = form.build().unwrap_err();
        assert_eq!(error.field, crate::forms::Field::Host);
        let mut form = form;
        form.host = "192.168.1.20".into();
        assert!(form.build().is_ok());
    }

    #[test]
    fn every_bundled_map_builds_into_a_connection() {
        for (id, map) in &library().maps {
            let mut form = map.master_form(map.block_forms(&[]));
            form.host = "10.0.0.1".into();
            form.serial.port = "/dev/ttyUSB0".into();
            let (_, spec) = form
                .build()
                .unwrap_or_else(|error| panic!("{id}: {}", error.message));
            assert!(spec.point_count() > 0, "{id}");
        }
    }

    #[test]
    fn strings_are_skipped_and_64_bit_counters_kept() {
        let json = r#"{"format":"voltrus-register-map","version":1,"id":"x/y","manufacturer":"X",
          "model":"Y","category":"energy-meter","protocol":"Modbus TCP","status":"community",
          "page":"https://voltrus.id/registers/x/y/","connection":{"transport":"tcp"},
          "addressing":{"printed":"zero-based","note":""},"wordOrder":"unspecified",
          "source":{"title":"t","url":"https://example.com"},
          "registers":[
            {"name":"Serial","area":"holding","address":0,"printed":0,"type":"string","words":8},
            {"name":"Energy","area":"holding","address":8,"printed":8,"type":"uint64","words":4,"unit":"Wh"},
            {"name":"Temp","area":"input","address":0,"printed":0,"type":"int16","scale":0.1,"offset":-40},
            {"name":"Run","area":"coil","address":3,"printed":3,"type":"bool","scale":10},
            {"name":"Far","area":"holding","address":70000,"printed":70000,"type":"uint16"}
          ]}"#;
        let map = DeviceMap::parse(json).unwrap();
        assert_eq!(map.status, Status::Community);
        assert_eq!(map.word_order(), None, "unconfirmed");
        assert!(map.has_multi_word());
        assert_eq!(map.skipped(), 2);
        let blocks = map.block_forms(&[]);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].data_type, DataType::U64);
        assert!((blocks[1].offset + 40.0).abs() < f64::EPSILON);
        assert!((blocks[1].scale - 0.1).abs() < 1e-12);
        assert!(
            (blocks[2].scale - 1.0).abs() < f64::EPSILON,
            "bits never scale"
        );
        let form = map.master_form(blocks);
        assert_eq!(form.word_order, WordOrder::Big);
        assert_eq!(map.connection_line(), "Modbus TCP port 502");
    }

    #[test]
    fn a_newer_format_is_refused_not_misread() {
        let index = r#"{"format":"voltrus-register-library","version":2,"devices":[]}"#;
        assert!(Index::parse(index).unwrap_err().contains("newer"));
        assert!(Index::parse(r#"{"format":"other","version":1,"devices":[]}"#).is_err());
    }

    #[test]
    fn a_refresh_fetches_only_changed_maps_and_keeps_the_rest() {
        let bundled = library().clone();
        let mut index = bundled.index.clone();
        // One map changed on the site, one was removed, one is new.
        index.devices[0].revision = "changed".into();
        let removed = index.devices.remove(1).id;
        let mut added = index.devices[0].clone();
        added.id = "acme/new".into();
        added.revision = "new".into();
        index.devices.push(added);
        let stale: Vec<&str> = bundled
            .stale(&index)
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(stale, [index.devices[0].id.as_str(), "acme/new"]);

        // The changed map downloaded; the new one failed.
        let mut changed = bundled.map(&index.devices[0].id).unwrap().clone();
        changed.summary = "Updated".into();
        let updated = bundled.updated(index.clone(), vec![changed]);
        assert_eq!(
            updated.map(&index.devices[0].id).unwrap().summary,
            "Updated"
        );
        assert!(updated.map(&removed).is_none());
        assert!(updated.map("acme/new").is_none());
        assert!(updated.index.devices.iter().all(|e| e.id != "acme/new"));
        assert_eq!(updated.maps.len(), updated.index.devices.len());

        // The cache keeps it across launches.
        let dir = tempfile::tempdir().unwrap();
        assert!(Library::load_cache(dir.path()).is_none());
        updated.save_cache(dir.path()).unwrap();
        assert_eq!(Library::load_cache(dir.path()).unwrap(), updated);
    }
}
