//! An in-process OPC UA server for a described plant: folders and objects holding variables (with
//! engineering units and ranges) and methods, anonymous, user-name and X.509 users, and None,
//! Basic256Sha256 and Aes256Sha256RsaPss endpoints. Values are set through the node manager, so
//! subscriptions see every change; writes from clients land in the address space, where
//! [`PlantServer::value`] reads them back.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use opcua::crypto::SecurityPolicy;
use opcua::server::address_space::{
    AccessLevel, AddressSpace, MethodBuilder, NodeType, ObjectBuilder, VariableBuilder,
};
use opcua::server::diagnostics::NamespaceMetadata;
use opcua::server::node_manager::memory::{
    InMemoryNodeManagerBuilder, SimpleNodeManager, SimpleNodeManagerBuilder,
};
use opcua::server::{ANONYMOUS_USER_TOKEN_ID, ServerBuilder, ServerHandle, ServerUserToken};
use opcua::types::{
    Argument, AttributeId, DataEncoding, DataTypeId, DataValue, DateTime, EUInformation,
    ExtensionObject, LocalizedText, MessageSecurityMode, NodeId, NumericRange, ObjectId,
    ObjectTypeId, QualifiedName, Range, StatusCode, TimestampsToReturn, UAString, VariableTypeId, Variant,
};
use tokio::task::JoinHandle;

use crate::opcua_client::{json_variant, variant_text};

/// The namespace every plant node lives in.
pub const PLANT_NAMESPACE: &str = "urn:voltrus:plant";
/// User token ids of the server's users.
const USER_TOKEN: &str = "operator";
const CERTIFICATE_TOKEN: &str = "operator-certificate";
/// How long a stopping server gets to let go of its port.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// One node of the plant's tree, under the Objects folder.
#[derive(Debug, Clone, PartialEq)]
pub enum PlantNode {
    /// A FolderType object.
    Folder { key: String, name: String, children: Vec<PlantNode> },
    /// A BaseObjectType object (a machine), its variables and methods as components.
    Object { key: String, name: String, children: Vec<PlantNode> },
    Variable(PlantVariable),
    Method(PlantMethod),
}

/// A variable. Its node id is `ns=<plant>;s=<key>`.
#[derive(Debug, Clone, PartialEq)]
pub struct PlantVariable {
    pub key: String,
    pub name: String,
    /// A built-in type name: `Boolean`, `Double`, `UInt32`, `String`, ...
    pub data_type: String,
    /// Engineering unit shown by clients (EngineeringUnits property); empty for none.
    pub unit: String,
    /// The EURange property: analog items get both.
    pub range: Option<(f64, f64)>,
    pub writable: bool,
    pub initial: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlantMethod {
    pub key: String,
    pub name: String,
    pub inputs: Vec<PlantArgument>,
    pub outputs: Vec<PlantArgument>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlantArgument {
    pub name: String,
    pub data_type: String,
    pub description: String,
}

/// Who may sign in.
#[derive(Debug, Clone, PartialEq)]
pub struct PlantServerConfig {
    /// Address to listen on: `::` or `0.0.0.0` for every interface, `127.0.0.1` for this
    /// computer only.
    pub bind: std::net::IpAddr,
    pub port: u16,
    pub application_name: String,
    pub anonymous: bool,
    /// A user-name user; `None` turns user-name sign-in off.
    pub user: Option<(String, String)>,
    /// A user certificate (DER) whose holder may sign in; `None` turns certificate sign-in off.
    pub user_certificate: Option<PathBuf>,
    /// Namespaces registered before the plant's, so the plant's namespace gets a higher index
    /// (as another server, or the same server set up differently, would number it). Empty for
    /// the usual numbering (the plant at index 2).
    /// Each is a namespace URI and the nodes it holds under the Objects folder (variables and
    /// folders; methods are not answered there).
    pub extra_namespaces: Vec<(String, Vec<PlantNode>)>,
}

/// Answers a method call: the method's key and its input arguments as JSON; the output arguments
/// as JSON (converted to the method's declared output types), or why the call is refused.
pub type MethodHandler =
    Arc<dyn Fn(&str, &[serde_json::Value]) -> Result<Vec<serde_json::Value>, String> + Send + Sync>;

pub struct PlantServer {
    handle: ServerHandle,
    values: PlantValues,
    namespace: u16,
    url: String,
    task: JoinHandle<Result<(), String>>,
    /// The server's own runtime: its sessions never share worker threads with the caller's tasks
    /// (a client of it in the same process keeps running whatever the server is doing).
    runtime: Option<tokio::runtime::Runtime>,
}

/// Reads and sets the plant's variables. Cheap to clone. Its calls take the address space's lock,
/// so async callers run them on a blocking thread.
#[derive(Clone)]
pub struct PlantValues {
    handle: ServerHandle,
    node_manager: Arc<SimpleNodeManager>,
    namespace: u16,
}

/// Make a user certificate and private key (PEM) at the given paths unless they exist: what a
/// client signs in with to the server's certificate user. Blocking: call it off the async workers.
pub fn create_user_certificate(certificate: &Path, private_key: &Path, common_name: &str) -> Result<()> {
    crate::pki::ensure_certificate(
        certificate,
        private_key,
        common_name,
        &format!("urn:voltrus:user:{}", common_name.replace(' ', "-")),
    )
    .map_err(|e| anyhow!("Cannot create the user certificate: {e}"))
}

fn data_type_id(name: &str) -> NodeId {
    match name {
        "Boolean" => DataTypeId::Boolean,
        "SByte" => DataTypeId::SByte,
        "Byte" => DataTypeId::Byte,
        "Int16" => DataTypeId::Int16,
        "UInt16" => DataTypeId::UInt16,
        "Int32" => DataTypeId::Int32,
        "UInt32" => DataTypeId::UInt32,
        "Int64" => DataTypeId::Int64,
        "UInt64" => DataTypeId::UInt64,
        "Float" => DataTypeId::Float,
        "String" => DataTypeId::String,
        "DateTime" => DataTypeId::DateTime,
        _ => DataTypeId::Double,
    }
    .into()
}

fn argument(arg: &PlantArgument) -> Argument {
    Argument {
        name: UAString::from(arg.name.as_str()),
        data_type: data_type_id(&arg.data_type),
        value_rank: -1,
        array_dimensions: None,
        description: LocalizedText::new("", &arg.description),
    }
}

fn read_write(writable: bool) -> AccessLevel {
    if writable {
        AccessLevel::CURRENT_READ | AccessLevel::CURRENT_WRITE
    } else {
        AccessLevel::CURRENT_READ
    }
}

struct Builder<'a> {
    space: &'a mut AddressSpace,
    namespace: u16,
    /// Method key → (node id, output types), for the call handler.
    methods: Vec<(NodeId, String, Vec<String>)>,
}

impl Builder<'_> {
    fn id(&self, key: &str) -> NodeId {
        NodeId::new(self.namespace, key)
    }

    /// A browse name in the plant's namespace, as a real server names its own nodes (properties
    /// such as EURange keep the standard's namespace 0 names).
    fn name(&self, name: &str) -> QualifiedName {
        QualifiedName::new(self.namespace, name)
    }

    fn add(&mut self, node: &PlantNode, parent: &NodeId, organized: bool) {
        match node {
            PlantNode::Folder { key, name, children } | PlantNode::Object { key, name, children } => {
                let id = self.id(key);
                let builder = ObjectBuilder::new(&id, self.name(name), name.as_str());
                let builder = if matches!(node, PlantNode::Folder { .. }) {
                    builder.is_folder()
                } else {
                    builder.has_type_definition(ObjectTypeId::BaseObjectType)
                };
                let builder = if organized {
                    builder.organized_by(parent.clone())
                } else {
                    builder.component_of(parent.clone())
                };
                builder.insert(&mut *self.space);
                let folder = matches!(node, PlantNode::Folder { .. });
                for child in children {
                    self.add(child, &id, folder);
                }
            }
            PlantNode::Variable(variable) => self.variable(variable, parent, organized),
            PlantNode::Method(method) => {
                let id = self.id(&method.key);
                let inputs: Vec<Argument> = method.inputs.iter().map(argument).collect();
                let outputs: Vec<Argument> = method.outputs.iter().map(argument).collect();
                let mut builder = MethodBuilder::new(&id, self.name(&method.name), method.name.as_str())
                    .component_of(parent.clone())
                    .executable(true)
                    .user_executable(true);
                if !inputs.is_empty() {
                    let args = self.id(&format!("{}.InputArguments", method.key));
                    builder = builder.input_args(&mut *self.space, &args, &inputs);
                }
                if !outputs.is_empty() {
                    let args = self.id(&format!("{}.OutputArguments", method.key));
                    builder = builder.output_args(&mut *self.space, &args, &outputs);
                }
                builder.insert(&mut *self.space);
                self.methods.push((
                    id,
                    method.key.clone(),
                    method.outputs.iter().map(|arg| arg.data_type.clone()).collect(),
                ));
            }
        }
    }

    fn variable(&mut self, variable: &PlantVariable, parent: &NodeId, organized: bool) {
        let id = self.id(&variable.key);
        let initial = json_variant(&variable.data_type, &variable.initial).unwrap_or(Variant::Empty);
        let analog = variable.range.is_some();
        let builder = VariableBuilder::new(&id, self.name(&variable.name), variable.name.as_str())
            .data_type(data_type_id(&variable.data_type))
            .value(initial)
            .access_level(read_write(variable.writable))
            .user_access_level(read_write(variable.writable))
            .has_type_definition(if analog {
                VariableTypeId::AnalogItemType
            } else {
                VariableTypeId::BaseDataVariableType
            });
        let builder = if organized {
            builder.organized_by(parent.clone())
        } else {
            builder.component_of(parent.clone())
        };
        builder.insert(&mut *self.space);
        if let Some((low, high)) = variable.range {
            VariableBuilder::new(&self.id(&format!("{}.EURange", variable.key)), "EURange", "EURange")
                .property_of(id.clone())
                .has_type_definition(VariableTypeId::PropertyType)
                .data_type(DataTypeId::Range)
                .value(Variant::from(ExtensionObject::from_message(Range { low, high })))
                .insert(&mut *self.space);
        }
        if !variable.unit.is_empty() {
            VariableBuilder::new(
                &self.id(&format!("{}.EngineeringUnits", variable.key)),
                "EngineeringUnits",
                "EngineeringUnits",
            )
            .property_of(id)
            .has_type_definition(VariableTypeId::PropertyType)
            .data_type(DataTypeId::EUInformation)
            .value(Variant::from(ExtensionObject::from_message(EUInformation {
                namespace_uri: UAString::from("http://www.opcfoundation.org/UA/units/un/cefact"),
                unit_id: -1,
                display_name: LocalizedText::new("", &variable.unit),
                description: LocalizedText::new("", &variable.unit),
            })))
            .insert(&mut *self.space);
        }
    }
}

fn in_use_or(error: std::io::Error, port: u16) -> anyhow::Error {
    if error.kind() == std::io::ErrorKind::AddrInUse {
        anyhow!("TCP port {port} is in use by another program")
    } else {
        anyhow!("Cannot listen on TCP port {port}: {error}")
    }
}

/// Listen on `address`: an unspecified address takes IPv4 and IPv6 clients (see [`crate::listen`]).
/// Fails with "TCP port … is in use by another program" when the port is taken. Hand the listener
/// to [`PlantServer::start_on`] to hold the port while slow work (certificates) runs first.
pub fn bind(address: std::net::IpAddr, port: u16) -> Result<std::net::TcpListener> {
    crate::listen::listen(address, port).map_err(|e| in_use_or(e, port))
}

/// The host clients reach a server listening on `address` by: `localhost` when it listens on
/// every interface, the address itself otherwise (the OPC UA client dials only the first address
/// a name resolves to, so `localhost` would miss an IPv4-only loopback listener on macOS).
pub fn advertised_host(address: std::net::IpAddr) -> String {
    match address {
        address if address.is_unspecified() => "localhost".to_owned(),
        std::net::IpAddr::V6(v6) => format!("[{v6}]"),
        std::net::IpAddr::V4(v4) => v4.to_string(),
    }
}

impl PlantServer {
    /// Build the address space and listen on `config.bind`:`config.port`. Fails, without
    /// panicking, when the port is taken or the PKI folder cannot be written.
    pub async fn start(config: PlantServerConfig, nodes: &[PlantNode], on_call: MethodHandler) -> Result<Self> {
        let listener = bind(config.bind, config.port)?;
        Self::start_on(listener, config, nodes, on_call).await
    }

    /// [`start`](Self::start) on a listener already bound with [`bind`] to `config.bind`: the
    /// port stays held from the bind on, so no other program takes it while this server's
    /// certificates are made.
    pub async fn start_on(
        listener: std::net::TcpListener,
        config: PlantServerConfig,
        nodes: &[PlantNode],
        on_call: MethodHandler,
    ) -> Result<Self> {
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(config.port);
        // The server's own certificate, made here without resolving the host name.
        crate::pki::ensure_own_certificate(
            crate::pki::server_dir(port),
            &config.application_name,
            "urn:voltrus:tools:plant",
        )
        .await
        .map_err(|e| anyhow!(e))?;
        let host = advertised_host(config.bind);
        let url = format!("opc.tcp://{host}:{port}");

        let mut tokens: Vec<&str> = Vec::new();
        if config.anonymous {
            tokens.push(ANONYMOUS_USER_TOKEN_ID);
        }
        let mut builder = ServerBuilder::new()
            .application_name(config.application_name.as_str())
            .application_uri("urn:voltrus:tools:plant")
            .product_uri("urn:voltrus:tools")
            .create_sample_keypair(true)
            .pki_dir(crate::pki::server_dir(port))
            .host(host.as_str())
            .port(port)
            .trust_client_certs(true)
            .discovery_urls(vec![url.clone()]);
        if let Some((user, password)) = &config.user {
            builder = builder.add_user_token(USER_TOKEN, ServerUserToken::user_pass(user.as_str(), password.as_str()));
            tokens.push(USER_TOKEN);
        }
        if let Some(certificate) = &config.user_certificate {
            builder = builder.add_user_token(CERTIFICATE_TOKEN, ServerUserToken::x509("operator", certificate));
            tokens.push(CERTIFICATE_TOKEN);
        }
        if tokens.is_empty() {
            return Err(anyhow!("Allow anonymous clients or give the server a user"));
        }
        let endpoints = [
            ("none", SecurityPolicy::None, MessageSecurityMode::None),
            ("basic256sha256_sign", SecurityPolicy::Basic256Sha256, MessageSecurityMode::Sign),
            ("basic256sha256_sign_encrypt", SecurityPolicy::Basic256Sha256, MessageSecurityMode::SignAndEncrypt),
            ("aes256sha256rsapss_sign_encrypt", SecurityPolicy::Aes256Sha256RsaPss, MessageSecurityMode::SignAndEncrypt),
        ];
        for (id, policy, mode) in endpoints {
            builder = builder.add_endpoint(id, ("/", policy, mode, tokens.as_slice()));
        }
        for (n, (uri, _)) in config.extra_namespaces.iter().enumerate() {
            builder = builder.with_node_manager(InMemoryNodeManagerBuilder::new(SimpleNodeManagerBuilder::new(
                NamespaceMetadata { namespace_uri: uri.clone(), ..Default::default() },
                &format!("extra{n}"),
            )));
        }
        let (server, handle) = builder
            .with_node_manager(InMemoryNodeManagerBuilder::new(SimpleNodeManagerBuilder::new(
                NamespaceMetadata { namespace_uri: PLANT_NAMESPACE.to_owned(), ..Default::default() },
                "plant",
            )))
            .build()
            .map_err(|e| anyhow!("Cannot build the server: {e}"))?;
        let node_manager: Arc<SimpleNodeManager> = handle
            .node_managers()
            .get_by_name::<SimpleNodeManager>("plant")
            .ok_or_else(|| anyhow!("The server has no node manager"))?;
        let namespace = handle
            .get_namespace_index(PLANT_NAMESPACE)
            .ok_or_else(|| anyhow!("The server has no plant namespace"))?;

        for (n, (uri, extra_nodes)) in config.extra_namespaces.iter().enumerate() {
            let manager: Arc<SimpleNodeManager> = handle
                .node_managers()
                .get_by_name::<SimpleNodeManager>(&format!("extra{n}"))
                .ok_or_else(|| anyhow!("The server has no node manager for {uri}"))?;
            let index = handle
                .get_namespace_index(uri)
                .ok_or_else(|| anyhow!("The server has no namespace {uri}"))?;
            let address_space = manager.address_space().clone();
            let mut space = address_space.write();
            let mut builder = Builder { space: &mut *space, namespace: index, methods: Vec::new() };
            let objects: NodeId = ObjectId::ObjectsFolder.into();
            for node in extra_nodes {
                builder.add(node, &objects, true);
            }
        }
        let methods = {
            let address_space = node_manager.address_space().clone();
            let mut space = address_space.write();
            let mut builder = Builder { space: &mut *space, namespace, methods: Vec::new() };
            let objects: NodeId = ObjectId::ObjectsFolder.into();
            for node in nodes {
                builder.add(node, &objects, true);
            }
            builder.methods
        };
        for (id, key, outputs) in methods {
            let on_call = on_call.clone();
            node_manager.inner().add_method_callback(id, move |inputs: &[Variant]| {
                let inputs: Vec<serde_json::Value> = inputs.iter().map(variant_json).collect();
                let outputs_json =
                    on_call(key.as_str(), inputs.as_slice()).map_err(|_| StatusCode::BadInvalidArgument)?;
                outputs
                    .iter()
                    .zip(&outputs_json)
                    .map(|(data_type, value)| json_variant(data_type, value).map_err(|_| StatusCode::BadInternalError))
                    .collect()
            });
        }

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("opcua-plant")
            .enable_all()
            .build()
            .map_err(|e| anyhow!("Cannot start the server's threads: {e}"))?;
        let task = runtime.spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?;
            server.run_with(listener).await
        });
        let values = PlantValues {
            handle: handle.clone(),
            node_manager,
            namespace,
        };
        Ok(Self { handle, values, namespace, url, task, runtime: Some(runtime) })
    }

    /// `opc.tcp://<advertised host>:<port>`.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn namespace_index(&self) -> u16 {
        self.namespace
    }

    /// The node id of a plant key, as clients see it.
    pub fn node_id(&self, key: &str) -> String {
        NodeId::new(self.namespace, key).to_string()
    }

    /// A handle on the variables, for a blocking thread.
    pub fn values(&self) -> PlantValues {
        self.values.clone()
    }

    /// Stop serving and wait (briefly) for the port to be free again.
    pub async fn stop(mut self) {
        self.handle.cancel();
        let _ = tokio::time::timeout(STOP_WAIT, &mut self.task).await;
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl Drop for PlantServer {
    fn drop(&mut self) {
        self.handle.cancel();
        // A runtime may not be dropped from async code; let its threads go in the background.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl PlantValues {
    /// Set variables (key, JSON value converted to the given type) in one go, then notify
    /// subscriptions. The address space's lock is let go before the subscriptions are told: the
    /// stack's own `set_values` notifies while holding it, which can deadlock against a session
    /// that holds its subscription state and reads the address space.
    pub fn set_values(&self, values: &[(&str, &str, serde_json::Value)]) -> Result<()> {
        let now = DateTime::now();
        let mut updates = Vec::with_capacity(values.len());
        for (key, data_type, value) in values {
            let variant = json_variant(data_type, value).map_err(|e| anyhow!("{key}: {e}"))?;
            updates.push((
                NodeId::new(self.namespace, *key),
                DataValue {
                    value: Some(variant),
                    status: Some(StatusCode::Good),
                    source_timestamp: Some(now),
                    server_timestamp: Some(now),
                    ..Default::default()
                },
            ));
        }
        {
            let address_space = self.node_manager.address_space().clone();
            let mut space = address_space.write();
            for (id, value) in &updates {
                match space.find_mut(id) {
                    Some(NodeType::Variable(variable)) => variable.set_data_value(value.clone()),
                    _ => return Err(anyhow!("No variable {id}")),
                }
            }
        }
        self.handle.subscriptions().notify_data_change(
            updates.iter().map(|(id, value)| (value.clone(), id, AttributeId::Value)),
        );
        Ok(())
    }

    /// A variable's current value as a number (if it is one) and as text.
    pub fn value(&self, key: &str) -> Option<(Option<f64>, String)> {
        let address_space = self.node_manager.address_space().clone();
        let space = address_space.read();
        let id = NodeId::new(self.namespace, key);
        let found = match space.find(&id) {
            Some(NodeType::Variable(variable)) => variable
                .value(TimestampsToReturn::Neither, &NumericRange::None, &DataEncoding::Binary, 0.0)
                .value
                .map(|value| variant_text(&value)),
            _ => None,
        };
        found
    }
}

fn variant_json(value: &Variant) -> serde_json::Value {
    match value {
        Variant::Boolean(b) => serde_json::Value::Bool(*b),
        Variant::String(text) => serde_json::Value::String(text.as_ref().to_owned()),
        Variant::LocalizedText(text) => serde_json::Value::String(text.text.as_ref().to_owned()),
        other => match variant_text(other) {
            (Some(number), _) => serde_json::json!(number),
            (None, text) => serde_json::Value::String(text),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    #[test]
    fn a_loopback_bind_listens_on_loopback_only() {
        let listener = bind(IpAddr::V4(Ipv4Addr::LOCALHOST), 0).expect("bind loopback");
        assert_eq!(listener.local_addr().unwrap().ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
    }

    #[test]
    fn clients_reach_the_server_by_its_bind_address() {
        assert_eq!(advertised_host(IpAddr::V4(Ipv4Addr::LOCALHOST)), "127.0.0.1");
        assert_eq!(advertised_host(IpAddr::V6(Ipv6Addr::LOCALHOST)), "[::1]");
        assert_eq!(advertised_host(IpAddr::V6(Ipv6Addr::UNSPECIFIED)), "localhost");
        assert_eq!(advertised_host(IpAddr::V4(Ipv4Addr::UNSPECIFIED)), "localhost");
    }
}
