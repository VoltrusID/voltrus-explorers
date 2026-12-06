//! Forum topics that answer a failure the app can recognise: a quiet
//! "Help: …" link beside the error, on the platform the topic is about.

use std::net::IpAddr;

use vt_protocol::{ModbusLink, Role, SessionSpec, SessionState};

/// "Serial adapter not showing up on macOS (CH340, PL2303)".
pub const SERIAL_ADAPTERS_URL: &str =
    "https://forum.voltrus.id/t/serial-adapter-not-showing-up-on-macos-ch340-pl2303/4";
/// "macOS asks about Local Network access: why, and how to fix it".
pub const LOCAL_NETWORK_URL: &str =
    "https://forum.voltrus.id/t/macos-asks-about-local-network-access-why-and-how-to-fix-it/5";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Other,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Other
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpLink {
    pub label: &'static str,
    pub url: &'static str,
}

const SERIAL_ADAPTERS: HelpLink = HelpLink {
    label: "Help: serial adapters on macOS",
    url: SERIAL_ADAPTERS_URL,
};
const LOCAL_NETWORK: HelpLink = HelpLink {
    label: "Help: Local Network access",
    url: LOCAL_NETWORK_URL,
};

/// What went wrong, as far as picking a help topic goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure<'a> {
    /// The port picker found no ports, or could not list them.
    NoSerialPorts,
    /// A serial port (a real one, not this app's virtual port) did not open
    /// or went away.
    SerialOpen,
    /// A TCP/UDP client to `address` (`host:port`) failed with `error`.
    Network { address: &'a str, error: &'a str },
}

/// The topic that answers `failure` on `platform`, if there is one.
pub fn help_link(failure: Failure<'_>, platform: Platform) -> Option<HelpLink> {
    if platform != Platform::MacOs {
        return None;
    }
    match failure {
        Failure::NoSerialPorts | Failure::SerialOpen => Some(SERIAL_ADAPTERS),
        // macOS answers a connection the Local Network privacy setting
        // blocks with EHOSTUNREACH; only a LAN address can be blocked so.
        Failure::Network { address, error } => {
            (host_unreachable(error) && on_local_network(address)).then_some(LOCAL_NETWORK)
        }
    }
}

/// The topic for a session in `state`, if it failed in a way one answers.
pub fn session_help(
    spec: &SessionSpec,
    state: &SessionState,
    platform: Platform,
) -> Option<HelpLink> {
    let error = match state {
        SessionState::Closed { error: Some(error) } => error,
        SessionState::Reconnecting { reason, .. } => reason,
        _ => return None,
    };
    let serial_port = match spec {
        SessionSpec::SerialMonitor(spec) => Some(&spec.link.port),
        SessionSpec::ModbusMaster(spec) => match &spec.link {
            ModbusLink::Rtu(link) => Some(&link.port),
            ModbusLink::Tcp { .. } => None,
        },
        _ => None,
    };
    match serial_port {
        Some(port) if vt_protocol::is_in_app_port(port) => None,
        Some(_) => help_link(Failure::SerialOpen, platform),
        None if spec.role() == Role::Client => help_link(
            Failure::Network {
                address: &spec.address(),
                error,
            },
            platform,
        ),
        None => None,
    }
}

/// EHOSTUNREACH as Rust prints it: "No route to host (os error 65)" on
/// macOS, "Host is unreachable" elsewhere.
fn host_unreachable(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("no route to host")
        || error.contains("host is unreachable")
        || error.contains("os error 65)")
}

/// Whether `address` (`host:port`, a bare host, or `[v6]:port`) is on the
/// local network: a private, link-local or `.local` host.
fn on_local_network(address: &str) -> bool {
    let address = address.trim();
    let host = if let Some(rest) = address.strip_prefix('[') {
        rest.split_once(']').map_or(rest, |(host, _)| host)
    } else if address.matches(':').count() == 1 {
        address.split_once(':').map_or(address, |(host, _)| host)
    } else {
        address
    };
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => {
            let first = ip.segments()[0];
            first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
        Err(_) => host.to_ascii_lowercase().ends_with(".local"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vt_protocol::SerialLink;

    const MAC: Platform = Platform::MacOs;
    const UNREACHABLE: &str = "No route to host (os error 65)";

    fn network(address: &str, error: &str) -> Option<HelpLink> {
        help_link(Failure::Network { address, error }, MAC)
    }

    #[test]
    fn serial_failures_link_the_adapter_topic_on_macos_only() {
        for failure in [Failure::NoSerialPorts, Failure::SerialOpen] {
            assert_eq!(help_link(failure, MAC), Some(SERIAL_ADAPTERS));
            assert_eq!(help_link(failure, Platform::Other), None);
        }
    }

    #[test]
    fn unreachable_lan_hosts_link_the_local_network_topic() {
        for address in [
            "192.168.1.20:502",
            "10.0.0.5:4840",
            "172.16.4.1:102",
            "169.254.10.2:44818",
            "[fd00::12]:502",
            "[fe80::1]:502",
            "plc-7.local:502",
            "192.168.1.20",
        ] {
            assert_eq!(
                network(address, UNREACHABLE),
                Some(LOCAL_NETWORK),
                "{address}"
            );
        }
        assert_eq!(
            network("10.0.0.5:502", "connect: Host is unreachable"),
            Some(LOCAL_NETWORK)
        );
        assert_eq!(
            network("10.0.0.5:502", UNREACHABLE).unwrap().url,
            LOCAL_NETWORK_URL
        );
    }

    #[test]
    fn other_network_failures_link_nothing() {
        // Public and loopback hosts are not behind the Local Network setting.
        assert_eq!(network("8.8.8.8:502", UNREACHABLE), None);
        assert_eq!(network("127.0.0.1:502", UNREACHABLE), None);
        assert_eq!(network("broker.example.com:1883", UNREACHABLE), None);
        // A refused or timed-out connection reached the network.
        assert_eq!(
            network("192.168.1.20:502", "Connection refused (os error 61)"),
            None
        );
        assert_eq!(network("192.168.1.20:502", "timed out"), None);
        assert_eq!(
            help_link(
                Failure::Network {
                    address: "192.168.1.20:502",
                    error: UNREACHABLE
                },
                Platform::Other
            ),
            None
        );
    }

    #[test]
    fn sessions_pick_the_topic_from_their_spec_and_state() {
        let reconnecting = |reason: &str| SessionState::Reconnecting {
            attempt: 1,
            retry_in_ms: 1000,
            reason: reason.into(),
        };
        let tcp = SessionSpec::ModbusMaster(vt_protocol::ModbusMasterSpec {
            link: ModbusLink::Tcp {
                host: "192.168.1.20".into(),
                port: 502,
            },
            ..Default::default()
        });
        assert_eq!(
            session_help(&tcp, &reconnecting(UNREACHABLE), MAC),
            Some(LOCAL_NETWORK)
        );
        assert_eq!(session_help(&tcp, &SessionState::Connected, MAC), None);

        let rtu = SessionSpec::ModbusMaster(vt_protocol::ModbusMasterSpec {
            link: ModbusLink::Rtu(SerialLink {
                port: "/dev/cu.usbserial-110".into(),
                ..SerialLink::default()
            }),
            ..Default::default()
        });
        let failed = SessionState::Closed {
            error: Some("cu.usbserial-110: Permission denied".into()),
        };
        assert_eq!(session_help(&rtu, &failed, MAC), Some(SERIAL_ADAPTERS));
        assert_eq!(session_help(&rtu, &failed, Platform::Other), None);
        assert_eq!(
            session_help(&rtu, &SessionState::Closed { error: None }, MAC),
            None
        );
    }
}
