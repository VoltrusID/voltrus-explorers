//! The network scan's app side without UI: which probes a scan sends, and the
//! new connection a hit fills in. A hit never connects by itself: the editor
//! opens with it filled in, and nothing runs until the user saves.

use vt_protocol::{
    BacnetClientSpec, EnipClientSpec, ModbusLink, ModbusMasterSpec, MqttClientSpec,
    OpcuaClientSpec, S7ClientSpec, ScanDetail, ScanHit, ScanProbe, ScanProtocol, ScanRange,
    SessionSpec,
};

/// The probes for `protocols` on their usual ports, plus, when `range` holds
/// loopback, the ports of this app's simulators of those protocols (they
/// listen on 127.0.0.1, often off the usual port: a Modbus simulator on
/// 5020).
pub fn probes<'a>(
    protocols: &[ScanProtocol],
    range: &ScanRange,
    simulators: impl IntoIterator<Item = &'a SessionSpec>,
) -> Vec<ScanProbe> {
    let mut probes: Vec<ScanProbe> = protocols
        .iter()
        .map(|protocol| ScanProbe::standard(*protocol))
        .collect();
    if range.has_loopback() {
        for spec in simulators {
            for probe in simulator_probes(spec) {
                if protocols.contains(&probe.protocol) {
                    probes.push(probe);
                }
            }
        }
    }
    probes.sort();
    probes.dedup();
    probes
}

/// Where a simulator of a scanned protocol answers.
fn simulator_probes(spec: &SessionSpec) -> Vec<ScanProbe> {
    let probe = |protocol, port| ScanProbe { protocol, port };
    match spec {
        SessionSpec::ModbusSlave(slave) => slave
            .tcp_port()
            .map(|port| probe(ScanProtocol::Modbus, port))
            .into_iter()
            .collect(),
        SessionSpec::S7Server(server) => vec![probe(ScanProtocol::S7, server.port)],
        SessionSpec::OpcuaServer(server) => vec![probe(ScanProtocol::Opcua, server.port)],
        SessionSpec::MqttBroker(broker) => vec![probe(ScanProtocol::Mqtt, broker.port)],
        SessionSpec::EnipAdapter(adapter) => vec![probe(ScanProtocol::Enip, adapter.port)],
        SessionSpec::BacnetDevice(device) => vec![probe(ScanProtocol::Bacnet, device.port)],
        _ => Vec::new(),
    }
}

/// The name and settings of a new connection to what `hit` found.
pub fn prefill(hit: &ScanHit) -> (String, SessionSpec) {
    let host = hit.address.clone();
    let port = hit.port;
    let spec = match &hit.detail {
        ScanDetail::Modbus { unit, .. } => SessionSpec::ModbusMaster(ModbusMasterSpec {
            link: ModbusLink::Tcp { host, port },
            unit_id: *unit,
            ..ModbusMasterSpec::default()
        }),
        ScanDetail::S7 { rack, slot } => SessionSpec::S7Client(S7ClientSpec {
            host,
            port,
            rack: *rack,
            slot: *slot,
            ..S7ClientSpec::default()
        }),
        ScanDetail::Opcua { endpoint } => SessionSpec::OpcuaClient(OpcuaClientSpec {
            endpoint: endpoint.clone(),
            ..OpcuaClientSpec::default()
        }),
        ScanDetail::Mqtt { tls, .. } => SessionSpec::MqttClient(MqttClientSpec {
            host,
            port,
            tls: *tls,
            ..MqttClientSpec::default()
        }),
        ScanDetail::Enip { .. } => SessionSpec::EnipClient(EnipClientSpec {
            host,
            port,
            ..EnipClientSpec::default()
        }),
        ScanDetail::Bacnet { instance } => SessionSpec::BacnetClient(BacnetClientSpec {
            host,
            port,
            device_instance: Some(*instance),
            ..BacnetClientSpec::default()
        }),
    };
    (name(hit), spec)
}

/// The device's own name or model where it gave one, else the protocol, with
/// the address: `CPU 1214C (192.168.0.10)`.
fn name(hit: &ScanHit) -> String {
    let what = [&hit.name, &hit.model]
        .into_iter()
        .find(|text| !text.trim().is_empty())
        .map_or_else(
            || match hit.protocol() {
                ScanProtocol::MqttTls | ScanProtocol::Mqtt => "MQTT broker".to_owned(),
                ScanProtocol::Opcua => "OPC UA server".to_owned(),
                protocol => protocol.label().to_owned(),
            },
            |text| text.trim().to_owned(),
        );
    format!("{what} ({})", hit.address)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vt_protocol::{ModbusSlaveSpec, MqttBrokerSpec, S7ServerSpec};

    fn hit(detail: ScanDetail) -> ScanHit {
        ScanHit {
            address: "192.168.0.10".into(),
            port: 102,
            vendor: String::new(),
            model: String::new(),
            name: String::new(),
            detail,
        }
    }

    #[test]
    fn loopback_scans_also_probe_this_apps_simulators() {
        let simulators = [
            SessionSpec::ModbusSlave(ModbusSlaveSpec::default()),
            SessionSpec::S7Server(S7ServerSpec {
                port: 1102,
                ..S7ServerSpec::default()
            }),
            SessionSpec::MqttBroker(MqttBrokerSpec::default()),
        ];
        let picked = [ScanProtocol::Modbus, ScanProtocol::S7];
        let local = ScanRange::parse("localhost").expect("range");
        let ports: Vec<_> = probes(&picked, &local, &simulators)
            .into_iter()
            .map(|probe| (probe.protocol, probe.port))
            .collect();
        assert_eq!(
            ports,
            [
                (ScanProtocol::Modbus, 502),
                (ScanProtocol::Modbus, 5020),
                (ScanProtocol::S7, 102),
                (ScanProtocol::S7, 1102)
            ]
        );
        let lan = ScanRange::parse("192.168.0.0/24").expect("range");
        assert_eq!(probes(&picked, &lan, &simulators).len(), 2);
    }

    #[test]
    fn hits_fill_in_their_protocols_connection() {
        let mut s7 = hit(ScanDetail::S7 { rack: 0, slot: 2 });
        s7.model = "CPU 315-2 PN/DP".into();
        let (name, spec) = prefill(&s7);
        assert_eq!(name, "CPU 315-2 PN/DP (192.168.0.10)");
        let SessionSpec::S7Client(spec) = spec else {
            panic!("{spec:?}")
        };
        assert_eq!(
            (spec.host.as_str(), spec.port, spec.rack, spec.slot),
            ("192.168.0.10", 102, 0, 2)
        );

        let (name, spec) = prefill(&hit(ScanDetail::Modbus {
            unit: 1,
            identified: false,
        }));
        assert_eq!(name, "Modbus TCP (192.168.0.10)");
        assert!(matches!(spec, SessionSpec::ModbusMaster(ModbusMasterSpec {
            link: ModbusLink::Tcp { ref host, port: 102 }, unit_id: 1, ..
        }) if host == "192.168.0.10"));

        let (_, spec) = prefill(&hit(ScanDetail::Mqtt {
            tls: true,
            login_needed: true,
        }));
        assert!(matches!(
            spec,
            SessionSpec::MqttClient(MqttClientSpec { tls: true, .. })
        ));

        let (_, spec) = prefill(&hit(ScanDetail::Opcua {
            endpoint: "opc.tcp://192.168.0.10:4840".into(),
        }));
        assert!(matches!(spec, SessionSpec::OpcuaClient(ref client)
            if client.endpoint == "opc.tcp://192.168.0.10:4840"));

        let (_, spec) = prefill(&hit(ScanDetail::Bacnet { instance: 77 }));
        assert!(matches!(
            spec,
            SessionSpec::BacnetClient(BacnetClientSpec {
                device_instance: Some(77),
                ..
            })
        ));
        let (_, spec) = prefill(&hit(ScanDetail::Enip {
            device_type: "AC Drive".into(),
            revision: "1.2".into(),
        }));
        assert!(matches!(spec, SessionSpec::EnipClient(_)));
    }
}
