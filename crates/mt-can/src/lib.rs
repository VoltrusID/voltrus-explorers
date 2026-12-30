//! `mt-can`: CAN and CAN FD for CAN Explorer.
//!
//! - [`frame`]: frames, identifiers, DLC and hex helpers
//! - [`slcan`]: the SLCAN (Lawicel) ASCII protocol of USB-CAN adapters (CANable, CANUSB, USBtin)
//! - [`gsusb`]: gs_usb / candleLight USB adapters, driven from user space (no driver needed on macOS)
//! - [`pcan`]: PEAK PCAN adapters on Windows, through PEAK's PCANBasic.dll (loaded at runtime, not shipped)
//! - `netcan`: GVRET devices on USB or Wi-Fi, and socketcand servers
//! - [`bus`]: opening an SLCAN or gs_usb adapter, a Linux SocketCAN interface or the in-process virtual bus
//! - `mqttcan`: frames through an MQTT broker, as SavvyCAN sends them
//! - [`flexray`]: listening to FlexRay with a pico-flexray board
//! - [`flash`]: writing software into a control unit over UDS
//! - [`dbc`]: DBC parsing, signal decoding and encoding
//! - [`dbcedit`]: changing messages in a DBC file
//! - [`log`]: trace files: reading, with [`logfmt`] (other tools' text logs) and [`binlog`] (Vector BLF, Wireshark),
//!   and writing ([`logsave`])
//! - [`analysis`]: finding signals in recordings: compare two, statistics of an identifier, smooth and on/off signals
//! - [`protocols`]: J1939, CANopen and OBD-II labels
//! - [`obd`]: reading values, trouble codes and the VIN of a vehicle over OBD-II
//! - [`uds`]: UDS diagnostics: finding control units, reading their data and trouble codes
//! - [`rules`], [`fuzz`]: frames sent by triggers, and frames with changing identifiers and bits
//! - [`sim`]: a simulated genset (J1939 engine, generator, pump drive, CANopen I/O node, OBD-II)

pub mod analysis;
mod binlog;
pub mod bus;
pub mod dbc;
pub mod dbcedit;
pub mod error;
pub mod flash;
pub mod flexray;
pub mod frame;
pub mod fuzz;
pub mod gsusb;
pub mod log;
mod logfmt;
pub mod logsave;
mod mqttcan;
mod netcan;
pub mod obd;
pub mod pcan;
pub mod protocols;
pub mod rules;
pub mod sim;
pub mod slcan;
pub mod uds;
#[cfg(target_os = "linux")]
mod socketcan;

pub use bus::{BusEvent, CanHandle, CanSender, InterfaceConfig, PortInfo, VirtualBus, list_ports, open};
pub use dbc::{Dbc, Message, Signal, SignalValue};
pub use error::CanError;
pub use frame::{CanFrame, Direction, TimedFrame};
