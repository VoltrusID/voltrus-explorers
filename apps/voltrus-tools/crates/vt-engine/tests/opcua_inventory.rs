//! Addresses that survive a new namespace order, and address-space inventories.
//!
//! Two plant servers hold the same plant: one numbers the plant's namespace 2, the other registers
//! a decoy namespace first, so the plant is namespace 3 and `ns=2;s=Plant.Line1.Temp` is the
//! decoy's node. `nsu=` ids and browse paths still read the plant's nodes on both (and after a
//! reconnect to a server restarted with the other order), while the stored `ns=` id reads the
//! decoy. Inventories walk the plant from the Objects folder: their CSV and JSON, the limits,
//! cancelling, and reading a file back offline.

mod common;
use common::free_port;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use mt_opcua::{PlantNode, PlantServer, PlantServerConfig, PlantVariable};
use vt_engine::opcua::inventory::{self, Inventory, InventoryFormat, InventoryOptions};
use vt_protocol::{
    Command, Event, EventKind, OpcuaClientSpec, OpcuaEvent, OpcuaInventoryEvent,
    OpcuaInventorySpec, OpcuaNode, OpcuaRequest, PointInfo, SessionId, SessionSpec, SessionState,
};

const PLANT: &str = "urn:voltrus:plant";
const DECOY: &str = "urn:example:decoy";
const TEMP_NSU: &str = "nsu=urn:voltrus:plant;s=Plant.Line1.Temp";
const SPEED_PATH: &str =
    "/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Line1/{urn:voltrus:plant}Speed";

static PKI: Once = Once::new();

fn pki_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!("vt-engine-inventory-{}", std::process::id()));
    PKI.call_once(|| {
        let _ = std::fs::remove_dir_all(&root);
        vt_engine::opcua::set_pki_root(root.clone());
    });
    root
}

fn variable(key: &str, name: &str, value: f64, writable: bool) -> PlantNode {
    PlantNode::Variable(PlantVariable {
        key: key.into(),
        name: name.into(),
        data_type: "Double".into(),
        unit: String::new(),
        range: None,
        writable,
        initial: serde_json::json!(value),
    })
}

/// The plant: Plant (folder) › Line1 (object) › Temp, Speed (and a read-only Count).
fn plant(temp: f64, speed: f64) -> Vec<PlantNode> {
    vec![PlantNode::Folder {
        key: "Plant".into(),
        name: "Plant".into(),
        children: vec![PlantNode::Object {
            key: "Plant.Line1".into(),
            name: "Line1".into(),
            children: vec![
                variable("Plant.Line1.Temp", "Temp", temp, true),
                variable("Plant.Line1.Speed", "Speed", speed, false),
                variable("Plant.Line1.Count", "Count", 7.0, false),
            ],
        }],
    }]
}

/// A plant server on `port`; `decoy_first` registers the decoy namespace before the plant's,
/// with a node of the same identifier as the plant's Temp.
fn start(
    runtime: &tokio::runtime::Runtime,
    port: u16,
    decoy_first: bool,
    temp: f64,
) -> PlantServer {
    let extra = if decoy_first {
        vec![(
            DECOY.to_owned(),
            vec![PlantNode::Folder {
                key: "Decoy".into(),
                name: "Decoy".into(),
                children: vec![variable("Plant.Line1.Temp", "NotTemp", -999.0, false)],
            }],
        )]
    } else {
        Vec::new()
    };
    let config = PlantServerConfig {
        bind: std::net::IpAddr::from([127, 0, 0, 1]),
        port,
        application_name: "Inventory test plant".into(),
        anonymous: true,
        user: None,
        user_certificate: None,
        extra_namespaces: extra,
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let started = runtime.block_on(PlantServer::start(
            config.clone(),
            &plant(temp, 1500.0),
            Arc::new(|_, _| Ok(Vec::new())),
        ));
        match started {
            Ok(server) => return server,
            // A restarted server may wait a moment for the old one's port.
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            Err(error) => panic!("plant server on {port}: {error}"),
        }
    }
}

struct Events {
    receiver: async_channel::Receiver<Event>,
    kept: Vec<Event>,
}

impl Events {
    #[track_caller]
    fn wait<T>(
        &mut self,
        session: SessionId,
        mut accept: impl FnMut(&EventKind) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut scanned = 0;
        loop {
            while scanned < self.kept.len() {
                let event = &self.kept[scanned];
                if event.session == session
                    && let Some(found) = accept(&event.kind)
                {
                    let mut index = 0;
                    self.kept.retain(|event| {
                        index += 1;
                        index > scanned + 1 || event.session != session
                    });
                    return found;
                }
                scanned += 1;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {session}; it said:\n{}",
                self.kept
                    .iter()
                    .filter(|e| e.session == session
                        && !matches!(e.kind, EventKind::Values(_) | EventKind::Stats(_)))
                    .map(|e| format!("{:?}", e.kind))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            match self.receiver.try_recv() {
                Ok(event) => self.kept.push(event),
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    #[track_caller]
    fn connected(&mut self, session: SessionId) {
        let state = self.wait(session, |kind| match kind {
            EventKind::State(state @ (SessionState::Connected | SessionState::Closed { .. })) => {
                Some(state.clone())
            }
            _ => None,
        });
        assert_eq!(state, SessionState::Connected);
    }

    #[track_caller]
    fn points(&mut self, session: SessionId) -> Vec<PointInfo> {
        self.wait(session, |kind| match kind {
            EventKind::Points(points) => Some(points.clone()),
            _ => None,
        })
    }

    /// Wait until every point of `session` reads its expected value (first reads and data
    /// changes alike).
    #[track_caller]
    fn reads(&mut self, session: SessionId, expected: &[f64]) {
        self.wait(session, |kind| match kind {
            EventKind::Values(frame)
                if frame.readings.len() == expected.len()
                    && frame
                        .readings
                        .iter()
                        .zip(expected)
                        .all(|(reading, want)| (reading.value - want).abs() < 1e-9) =>
            {
                Some(())
            }
            _ => None,
        });
    }

    #[track_caller]
    fn logged(&mut self, session: SessionId, text: &str) {
        self.wait(session, |kind| match kind {
            EventKind::Log(entry) if entry.message.contains(text) => Some(()),
            _ => None,
        });
    }
}

fn client(port: u16, nodes: &[(&str, &str)]) -> OpcuaClientSpec {
    OpcuaClientSpec {
        endpoint: format!("opc.tcp://127.0.0.1:{port}"),
        publishing_ms: 100,
        sampling_ms: 50,
        nodes: nodes
            .iter()
            .map(|(id, name)| OpcuaNode::new(*id, *name))
            .collect(),
        ..OpcuaClientSpec::default()
    }
}

fn open(engine: &vt_engine::EngineHandle, session: SessionId, spec: OpcuaClientSpec) {
    assert!(engine.send(Command::Open {
        session,
        spec: SessionSpec::OpcuaClient(spec),
    }));
}

#[test]
fn nsu_ids_and_browse_paths_read_the_same_nodes_whatever_the_namespace_order() {
    pki_root();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (port_a, port_b) = (free_port(), free_port());
    let server_a = start(&runtime, port_a, false, 21.5);
    let server_b = start(&runtime, port_b, true, 21.5);
    assert_eq!(server_a.namespace_index(), 2);
    assert_eq!(
        server_b.namespace_index(),
        3,
        "the decoy namespace comes first"
    );

    let (engine, receiver) = vt_engine::start().expect("the engine");
    let mut events = Events {
        receiver,
        kept: Vec::new(),
    };
    let portable = [(TEMP_NSU, "Temp"), (SPEED_PATH, "Speed")];

    // Server A: the plant is namespace 2.
    let a = SessionId(1);
    open(&engine, a, client(port_a, &portable));
    // Resolved, then monitored, then connected: the events come in that order.
    events.logged(a, &format!("{TEMP_NSU} is ns=2;s=Plant.Line1.Temp"));
    events.logged(a, &format!("{SPEED_PATH} is ns=2;s=Plant.Line1.Speed"));
    let points = events.points(a);
    events.connected(a);
    let addresses: Vec<&str> = points.iter().map(|point| point.address.as_str()).collect();
    // The points keep the address as given, so a saved connection keeps it too.
    assert_eq!(addresses, [TEMP_NSU, SPEED_PATH]);
    events.reads(a, &[21.5, 1500.0]);

    // Server B: the same addresses become namespace 3 and read the same nodes.
    let b = SessionId(2);
    open(&engine, b, client(port_b, &portable));
    events.logged(b, &format!("{TEMP_NSU} is ns=3;s=Plant.Line1.Temp"));
    events.logged(b, &format!("{SPEED_PATH} is ns=3;s=Plant.Line1.Speed"));
    events.connected(b);
    events.reads(b, &[21.5, 1500.0]);

    // The ns= id stored from server A reads the decoy on server B.
    let stored = SessionId(3);
    open(
        &engine,
        stored,
        client(port_b, &[("ns=2;s=Plant.Line1.Temp", "Temp (ns=2)")]),
    );
    events.connected(stored);
    events.reads(stored, &[-999.0]);

    // Monitoring by address while connected; unknown namespaces and paths are refused clearly.
    assert!(engine.send(Command::Opcua {
        session: b,
        request: OpcuaRequest::Monitor {
            nodes: vec![
                OpcuaNode::new("/3:Plant/3:Line1/3:Count", "Count"),
                OpcuaNode::new("nsu=urn:nope;s=Plant.Line1.Temp", ""),
                OpcuaNode::new("/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Nope", ""),
                OpcuaNode::new("/{urn:voltrus:plant}Plant/Line1", ""),
            ],
        },
    }));
    let outcomes = events.wait(b, |kind| match kind {
        EventKind::Opcua(OpcuaEvent::Monitored(outcomes)) => Some(outcomes.clone()),
        _ => None,
    });
    assert_eq!(outcomes.len(), 4);
    assert_eq!(outcomes[0], ("/3:Plant/3:Line1/3:Count".to_owned(), Ok(())));
    let error = |i: usize| outcomes[i].1.clone().unwrap_err();
    assert!(
        error(1).contains("no namespace “urn:nope”") && error(1).contains(&format!("3 {PLANT}")),
        "{}",
        error(1)
    );
    assert!(error(2).contains("does not lead to a node"), "{}", error(2));
    // A segment without a namespace is namespace 0, where the plant has no Line1.
    assert!(error(3).contains("does not lead to a node"), "{}", error(3));
    events.reads(b, &[21.5, 1500.0, 7.0]);

    // A node's addresses, for the copy actions.
    assert!(engine.send(Command::Opcua {
        session: b,
        request: OpcuaRequest::Addresses {
            node_id: "ns=3;s=Plant.Line1.Temp".into()
        },
    }));
    let found = events.wait(b, |kind| match kind {
        EventKind::Opcua(OpcuaEvent::Addresses { result, .. }) => Some(result.clone()),
        _ => None,
    });
    let found = found.expect("addresses");
    assert_eq!(found.node_id_nsu, TEMP_NSU);
    assert_eq!(found.browse_path, "/3:Plant/3:Line1/3:Temp");
    assert_eq!(
        found.browse_path_nsu,
        "/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Line1/{urn:voltrus:plant}Temp"
    );

    // Reconnect: server A restarts with the decoy first (the plant moves to namespace 3) and a new
    // Temp; session A finds its nodes again by URI and path.
    runtime.block_on(server_a.stop());
    let server_a = start(&runtime, port_a, true, 30.25);
    assert_eq!(server_a.namespace_index(), 3);
    // Either the session is lost, or the stack reconnects by itself and the client sees the new
    // namespace order: both sign in again.
    events.wait(a, |kind| {
        matches!(kind, EventKind::State(SessionState::Reconnecting { .. })).then_some(())
    });
    events.logged(a, &format!("{TEMP_NSU} is ns=3;s=Plant.Line1.Temp"));
    events.connected(a);
    events.reads(a, &[30.25, 1500.0]);

    for session in [a, b, stored] {
        assert!(engine.send(Command::Close { session }));
    }
    runtime.block_on(server_a.stop());
    runtime.block_on(server_b.stop());
}

fn export(port: u16, options: InventoryOptions) -> Result<Inventory, String> {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let cancel = AtomicBool::new(false);
    let mut steps = 0;
    let result = runtime.block_on(inventory::export(
        &client(port, &[]),
        &options,
        &mut |_| steps += 1,
        &cancel,
    ));
    assert!(result.is_err() || steps > 0, "progress was reported");
    result
}

fn row<'a>(inventory: &'a Inventory, node_id: &str) -> &'a inventory::InventoryNode {
    inventory
        .nodes
        .iter()
        .find(|node| node.node_id == node_id)
        .unwrap_or_else(|| panic!("{node_id} is not in the inventory"))
}

#[test]
fn inventories_list_every_node_with_both_address_forms() {
    pki_root();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (port_a, port_b) = (free_port(), free_port());
    let server_a = start(&runtime, port_a, false, 21.5);
    let server_b = start(&runtime, port_b, true, 21.5);

    let a = export(port_a, InventoryOptions::default()).expect("inventory of A");
    let b = export(port_b, InventoryOptions::default()).expect("inventory of B");
    assert_eq!(a.endpoint, format!("opc.tcp://127.0.0.1:{port_a}"));
    assert_eq!(a.root, "i=85");
    assert!(!a.truncated);
    assert_eq!(a.namespaces[2], PLANT);
    assert_eq!(b.namespaces[2], DECOY);
    assert_eq!(b.namespaces[3], PLANT);
    assert!(
        a.exported_at.ends_with('Z') && a.exported_at.starts_with("20"),
        "{}",
        a.exported_at
    );
    // The Server object (namespace 0) is under the Objects folder too.
    assert!(a.nodes.iter().any(|node| node.node_id == "i=2253"));

    let temp = row(&a, "ns=2;s=Plant.Line1.Temp");
    assert_eq!(temp.node_id_nsu, TEMP_NSU);
    assert_eq!(temp.browse_path, "/2:Plant/2:Line1/2:Temp");
    assert_eq!(
        temp.browse_path_nsu,
        "/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Line1/{urn:voltrus:plant}Temp"
    );
    assert_eq!(temp.browse_name, "2:Temp");
    assert_eq!(temp.display_name, "Temp");
    assert_eq!(temp.node_class, "Variable");
    assert_eq!(temp.data_type, "Double");
    assert_eq!(temp.reference_type, "HasComponent");
    assert_eq!(temp.access_level, Some(3));
    assert_eq!(temp.access, "CurrentRead|CurrentWrite");
    assert_eq!(temp.namespace_uri, PLANT);
    assert_eq!(temp.parent_node_id, "ns=2;s=Plant.Line1");
    assert_eq!(temp.depth, 3);
    let speed = row(&a, "ns=2;s=Plant.Line1.Speed");
    assert_eq!(speed.access, "CurrentRead");
    let folder = row(&a, "ns=2;s=Plant");
    assert_eq!(folder.reference_type, "Organizes");
    assert_eq!(folder.node_class, "Object");
    assert!(folder.data_type.is_empty() && folder.access_level.is_none());

    // On B the ns= forms differ, the nsu= forms and URI paths do not.
    let temp_b = row(&b, "ns=3;s=Plant.Line1.Temp");
    assert_eq!(temp_b.browse_path, "/3:Plant/3:Line1/3:Temp");
    assert_eq!(temp_b.node_id_nsu, temp.node_id_nsu);
    assert_eq!(temp_b.browse_path_nsu, temp.browse_path_nsu);
    let decoy = row(&b, "ns=2;s=Plant.Line1.Temp");
    assert_eq!(decoy.display_name, "NotTemp");

    // A data type a server defines is named by its browse name: the data types live under Types,
    // so they are not listed, but EURange-style properties' types are built-in; every variable has
    // a type.
    assert!(
        a.nodes
            .iter()
            .filter(|n| n.node_class == "Variable")
            .all(|n| !n.data_type.is_empty())
    );

    // CSV and JSON files, read back offline.
    let dir = tempfile::tempdir().unwrap();
    for format in [InventoryFormat::Csv, InventoryFormat::Json] {
        let path = dir.path().join(format!("plant.{}", format.extension()));
        inventory::write(&a, &path, inventory::format_of(&path)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        match format {
            InventoryFormat::Csv => {
                assert!(text.starts_with("node_id,node_id_nsu,browse_path,browse_path_nsu,"));
                assert_eq!(text.lines().count(), a.nodes.len() + 1);
            }
            InventoryFormat::Json => {
                let json: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(json["format"], "voltrus-opcua-inventory");
                assert_eq!(json["namespaces"][2], PLANT);
                assert_eq!(json["endpoint"], a.endpoint);
                assert_eq!(json["nodes"].as_array().unwrap().len(), a.nodes.len());
            }
        }
        let back = inventory::open(&path).unwrap();
        assert_eq!(back.nodes, a.nodes, "{format:?}");
        // The offline tree: Objects › Plant › Line1 › Temp, Speed, Count.
        let children = back.children();
        // Servers list references in any order.
        let names = |parent: &str| -> Vec<&str> {
            let mut names: Vec<&str> = children[parent]
                .iter()
                .map(|&i| back.nodes[i].display_name.as_str())
                .collect();
            names.sort_unstable();
            names
        };
        assert!(names("i=85").contains(&"Plant"));
        assert_eq!(names("ns=2;s=Plant"), ["Line1"]);
        assert_eq!(names("ns=2;s=Plant.Line1"), ["Count", "Speed", "Temp"]);
        // No partial file is left beside it.
        assert!(
            !dir.path()
                .join(format!(".plant.{}.partial", format.extension()))
                .exists()
        );
    }

    runtime.block_on(server_a.stop());
    runtime.block_on(server_b.stop());
}

#[test]
fn inventory_limits_roots_and_cancelling() {
    pki_root();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let port = free_port();
    let server = start(&runtime, port, false, 21.5);

    // One level: only the Objects folder's children.
    let shallow = export(
        port,
        InventoryOptions {
            max_depth: 1,
            ..InventoryOptions::default()
        },
    )
    .unwrap();
    assert!(shallow.nodes.iter().all(|node| node.depth == 1));
    assert!(
        shallow
            .nodes
            .iter()
            .any(|node| node.node_id == "ns=2;s=Plant")
    );
    assert!(
        !shallow
            .nodes
            .iter()
            .any(|node| node.node_id == "ns=2;s=Plant.Line1")
    );

    // Three nodes at most: cut short, and it says so.
    let few = export(
        port,
        InventoryOptions {
            max_nodes: 3,
            ..InventoryOptions::default()
        },
    )
    .unwrap();
    assert_eq!(few.nodes.len(), 3);
    assert!(few.truncated);
    assert_eq!(few.max_nodes, 3);

    // From another root, by browse path: paths still start at the Objects folder.
    let line = export(
        port,
        InventoryOptions {
            root: "/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Line1".into(),
            ..InventoryOptions::default()
        },
    )
    .unwrap();
    assert_eq!(line.root, "ns=2;s=Plant.Line1");
    assert_eq!(line.root_path, "/2:Plant/2:Line1");
    let temp = row(&line, "ns=2;s=Plant.Line1.Temp");
    assert_eq!(temp.browse_path, "/2:Plant/2:Line1/2:Temp");
    assert_eq!(temp.depth, 1);
    assert!(
        line.nodes
            .iter()
            .all(|node| !node.node_id.contains("Server"))
    );
    let unknown = export(
        port,
        InventoryOptions {
            root: "nsu=urn:nope;s=X".into(),
            ..InventoryOptions::default()
        },
    );
    assert!(unknown.unwrap_err().contains("urn:nope"));

    // A set cancel flag stops the walk before it starts.
    let cancel = AtomicBool::new(true);
    let cancelled = runtime.block_on(inventory::export(
        &client(port, &[]),
        &InventoryOptions::default(),
        &mut |_| {},
        &cancel,
    ));
    assert_eq!(cancelled.unwrap_err(), "Cancelled");

    // Through the engine, as the app runs it: progress, the file, and Close stopping one.
    let (engine, receiver) = vt_engine::start().expect("the engine");
    let mut events = Events {
        receiver,
        kept: Vec::new(),
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plant.json");
    let job = SessionId(10);
    assert!(engine.send(Command::OpcuaInventory {
        session: job,
        spec: OpcuaInventorySpec {
            client: client(port, &[]),
            root: String::new(),
            max_depth: 16,
            max_nodes: 50_000,
            path: path.display().to_string(),
        },
    }));
    events.wait(job, |kind| match kind {
        EventKind::OpcuaInventory(OpcuaInventoryEvent::Progress { nodes, .. }) if *nodes > 0 => {
            Some(())
        }
        _ => None,
    });
    let done = events.wait(job, |kind| match kind {
        EventKind::OpcuaInventory(OpcuaInventoryEvent::Done { result, cancelled }) => {
            Some((result.clone(), *cancelled))
        }
        _ => None,
    });
    let written = done.0.expect("written");
    assert!(!done.1);
    assert_eq!(written.path, path.display().to_string());
    assert_eq!(
        inventory::open(&path).unwrap().nodes.len(),
        written.nodes as usize
    );

    let stopped = dir.path().join("stopped.csv");
    let job = SessionId(11);
    assert!(engine.send(Command::OpcuaInventory {
        session: job,
        spec: OpcuaInventorySpec {
            client: client(port, &[]),
            root: String::new(),
            max_depth: 16,
            max_nodes: 50_000,
            path: stopped.display().to_string(),
        },
    }));
    assert!(engine.send(Command::Close { session: job }));
    let done = events.wait(job, |kind| match kind {
        EventKind::OpcuaInventory(OpcuaInventoryEvent::Done { result, cancelled }) => {
            Some((result.clone(), *cancelled))
        }
        _ => None,
    });
    assert!(done.1, "cancelled: {done:?}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!stopped.exists(), "a cancelled export writes no file");

    runtime.block_on(server.stop());
}
