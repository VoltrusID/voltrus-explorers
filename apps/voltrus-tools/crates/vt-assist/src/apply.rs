//! Turning a reviewed proposal into connections, through the same form
//! validation the editors use: a proposal can't save anything an editor
//! would refuse.
//!
//! A new connection takes its selected points (Modbus blocks, OPC UA nodes,
//! EtherNet/IP points; DBC signals and BACnet objects come with the DBC and
//! the device), and the address the user typed in the review sheet. An
//! address printed in the document is never used unless the user keeps it
//! in that field.

use vt_app_core::forms::{
    BacnetClientForm, CanClientForm, EnipClientForm, MasterForm, OpcuaClientForm,
};
use vt_protocol::{ModbusLink, OpcuaNode, SessionSpec, WordOrder};

use crate::proposal::{Change, Item, ItemId, PointDraft, Proposal, Target};

/// What the review sheet asks for a new connection: the field's label and
/// placeholder. `None` when the connection needs no address (CAN on the
/// in-app bus).
pub fn address_field(spec: &SessionSpec) -> Option<(&'static str, &'static str)> {
    match spec {
        SessionSpec::ModbusMaster(spec) => match spec.link {
            ModbusLink::Tcp { .. } => Some(("Device address", "192.168.1.10 or 192.168.1.10:502")),
            ModbusLink::Rtu(_) => Some(("Serial port", "/dev/tty.usbserial")),
        },
        SessionSpec::OpcuaClient(_) => Some(("Server endpoint", "opc.tcp://192.168.1.20:4840")),
        SessionSpec::BacnetClient(_) | SessionSpec::EnipClient(_) => {
            Some(("Device address", "192.168.1.30"))
        }
        _ => None,
    }
}

/// `host` and an optional `:port`.
fn split_host(text: &str, default_port: u16) -> Result<(String, u16), String> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('[') {
        // [IPv6]:port
        let (host, after) = rest
            .split_once(']')
            .ok_or("Close the IPv6 address with ]")?;
        let port = match after.strip_prefix(':') {
            Some(port) => port
                .parse()
                .map_err(|_| format!("“{port}” is not a port"))?,
            None => default_port,
        };
        return Ok((host.to_owned(), port));
    }
    match text.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => Ok((
            host.to_owned(),
            port.parse()
                .map_err(|_| format!("“{port}” is not a port"))?,
        )),
        _ => Ok((text.to_owned(), default_port)),
    }
}

/// The points that go with connection item `connection`.
fn points_of(proposal: &Proposal, connection: ItemId) -> Vec<&PointDraft> {
    proposal
        .selected()
        .filter_map(|item| match &item.change {
            Change::Point {
                target: Target::New { item },
                point,
            } if *item == connection => Some(point),
            _ => None,
        })
        .collect()
}

/// The connection item `id`, validated with its selected points and the
/// address the user typed, as the editor would save it.
pub fn build_connection(
    proposal: &Proposal,
    id: ItemId,
    address: &str,
) -> Result<(String, SessionSpec), String> {
    let Some(Item {
        change: Change::NewConnection { name, spec, .. },
        ..
    }) = proposal.item(id)
    else {
        return Err("Not a new connection".into());
    };
    let points = points_of(proposal, id);
    let error = |error: vt_app_core::forms::FormError| error.message;
    match spec {
        SessionSpec::ModbusMaster(spec) => {
            let mut spec = spec.clone();
            let mut orders = Vec::new();
            for point in &points {
                if let PointDraft::Modbus {
                    block, word_order, ..
                } = point
                {
                    spec.blocks.push(block.clone());
                    if block.data_type.words() > 1 {
                        orders.push(word_order.unwrap_or(spec.word_order));
                    }
                }
            }
            // The connection has one word order: the one its multi-register
            // values share, or the document's most common.
            if let Some(order) = most_common(&orders) {
                spec.word_order = order;
            }
            let mut form = MasterForm::from_spec(name, &spec);
            if matches!(spec.link, ModbusLink::Tcp { .. }) {
                let (host, port) = split_host(address, 502)?;
                form.host = host;
                form.port = port.to_string();
            } else {
                form.serial.port = address.trim().to_owned();
            }
            let (name, spec) = form.build().map_err(error)?;
            Ok((name, SessionSpec::ModbusMaster(spec)))
        }
        SessionSpec::OpcuaClient(spec) => {
            let mut spec = spec.clone();
            spec.nodes = points
                .iter()
                .filter_map(|point| match point {
                    PointDraft::Opcua { node_id, name, .. } => {
                        Some(OpcuaNode::new(node_id.clone(), name.clone()))
                    }
                    _ => None,
                })
                .collect();
            let mut form = OpcuaClientForm::from_spec(name, &spec);
            let endpoint = address.trim();
            form.endpoint = if endpoint.contains("://") || endpoint.is_empty() {
                endpoint.to_owned()
            } else {
                format!("opc.tcp://{endpoint}")
            };
            let (name, spec) = form.build().map_err(error)?;
            Ok((name, SessionSpec::OpcuaClient(spec)))
        }
        SessionSpec::EnipClient(spec) => {
            let mut spec = spec.clone();
            spec.points = points
                .iter()
                .filter_map(|point| match point {
                    PointDraft::Enip { point } => Some(point.clone()),
                    _ => None,
                })
                .collect();
            let (host, port) = split_host(address, spec.port)?;
            spec.host = host;
            spec.port = port;
            let (name, spec) = EnipClientForm::from_spec(name, &spec)
                .build()
                .map_err(error)?;
            Ok((name, SessionSpec::EnipClient(spec)))
        }
        SessionSpec::BacnetClient(spec) => {
            let mut spec = spec.clone();
            let (host, port) = split_host(address, spec.port)?;
            spec.host = host;
            spec.port = port;
            let (name, spec) = BacnetClientForm::from_spec(name, &spec)
                .build()
                .map_err(error)?;
            Ok((name, SessionSpec::BacnetClient(spec)))
        }
        SessionSpec::CanClient(spec) => {
            let (name, spec) = CanClientForm::from_spec(name, spec)
                .build()
                .map_err(error)?;
            Ok((name, SessionSpec::CanClient(spec)))
        }
        _ => Err("Voltrus Tools can't add this kind of connection from a document yet".into()),
    }
}

fn most_common(orders: &[WordOrder]) -> Option<WordOrder> {
    WordOrder::ALL
        .into_iter()
        .max_by_key(|order| orders.iter().filter(|o| *o == order).count())
        .filter(|_| !orders.is_empty())
}

/// Take the document's plain register numbers as starting at `base` (0 or
/// 1): every Modbus point whose printed address is a plain number moves to
/// `printed - base`. Modicon and hex addresses don't move: they say their
/// numbering themselves.
pub fn set_address_base(proposal: &mut Proposal, base: u16) {
    if proposal.address_base.is_none() {
        return;
    }
    proposal.address_base = Some(base);
    for item in proposal.items_mut() {
        if let Change::Point {
            point:
                PointDraft::Modbus {
                    block,
                    documented_address: Some(printed),
                    ..
                },
            ..
        } = &mut item.change
            && let Ok(number) = printed.trim().replace([',', ' '], "").parse::<u16>()
            && let Some(start) = number.checked_sub(base)
        {
            block.start = start;
        }
    }
}

/// The new-connection items Apply would save, in order.
pub fn connections(proposal: &Proposal) -> Vec<ItemId> {
    proposal
        .selected()
        .filter(|item| matches!(item.change, Change::NewConnection { .. }))
        .map(|item| item.id)
        .collect()
}

/// Selected points per new connection, for the Apply button's count.
pub fn point_count(proposal: &Proposal) -> usize {
    connections(proposal)
        .into_iter()
        .map(|id| points_of(proposal, id).len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProposalId, import};

    fn golden(file: &str) -> Proposal {
        let path = format!("{}/tests/golden/{file}", env!("CARGO_MANIFEST_DIR"));
        import(file, &std::fs::read(path).unwrap(), ProposalId(1)).unwrap()
    }

    #[test]
    fn modbus_table_builds_through_the_editor_rules() {
        let proposal = golden("power-meter-registers.csv");
        // No address yet: the editor's own message.
        let error = build_connection(&proposal, ItemId(0), "").unwrap_err();
        assert!(error.contains("IP address"), "{error}");
        let (name, spec) = build_connection(&proposal, ItemId(0), "10.0.0.7:1502").unwrap();
        assert_eq!(name, "power-meter-registers");
        let SessionSpec::ModbusMaster(spec) = spec else {
            panic!("modbus");
        };
        assert_eq!(
            spec.link,
            ModbusLink::Tcp {
                host: "10.0.0.7".into(),
                port: 1502
            }
        );
        // Every row with an address, the UInt64 energy counter included.
        assert_eq!(spec.blocks.len(), 10);
        // Four Float32 in AB CD, two 32-bit values in CD AB: AB CD wins.
        assert_eq!(spec.word_order, WordOrder::Big);
        assert_eq!(point_count(&proposal), 10);
    }

    #[test]
    fn deselected_points_stay_out() {
        let mut proposal = golden("pump-skid.xlsx");
        proposal.item_mut(ItemId(2)).unwrap().select(false);
        let (_, spec) = build_connection(&proposal, ItemId(0), "10.0.0.8").unwrap();
        let SessionSpec::ModbusMaster(spec) = spec else {
            panic!("modbus");
        };
        let names: Vec<&str> = spec
            .blocks
            .iter()
            .map(|block| block.name.as_str())
            .collect();
        assert_eq!(names, ["Tank level", "Setpoint", "Pump run"]);
    }

    #[test]
    fn other_protocols() {
        let (_, spec) =
            build_connection(&golden("boiler.NodeSet2.xml"), ItemId(0), "10.0.0.9:4840").unwrap();
        let SessionSpec::OpcuaClient(spec) = spec else {
            panic!("opc ua");
        };
        assert_eq!(spec.endpoint, "opc.tcp://10.0.0.9:4840");
        assert_eq!(spec.nodes.len(), 3);

        let (_, spec) = build_connection(&golden("acme_vfd.eds"), ItemId(0), "10.0.0.10").unwrap();
        let SessionSpec::EnipClient(spec) = spec else {
            panic!("enip");
        };
        assert_eq!((spec.host.as_str(), spec.points.len()), ("10.0.0.10", 6));

        let (_, spec) = build_connection(&golden("ahu.ede.csv"), ItemId(0), "10.0.0.11").unwrap();
        let SessionSpec::BacnetClient(spec) = spec else {
            panic!("bacnet");
        };
        assert_eq!(spec.device_instance, Some(1001));

        // The DBC goes with the client, on the in-app bus until an adapter is chosen.
        let proposal = golden("toyota_prius_2010_pt.dbc");
        assert_eq!(
            address_field(match &proposal.item(ItemId(0)).unwrap().change {
                Change::NewConnection { spec, .. } => spec,
                _ => panic!("connection"),
            }),
            None
        );
        let (_, spec) = build_connection(&proposal, ItemId(0), "").unwrap();
        let SessionSpec::CanClient(spec) = spec else {
            panic!("can");
        };
        assert_eq!(spec.dbc.name(), "toyota_prius_2010_pt.dbc");
    }

    #[test]
    fn plain_numbers_shift_with_the_chosen_base() {
        let csv = "Register,Name,Type\n3000,Current A,FLOAT32\n3002,Current B,FLOAT32\nnote,,\n";
        let mut proposal = import("pm.csv", csv.as_bytes(), ProposalId(1)).unwrap();
        assert_eq!(proposal.address_base, Some(0));
        let coverage = proposal.coverage.clone().unwrap();
        assert_eq!(
            (coverage.rows, coverage.read, coverage.unread),
            (3, 2, vec![4])
        );
        set_address_base(&mut proposal, 1);
        let (_, spec) = build_connection(&proposal, ItemId(0), "10.0.0.1").unwrap();
        let SessionSpec::ModbusMaster(spec) = spec else {
            panic!("modbus");
        };
        let starts: Vec<u16> = spec.blocks.iter().map(|block| block.start).collect();
        assert_eq!(starts, [2999, 3001]);
        set_address_base(&mut proposal, 0);
        let (_, spec) = build_connection(&proposal, ItemId(0), "10.0.0.1").unwrap();
        let SessionSpec::ModbusMaster(spec) = spec else {
            panic!("modbus");
        };
        assert_eq!(spec.blocks[0].start, 3000);
        // Modicon numbers say their numbering: no choice offered.
        assert_eq!(golden("power-meter-registers.csv").address_base, None);
    }

    #[test]
    fn hosts_and_ports() {
        assert_eq!(
            split_host("10.0.0.1", 502).unwrap(),
            ("10.0.0.1".into(), 502)
        );
        assert_eq!(
            split_host(" plc.local:5020 ", 502).unwrap(),
            ("plc.local".into(), 5020)
        );
        assert_eq!(
            split_host("[fe80::1]:503", 502).unwrap(),
            ("fe80::1".into(), 503)
        );
        assert_eq!(split_host("fe80::1", 502).unwrap(), ("fe80::1".into(), 502));
        assert!(split_host("plc:http", 502).is_err());
    }
}
