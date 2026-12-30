//! The public OPC UA server. It listens on loopback only; the public port is the admission proxy
//! in main.rs (per-address caps), so endpoint URLs carry the public host name and port.
//!
//! Address space (namespace `urn:voltrus:demo`, index printed at start, normally 2):
//! - `WTP` (object) with one folder per plant area; each tag `WTP.<key>`, read-only, Double or
//!   Boolean, analog tags with EURange and EngineeringUnits.
//! - `Status.Heartbeat` (UInt32), `Status.SandboxResetIn` (UInt32, s), `Status.PlantLive` (Boolean).
//! - `Sandbox` (object): `Sandbox.Setpoint` (Double), `Sandbox.Enabled` (Boolean),
//!   `Sandbox.Counter` (Int32), `Sandbox.Text` (String), writable by anyone and reset every
//!   sandbox period; methods `Sandbox.Add(a, b) -> sum` and `Sandbox.Reset()`.
//! - Events: a BaseEventType on the Server object each time intake pump P-101B trips or clears.
//! - `Alarms` (folder, event notifier): Alarms & Conditions, see opcua_ac.rs. The tags listed in
//!   `opcua_ac::HISTORIZED` are historized (AccessLevel HistoryRead, Historizing true).

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use opcua::crypto::SecurityPolicy;
use opcua::nodes::{BaseEventType, Event};
use opcua::server::address_space::{
    AccessLevel, MethodBuilder, NodeType, ObjectBuilder, VariableBuilder,
};
use opcua::server::diagnostics::{DiagnosticsNodeManagerBuilder, NamespaceMetadata};
use opcua::server::node_manager::memory::{
    CoreNodeManagerBuilder, InMemoryNodeManagerBuilder, SimpleNodeManager, SimpleNodeManagerBuilder,
};
use opcua::server::{ANONYMOUS_USER_TOKEN_ID, ServerBuilder, ServerHandle, ServerUserToken};
use opcua::types::{
    Argument, AttributeId, ByteString, DataTypeId, DataValue, DateTime, EUInformation,
    ExtensionObject, LocalizedText, MessageSecurityMode, NodeId, ObjectId, ObjectTypeId,
    QualifiedName, Range, StatusCode, UAString, VariableTypeId, Variant,
};

use crate::opcua_ac::{self, Ext, Role, WrapBuilder};
use crate::plant::{self, AREAS, Shared, TAGS};

pub const NAMESPACE: &str = "urn:voltrus:demo";
const USER_TOKEN: &str = "demo-user";

pub struct Config {
    pub public_host: String,
    pub public_port: u16,
    pub pki: PathBuf,
    pub user: (String, String),
}

pub struct Opcua {
    handle: ServerHandle,
    manager: Arc<SimpleNodeManager>,
    ns: u16,
    ext: Arc<Ext>,
}

type MakeValue = fn() -> Variant;

const SANDBOX_DEFAULTS: [(&str, MakeValue); 4] = [
    ("Sandbox.Setpoint", || Variant::Double(50.0)),
    ("Sandbox.Enabled", || Variant::Boolean(false)),
    ("Sandbox.Counter", || Variant::Int32(0)),
    ("Sandbox.Text", || {
        Variant::String(UAString::from("hello from Voltrus"))
    }),
];

pub async fn start(cfg: Config, listener: tokio::net::TcpListener) -> Result<Arc<Opcua>> {
    let url = format!("opc.tcp://{}:{}/", cfg.public_host, cfg.public_port);
    let mut builder = ServerBuilder::new()
        .application_name("Voltrus public OPC UA test server")
        .application_uri("urn:voltrus:demo:opcua")
        .product_uri("urn:voltrus:demo")
        .create_sample_keypair(true)
        .pki_dir(&cfg.pki)
        .host(cfg.public_host.as_str())
        .port(cfg.public_port)
        // Any client certificate is accepted (it is a public test server); main.rs clears the
        // trusted folder on a timer so it cannot grow.
        .trust_client_certs(true)
        .discovery_urls(vec![url.clone()])
        .add_user_token(
            USER_TOKEN,
            ServerUserToken::user_pass(cfg.user.0.as_str(), cfg.user.1.as_str()),
        )
        .diagnostics_enabled(false)
        .max_sessions(40)
        .max_session_timeout_ms(10 * 60 * 1000)
        .max_message_size(1 << 20)
        .max_chunk_count(64)
        .max_string_length(4096)
        .max_array_length(1000)
        .max_byte_string_length(16 * 1024)
        .max_browse_continuation_points(20);
    // Never registers with a discovery server: it makes no outbound connections.
    builder.config_mut().discovery_server_url = None;
    {
        let limits = builder.limits_mut();
        limits.subscriptions.max_subscriptions_per_session = 4;
        limits.subscriptions.max_monitored_items_per_sub = 200;
        limits.subscriptions.min_sampling_interval_ms = 250.0;
        limits.subscriptions.min_publishing_interval_ms = 250.0;
        limits.subscriptions.max_queued_notifications = 1000;
        limits.subscriptions.max_monitored_item_queue_size = 20;
        limits.operational.max_nodes_per_read = 500;
        limits.operational.max_nodes_per_write = 20;
        limits.operational.max_nodes_per_browse = 200;
        limits.operational.max_monitored_items_per_call = 200;
        limits.operational.max_nodes_per_history_read_data = 20;
        limits.operational.max_nodes_per_history_read_events = 4;
        limits.operational.max_nodes_per_history_update = 0;
        limits.max_history_continuation_points = 10;
    }
    let tokens = [ANONYMOUS_USER_TOKEN_ID, USER_TOKEN];
    let endpoints = [
        ("none", SecurityPolicy::None, MessageSecurityMode::None),
        (
            "basic256sha256_sign",
            SecurityPolicy::Basic256Sha256,
            MessageSecurityMode::Sign,
        ),
        (
            "basic256sha256_sign_encrypt",
            SecurityPolicy::Basic256Sha256,
            MessageSecurityMode::SignAndEncrypt,
        ),
        (
            "aes256sha256rsapss_sign_encrypt",
            SecurityPolicy::Aes256Sha256RsaPss,
            MessageSecurityMode::SignAndEncrypt,
        ),
    ];
    for (id, policy, mode) in endpoints {
        builder = builder.add_endpoint(id, ("/", policy, mode, &tokens[..]));
    }
    // The core node manager is wrapped to answer the condition methods (ConditionRefresh,
    // Acknowledge, ...) and event history on the Server object; the demo one for history reads.
    let ext = Ext::new();
    let demo_out = Arc::new(std::sync::OnceLock::new());
    let (server, handle) = builder
        .without_node_managers()
        .with_node_manager(WrapBuilder {
            inner: Box::new(InMemoryNodeManagerBuilder::new(CoreNodeManagerBuilder)),
            ext: ext.clone(),
            role: Role::Core,
            out: Arc::new(std::sync::OnceLock::new()),
        })
        .with_node_manager(DiagnosticsNodeManagerBuilder)
        .with_node_manager(WrapBuilder {
            inner: Box::new(InMemoryNodeManagerBuilder::new(
                SimpleNodeManagerBuilder::new(
                    NamespaceMetadata {
                        namespace_uri: NAMESPACE.to_owned(),
                        ..Default::default()
                    },
                    "demo",
                ),
            )),
            ext: ext.clone(),
            role: Role::Demo,
            out: demo_out.clone(),
        })
        .build()
        .map_err(|e| anyhow!("cannot build the OPC UA server: {e}"))?;
    let manager: Arc<SimpleNodeManager> = demo_out
        .get()
        .cloned()
        .and_then(|m| m.into_any_arc().downcast::<SimpleNodeManager>().ok())
        .ok_or_else(|| anyhow!("no node manager"))?;
    let ns = handle
        .get_namespace_index(NAMESPACE)
        .ok_or_else(|| anyhow!("no demo namespace"))?;

    build_address_space(&manager, ns, &ext);
    let add_id = NodeId::new(ns, "Sandbox.Add");
    manager
        .inner()
        .add_method_callback(add_id, |inputs: &[Variant]| {
            let number = |v: Option<&Variant>| match v {
                Some(Variant::Double(x)) => Ok(*x),
                Some(Variant::Float(x)) => Ok(*x as f64),
                Some(Variant::Int32(x)) => Ok(*x as f64),
                _ => Err(StatusCode::BadInvalidArgument),
            };
            if inputs.len() != 2 {
                return Err(StatusCode::BadArgumentsMissing);
            }
            Ok(vec![Variant::Double(
                number(inputs.first())? + number(inputs.get(1))?,
            )])
        });
    let opcua = Arc::new(Opcua {
        handle: handle.clone(),
        manager: manager.clone(),
        ns,
        ext,
    });
    {
        let o = opcua.clone();
        manager.inner().add_method_callback(
            NodeId::new(ns, "Sandbox.Reset"),
            move |_inputs: &[Variant]| {
                o.reset_sandbox();
                Ok(vec![])
            },
        );
    }

    tracing::info!("OPC UA: {url} (namespace {NAMESPACE} is ns={ns})");
    tokio::spawn(async move {
        if let Err(e) = server.run_with(listener).await {
            tracing::error!("OPC UA server stopped: {e}");
        }
    });
    Ok(opcua)
}

fn read_only() -> AccessLevel {
    AccessLevel::CURRENT_READ
}

fn read_write() -> AccessLevel {
    AccessLevel::CURRENT_READ | AccessLevel::CURRENT_WRITE
}

fn build_address_space(manager: &SimpleNodeManager, ns: u16, ext: &Ext) {
    let address_space = manager.address_space().clone();
    let mut space = address_space.write();
    let objects: NodeId = ObjectId::ObjectsFolder.into();
    let id = |key: &str| NodeId::new(ns, key);
    let name = |n: &str| QualifiedName::new(ns, n);

    let wtp = id("WTP");
    ObjectBuilder::new(&wtp, name("WaterTreatmentPlant"), "Water Treatment Plant")
        .description("Live values from the Voltrus demo plant (read-only)")
        .has_type_definition(ObjectTypeId::BaseObjectType)
        .organized_by(objects.clone())
        .insert(&mut *space);
    for area in AREAS {
        let area_id = id(&format!("WTP.{area}"));
        ObjectBuilder::new(&area_id, name(area), *area)
            .is_folder()
            .component_of(wtp.clone())
            .insert(&mut *space);
        for tag in TAGS.iter().filter(|t| t.area == *area) {
            let tag_id = id(&format!("WTP.{}", tag.key));
            let (data_type, value) = if tag.digital {
                (DataTypeId::Boolean, Variant::Boolean(false))
            } else {
                (DataTypeId::Double, Variant::Double(0.0))
            };
            let historized = opcua_ac::HISTORIZED.contains(&tag.key);
            let access = if historized {
                read_only() | AccessLevel::HISTORY_READ
            } else {
                read_only()
            };
            VariableBuilder::new(&tag_id, name(tag.key), tag.name)
                .description(tag.name)
                .data_type(data_type)
                .value(value)
                .access_level(access)
                .user_access_level(access)
                .historizing(historized)
                .minimum_sampling_interval(1000.0)
                .has_type_definition(if tag.digital {
                    VariableTypeId::BaseDataVariableType
                } else {
                    VariableTypeId::AnalogItemType
                })
                .organized_by(area_id.clone())
                .insert(&mut *space);
            if !tag.digital {
                VariableBuilder::new(
                    &id(&format!("WTP.{}.EURange", tag.key)),
                    "EURange",
                    "EURange",
                )
                .property_of(tag_id.clone())
                .has_type_definition(VariableTypeId::PropertyType)
                .data_type(DataTypeId::Range)
                .value(Variant::from(ExtensionObject::from_message(Range {
                    low: tag.lo,
                    high: tag.hi,
                })))
                .insert(&mut *space);
            }
            if !tag.unit.is_empty() {
                VariableBuilder::new(
                    &id(&format!("WTP.{}.EngineeringUnits", tag.key)),
                    "EngineeringUnits",
                    "EngineeringUnits",
                )
                .property_of(tag_id.clone())
                .has_type_definition(VariableTypeId::PropertyType)
                .data_type(DataTypeId::EUInformation)
                .value(Variant::from(ExtensionObject::from_message(
                    EUInformation {
                        namespace_uri: UAString::from(
                            "http://www.opcfoundation.org/UA/units/un/cefact",
                        ),
                        unit_id: -1,
                        display_name: LocalizedText::new("", tag.unit),
                        description: LocalizedText::new("", tag.unit),
                    },
                )))
                .insert(&mut *space);
            }
        }
    }

    let status = id("Status");
    ObjectBuilder::new(&status, name("Status"), "Status")
        .is_folder()
        .organized_by(objects.clone())
        .insert(&mut *space);
    for (key, display, data_type, value) in [
        (
            "Status.Heartbeat",
            "Heartbeat",
            DataTypeId::UInt32,
            Variant::UInt32(0),
        ),
        (
            "Status.SandboxResetIn",
            "SandboxResetIn",
            DataTypeId::UInt32,
            Variant::UInt32(0),
        ),
        (
            "Status.PlantLive",
            "PlantLive",
            DataTypeId::Boolean,
            Variant::Boolean(false),
        ),
    ] {
        VariableBuilder::new(&id(key), name(display), display)
            .data_type(data_type)
            .value(value)
            .access_level(read_only())
            .user_access_level(read_only())
            .organized_by(status.clone())
            .insert(&mut *space);
    }

    let sandbox = id("Sandbox");
    ObjectBuilder::new(&sandbox, name("Sandbox"), "Sandbox")
        .description("Writable by anyone; reset every few minutes")
        .has_type_definition(ObjectTypeId::BaseObjectType)
        .organized_by(objects)
        .insert(&mut *space);
    for (key, make) in SANDBOX_DEFAULTS {
        let display = key.trim_start_matches("Sandbox.");
        let value = make();
        let data_type = match value {
            Variant::Double(_) => DataTypeId::Double,
            Variant::Boolean(_) => DataTypeId::Boolean,
            Variant::Int32(_) => DataTypeId::Int32,
            _ => DataTypeId::String,
        };
        VariableBuilder::new(&id(key), name(display), display)
            .data_type(data_type)
            .value(value)
            .access_level(read_write())
            .user_access_level(read_write())
            .component_of(sandbox.clone())
            .insert(&mut *space);
    }
    let arg = |n: &str, d: &str| Argument {
        name: UAString::from(n),
        data_type: DataTypeId::Double.into(),
        value_rank: -1,
        array_dimensions: None,
        description: LocalizedText::new("", d),
    };
    MethodBuilder::new(&id("Sandbox.Add"), name("Add"), "Add")
        .description("Returns a + b")
        .component_of(sandbox.clone())
        .executable(true)
        .user_executable(true)
        .input_args(
            &mut *space,
            &id("Sandbox.Add.InputArguments"),
            &[arg("a", "First number"), arg("b", "Second number")],
        )
        .output_args(
            &mut *space,
            &id("Sandbox.Add.OutputArguments"),
            &[arg("sum", "a + b")],
        )
        .insert(&mut *space);
    MethodBuilder::new(&id("Sandbox.Reset"), name("Reset"), "Reset")
        .description("Puts the sandbox variables back to their defaults")
        .component_of(sandbox)
        .executable(true)
        .user_executable(true)
        .insert(&mut *space);

    opcua_ac::add_nodes(ext, &mut space, ns);
}

impl Opcua {
    /// Set values and tell subscriptions. The address space lock is released before notifying
    /// (the stack's own set_values notifies while holding it).
    fn set(&self, updates: Vec<(NodeId, Variant)>) {
        let now = DateTime::now();
        let values: Vec<(NodeId, DataValue)> = updates
            .into_iter()
            .map(|(id, v)| {
                (
                    id,
                    DataValue {
                        value: Some(v),
                        status: Some(StatusCode::Good),
                        source_timestamp: Some(now),
                        server_timestamp: Some(now),
                        ..Default::default()
                    },
                )
            })
            .collect();
        {
            let address_space = self.manager.address_space().clone();
            let mut space = address_space.write();
            for (id, value) in &values {
                if let Some(NodeType::Variable(variable)) = space.find_mut(id) {
                    variable.set_data_value(value.clone());
                }
            }
        }
        self.handle.subscriptions().notify_data_change(
            values
                .iter()
                .map(|(id, value)| (value.clone(), id, AttributeId::Value)),
        );
    }

    pub fn update(&self, plant: &Shared, reset_period: u64) {
        let (values, live, heartbeat) = {
            let s = plant.read().unwrap();
            (s.values, s.live, s.heartbeat)
        };
        let mut updates: Vec<(NodeId, Variant)> = TAGS
            .iter()
            .zip(values)
            .map(|(tag, v)| {
                let value = if tag.digital {
                    Variant::Boolean(v >= 0.5)
                } else {
                    Variant::Double(v as f64)
                };
                (NodeId::new(self.ns, format!("WTP.{}", tag.key)), value)
            })
            .collect();
        updates.push((
            NodeId::new(self.ns, "Status.Heartbeat"),
            Variant::UInt32(heartbeat),
        ));
        updates.push((
            NodeId::new(self.ns, "Status.SandboxResetIn"),
            Variant::UInt32(plant::reset_in(reset_period) as u32),
        ));
        updates.push((
            NodeId::new(self.ns, "Status.PlantLive"),
            Variant::Boolean(live),
        ));
        self.ext.sample(&values);
        updates.extend(self.ext.evaluate(&values, self.handle.subscriptions()));
        self.set(updates);
    }

    pub fn reset_sandbox(&self) {
        self.set(
            SANDBOX_DEFAULTS
                .iter()
                .map(|(k, make)| (NodeId::new(self.ns, *k), make()))
                .collect(),
        );
    }

    /// A BaseEventType on the Server object (where clients usually subscribe to events).
    pub fn raise(&self, source_key: &str, source_name: &str, message: &str, severity: u16) {
        let mut id = [0u8; 16];
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        id.copy_from_slice(&nanos.to_be_bytes());
        let mut event = BaseEventType::new_now(
            ObjectTypeId::BaseEventType,
            ByteString::from(id.to_vec()),
            message,
        )
        .set_source_node(NodeId::new(self.ns, source_key))
        .set_source_name(UAString::from(source_name));
        event.severity = severity;
        let server: NodeId = ObjectId::Server.into();
        self.handle
            .subscriptions()
            .notify_events([(&event as &dyn Event, &server)].into_iter());
    }
}
