//! CAN bus sessions: a bus monitor on an SLCAN or gs_usb adapter, a Linux
//! SocketCAN interface or a virtual bus in this app, and a simulated machine
//! on a virtual bus.

use serde::{Deserialize, Serialize};

/// The virtual bus a new simulator plays on and a new client listens to.
pub const CAN_VIRTUAL_BUS: &str = "vbus0";

/// Nominal bit rates the editor offers, slowest first. SLCAN adapters take a
/// fixed set (which one depends on the firmware); gs_usb adapters take any
/// rate their clock divides into.
pub const CAN_BITRATES: [u32; 11] = [
    10_000, 20_000, 50_000, 83_333, 100_000, 125_000, 250_000, 500_000, 750_000, 800_000, 1_000_000,
];

/// CAN FD data bit rates the editor offers (CANable 2's SLCAN firmware has
/// only these two).
pub const CAN_DATA_BITRATES: [u32; 2] = [2_000_000, 5_000_000];

/// The largest 11-bit and 29-bit identifiers.
pub const CAN_MAX_STD_ID: u32 = 0x7FF;
pub const CAN_MAX_EXT_ID: u32 = 0x1FFF_FFFF;

/// A bit rate as people write it: `500 kbit/s`, `83.3 kbit/s`, `1 Mbit/s`.
pub fn can_rate_text(bps: u32) -> String {
    if bps >= 1_000_000 && bps.is_multiple_of(1_000_000) {
        format!("{} Mbit/s", bps / 1_000_000)
    } else if bps.is_multiple_of(1000) {
        format!("{} kbit/s", bps / 1000)
    } else if bps >= 1000 {
        format!("{:.1} kbit/s", f64::from(bps) / 1000.0)
    } else {
        format!("{bps} bit/s")
    }
}

/// An identifier written in hex (`123`, `0x18FEEE00`, `18feee00h`): the
/// number and whether it needs 29 bits (more than three digits or above
/// 0x7FF).
pub fn parse_can_id(text: &str) -> Result<(u32, bool), String> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    let digits = digits
        .strip_suffix('h')
        .or_else(|| digits.strip_suffix('H'))
        .unwrap_or(digits);
    if digits.is_empty() {
        return Err("Enter an identifier in hex, like 123 or 18FEEE00".into());
    }
    let id = u32::from_str_radix(digits, 16)
        .map_err(|_| format!("\"{trimmed}\" is not an identifier in hex, like 123 or 18FEEE00"))?;
    if id > CAN_MAX_EXT_ID {
        return Err(format!("0x{id:X} is longer than 29 bits"));
    }
    Ok((id, digits.len() > 3 || id > CAN_MAX_STD_ID))
}

/// Where a CAN client reads and sends frames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CanAdapter {
    /// An SLCAN (Lawicel) adapter on a serial port: CANable, CANUSB, USBtin.
    Slcan {
        port: String,
        /// Serial line speed; USB adapters ignore it.
        #[serde(default = "default_serial_baud")]
        serial_baud: u32,
    },
    /// A gs_usb (candleLight) USB adapter, driven without a driver.
    GsUsb {
        /// Serial number from the adapter list; empty takes the first one.
        #[serde(default)]
        device: String,
        /// Channel on multi-channel adapters, from 0.
        #[serde(default)]
        channel: u8,
    },
    /// A Linux SocketCAN interface (`can0`, `vcan0`), already up.
    Socketcan { ifname: String },
    /// A virtual bus in this app, where its CAN simulators play.
    Virtual { bus: String },
}

fn default_serial_baud() -> u32 {
    115_200
}

impl CanAdapter {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Slcan { .. } => "SLCAN",
            Self::GsUsb { .. } => "gs_usb",
            Self::Socketcan { .. } => "SocketCAN",
            Self::Virtual { .. } => "Virtual bus",
        }
    }

    /// Whether the adapter has a bit rate to set (SocketCAN interfaces are
    /// configured outside the app; a virtual bus has none).
    pub fn has_bitrate(&self) -> bool {
        matches!(self, Self::Slcan { .. } | Self::GsUsb { .. })
    }

    /// The adapter in a few words: `/dev/cu.usbmodem1`, `gs_usb channel 2`,
    /// `can0`, `virtual vbus0`.
    pub fn label(&self) -> String {
        match self {
            Self::Slcan { port, .. } => crate::short_port(port).to_owned(),
            Self::GsUsb { device, channel } => {
                let device = if device.is_empty() {
                    "gs_usb".to_owned()
                } else {
                    format!("gs_usb {device}")
                };
                if *channel > 0 {
                    format!("{device} channel {}", channel + 1)
                } else {
                    device
                }
            }
            Self::Socketcan { ifname } => ifname.clone(),
            Self::Virtual { bus } => format!("virtual {bus}"),
        }
    }
}

/// The DBC file a client decodes frames with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CanDbc {
    /// No DBC: every identifier seen is a point.
    #[default]
    None,
    /// The simulator's own DBC, bundled with the app.
    Simulator,
    /// A file the user chose, read when it was chosen: `name` for display,
    /// `text` its contents.
    File { name: String, text: String },
}

impl CanDbc {
    pub fn name(&self) -> &str {
        match self {
            Self::None => "None",
            Self::Simulator => "Simulator (genset)",
            Self::File { name, .. } => name,
        }
    }
}

/// Watch a CAN bus: every frame in the traffic view, decoded signals (with
/// a DBC) or identifiers (without) as points, and frames sent on request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CanClientSpec {
    pub adapter: CanAdapter,
    /// Nominal bit rate, bit/s (SLCAN and gs_usb).
    pub bitrate: u32,
    /// CAN FD data bit rate, bit/s; `None` for classic CAN.
    pub data_bitrate: Option<u32>,
    /// Open the adapter without acknowledging or sending.
    pub listen_only: bool,
    pub dbc: CanDbc,
}

impl Default for CanClientSpec {
    fn default() -> Self {
        Self {
            adapter: CanAdapter::Slcan {
                port: String::new(),
                serial_baud: default_serial_baud(),
            },
            bitrate: 500_000,
            data_bitrate: None,
            listen_only: false,
            dbc: CanDbc::None,
        }
    }
}

impl CanClientSpec {
    /// The adapter and its rates: `/dev/cu.usbmodem1 · 500 kbit/s`.
    pub fn describe(&self) -> String {
        let mut text = self.adapter.label();
        if self.adapter.has_bitrate() {
            text.push_str(" · ");
            text.push_str(&can_rate_text(self.bitrate));
            if let Some(data) = self.data_bitrate {
                text.push_str(" / ");
                text.push_str(&can_rate_text(data));
            }
        }
        if self.listen_only {
            text.push_str(" · listen only");
        }
        text
    }
}

/// Play a diesel genset on a CAN bus: a J1939 engine ECU, a generator
/// controller, a pump drive, a CANopen I/O node, OBD-II answers and a CAN FD
/// battery pack. On a virtual bus in this app, or through an adapter on a
/// real bus, where real nodes see its frames and command it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CanSimulatorSpec {
    /// The virtual bus it plays on; clients choose it by this name. Kept for
    /// switching back while it plays on an adapter.
    pub bus: String,
    /// Send the CAN FD battery pack message (64 bytes). On an adapter only
    /// with a CAN FD data rate.
    pub fd: bool,
    /// Play on a real bus through this adapter (SLCAN, gs_usb or SocketCAN)
    /// instead of the virtual `bus`. It acknowledges and sends: never
    /// listen-only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapter: Option<CanAdapter>,
    /// Nominal bit rate on an SLCAN or gs_usb adapter, bit/s.
    pub bitrate: u32,
    /// CAN FD data bit rate on an SLCAN or gs_usb adapter; `None` for
    /// classic CAN.
    pub data_bitrate: Option<u32>,
}

impl Default for CanSimulatorSpec {
    fn default() -> Self {
        Self {
            bus: CAN_VIRTUAL_BUS.into(),
            fd: true,
            adapter: None,
            bitrate: 500_000,
            data_bitrate: None,
        }
    }
}

impl CanSimulatorSpec {
    /// The real adapter it plays on, if any.
    pub fn hardware(&self) -> Option<&CanAdapter> {
        self.adapter
            .as_ref()
            .filter(|adapter| !matches!(adapter, CanAdapter::Virtual { .. }))
    }

    /// Whether it means to send the CAN FD battery frame: on a virtual bus or
    /// a SocketCAN interface when asked (an interface without CAN FD then
    /// refuses it), on an SLCAN or gs_usb adapter only with a CAN FD data
    /// rate.
    pub fn sends_fd(&self) -> bool {
        self.fd
            && match self.hardware() {
                Some(adapter) if adapter.has_bitrate() => self.data_bitrate.is_some(),
                _ => true,
            }
    }

    /// Where it plays: `virtual vbus0`, `can0`, `/dev/ttyACM0 · 500 kbit/s`.
    pub fn describe(&self) -> String {
        match self.hardware() {
            None => format!("virtual {}", self.bus),
            Some(adapter) => CanClientSpec {
                adapter: adapter.clone(),
                bitrate: self.bitrate,
                data_bitrate: self.data_bitrate,
                ..CanClientSpec::default()
            }
            .describe(),
        }
    }

    /// A client of this simulator on its virtual bus, decoding with its DBC.
    pub fn client(&self) -> CanClientSpec {
        CanClientSpec {
            adapter: CanAdapter::Virtual {
                bus: self.bus.clone(),
            },
            dbc: CanDbc::Simulator,
            ..CanClientSpec::default()
        }
    }

    /// A client in this app that sees it: on its virtual bus, or on the same
    /// SocketCAN interface. An SLCAN or gs_usb adapter is the simulator's
    /// alone, so `None` there.
    pub fn in_app_client(&self) -> Option<CanClientSpec> {
        match self.hardware() {
            None => Some(self.client()),
            Some(CanAdapter::Socketcan { ifname }) => Some(CanClientSpec {
                adapter: CanAdapter::Socketcan {
                    ifname: ifname.clone(),
                },
                dbc: CanDbc::Simulator,
                ..CanClientSpec::default()
            }),
            Some(_) => None,
        }
    }
}

/// What a CAN client does on request, besides point writes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum CanRequest {
    /// Send one frame.
    Send {
        id: u32,
        extended: bool,
        /// A CAN FD frame (up to 64 bytes).
        fd: bool,
        data: Vec<u8>,
    },
    /// Encode a DBC message from signal values and send it; signals not
    /// named keep the values last seen on the bus (or zero).
    SendMessage {
        message: String,
        signals: Vec<(String, f64)>,
    },
}

/// A CAN client's answers and news.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum CanEvent {
    /// The DBC the session decodes with, after it starts.
    Dbc(CanDbcInfo),
    /// Outcome of a [`CanRequest`] (or a point write): the frame sent.
    Sent(Result<String, String>),
    /// The controller's error state changed: `Error active`, `Bus off`…
    Bus(String),
}

/// A DBC's messages, for the send card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanDbcInfo {
    pub name: String,
    pub messages: Vec<CanMessageInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanMessageInfo {
    pub name: String,
    pub id: u32,
    pub extended: bool,
    /// The node that sends it, as the DBC names it.
    pub transmitter: String,
    pub signals: Vec<String>,
}

/// Answer to [`crate::Command::ListCanAdapters`]: what this computer can
/// reach a CAN bus with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanAdapters {
    /// Serial ports, likely SLCAN adapters first.
    pub ports: Vec<CanPortInfo>,
    pub gs_usb: Vec<CanUsbInfo>,
    /// SocketCAN interfaces (Linux).
    pub socketcan: Vec<String>,
    /// Virtual buses something in this app is on.
    pub virtual_buses: Vec<String>,
    /// Why a kind could not be listed (USB access refused, …).
    pub problems: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanPortInfo {
    pub path: String,
    pub description: String,
    /// A known SLCAN adapter by its USB ids or name.
    pub likely: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanUsbInfo {
    /// Serial number (or bus position): what [`CanAdapter::GsUsb`] takes.
    pub id: String,
    pub description: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_hex_and_long_ones_are_extended() {
        assert_eq!(parse_can_id("123"), Ok((0x123, false)));
        assert_eq!(parse_can_id("0x7ff"), Ok((0x7FF, false)));
        assert_eq!(parse_can_id("18FEEE00"), Ok((0x18FE_EE00, true)));
        // Four digits mean 29 bits even when the number is small.
        assert_eq!(parse_can_id("0123"), Ok((0x123, true)));
        assert_eq!(parse_can_id("800"), Ok((0x800, true)));
        assert!(parse_can_id("").is_err());
        assert!(parse_can_id("xyz").is_err());
        assert!(parse_can_id("20000000").is_err());
    }

    #[test]
    fn specs_round_trip_and_describe_their_adapter() {
        let spec = CanClientSpec {
            adapter: CanAdapter::GsUsb {
                device: "0039001A".into(),
                channel: 1,
            },
            data_bitrate: Some(2_000_000),
            listen_only: true,
            dbc: CanDbc::File {
                name: "car.dbc".into(),
                text: "VERSION \"\"".into(),
            },
            ..CanClientSpec::default()
        };
        let text = serde_json::to_string(&spec).unwrap();
        assert_eq!(serde_json::from_str::<CanClientSpec>(&text).unwrap(), spec);
        assert_eq!(
            spec.describe(),
            "gs_usb 0039001A channel 2 · 500 kbit/s / 2 Mbit/s · listen only"
        );
        let virtual_bus = CanSimulatorSpec::default().client();
        assert_eq!(virtual_bus.describe(), "virtual vbus0");
        assert_eq!(can_rate_text(83_333), "83.3 kbit/s");
        // Fields may be missing from a saved workspace.
        let saved: CanClientSpec =
            serde_json::from_str(r#"{"adapter":{"kind":"slcan","port":"/dev/ttyACM0"}}"#).unwrap();
        assert_eq!(
            saved.adapter,
            CanAdapter::Slcan {
                port: "/dev/ttyACM0".into(),
                serial_baud: 115_200
            }
        );
        assert_eq!(saved.bitrate, 500_000);
    }

    #[test]
    fn simulators_play_on_a_virtual_bus_or_an_adapter() {
        let virtual_bus = CanSimulatorSpec::default();
        assert_eq!(virtual_bus.hardware(), None);
        assert!(virtual_bus.sends_fd());
        assert_eq!(virtual_bus.describe(), "virtual vbus0");
        assert_eq!(virtual_bus.in_app_client(), Some(virtual_bus.client()));
        // Saved before adapters existed: a virtual bus.
        let saved: CanSimulatorSpec =
            serde_json::from_str(r#"{"bus":"vbus2","fd":false}"#).unwrap();
        assert_eq!(saved.hardware(), None);
        assert_eq!(saved.bitrate, 500_000);

        let slcan = CanSimulatorSpec {
            adapter: Some(CanAdapter::Slcan {
                port: "/dev/ttyACM0".into(),
                serial_baud: 115_200,
            }),
            bitrate: 250_000,
            ..CanSimulatorSpec::default()
        };
        assert_eq!(slcan.describe(), "/dev/ttyACM0 · 250 kbit/s");
        // Classic CAN on the adapter: no FD battery frame.
        assert!(!slcan.sends_fd());
        assert!(
            CanSimulatorSpec {
                data_bitrate: Some(2_000_000),
                ..slcan.clone()
            }
            .sends_fd()
        );
        // The adapter is the simulator's: no client beside it in the app.
        assert_eq!(slcan.in_app_client(), None);
        let text = serde_json::to_string(&slcan).unwrap();
        assert_eq!(
            serde_json::from_str::<CanSimulatorSpec>(&text).unwrap(),
            slcan
        );

        let socketcan = CanSimulatorSpec {
            adapter: Some(CanAdapter::Socketcan {
                ifname: "vcan0".into(),
            }),
            ..CanSimulatorSpec::default()
        };
        assert_eq!(socketcan.describe(), "vcan0");
        // The interface's own MTU decides.
        assert!(socketcan.sends_fd());
        assert_eq!(
            socketcan.in_app_client().map(|client| client.adapter),
            Some(CanAdapter::Socketcan {
                ifname: "vcan0".into()
            })
        );
    }
}
