//! A first-time user against a server set up the way Prosys OPC UA Simulation Server is by
//! default: endpoints under /OPCUA/SimulationServer advertised with the server's computer name
//! (which this machine cannot resolve), a certificate that names only that computer, unknown
//! client certificates rejected until someone trusts them, anonymous and user-name logins, and
//! the signals inside a Simulation folder.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{Duration, Instant};

use mt_opcua::{OpcUaConfig, OpcUaProtocolClient, pki};
use opcua::crypto::{CertificateStore, SecurityPolicy, X509Data};
use opcua::server::address_space::{AccessLevel, ObjectBuilder, VariableBuilder};
use opcua::server::diagnostics::NamespaceMetadata;
use opcua::server::node_manager::memory::{InMemoryNodeManagerBuilder, SimpleNodeManager, SimpleNodeManagerBuilder};
use opcua::server::{ANONYMOUS_USER_TOKEN_ID, ServerBuilder, ServerHandle, ServerUserToken};
use opcua::types::{DataTypeId, MessageSecurityMode, NodeId, ObjectId, Variant, VariableTypeId};

const HOST: &str = "prosys-vm.invalid";
const PATH: &str = "/OPCUA/SimulationServer";
const APP_URI: &str = "urn:prosys-vm.invalid:OPCUA:SimulationServer";
const NAMESPACE: &str = "http://www.prosysopc.com/OPCUA/SimulationNodes/";
const BIG: usize = 1500;

static PKI: Once = Once::new();

fn pki_root() -> PathBuf {
    std::env::temp_dir().join(format!("mt-opcua-prosys-like-{}", std::process::id()))
}

fn init_pki() {
    PKI.call_once(|| {
        let _ = std::fs::remove_dir_all(pki_root());
        pki::set_root(pki_root());
    });
}

fn server_pki(port: u16) -> PathBuf {
    pki_root().join(format!("prosys-{port}"))
}

/// A server certificate that names only the server's computer, like Prosys's.
fn computer_certificate(pki: &Path) {
    let data = X509Data {
        key_size: 2048,
        common_name: format!("SimulationServer@{HOST}"),
        organization: "Prosys-like".into(),
        organizational_unit: String::new(),
        country: "FI".into(),
        state: String::new(),
        alt_host_names: X509Data::alt_host_names(APP_URI, Some(vec![HOST.into()]), false, false, false),
        certificate_duration_days: 365,
    };
    CertificateStore::create_certificate_and_key(
        &data,
        true,
        &pki.join("own").join("cert.der"),
        &pki.join("private").join("private.pem"),
    )
    .expect("server certificate");
}

struct Server {
    handle: ServerHandle,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.handle.cancel();
    }
}

async fn start_server(anonymous: bool) -> Server {
    init_pki();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let pki = server_pki(port);
    computer_certificate(&pki);

    let mut tokens = vec!["prosys"];
    if anonymous {
        tokens.push(ANONYMOUS_USER_TOKEN_ID);
    }
    let mut builder = ServerBuilder::new()
        .application_name("SimulationServer")
        .application_uri(APP_URI)
        .create_sample_keypair(false)
        .pki_dir(&pki)
        .host(HOST)
        .port(port)
        .trust_client_certs(false)
        .discovery_urls(vec![format!("opc.tcp://{HOST}:{port}{PATH}")])
        .add_user_token("prosys", ServerUserToken::user_pass("prosys", "simulation"));
    for (id, policy, mode) in [
        ("none", SecurityPolicy::None, MessageSecurityMode::None),
        ("sign", SecurityPolicy::Basic256Sha256, MessageSecurityMode::Sign),
        ("encrypt", SecurityPolicy::Basic256Sha256, MessageSecurityMode::SignAndEncrypt),
    ] {
        builder = builder.add_endpoint(id, (PATH, policy, mode, tokens.as_slice()));
    }
    let (server, handle) = builder
        .with_node_manager(InMemoryNodeManagerBuilder::new(SimpleNodeManagerBuilder::new(
            NamespaceMetadata { namespace_uri: NAMESPACE.to_owned(), ..Default::default() },
            "sim",
        )))
        .build()
        .expect("server build");
    let manager = handle.node_managers().get_by_name::<SimpleNodeManager>("sim").unwrap();
    let ns = handle.get_namespace_index(NAMESPACE).unwrap();
    {
        let address_space = manager.address_space().clone();
        let mut space = address_space.write();
        let objects: NodeId = ObjectId::ObjectsFolder.into();
        let variable = |id: &NodeId, name: &str, parent: &NodeId, value: f64| {
            VariableBuilder::new(id, name, name)
                .data_type(DataTypeId::Double)
                .value(Variant::Double(value))
                .access_level(AccessLevel::CURRENT_READ)
                .user_access_level(AccessLevel::CURRENT_READ)
                .component_of(parent.clone())
                .has_type_definition(VariableTypeId::BaseDataVariableType)
        };
        let simulation = NodeId::new(ns, "Simulation");
        ObjectBuilder::new(&simulation, "Simulation", "Simulation").is_folder().organized_by(objects.clone()).insert(&mut *space);
        for (i, name) in ["Counter", "Random", "Sawtooth", "Sinusoid", "Square", "Triangle"].iter().enumerate() {
            variable(&NodeId::new(ns, 1001 + i as u32), name, &simulation, i as f64).insert(&mut *space);
        }
        let big = NodeId::new(ns, "MyBigNodeManager");
        ObjectBuilder::new(&big, "MyBigNodeManager", "MyBigNodeManager").is_folder().organized_by(objects).insert(&mut *space);
        for i in 0..BIG {
            variable(&NodeId::new(ns, format!("Big/Tag{i}")), &format!("Tag{i}"), &big, i as f64).insert(&mut *space);
        }
    }
    tokio::spawn(server.run_with(tokio::net::TcpListener::from_std(listener).unwrap()));
    Server { handle, port }
}

fn config(url: String, policy: &str, mode: &str, user: Option<(&str, &str)>) -> OpcUaConfig {
    OpcUaConfig {
        endpoint_url: url,
        security_policy: policy.into(),
        security_mode: mode.into(),
        username: user.map(|(u, _)| u.to_string()),
        password: user.map(|(_, p)| p.to_string()),
        poll_interval_ms: 1000,
    }
}

/// Move what the server rejected into its trusted folder: what "Trust" in Prosys's Certificates
/// tab does.
fn trust_rejected(port: u16) {
    let pki = server_pki(port);
    let trusted = pki.join("trusted");
    std::fs::create_dir_all(&trusted).unwrap();
    // The server may write the rejected certificate a moment after it answers the client.
    let rejected = pki.join("rejected");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::fs::read_dir(&rejected).map_or(true, |mut d| d.next().is_none()) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for entry in std::fs::read_dir(pki.join("rejected")).unwrap().flatten() {
        std::fs::rename(entry.path(), trusted.join(entry.file_name())).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_typed_address_works_without_the_path_and_finds_nested_and_big_folders() {
    let server = start_server(true).await;

    // Discovery hands back endpoints at the address the user typed, not the server's own name.
    let endpoints = OpcUaProtocolClient::get_endpoints(&format!("opc.tcp://127.0.0.1:{}{PATH}", server.port)).await.unwrap();
    assert!(!endpoints.is_empty());
    for e in &endpoints {
        assert_eq!(e.url, format!("opc.tcp://127.0.0.1:{}{PATH}", server.port));
        assert_eq!(e.advertised_url, format!("opc.tcp://{HOST}:{}{PATH}", server.port));
    }

    // async-opcua's server, unlike Prosys and node-opcua, refuses a Hello without its path, so
    // this server is reached at its full URL (the path-less case is a unit test).
    let mut client = OpcUaProtocolClient::new();
    client.connect(config(format!("opc.tcp://localhost:{}{PATH}", server.port), "None", "None", None)).await.unwrap();

    // The signals are inside folders, not directly under Objects.
    let nodes = client.browse_nodes().await.unwrap();
    assert!(nodes.iter().any(|n| n.name == "Simulation/Counter"), "{:?}", nodes.iter().take(10).collect::<Vec<_>>());
    assert_eq!(nodes.len(), 6 + BIG);
    assert!(!nodes.iter().any(|n| n.node_id.starts_with("i=")), "standard nodes left out");

    // A folder with more children than the server sends in one Browse response.
    let big = nodes.iter().find(|n| n.name == "MyBigNodeManager/Tag0").unwrap();
    let parent = big.node_id.replace("Big/Tag0", "MyBigNodeManager");
    let children = client.browse_children(&parent).await.unwrap();
    assert_eq!(children.len(), BIG);
    assert!(children.iter().all(|c| c.data_type == "Double"));
    client.disconnect().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rejected_certificate_is_explained_at_once_and_works_once_trusted() {
    let server = start_server(true).await;
    let url = format!("opc.tcp://127.0.0.1:{}{PATH}", server.port);

    // The client's key is made first (slow in a debug build): the wait measured is the server's.
    OpcUaProtocolClient::prepare_certificate().await.unwrap();
    let started = Instant::now();
    let mut client = OpcUaProtocolClient::new();
    let err = client.connect(config(url.clone(), "Basic256Sha256", "SignAndEncrypt", None)).await.unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5), "took {:?}: {err}", started.elapsed());
    assert!(err.contains("rejected this app's certificate"), "{err}");
    assert!(err.contains("OPC UA Explorer Client"), "{err}");

    trust_rejected(server.port);
    // Reached by IP although the server's certificate names only its computer.
    let mut client = OpcUaProtocolClient::new();
    client.connect(config(url.clone(), "Basic256Sha256", "SignAndEncrypt", None)).await.unwrap();
    assert!(client.read_namespaces().await.unwrap().iter().any(|n| n.uri == NAMESPACE));
    client.disconnect().unwrap();

    let mut client = OpcUaProtocolClient::new();
    client.connect(config(url, "Basic256Sha256", "Sign", Some(("prosys", "simulation")))).await.unwrap();
    client.disconnect().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_logins_are_explained_at_once() {
    let server = start_server(false).await;
    let url = format!("opc.tcp://127.0.0.1:{}{PATH}", server.port);

    let err = OpcUaProtocolClient::new().connect(config(url.clone(), "None", "None", None)).await.unwrap_err();
    assert!(err.contains("does not allow anonymous"), "{err}");

    OpcUaProtocolClient::prepare_certificate().await.unwrap();
    let started = Instant::now();
    let err = OpcUaProtocolClient::new()
        .connect(config(url.clone(), "None", "None", Some(("prosys", "wrong"))))
        .await
        .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5), "took {:?}: {err}", started.elapsed());
    assert!(err.contains("user name or password"), "{err}");

    let mut client = OpcUaProtocolClient::new();
    client.connect(config(url, "None", "None", Some(("prosys", "simulation")))).await.unwrap();
    client.disconnect().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_servers_own_name_is_explained() {
    let server = start_server(true).await;
    let err = OpcUaProtocolClient::new()
        .connect(config(format!("opc.tcp://{HOST}:{}{PATH}", server.port), "None", "None", None))
        .await
        .unwrap_err();
    assert!(err.contains("cannot resolve the host name"), "{err}");
    let err = OpcUaProtocolClient::new()
        .connect(config(format!("opc.tcp://127.0.0.1:{}{PATH}", server.port), "None", "Sign", None))
        .await
        .unwrap_err();
    assert!(err.contains("Basic256Sha256 / SignAndEncrypt"), "{err}");
}
