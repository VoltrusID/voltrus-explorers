use serde::{Deserialize, Serialize};

/// The standard BACnet/IP UDP port (0xBAC0).
pub const BACNET_PORT: u16 = 47808;

/// Read a BACnet/IP device's input, output and value objects, poll them or
/// subscribe to their changes, and command them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetClientSpec {
    /// The device's IP address or host name.
    pub host: String,
    /// The device's UDP port.
    pub port: u16,
    /// Device object instance; `None` asks the device with a directed Who-Is.
    pub device_instance: Option<u32>,
    /// Local address the client binds: `0.0.0.0` for every interface, or one
    /// interface's address.
    pub bind: String,
    /// Local UDP port; 0 takes any free port.
    pub local_port: u16,
    pub poll_ms: u64,
    /// Subscribe to change-of-value notifications where the device supports
    /// them; objects it refuses are polled.
    pub cov: bool,
    /// Command priority of writes (1-16, not 6), and the slot a relinquish clears.
    pub priority: u8,
}

impl Default for BacnetClientSpec {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: BACNET_PORT,
            device_instance: None,
            bind: "0.0.0.0".into(),
            local_port: 0,
            poll_ms: 1000,
            cov: true,
            priority: 8,
        }
    }
}

impl BacnetClientSpec {
    /// Priority 6 is reserved for minimum on/off time (ASHRAE 135 clause 19.2.1.1).
    pub fn valid_priority(priority: u8) -> bool {
        (1..=16).contains(&priority) && priority != 6
    }
}

/// Play a BACnet/IP device on this computer: a plant's objects with simulated
/// values that clients read, subscribe to and command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetDeviceSpec {
    /// Address to listen on: `127.0.0.1` for this computer only, `0.0.0.0` for
    /// every interface. Empty in files saved before this field existed, when
    /// every simulator answered on every interface: nobody chose that, so it
    /// means this computer only ([`listen_on`](Self::listen_on)).
    #[serde(default)]
    pub bind: String,
    /// UDP port the device answers on.
    pub port: u16,
    pub device_instance: u32,
    /// Built-in plant template id.
    pub template: String,
}

impl BacnetDeviceSpec {
    const THIS_COMPUTER: &str = "127.0.0.1";

    /// The address the simulator listens on.
    pub fn listen_on(&self) -> &str {
        if self.is_undecided() {
            Self::THIS_COMPUTER
        } else {
            &self.bind
        }
    }

    /// Saved before "Listen on" existed, so nobody chose where it answers.
    pub fn is_undecided(&self) -> bool {
        self.bind.trim().is_empty()
    }

    /// Keep the address it listens on; `true` when nobody had chosen one.
    pub fn decide(&mut self) -> bool {
        let undecided = self.is_undecided();
        if undecided {
            self.bind = Self::THIS_COMPUTER.into();
        }
        undecided
    }
}

impl Default for BacnetDeviceSpec {
    fn default() -> Self {
        Self {
            bind: Self::THIS_COMPUTER.into(),
            port: BACNET_PORT,
            device_instance: 1001,
            template: "ahu".into(),
        }
    }
}

/// Who-Is: find the BACnet devices that answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetDiscoverSpec {
    /// Local address to send from.
    pub bind: String,
    /// Broadcast the Who-Is to this BACnet port on every interface.
    pub broadcast_port: Option<u16>,
    /// Addresses (`host:port`) that also get a Who-Is of their own: devices
    /// on other ports, behind routers, or on this computer.
    pub directed: Vec<String>,
    /// How long to collect I-Am answers.
    pub wait_ms: u64,
}

/// A device that answered a Who-Is: one per device instance, at the address
/// to use (one the Who-Is was sent to, else loopback, else the first).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacnetDeviceInfo {
    pub instance: u32,
    pub address: String,
    pub port: u16,
    pub vendor: String,
    /// Other addresses (`host:port`) the same device answered from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulators_stay_on_this_computer_unless_the_user_opens_them() {
        assert_eq!(BacnetDeviceSpec::default().bind, "127.0.0.1");
        let saved = r#"{"port":47808,"device_instance":1001,"template":"ahu"}"#;
        let mut saved: BacnetDeviceSpec = serde_json::from_str(saved).unwrap();
        assert!(saved.is_undecided());
        assert_eq!(saved.listen_on(), "127.0.0.1");
        assert!(saved.decide());
        assert_eq!(saved.bind, "127.0.0.1");
        assert!(!saved.decide(), "decided once");
        let mut opened = BacnetDeviceSpec {
            bind: "0.0.0.0".into(),
            ..saved
        };
        assert!(!opened.decide());
        assert_eq!(opened.listen_on(), "0.0.0.0");
    }

    #[test]
    fn priority_six_is_reserved() {
        assert!(BacnetClientSpec::valid_priority(1));
        assert!(BacnetClientSpec::valid_priority(16));
        assert!(!BacnetClientSpec::valid_priority(0));
        assert!(!BacnetClientSpec::valid_priority(6));
        assert!(!BacnetClientSpec::valid_priority(17));
    }
}
