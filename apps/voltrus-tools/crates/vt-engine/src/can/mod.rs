//! CAN: a bus monitor on `mt-can`'s adapters (SLCAN, gs_usb, SocketCAN on
//! Linux, or a virtual bus in this app) that turns frames into points,
//! traffic and sends, and a simulator that plays `mt-can`'s genset on a
//! virtual bus.
//!
//! Virtual buses live in the engine by name, so a client and a simulator of
//! the same name meet on one bus, as two programs on one `vcan0` would.

pub(crate) mod client;
pub(crate) mod simulator;

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, PoisonError};

use mt_can::frame::BusStatus;
use mt_can::{CanFrame, Dbc, InterfaceConfig, VirtualBus};
use vt_protocol::{
    CanAdapter, CanAdapters, CanClientSpec, CanDbc, CanDbcInfo, CanMessageInfo, CanPortInfo,
    CanUsbInfo, Direction, TrafficFrame,
};

/// The simulator's DBC (a diesel genset: J1939 engine ECU, generator, pump
/// drive, CANopen I/O node, OBD-II, CAN FD battery pack), bundled with the
/// app so its clients decode what it sends.
pub const DEMO_DBC: &str = mt_can::sim::SIM_DBC;

/// The virtual buses by name.
static BUSES: LazyLock<Mutex<HashMap<String, VirtualBus>>> = LazyLock::new(Mutex::default);
/// The virtual buses a simulator plays on.
static SIMULATED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// The virtual bus called `name`, made on first use.
pub(crate) fn virtual_bus(name: &str) -> VirtualBus {
    BUSES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(name.to_owned())
        .or_default()
        .clone()
}

/// A simulator's hold on its bus: one simulator per bus, released on drop.
pub(crate) struct BusClaim(String);

impl BusClaim {
    pub(crate) fn take(name: &str) -> Option<Self> {
        SIMULATED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_owned())
            .then(|| Self(name.to_owned()))
    }
}

impl Drop for BusClaim {
    fn drop(&mut self) {
        SIMULATED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// Answer a [`vt_protocol::Command::ListCanAdapters`].
pub(crate) async fn list_adapters() -> Result<CanAdapters, String> {
    let mut found = CanAdapters::default();
    match tokio::task::spawn_blocking(mt_can::list_ports).await {
        Ok(Ok(ports)) => {
            // Built-in UARTs (ttyS0…ttyS31 on Linux) are never CAN
            // adapters: only USB, Bluetooth and known adapters are offered.
            found.ports = ports
                .into_iter()
                .filter(|port| port.likely_can || !port.description.is_empty())
                .map(|port| CanPortInfo {
                    path: port.name,
                    description: port.description,
                    likely: port.likely_can,
                })
                .collect();
        }
        Ok(Err(error)) => found.problems.push(format!("Serial ports: {error}")),
        Err(error) => found.problems.push(format!("Serial ports: {error}")),
    }
    match mt_can::gsusb::list_devices().await {
        Ok(devices) => {
            found.gs_usb = devices
                .into_iter()
                .map(|device| CanUsbInfo {
                    id: device.id,
                    description: device.description,
                })
                .collect();
        }
        Err(error) => found.problems.push(format!("USB: {error}")),
    }
    found.socketcan = socketcan_interfaces();
    let mut buses: Vec<String> = BUSES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|(_, bus)| bus.nodes() > 0)
        .map(|(name, _)| name.clone())
        .collect();
    buses.sort();
    found.virtual_buses = buses;
    Ok(found)
}

/// SocketCAN interfaces (network devices of type 280, CAN).
#[cfg(target_os = "linux")]
fn socketcan_interfaces() -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/net") {
        for entry in entries.flatten() {
            let kind = std::fs::read_to_string(entry.path().join("type")).unwrap_or_default();
            if kind.trim() == "280" {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    names.sort();
    names
}

#[cfg(not(target_os = "linux"))]
fn socketcan_interfaces() -> Vec<String> {
    Vec::new()
}

/// The `mt-can` interface a client spec opens.
pub(crate) fn interface(spec: &CanClientSpec) -> InterfaceConfig {
    match &spec.adapter {
        CanAdapter::Slcan { port, serial_baud } => InterfaceConfig::Slcan {
            port: port.clone(),
            bitrate: spec.bitrate,
            data_bitrate: spec.data_bitrate,
            serial_baud: *serial_baud,
            listen_only: spec.listen_only,
        },
        CanAdapter::GsUsb { device, channel } => InterfaceConfig::GsUsb {
            device: (!device.trim().is_empty()).then(|| device.trim().to_owned()),
            channel: *channel,
            bitrate: spec.bitrate,
            data_bitrate: spec.data_bitrate,
            listen_only: spec.listen_only,
        },
        CanAdapter::Socketcan { ifname } => InterfaceConfig::Socketcan {
            ifname: ifname.clone(),
        },
        CanAdapter::Virtual { .. } => InterfaceConfig::Virtual,
    }
}

/// Parse a client's DBC: `None` without one.
pub(crate) fn load_dbc(dbc: &CanDbc) -> Result<Option<Dbc>, String> {
    let text = match dbc {
        CanDbc::None => return Ok(None),
        CanDbc::Simulator => DEMO_DBC,
        CanDbc::File { text, .. } => text.as_str(),
    };
    Dbc::parse(text)
        .map(Some)
        .map_err(|error| format!("{}: {error}", dbc.name()))
}

/// What a DBC holds, in a few words (`17 messages, 112 signals`), or why it
/// does not parse. The editor checks a file with it as it is chosen.
pub fn dbc_summary(text: &str) -> Result<String, String> {
    let dbc = Dbc::parse(text).map_err(|error| error.to_string())?;
    if dbc.messages.is_empty() {
        return Err("it describes no messages".into());
    }
    Ok(format!(
        "{} message{}, {} signal{}",
        dbc.messages.len(),
        if dbc.messages.len() == 1 { "" } else { "s" },
        dbc.signal_count(),
        if dbc.signal_count() == 1 { "" } else { "s" },
    ))
}

/// A DBC's messages for the send card.
pub(crate) fn dbc_info(name: &str, dbc: &Dbc) -> CanDbcInfo {
    CanDbcInfo {
        name: name.to_owned(),
        messages: dbc
            .messages
            .iter()
            .map(|message| CanMessageInfo {
                name: message.name.clone(),
                id: message.id,
                extended: message.extended,
                transmitter: message.transmitter.clone(),
                signals: message
                    .signals
                    .iter()
                    .map(|signal| signal.name.clone())
                    .collect(),
            })
            .collect(),
    }
}

/// `0CF00400 EXT` or `321 STD`, with `FD`, `BRS` and `RTR` when they apply.
pub(crate) fn id_label(frame: &CanFrame) -> String {
    let mut text = format!(
        "{} {}",
        frame.id_text(),
        if frame.extended { "EXT" } else { "STD" }
    );
    if frame.fd {
        text.push_str(if frame.brs { " FD BRS" } else { " FD" });
    }
    if frame.rtr {
        text.push_str(" RTR");
    }
    text
}

/// One line of the traffic view: identifier, kind and DLC (and the DBC
/// message's name) as the summary, the data bytes as the detail.
pub(crate) fn traffic_frame(
    at_us: u64,
    direction: Direction,
    frame: &CanFrame,
    message: Option<&str>,
) -> TrafficFrame {
    let mut summary = format!("{}  [{}]", id_label(frame), frame.dlc());
    if let Some(name) = message {
        summary.push_str("  ");
        summary.push_str(name);
    }
    TrafficFrame {
        at_ms: at_us / 1000,
        direction,
        summary,
        detail: if frame.rtr {
            "remote request".to_owned()
        } else {
            mt_can::frame::hex_bytes(&frame.data)
        },
        bytes: u32::try_from(frame.data.len()).unwrap_or(u32::MAX),
    }
}

/// The controller's state as people say it: `Error passive (TX 128, RX 0)`.
pub(crate) fn status_text(status: &BusStatus) -> String {
    let state = status.state.text();
    let mut text = String::with_capacity(state.len() + 20);
    let mut chars = state.chars();
    if let Some(first) = chars.next() {
        text.extend(first.to_uppercase());
        text.push_str(chars.as_str());
    }
    if let (Some(tx), Some(rx)) = (status.tx_errors, status.rx_errors) {
        text.push_str(&format!(" (TX errors {tx}, RX errors {rx})"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_dbc_parses_and_says_what_it_holds() {
        let summary = dbc_summary(DEMO_DBC).expect("the bundled DBC parses");
        assert!(summary.contains("messages"), "{summary}");
        assert!(dbc_summary("VERSION \"\"\n").is_err(), "no messages");
    }

    #[test]
    fn traffic_lines_name_the_identifier_kind_and_length() {
        let frame = CanFrame::with_ext(0x0CF0_0400, true, &[1, 2, 0xAB]).expect("valid");
        let line = traffic_frame(5_000_000, Direction::Rx, &frame, Some("EEC1"));
        assert_eq!(line.summary, "0CF00400 EXT  [3]  EEC1");
        assert_eq!(line.detail, "01 02 AB");
        assert_eq!(line.at_ms, 5000);
        let fd = CanFrame::fd(0x4A0, false, true, &[0; 12]).expect("valid");
        assert_eq!(id_label(&fd), "4A0 STD FD BRS");
    }

    #[test]
    fn virtual_buses_are_shared_by_name_and_claimed_once() {
        let first = virtual_bus("test-claims");
        let again = virtual_bus("test-claims");
        assert_eq!(first.nodes(), again.nodes());
        let claim = BusClaim::take("test-claims").expect("free");
        assert!(BusClaim::take("test-claims").is_none(), "one simulator");
        drop(claim);
        assert!(BusClaim::take("test-claims").is_some(), "released");
    }
}
