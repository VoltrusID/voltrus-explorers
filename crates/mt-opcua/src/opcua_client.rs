use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use opcua::client::{Client, ClientBuilder, IdentityToken, Session};
use opcua::types::{
    ApplicationDescription, AttributeId, BrowseDescription, BrowseDirection, BrowseResultMask,
    DataValue, DateTime, EndpointDescription, ExtensionObject, MessageSecurityMode,
    MonitoringMode, MonitoringParameters, MonitoredItemCreateRequest, NodeClass, NodeClassMask,
    NodeId, NumericRange, ObjectId, ReadValueId, ReferenceTypeId, StatusCode,
    TimestampsToReturn, Variant, WriteValue, DataTypeId,
    DataChangeFilter, DataChangeTrigger, EUInformation, Range,
};

use crate::types::{
    AttributeRead, BrowseChild, EndpointInfo, MonitoredItemDef, NamespaceInfo, NotificationValue,
    OpcUaConfig, OpcUaNode, OpcUaValue, ReferenceInfo, ServerInfo, SubscriptionConfig,
};

mod connect;
mod explore;
mod inventory;

/// How long the secure channel, CreateSession and ActivateSession may take together.
const CONNECT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// How many folder/object levels below Objects [`OpcUaProtocolClient::browse_nodes`] looks into.
const DISCOVER_DEPTH: usize = 6;

/// The most variables [`OpcUaProtocolClient::browse_nodes`] lists.
const DISCOVER_LIMIT: usize = 2000;

/// This app's certificate as servers list it: its common name and SHA-1 thumbprint.
fn own_certificate() -> Option<(String, String)> {
    let der = std::fs::read(crate::pki::client_dir().join("own").join("cert.der")).ok()?;
    let cert = opcua::crypto::X509::from_der(&der).ok()?;
    let name = cert
        .common_name()
        .ok()
        .map(|n| n.trim_start_matches("CN=").to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "OPC UA Explorer Client".into());
    Some((name, cert.thumbprint().as_hex_string().to_ascii_lowercase()))
}

pub use inventory::NodeAddresses;

pub use explore::{
    ArgumentInfo, BrowseNode, UaQuality, UaValue, UserIdentity, VariableInfo, canonical_node_id, change_number,
    json_variant, type_name, ua_value, variant_text,
};

/// The threads every client session's event loop runs on, made on first use.
static EVENT_LOOP_RUNTIME: std::sync::LazyLock<Option<tokio::runtime::Runtime>> =
    std::sync::LazyLock::new(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("opcua-client")
            .enable_all()
            .build()
            .ok()
    });

fn event_loop_runtime() -> Option<&'static tokio::runtime::Runtime> {
    EVENT_LOOP_RUNTIME.as_ref()
}

/// Receives live subscription data-change notifications out of the OPC UA session
/// thread. Implemented by the Tauri layer (which forwards to a webview event);
/// the crate stays free of any Tauri dependency.
pub trait NotificationSink: Send + Sync {
    fn notify(&self, value: NotificationValue);

    /// The changes received since the last batch, oldest first: every change, so one monitored
    /// item can appear several times (a server queue of more than one sample, or a slow sink).
    /// The default hands them to [`notify`](Self::notify) one by one; a sink that crosses a
    /// costly boundary (a webview event) overrides it to send them together.
    fn notify_batch(&self, values: Vec<NotificationValue>) {
        for value in values {
            self.notify(value);
        }
    }

    /// The connection of a client that reconnects by itself (see
    /// [`OpcUaProtocolClient::set_auto_reconnect`]) was lost (`connected` false, with the reason) or
    /// is back (true). Values received before a loss are stale until it is back.
    fn link_state(&self, _connected: bool, _detail: &str) {}
}

/// Where the session's event loop reports a lost or restored connection.
type LinkSink = Arc<std::sync::RwLock<Option<Arc<dyn NotificationSink>>>>;

/// Run a session's event loop. Without `reconnect` it ends when the connection is lost (the stack
/// is built not to retry). With it, the stack reconnects, with its subscriptions, as long as the
/// client lives, but the first connection still ends the loop on its first refusal: a wrong
/// password or an untrusted certificate is an answer, not something to retry.
async fn drive_session<T>(
    event_loop: opcua::client::SessionEventLoop<T>,
    session: Arc<Session>,
    reconnect: bool,
    link: LinkSink,
) -> StatusCode
where
    T: opcua::client::transport::Connector + Send + Sync + 'static,
{
    use futures_util::TryStreamExt;
    use opcua::client::SessionPollResult;
    if !reconnect {
        return event_loop.run().await;
    }
    let tell = |connected: bool, detail: String| {
        if let Some(sink) = link.read().ok().and_then(|sink| sink.clone()) {
            sink.link_state(connected, &detail);
        }
    };
    let stream = event_loop.enter();
    tokio::pin!(stream);
    let mut connected_once = false;
    let mut lost = false;
    loop {
        match stream.try_next().await {
            Ok(None) => return StatusCode::Good,
            Err(status) => return status,
            Ok(Some(SessionPollResult::Reconnected(_))) => {
                if lost {
                    eprintln!("[OPCUA-CLIENT] Reconnected");
                    // The stack moves or recreates the subscriptions while it reconnects, before its
                    // new publish loop starts, and that loop then waits for a subscription to be made
                    // before it publishes: without this nudge no value would arrive again.
                    session.trigger_publish_now();
                    tell(true, String::new());
                }
                connected_once = true;
                lost = false;
            }
            Ok(Some(SessionPollResult::ReconnectFailed(status))) if !connected_once => return status,
            Ok(Some(SessionPollResult::ConnectionLost(status))) => {
                eprintln!("[OPCUA-CLIENT] Connection lost ({status}), reconnecting");
                lost = true;
                tell(false, status.to_string());
            }
            Ok(Some(_)) => {}
        }
    }
}

fn parse_node_id(s: &str) -> Result<NodeId> {
    // Every form the standard prints (`i=85`, `ns=2;s=Pump`, `ns=1;g=…`, `ns=1;b=…`), a Guid
    // in its standard text.
    if let Some(id) = crate::value_json::parse_node_id_text(s) {
        return Ok(id);
    }
    let rest = s.strip_prefix("ns=").ok_or_else(|| anyhow!("missing ns="))?;
    let (ns_str, id_part) = rest.split_once(';').ok_or_else(|| anyhow!("missing ;"))?;
    let ns: u16 = ns_str.parse()?;
    if let Some(id_str) = id_part.strip_prefix("s=") {
        Ok(NodeId::new(ns, id_str))
    } else if let Some(id_str) = id_part.strip_prefix('s') {
        Ok(NodeId::new(ns, id_str))
    } else if let Some(id_str) = id_part.strip_prefix("i=") {
        let id: u32 = id_str.parse()?;
        Ok(NodeId::new(ns, id))
    } else if let Some(id_str) = id_part.strip_prefix('i') {
        let id: u32 = id_str.parse()?;
        Ok(NodeId::new(ns, id))
    } else {
        Ok(NodeId::new(ns, id_part))
    }
}

/// Resolve a root node id; empty / "Objects" maps to the ObjectsFolder.
fn parse_root_node_id(s: &str) -> Result<NodeId> {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("objects") {
        return Ok(ObjectId::ObjectsFolder.into());
    }
    parse_node_id(trimmed)
}

use crate::value_json::{node_id_text, variant_to_json};

/// Format an attribute property value (EURange / EngineeringUnits / Hi-Lo limits etc.)
/// into a friendly JSON representation. Range and EUInformation arrive as
/// ExtensionObjects wrapping the generated struct types; downcast them so the
/// browser panel shows structured data instead of `null`.
fn format_property_value(name: &str, value: Option<&Variant>) -> serde_json::Value {
    let Some(v) = value else { return serde_json::Value::Null };
    match v {
        Variant::ExtensionObject(ext) => {
            if let Some(range) = ext.inner_as::<Range>() {
                serde_json::json!({ "low": range.low, "high": range.high })
            } else if let Some(eu) = ext.inner_as::<EUInformation>() {
                serde_json::json!({
                    "unit_id": eu.unit_id,
                    "display_name": eu.display_name.text.as_ref(),
                    "namespace_uri": eu.namespace_uri.as_ref(),
                    "description": eu.description.text.as_ref(),
                })
            } else if let Some(argument) = ext.inner_as::<opcua::types::Argument>() {
                // Input/OutputArguments: `Name: Type`.
                serde_json::json!(format!(
                    "{}: {}",
                    argument.name.as_ref(),
                    explore::type_name(&argument.data_type)
                ))
            } else {
                variant_to_json(v)
            }
        }
        Variant::Variant(inner) => format_property_value(name, Some(inner)),
        Variant::Array(arr) => serde_json::json!(
            arr.values.iter().map(|x| format_property_value(name, Some(x))).collect::<Vec<_>>()
        ),
        _ => variant_to_json(v),
    }
}

fn data_type_from_node_id(node_id: &NodeId) -> &'static str {
    match node_id.as_data_type_id() {
        Ok(DataTypeId::Boolean) => "Boolean",
        Ok(DataTypeId::Double) => "Double",
        Ok(DataTypeId::Float) => "Float",
        Ok(DataTypeId::Int32) => "Int32",
        Ok(DataTypeId::UInt32) => "UInt32",
        Ok(DataTypeId::Int16) => "Int16",
        Ok(DataTypeId::UInt16) => "UInt16",
        Ok(DataTypeId::Int64) => "Int64",
        Ok(DataTypeId::UInt64) => "UInt64",
        Ok(DataTypeId::String) => "String",
        Ok(DataTypeId::SByte) => "SByte",
        Ok(DataTypeId::Byte) => "Byte",
        Ok(DataTypeId::DateTime) => "DateTime",
        Ok(DataTypeId::Guid) => "Guid",
        Ok(DataTypeId::ByteString) => "ByteString",
        Ok(DataTypeId::XmlElement) => "XmlElement",
        Ok(DataTypeId::NodeId) => "NodeId",
        Ok(DataTypeId::ExpandedNodeId) => "ExpandedNodeId",
        Ok(DataTypeId::StatusCode) => "StatusCode",
        Ok(DataTypeId::QualifiedName) => "QualifiedName",
        Ok(DataTypeId::LocalizedText) => "LocalizedText",
        Ok(DataTypeId::Structure) => "Structure",
        Ok(DataTypeId::DataValue) => "DataValue",
        Ok(DataTypeId::DiagnosticInfo) => "DiagnosticInfo",
        Ok(DataTypeId::Number) => "Number",
        Ok(DataTypeId::Integer) => "Integer",
        Ok(DataTypeId::UInteger) => "UInteger",
        Ok(DataTypeId::Enumeration) => "Enumeration",
        Ok(DataTypeId::BaseDataType) => "BaseDataType",
        _ => "Unknown",
    }
}

fn node_class_to_string(nc: NodeClass) -> &'static str {
    match nc {
        NodeClass::Object => "Object",
        NodeClass::Variable => "Variable",
        NodeClass::Method => "Method",
        NodeClass::ObjectType => "ObjectType",
        NodeClass::VariableType => "VariableType",
        NodeClass::ReferenceType => "ReferenceType",
        NodeClass::DataType => "DataType",
        NodeClass::View => "View",
        _ => "Unspecified",
    }
}

fn node_class_from_i32(v: i32) -> &'static str {
    match v {
        1 => "Object",
        2 => "Variable",
        4 => "Method",
        8 => "ObjectType",
        16 => "VariableType",
        32 => "ReferenceType",
        64 => "DataType",
        128 => "View",
        _ => "Unspecified",
    }
}

/// Map a human security-policy name (or canonical URI) to its canonical URI string.
fn policy_uri(s: &str) -> &'static str {
    let lower = s.trim().to_ascii_lowercase();
    match lower.as_str() {
        "" | "none" => opcua::types::constants::SECURITY_POLICY_NONE_URI,
        "basic128rsa15" | "http://opcfoundation.org/ua/securitypolicy#basic128rsa15" => {
            "http://opcfoundation.org/UA/SecurityPolicy#Basic128Rsa15"
        }
        "basic256" | "http://opcfoundation.org/ua/securitypolicy#basic256" => {
            "http://opcfoundation.org/UA/SecurityPolicy#Basic256"
        }
        "basic256sha256" | "http://opcfoundation.org/ua/securitypolicy#basic256sha256" => {
            "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256"
        }
        "aes128sha256rsaoaep" | "aes128_sha256_rsaoaep"
            | "http://opcfoundation.org/ua/securitypolicy#aes128_sha256_rsaoaep" => {
            "http://opcfoundation.org/UA/SecurityPolicy#Aes128_Sha256_RsaOaep"
        }
        "aes256sha256rsapss" | "aes256_sha256_rsapss"
            | "http://opcfoundation.org/ua/securitypolicy#aes256_sha256_rsapss" => {
            "http://opcfoundation.org/UA/SecurityPolicy#Aes256_Sha256_RsaPss"
        }
        _ => opcua::types::constants::SECURITY_POLICY_NONE_URI,
    }
}

fn parse_mode(s: &str) -> MessageSecurityMode {
    match s.trim().to_ascii_lowercase().as_str() {
        "sign" => MessageSecurityMode::Sign,
        "signandencrypt" | "sign_and_encrypt" | "signencrypt" | "encrypt" => {
            MessageSecurityMode::SignAndEncrypt
        }
        _ => MessageSecurityMode::None,
    }
}

/// Best-effort readable name for a well-known reference-type node id (ns=0 numeric).
fn reference_type_name(node_id: &NodeId) -> String {
    let fallback = node_id_text(node_id);
    if let Some(id) = node_id.as_u32() {
        if node_id.namespace == 0 {
            let name = match id {
                31 => "References",
                32 => "NonHierarchicalReferences",
                33 => "HierarchicalReferences",
                34 => "HasChild",
                35 => "Organizes",
                36 => "HasEventSource",
                37 => "HasModellingRule",
                38 => "HasEncoding",
                39 => "HasDescription",
                40 => "HasTypeDefinition",
                41 => "GeneratesEvent",
                44 => "Aggregates",
                45 => "HasSubtype",
                46 => "HasProperty",
                47 => "HasComponent",
                48 => "HasOrderedComponent",
                49 => "HasNotifier",
                56 => "HasInterface",
                _ => return fallback,
            };
            return name.to_string();
        }
    }
    fallback
}

/// A data change as the Explorer's webview takes it.
fn notification_value(node_id: String, dv: &DataValue) -> NotificationValue {
    NotificationValue {
        node_id,
        value: dv.value.as_ref().map(variant_to_json).unwrap_or_default(),
        status: dv
            .status
            .map(|s| if s.is_bad() { format!("{s}") } else { "Good".to_string() })
            .unwrap_or_else(|| "Good".to_string()),
        source_ts: dv.source_timestamp.map(|dt| datetime_to_ms(&dt)).unwrap_or(0),
        server_ts: dv.server_timestamp.map(|dt| datetime_to_ms(&dt)).unwrap_or(0),
    }
}

fn datetime_to_ms(dt: &DateTime) -> u64 {
    crate::store::opc_ticks_to_unix_ms(dt.checked_ticks())
}

pub struct OpcUaProtocolClient {
    session: Option<Arc<Session>>,
    _event_loop: Option<tokio::task::JoinHandle<StatusCode>>,
    config: Option<OpcUaConfig>,
    notification_sink: Option<Arc<dyn NotificationSink>>,
    /// Open subscriptions, each as many server subscriptions as the server's
    /// monitored-items-per-subscription limit needs; known by their first one's id.
    subscriptions: Vec<crate::ingest::Subscriptions>,
    /// Node id of each monitored item this client created, by client handle - 1 (handles are
    /// unique across the client's subscriptions, so one table serves them all).
    item_nodes: Arc<std::sync::RwLock<Vec<Arc<str>>>>,
    /// Reconnect after a lost connection instead of ending the session (OPC UA Explorer).
    auto_reconnect: bool,
    /// The sink, also for the event loop's lost / restored connection reports.
    link_sink: LinkSink,
}

/// A client dropped mid-connect or after a failed step stops its event loop, so the server's
/// session does not outlive it.
impl Drop for OpcUaProtocolClient {
    fn drop(&mut self) {
        if let Some(handle) = self._event_loop.take() {
            handle.abort();
        }
    }
}

impl OpcUaProtocolClient {
    pub fn new() -> Self {
        Self {
            session: None,
            _event_loop: None,
            config: None,
            notification_sink: None,
            subscriptions: Vec::new(),
            item_nodes: Arc::default(),
            auto_reconnect: false,
            link_sink: Arc::default(),
        }
    }

    /// Reconnect by itself, keeping its subscriptions, when the connection to the server is lost
    /// (a restarted server, a dropped network), and report it through
    /// [`NotificationSink::link_state`]. Set before [`connect`](Self::connect). Off by default: the
    /// session then ends on a lost connection and the caller decides (Voltrus Tools reconnects and
    /// resolves its nodes again).
    pub fn set_auto_reconnect(&mut self, on: bool) {
        self.auto_reconnect = on;
    }

    pub fn set_notification_sink(&mut self, sink: Arc<dyn NotificationSink>) {
        if let Ok(mut slot) = self.link_sink.write() {
            *slot = Some(sink.clone());
        }
        self.notification_sink = Some(sink);
    }

    /// Build a throw-away client used for discovery (no session).
    fn discovery_client() -> Result<Client, String> {
        let pki_dir = crate::pki::client_dir();
        ClientBuilder::new()
            .application_name("OPC UA Explorer")
            .application_uri("urn:opcua-explorer-client")
            .pki_dir(pki_dir)
            .create_sample_keypair(true)
            .trust_server_certs(true)
            .session_retry_limit(0)
            .client()
            .map_err(|e| format!("Failed to create discovery client: {e:?}"))
    }

    pub async fn connect(&mut self, config: OpcUaConfig) -> Result<(), String> {
        let identity_token = match (&config.username, &config.password) {
            (Some(user), Some(pass)) if !user.trim().is_empty() => {
                IdentityToken::new_user_name(user.clone(), pass.clone())
            }
            _ => IdentityToken::Anonymous,
        };
        self.connect_with_token(config, identity_token).await
    }

    /// Connect with an explicit identity token (anonymous, user name or X.509).
    ///
    /// GetEndpoints runs at the address the user typed, and the session goes to the server
    /// endpoint with the requested security at that same host and port: servers advertise the
    /// computer name they know themselves by, which a client elsewhere often cannot resolve. A
    /// failure comes back in plain words with the next step (trust the certificate, check the
    /// password, ...), the OPC UA status name kept in the text.
    async fn connect_with_token(
        &mut self,
        config: OpcUaConfig,
        identity_token: IdentityToken,
    ) -> Result<(), String> {
        let pki_dir = crate::pki::client_dir();
        Self::prepare_certificate().await?;
        let policy_uri = policy_uri(&config.security_policy);
        let security_mode = parse_mode(&config.security_mode);
        let login = match &identity_token {
            IdentityToken::Anonymous => connect::Login::Anonymous,
            IdentityToken::UserName(..) => connect::Login::UserName,
            _ => connect::Login::Certificate,
        };

        let typed = connect::OpcUrl::parse(&config.endpoint_url)?;
        eprintln!(
            "[OPCUA-CLIENT] Connecting to {} ({policy_uri} / {security_mode:?})",
            typed.to_url()
        );
        let reached = connect::reach(&typed).await?;

        let mut client = ClientBuilder::new()
            .application_name("OPC UA Explorer Client")
            .application_uri("urn:opcua-explorer-client")
            .pki_dir(pki_dir)
            .create_sample_keypair(true)
            .trust_server_certs(true)
            // The server certificate is trusted on first use either way; checking its host names
            // against the address would refuse every server reached by IP or through a VM, NAT
            // or DNS alias (its certificate names the computer).
            .verify_server_certs(false)
            // Retries only once connected (drive_session ends the first connect on a refusal).
            .session_retry_limit(if self.auto_reconnect { -1 } else { 0 })
            .session_retry_max(std::time::Duration::from_secs(10))
            // A server that stops answering without closing the connection counts as lost.
            .max_failed_keep_alive_count(if self.auto_reconnect { 3 } else { 0 })
            // Publish responses carry up to MAX_NOTIFICATIONS_PER_PUBLISH values.
            .max_array_length(crate::ingest::MAX_ARRAY_LENGTH)
            .max_message_size(crate::ingest::MAX_MESSAGE_SIZE)
            .max_chunk_count(0)
            .client()
            .map_err(|e| format!("Failed to create client: {e:?}"))?;

        let (endpoints, reached) = Self::server_endpoints(&client, &reached).await?;
        let endpoint = connect::select_endpoint(&endpoints, &reached, policy_uri, security_mode)?;
        connect::check_login(&endpoint, login)?;
        eprintln!("[OPCUA-CLIENT] Using endpoint {}", endpoint.endpoint_url.as_ref());

        let (session, event_loop) = client
            .connect_to_endpoint_directly(endpoint.clone(), identity_token)
            .map_err(|e| format!("Failed to connect: {e}"))?;

        // The session's I/O runs on threads of its own, so it never shares a worker with the
        // caller's tasks.
        let driven = drive_session(event_loop, session.clone(), self.auto_reconnect, self.link_sink.clone());
        let mut handle = match event_loop_runtime() {
            Some(runtime) => runtime.spawn(driven),
            None => tokio::spawn(driven),
        };

        let attempt = connect::Attempt {
            address: &reached.host_port(),
            secure: security_mode != MessageSecurityMode::None,
            login,
            certificate: own_certificate(),
        };
        // The event loop ends on the first refusal (no retries): its status is the reason, so the
        // wait ends with it instead of running into the timeout.
        let outcome = tokio::time::timeout(CONNECT_WAIT, async {
            tokio::select! {
                connected = session.wait_for_connection() => Ok(connected),
                ended = &mut handle => Err(ended.unwrap_or(StatusCode::BadUnexpectedError)),
            }
        })
        .await;
        match outcome {
            Ok(Ok(true)) => eprintln!("[OPCUA-CLIENT] Connected"),
            Ok(Ok(false)) => {
                let status = match tokio::time::timeout(std::time::Duration::from_secs(1), &mut handle).await {
                    Ok(Ok(status)) if !status.is_good() => status,
                    _ => StatusCode::BadConnectionClosed,
                };
                handle.abort();
                return Err(connect::explain(status, &attempt));
            }
            Ok(Err(status)) => {
                eprintln!("[OPCUA-CLIENT] Connection refused: {status}");
                return Err(connect::explain(status, &attempt));
            }
            Err(_) => {
                handle.abort();
                return Err(format!(
                    "{} took the connection but did not open a session within {} s. The server may be \
                     overloaded, or (on a secure connection) waiting for someone to trust this app's \
                     certificate.",
                    reached.host_port(),
                    CONNECT_WAIT.as_secs()
                ));
            }
        }

        self.session = Some(session);
        self._event_loop = Some(handle);
        self.config = Some(config);

        Ok(())
    }

    /// The client's application instance certificate, made off the async workers and without
    /// resolving the host name (the stack's own sample certificate does both). Making its RSA key
    /// can take seconds (far longer in a debug build), so a caller that bounds discovery or a
    /// connection by a timeout calls this first: the wait is then for the server alone.
    pub async fn prepare_certificate() -> Result<(), String> {
        crate::pki::ensure_own_certificate(
            crate::pki::client_dir(),
            "OPC UA Explorer Client",
            "urn:opcua-explorer-client",
        )
        .await
    }

    /// GetEndpoints at `reached`. When a URL without a path gets discovery endpoints only
    /// (Prosys Simulation Server at opc.tcp://host:53530), FindServers names the server's path and
    /// the endpoints come from there, with that path in the returned URL.
    async fn server_endpoints(
        client: &Client,
        reached: &connect::OpcUrl,
    ) -> Result<(Vec<EndpointDescription>, connect::OpcUrl), String> {
        let endpoints = client
            .get_server_endpoints_from_url(reached.to_url().as_str())
            .await
            .map_err(|e| connect::discovery_failed(reached, &e.to_string()))?;
        if !reached.path.is_empty() || !connect::discovery_only(&endpoints) {
            return Ok((endpoints, reached.clone()));
        }
        let path = match client.find_servers(reached.to_url().as_str(), None, None).await {
            Ok(servers) => connect::server_path(&servers, reached.port),
            Err(_) => None,
        };
        let Some(path) = path else {
            return Ok((endpoints, reached.clone()));
        };
        let full = connect::OpcUrl { path, ..reached.clone() };
        match client.get_server_endpoints_from_url(full.to_url().as_str()).await {
            Ok(found) if !found.is_empty() => Ok((found, full)),
            _ => Ok((endpoints, reached.clone())),
        }
    }

    /// The server's endpoints. Each `url` is at the host and port in `url` (what the user can
    /// reach) with the server's path; `advertised_url` is the URL as the server sent it.
    pub async fn get_endpoints(url: &str) -> Result<Vec<EndpointInfo>, String> {
        Self::prepare_certificate().await?;
        let typed = connect::OpcUrl::parse(url)?;
        let reached = connect::reach(&typed).await?;
        let client = Self::discovery_client()?;
        let (endpoints, _) = Self::server_endpoints(&client, &reached).await?;

        Ok(endpoints
            .iter()
            .map(|e| EndpointInfo {
                url: typed.with_path_of(e.endpoint_url.as_ref()),
                advertised_url: e.endpoint_url.as_ref().to_string(),
                security_policy_uri: e.security_policy_uri.as_ref().to_string(),
                security_mode: format!("{:?}", e.security_mode),
                transport_profile_uri: e.transport_profile_uri.as_ref().to_string(),
                security_level: e.security_level,
                user_token_policies: e
                    .user_identity_tokens
                    .as_ref()
                    .map(|tokens| tokens.iter().map(|t| format!("{:?}", t.token_type)).collect())
                    .unwrap_or_default(),
            })
            .collect())
    }

    /// The servers a discovery server (or a server itself) knows. Their discovery URLs carry the
    /// host typed in `url` (the servers a discovery server lists run on its computer, which the
    /// user reached by that host) with each server's own port and path.
    pub async fn find_servers(url: &str) -> Result<Vec<ServerInfo>, String> {
        Self::prepare_certificate().await?;
        let typed = connect::OpcUrl::parse(url).ok();
        let client = Self::discovery_client()?;
        let servers = client
            .find_servers(url, None, None)
            .await
            .map_err(|e| format!("FindServers failed: {e}"))?;

        Ok(servers
            .iter()
            .map(|s: &ApplicationDescription| ServerInfo {
                application_name: s.application_name.text.as_ref().to_string(),
                application_uri: s.application_uri.as_ref().to_string(),
                application_type: format!("{:?}", s.application_type),
                product_uri: s.product_uri.as_ref().to_string(),
                discovery_urls: s
                    .discovery_urls
                    .as_ref()
                    .map(|urls| {
                        urls.iter()
                            .map(|u| match (&typed, connect::OpcUrl::parse(u.as_ref())) {
                                (Some(typed), Ok(found)) => connect::OpcUrl { host: typed.host.clone(), ..found }.to_url(),
                                _ => u.as_ref().to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect())
    }

    fn session(&self) -> Result<&Arc<Session>, String> {
        self.session.as_ref().ok_or_else(|| "Not connected".to_string())
    }

    /// The variables under the Objects folder, also inside folders and objects (Prosys keeps its
    /// signals under Simulation/, most servers under a device or channel object): breadth first, at
    /// most [`DISCOVER_DEPTH`] levels and [`DISCOVER_LIMIT`] variables. Standard objects (ns=0,
    /// such as Server) and a variable's own children (its properties) are left out. A nested
    /// variable is named by its path, `Simulation/Counter`.
    pub async fn browse_nodes(&self) -> Result<Vec<OpcUaNode>, String> {
        let session = self.session()?;
        let mut found: Vec<(NodeId, String)> = Vec::new();
        let mut seen = std::collections::HashSet::<NodeId>::new();
        let mut frontier: Vec<(NodeId, String)> = vec![(ObjectId::ObjectsFolder.into(), String::new())];
        for depth in 0..DISCOVER_DEPTH {
            if frontier.is_empty() || found.len() >= DISCOVER_LIMIT {
                break;
            }
            let descriptions = frontier
                .iter()
                .map(|(node_id, _)| BrowseDescription {
                    node_id: node_id.clone(),
                    browse_direction: BrowseDirection::Forward,
                    reference_type_id: ReferenceTypeId::HierarchicalReferences.into(),
                    include_subtypes: true,
                    node_class_mask: (NodeClassMask::VARIABLE | NodeClassMask::OBJECT).bits(),
                    result_mask: BrowseResultMask::All as u32,
                })
                .collect();
            // Every reference, also past a server's per-node reference limit (BrowseNext). A
            // failure below the top level keeps what was found so far.
            let results = match self.browse_all(descriptions).await {
                Ok(results) => results,
                Err(e) if depth == 0 => return Err(e),
                Err(_) => break,
            };
            let mut next = Vec::new();
            for ((_, parent_path), result) in frontier.iter().zip(results.iter()) {
                for r in result.references.iter().flatten() {
                    let node_id = r.node_id.node_id.clone();
                    if node_id.is_null() || !seen.insert(node_id.clone()) {
                        continue;
                    }
                    let name = r.browse_name.name.as_ref().to_string();
                    let path = if parent_path.is_empty() { name } else { format!("{parent_path}/{name}") };
                    match r.node_class {
                        NodeClass::Variable if found.len() < DISCOVER_LIMIT => found.push((node_id, path)),
                        NodeClass::Object if node_id.namespace != 0 => next.push((node_id, path)),
                        _ => {}
                    }
                }
            }
            frontier = next;
        }

        // The data types in reads of at most NODES_PER_CALL nodes, not one read per node.
        let reads: Vec<ReadValueId> = found
            .iter()
            .map(|(node_id, _)| ReadValueId {
                node_id: node_id.clone(),
                attribute_id: AttributeId::DataType as u32,
                ..Default::default()
            })
            .collect();
        let types = crate::ingest::read_chunked(session, &reads, TimestampsToReturn::Neither)
            .await
            .unwrap_or_default();

        Ok(found
            .into_iter()
            .enumerate()
            .map(|(i, (node_id, name))| {
                let data_type = types
                    .get(i)
                    .and_then(|dv| dv.value.as_ref())
                    .and_then(|v| match v {
                        Variant::NodeId(id) => Some(data_type_from_node_id(id)),
                        Variant::ExpandedNodeId(eid) => Some(data_type_from_node_id(&eid.node_id)),
                        _ => None,
                    })
                    .unwrap_or("Unknown");
                OpcUaNode { node_id: node_id_text(&node_id), name, data_type: data_type.to_string() }
            })
            .collect())
    }

    /// Single-level browse of all node classes under a node (recursive UI drives expansion).
    pub async fn browse_children(&self, node_id: &str) -> Result<Vec<BrowseChild>, String> {
        let session = self.session()?;
        let root = parse_root_node_id(node_id).map_err(|e| e.to_string())?;

        let desc = BrowseDescription {
            node_id: root,
            browse_direction: BrowseDirection::Forward,
            reference_type_id: ReferenceTypeId::HierarchicalReferences.into(),
            include_subtypes: true,
            node_class_mask: NodeClassMask::all().bits(),
            result_mask: BrowseResultMask::All as u32,
        };

        // Every child, also past the server's per-node limit (BrowseNext), and the variables'
        // data types in a few batched reads instead of one read per child.
        let browse_results = self.browse_all(vec![desc]).await?;
        let refs: Vec<_> = browse_results
            .into_iter()
            .next()
            .and_then(|result| result.references)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| !r.node_id.node_id.is_null())
            .collect();
        let variables: Vec<usize> = (0..refs.len()).filter(|&i| refs[i].node_class == NodeClass::Variable).collect();
        let reads: Vec<ReadValueId> = variables
            .iter()
            .map(|&i| ReadValueId {
                node_id: refs[i].node_id.node_id.clone(),
                attribute_id: AttributeId::DataType as u32,
                ..Default::default()
            })
            .collect();
        let mut types = vec![String::new(); refs.len()];
        if !reads.is_empty() {
            let values = crate::ingest::read_chunked(session, &reads, TimestampsToReturn::Neither)
                .await
                .unwrap_or_default();
            for (k, &i) in variables.iter().enumerate() {
                let data_type = values
                    .get(k)
                    .and_then(|dv| dv.value.as_ref())
                    .and_then(|v| match v {
                        Variant::NodeId(id) => Some(data_type_from_node_id(id)),
                        Variant::ExpandedNodeId(eid) => Some(data_type_from_node_id(&eid.node_id)),
                        _ => None,
                    })
                    .unwrap_or("Unknown");
                types[i] = data_type.to_string();
            }
        }

        Ok(refs
            .iter()
            .zip(types)
            .map(|(r, data_type)| BrowseChild {
                node_id: node_id_text(&r.node_id.node_id),
                browse_name: r.browse_name.name.as_ref().to_string(),
                display_name: r.display_name.text.as_ref().to_string(),
                node_class: node_class_to_string(r.node_class).to_string(),
                data_type,
                is_variable: r.node_class == NodeClass::Variable,
            })
            .collect())
    }

    /// Forward + inverse references for any node.
    pub async fn browse_references(&self, node_id: &str) -> Result<Vec<ReferenceInfo>, String> {
        let session = self.session()?;
        let root = parse_node_id(node_id).map_err(|e| format!("Invalid node ID: {e}"))?;

        let desc = BrowseDescription {
            node_id: root,
            browse_direction: BrowseDirection::Both,
            reference_type_id: ReferenceTypeId::References.into(),
            include_subtypes: true,
            node_class_mask: NodeClassMask::all().bits(),
            result_mask: BrowseResultMask::All as u32,
        };

        let browse_results = session
            .browse(&[desc], 1000, None)
            .await
            .map_err(|e| format!("Browse references failed: {e}"))?;

        let mut out = Vec::new();
        if let Some(result) = browse_results.first() {
            if let Some(refs) = &result.references {
                for r in refs {
                    let nid = r.node_id.node_id.clone();
                    if nid.is_null() {
                        continue;
                    }
                    out.push(ReferenceInfo {
                        reference_type: reference_type_name(&r.reference_type_id),
                        is_forward: r.is_forward,
                        node_id: node_id_text(&nid),
                        browse_name: r.browse_name.name.as_ref().to_string(),
                        display_name: r.display_name.text.as_ref().to_string(),
                        node_class: node_class_to_string(r.node_class).to_string(),
                    });
                }
            }
        }

        Ok(out)
    }

    /// Read the server NamespaceArray (ns=0;i=2255, Server_NamespaceArray) and map index → URI.
    pub async fn read_namespaces(&self) -> Result<Vec<NamespaceInfo>, String> {
        let session = self.session()?;
        let namespace_array = NodeId::new(0, 2255u32);

        let results = session
            .read(
                &[ReadValueId {
                    node_id: namespace_array,
                    attribute_id: AttributeId::Value as u32,
                    ..Default::default()
                }],
                TimestampsToReturn::Neither,
                0.0,
            )
            .await
            .map_err(|e| format!("Read NamespaceArray failed: {e}"))?;

        let mut out = vec![NamespaceInfo {
            index: 0,
            uri: "http://opcfoundation.org/UA/".to_string(),
        }];

        if let Some(dv) = results.first() {
            if let Some(v) = dv.value.as_ref() {
                if let Some(arr) = v.as_array() {
                    for (i, item) in arr.iter().enumerate() {
                        if let Variant::String(s) = item {
                            if i == 0 {
                                out[0].uri = s.as_ref().to_string();
                            } else {
                                out.push(NamespaceInfo {
                                    index: i as u16,
                                    uri: s.as_ref().to_string(),
                                });
                            }
                        }
                    }
                } else if let Variant::String(s) = v {
                    out[0].uri = s.as_ref().to_string();
                }
            }
        }

        Ok(out)
    }

    /// Read the common attributes of a node (Value, AccessLevel, BrowseName,
    /// DisplayName, Description, NodeClass, DataType).
    pub async fn read_attributes(&self, node_id: &str) -> Result<Vec<AttributeRead>, String> {
        let session = self.session()?;
        let nid = parse_node_id(node_id).map_err(|e| format!("Invalid node ID: {e}"))?;

        const ATTRS: &[(u32, &str)] = &[
            (AttributeId::Value as u32, "Value"),
            (AttributeId::AccessLevel as u32, "AccessLevel"),
            (AttributeId::UserAccessLevel as u32, "UserAccessLevel"),
            (AttributeId::BrowseName as u32, "BrowseName"),
            (AttributeId::DisplayName as u32, "DisplayName"),
            (AttributeId::Description as u32, "Description"),
            (AttributeId::NodeClass as u32, "NodeClass"),
            (AttributeId::DataType as u32, "DataType"),
        ];

        let nodes_to_read: Vec<ReadValueId> = ATTRS
            .iter()
            .map(|(id, _)| ReadValueId {
                node_id: nid.clone(),
                attribute_id: *id,
                ..Default::default()
            })
            .collect();

        let results = session
            .read(&nodes_to_read, TimestampsToReturn::Neither, 0.0)
            .await
            .map_err(|e| format!("Read attributes failed: {e}"))?;

        let mut out = Vec::with_capacity(ATTRS.len());
        for ((_, name), dv) in ATTRS.iter().zip(results.iter()) {
            let status = dv
                .status
                .map(|s| if s.is_bad() { format!("{s}") } else { "Good".to_string() })
                .unwrap_or_else(|| "Good".to_string());
            let value = match (*name, dv.value.as_ref()) {
                (_, None) => serde_json::Value::Null,
                ("BrowseName", Some(Variant::QualifiedName(qn))) => {
                    serde_json::json!(format!("{}:{}", qn.namespace_index, qn.name.as_ref()))
                }
                ("DisplayName", Some(Variant::LocalizedText(lt)))
                | ("Description", Some(Variant::LocalizedText(lt))) => {
                    serde_json::json!(lt.text.as_ref())
                }
                ("NodeClass", Some(Variant::Int32(i))) => {
                    serde_json::json!(node_class_from_i32(*i))
                }
                ("DataType", Some(Variant::NodeId(id))) => {
                    serde_json::json!(data_type_from_node_id(id))
                }
                ("DataType", Some(Variant::ExpandedNodeId(eid))) => {
                    serde_json::json!(data_type_from_node_id(&eid.node_id))
                }
                (_, Some(v)) => variant_to_json(v),
            };
            out.push(AttributeRead {
                attribute: (*name).to_string(),
                value,
                status,
            });
        }

        // Append HasProperty children: EURange, EngineeringUnits, Hi/Lo limits, etc.
        let prop_desc = BrowseDescription {
            node_id: nid.clone(),
            browse_direction: BrowseDirection::Forward,
            reference_type_id: ReferenceTypeId::HasProperty.into(),
            include_subtypes: false,
            node_class_mask: NodeClassMask::VARIABLE.bits(),
            result_mask: BrowseResultMask::All as u32,
        };
        if let Ok(results) = session.browse(&[prop_desc], 200, None).await {
            if let Some(result) = results.into_iter().next() {
                if let Some(refs) = result.references {
                    let prop_reads: Vec<ReadValueId> = refs.iter().filter_map(|r| {
                        let cid = r.node_id.node_id.clone();
                        if cid.is_null() { return None; }
                        Some(ReadValueId {
                            node_id: cid,
                            attribute_id: AttributeId::Value as u32,
                            ..Default::default()
                        })
                    }).collect();
                    let names: Vec<String> =
                        refs.iter().map(|r| r.browse_name.name.as_ref().to_string()).collect();
                    if let Ok(pvals) = session
                        .read(&prop_reads, TimestampsToReturn::Neither, 0.0)
                        .await
                    {
                        for (name, dv) in names.iter().zip(pvals.iter()) {
                            let pstatus = dv
                                .status
                                .map(|s| if s.is_bad() { format!("{s}") } else { "Good".to_string() })
                                .unwrap_or_else(|| "Good".to_string());
                            out.push(AttributeRead {
                                attribute: name.clone(),
                                value: format_property_value(name, dv.value.as_ref()),
                                status: pstatus,
                            });
                        }
                    }
                }
            }
        }

        Ok(out)
    }

    pub async fn read_tags(&self, tags: &[OpcUaNode]) -> Result<Vec<OpcUaValue>, String> {
        let session = self.session()?;

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let nodes_to_read: Vec<ReadValueId> = tags
            .iter()
            .filter_map(|tag| {
                let node_id = parse_node_id(&tag.node_id).ok()?;
                Some(ReadValueId {
                    node_id,
                    attribute_id: AttributeId::Value as u32,
                    ..Default::default()
                })
            })
            .collect();

        if nodes_to_read.is_empty() {
            return Ok(tags
                .iter()
                .map(|tag| OpcUaValue {
                    node_id: tag.node_id.clone(),
                    name: tag.name.clone(),
                    value: serde_json::Value::Null,
                    timestamp: now_ms,
                })
                .collect());
        }

        // In calls of at most NODES_PER_CALL nodes: servers refuse longer requests.
        let results =
            crate::ingest::read_chunked(session, &nodes_to_read, TimestampsToReturn::Both)
                .await
                .map_err(|e| format!("Read failed: {e}"))?;

        let mut values = Vec::with_capacity(tags.len());
        let mut read_idx = 0;

        for tag in tags {
            if parse_node_id(&tag.node_id).is_err() {
                values.push(OpcUaValue {
                    node_id: tag.node_id.clone(),
                    name: tag.name.clone(),
                    value: serde_json::Value::Null,
                    timestamp: now_ms,
                });
                continue;
            }

            if read_idx < results.len() {
                let dv = &results[read_idx];
                let val = dv
                    .value
                    .as_ref()
                    .map(variant_to_json)
                    .unwrap_or(serde_json::Value::Null);
                values.push(OpcUaValue {
                    node_id: tag.node_id.clone(),
                    name: tag.name.clone(),
                    value: val,
                    timestamp: now_ms,
                });
                read_idx += 1;
            } else {
                values.push(OpcUaValue {
                    node_id: tag.node_id.clone(),
                    name: tag.name.clone(),
                    value: serde_json::Value::Null,
                    timestamp: now_ms,
                });
            }
        }

        Ok(values)
    }

    pub async fn write_tag(&self, tag: &OpcUaNode, value: &OpcUaValue) -> Result<(), String> {
        let session = self.session()?;

        let node_id = parse_node_id(&tag.node_id)
            .map_err(|e| format!("Invalid node ID: {e}"))?;

        // A variable of an abstract type (BaseDataType, Number), of an enumeration or of a type
        // this client does not know takes a value of the type it holds now.
        let declared = tag.data_type.as_str();
        let current;
        let data_type = if matches!(
            declared,
            "" | "Unknown" | "BaseDataType" | "Number" | "Integer" | "UInteger" | "Enumeration" | "Structure"
        ) {
            let read = session
                .read(
                    &[ReadValueId {
                        node_id: node_id.clone(),
                        attribute_id: AttributeId::Value as u32,
                        ..Default::default()
                    }],
                    TimestampsToReturn::Neither,
                    0.0,
                )
                .await
                .map_err(|e| format!("Read failed: {e}"))?;
            current = read
                .first()
                .and_then(|dv| dv.value.as_ref())
                .and_then(explore::variant_type_name);
            match (current, declared) {
                (Some(held), _) => held,
                // An enumeration without a value yet still takes its Int32.
                (None, "Enumeration") => "Int32",
                (None, _) => {
                    return Err(format!(
                        "The variable's data type ({}) does not say what to write, and it holds no value to go by",
                        if declared.is_empty() { "Unknown" } else { declared }
                    ));
                }
            }
        } else {
            declared
        };
        // `[...]` typed for a text variable is text, unless the variable holds a list now.
        let list = match (&value.value, data_type) {
            (serde_json::Value::String(text), "String" | "LocalizedText" | "XmlElement")
                if text.trim_start().starts_with('[') =>
            {
                match serde_json::from_str::<serde_json::Value>(text.trim()) {
                    Ok(list @ serde_json::Value::Array(_)) => {
                        let read = session
                            .read(
                                &[ReadValueId {
                                    node_id: node_id.clone(),
                                    attribute_id: AttributeId::Value as u32,
                                    ..Default::default()
                                }],
                                TimestampsToReturn::Neither,
                                0.0,
                            )
                            .await
                            .map_err(|e| format!("Read failed: {e}"))?;
                        let holds_list =
                            matches!(read.first().and_then(|dv| dv.value.as_ref()), Some(Variant::Array(_)));
                        holds_list.then_some(list)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let variant = json_variant(data_type, list.as_ref().unwrap_or(&value.value))
            .map_err(|e| format!("Value conversion failed: {e}"))?;

        // The value alone: a server may refuse a write that also sets the status or a timestamp
        // (BadWriteNotSupported, OPC UA Part 4 5.10.4), and Voltrus Tools writes it the same way.
        let write_value = WriteValue {
            node_id,
            attribute_id: AttributeId::Value as u32,
            index_range: NumericRange::None,
            value: DataValue {
                value: Some(variant),
                ..Default::default()
            },
        };

        let results = session
            .write(&[write_value])
            .await
            .map_err(|e| format!("Write failed: {e}"))?;

        if let Some(status) = results.first() {
            if status.is_bad() {
                return Err(format!("Write rejected: {status}"));
            }
        }

        Ok(())
    }

    // ── Subscriptions & monitored items ──

    pub async fn create_subscription(&mut self, cfg: SubscriptionConfig) -> Result<u32, String> {
        let session = self.session()?.clone();
        let sink = self
            .notification_sink
            .clone()
            .ok_or_else(|| "No notification sink registered".to_string())?;

        // Each publish response is filed whole into a feed that keeps every change (recordings
        // need the samples between two publishes too); a task hands what is pending to the sink
        // in one batch.
        let feed = Arc::new(crate::ingest::Feed::every_change());
        let nodes = self.item_nodes.clone();
        let reader = feed.clone();
        tokio::spawn(async move {
            let feed = reader;
            let mut batch = Vec::new();
            loop {
                feed.changed().await;
                let closed = feed.is_closed();
                feed.take(&mut batch);
                if !batch.is_empty() {
                    let values: Vec<NotificationValue> = {
                        let nodes = nodes.read().unwrap_or_else(|e| e.into_inner());
                        batch
                            .drain(..)
                            .filter_map(|(index, dv)| {
                                let node_id = nodes.get(index as usize)?.to_string();
                                Some(notification_value(node_id, &dv))
                            })
                            .collect()
                    };
                    if !values.is_empty() {
                        sink.notify_batch(values);
                    }
                }
                if closed {
                    break;
                }
            }
        });

        let settings = crate::ingest::SubscriptionSettings {
            publishing_interval: std::time::Duration::from_millis(cfg.publishing_interval_ms as u64),
            lifetime_count: cfg.lifetime_count,
            max_keep_alive_count: cfg.max_keep_alive_count,
            max_notifications_per_publish: cfg.max_notifications_per_publish,
            priority: cfg.priority,
            publishing_enabled: cfg.publishing_enabled,
        };
        let group = crate::ingest::Subscriptions::create(&session, settings, feed)
            .await
            .map_err(|e| format!("create_subscription failed: {e}"))?;
        let sub_id = group.id();
        self.subscriptions.push(group);
        Ok(sub_id)
    }

    /// Monitor `items` in the subscription `subscription_id` (as [`create_subscription`] returned
    /// it), which opens more server subscriptions when the server's per-subscription limit needs
    /// them. Returns how many the server took. When it took none and the subscription monitors
    /// nothing else, the subscription is deleted, so a caller that falls back to reading leaves
    /// nothing running on the server.
    ///
    /// [`create_subscription`]: Self::create_subscription
    pub async fn create_monitored_items(
        &mut self,
        subscription_id: u32,
        items: Vec<MonitoredItemDef>,
    ) -> Result<usize, String> {
        let session = self.session()?.clone();
        let index = self
            .subscriptions
            .iter()
            .position(|group| group.id() == subscription_id)
            .ok_or_else(|| format!("Subscription {subscription_id} is not open"))?;

        // Our own client handles (index in `item_nodes` + 1), taken under the lock (nothing
        // awaits while it is held): the feed files each change by its handle.
        let reqs: Vec<MonitoredItemCreateRequest> = {
            let mut nodes = self.item_nodes.write().unwrap_or_else(|e| e.into_inner());
            items
                .into_iter()
                .filter_map(|m| {
                    let node_id = parse_node_id(&m.node_id).ok()?;
                    let mode = match m.monitoring_mode.trim().to_ascii_lowercase().as_str() {
                        "sampling" => MonitoringMode::Sampling,
                        "disabled" => MonitoringMode::Disabled,
                        _ => MonitoringMode::Reporting,
                    };
                    let mut params = MonitoringParameters::default();
                    params.sampling_interval = m.sampling_interval_ms;
                    params.queue_size = m.queue_size;
                    params.discard_oldest = m.discard_oldest;
                    nodes.push(Arc::from(node_id_text(&node_id)));
                    params.client_handle = nodes.len() as u32;
                    if m.trigger != "Status" || m.deadband_type != 0 {
                        let trigger = match m.trigger.trim().to_ascii_lowercase().as_str() {
                            "statusvalue" => DataChangeTrigger::StatusValue,
                            "statusvaluetimestamp" => DataChangeTrigger::StatusValueTimestamp,
                            _ => DataChangeTrigger::Status,
                        };
                        params.filter = ExtensionObject::new(DataChangeFilter {
                            trigger,
                            deadband_type: m.deadband_type,
                            deadband_value: m.deadband_value,
                        });
                    }
                    Some(MonitoredItemCreateRequest::new(
                        ReadValueId {
                            node_id,
                            attribute_id: m.attribute_id,
                            ..Default::default()
                        },
                        mode,
                        params,
                    ))
                })
                .collect()
        };

        if reqs.is_empty() {
            return Err("No valid monitored items".to_string());
        }
        let group = &mut self.subscriptions[index];
        let results = group.monitor(&session, reqs).await;
        let created = results.iter().filter(|r| r.status_code.is_good()).count();
        if created == 0 {
            let status = results.first().map_or(StatusCode::BadUnexpectedError, |r| r.status_code);
            if group.items() == 0 {
                let _ = group.delete(&session).await;
                self.subscriptions.remove(index);
            }
            return Err(format!("create_monitored_items failed: {status}"));
        }
        Ok(created)
    }

    /// The server subscriptions of the subscription `subscription_id` and the items each holds.
    pub fn subscription_parts(&self, subscription_id: u32) -> Option<Vec<(u32, usize)>> {
        let group = self.subscriptions.iter().find(|group| group.id() == subscription_id)?;
        Some(group.subscription_ids().into_iter().zip(group.items_per_subscription()).collect())
    }

    /// The subscription `subscription_id` as [`create_subscription`](Self::create_subscription)
    /// or [`subscribe_feed`](Self::subscribe_feed) made it.
    pub fn subscriptions(&self, subscription_id: u32) -> Option<&crate::ingest::Subscriptions> {
        self.subscriptions.iter().find(|group| group.id() == subscription_id)
    }

    /// Delete the subscription `subscription_id`: every server subscription it is made of.
    pub async fn delete_subscription(&mut self, subscription_id: u32) -> Result<(), String> {
        let session = self.session()?.clone();
        let Some(index) = self.subscriptions.iter().position(|group| group.id() == subscription_id)
        else {
            return session
                .delete_subscriptions(&[subscription_id])
                .await
                .map(drop)
                .map_err(|e| format!("delete_subscription failed: {e}"));
        };
        let mut group = self.subscriptions.remove(index);
        group
            .delete(&session)
            .await
            .map_err(|e| format!("delete_subscription failed: {e}"))
    }

    /// The first open subscription's id.
    pub fn subscription_id(&self) -> Option<u32> {
        self.subscriptions.first().map(crate::ingest::Subscriptions::id)
    }

    pub fn disconnect(&mut self) -> Result<(), String> {
        self.session = None;
        // A detached event loop would keep the session open on the server.
        if let Some(handle) = self._event_loop.take() {
            handle.abort();
        }
        self.subscriptions.clear();
        Ok(())
    }

    pub fn is_connected(&self) -> bool {
        self.session.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in event loop that reports, through `alive`, when it stops running.
    fn event_loop() -> (tokio::task::JoinHandle<StatusCode>, tokio::sync::oneshot::Receiver<()>) {
        let (alive, stopped) = tokio::sync::oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            let _alive = alive;
            std::future::pending::<()>().await;
            StatusCode::Good
        });
        (handle, stopped)
    }

    #[tokio::test]
    async fn dropping_the_client_stops_its_event_loop() {
        let (handle, stopped) = event_loop();
        let mut client = OpcUaProtocolClient::new();
        client._event_loop = Some(handle);
        drop(client);
        // The aborted task drops its future, and with it the sender.
        tokio::time::timeout(std::time::Duration::from_secs(5), stopped)
            .await
            .expect("the event loop is aborted")
            .expect_err("the event loop never finishes on its own");
    }

    #[tokio::test]
    async fn disconnect_stops_the_event_loop() {
        let (handle, stopped) = event_loop();
        let mut client = OpcUaProtocolClient::new();
        client._event_loop = Some(handle);
        client.disconnect().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), stopped)
            .await
            .expect("the event loop is aborted")
            .expect_err("the event loop never finishes on its own");
    }
}
