//! CFX message bodies Voltrus reads and writes as types, and the registry that names them.
//!
//! Each body serializes with the SDK's field names and order; [`Body::to_value`] adds the `$type` the SDK puts
//! first so it can read the body back as the right class. A message this crate does not type is kept as
//! [`Body::Other`] with its JSON.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::enums::{ProcessingResult, ResourceState, Surface, WorkResult};
use crate::schema::{self, Field};
use crate::structures::{
    Endpoint, Fault, InstalledMaterial, Operator, PerformanceImpact, ProcessedUnit, RequestResult,
    UnitPosition, WorkOrderIdentifier,
};
use crate::time::TimeSpan;

/// `CFX.ResourcePerformance.StationStateChanged`: the station moved to another SEMI E10 state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationStateChanged {
    #[serde(rename = "OldState")]
    pub old_state: ResourceState,
    #[serde(rename = "OldStateDuration")]
    pub old_state_duration: Option<TimeSpan>,
    #[serde(rename = "NewState")]
    pub new_state: ResourceState,
    #[serde(rename = "RelatedFault")]
    pub related_fault: Option<Fault>,
}

/// `CFX.ResourcePerformance.FaultOccurred`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FaultOccurred {
    #[serde(rename = "Fault")]
    pub fault: Fault,
}

/// `CFX.ResourcePerformance.FaultCleared`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FaultCleared {
    #[serde(rename = "FaultOccurrenceId")]
    pub fault_occurrence_id: Uuid,
    #[serde(rename = "Operator")]
    pub operator: Option<Operator>,
}

/// `CFX.Production.WorkStarted`: a unit (board, panel) entered processing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkStarted {
    #[serde(rename = "PrimaryIdentifier")]
    pub primary_identifier: Option<String>,
    #[serde(rename = "HermesIdentifier")]
    pub hermes_identifier: Option<String>,
    #[serde(rename = "TransactionID")]
    pub transaction_id: Uuid,
    #[serde(rename = "Lane")]
    pub lane: Option<i32>,
    #[serde(rename = "UnitCount")]
    pub unit_count: i32,
    #[serde(rename = "Units")]
    pub units: Option<Vec<UnitPosition>>,
    #[serde(rename = "RecipeName")]
    pub recipe_name: Option<String>,
    #[serde(rename = "Revision")]
    pub revision: Option<String>,
    #[serde(rename = "RelevantSurface")]
    pub relevant_surface: Surface,
    #[serde(rename = "WorkOrderIdentifier")]
    pub work_order_identifier: Option<WorkOrderIdentifier>,
}

/// `CFX.Production.WorkCompleted`: the unit left processing, with how it ended.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkCompleted {
    #[serde(rename = "TransactionID")]
    pub transaction_id: Uuid,
    #[serde(rename = "Result")]
    pub result: WorkResult,
    #[serde(rename = "PrimaryIdentifier")]
    pub primary_identifier: Option<String>,
    #[serde(rename = "HermesIdentifier")]
    pub hermes_identifier: Option<String>,
    #[serde(rename = "UnitCount")]
    pub unit_count: i32,
    #[serde(rename = "Units")]
    pub units: Option<Vec<UnitPosition>>,
    #[serde(rename = "PerformanceImpacts")]
    pub performance_impacts: Option<Vec<PerformanceImpact>>,
}

/// `CFX.Production.Processing.UnitsProcessed`: the process result of each unit.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnitsProcessed {
    #[serde(rename = "TransactionId")]
    pub transaction_id: Uuid,
    #[serde(rename = "OverallResult")]
    pub overall_result: ProcessingResult,
    /// Polymorphic (`$type`) process data, kept as JSON.
    #[serde(rename = "CommonProcessData")]
    pub common_process_data: Value,
    #[serde(rename = "UnitProcessData")]
    pub unit_process_data: Option<Vec<ProcessedUnit>>,
}

/// `CFX.Production.Assembly.MaterialsInstalled`: components placed onto units, and from which packages.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialsInstalled {
    #[serde(rename = "TransactionId")]
    pub transaction_id: Uuid,
    #[serde(rename = "InstalledMaterials")]
    pub installed_materials: Option<Vec<InstalledMaterial>>,
}

/// `CFX.Sensor.Identification.IdentifiersRead`: a reader (barcode, RFID) identified units.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdentifiersRead {
    #[serde(rename = "PrimaryIdentifier")]
    pub primary_identifier: Option<String>,
    #[serde(rename = "HermesIdentifier")]
    pub hermes_identifier: Option<String>,
    #[serde(rename = "Units")]
    pub units: Option<Vec<UnitPosition>>,
}

/// `CFX.Sensor.Identification.IdentifiersNotRead`: positions the reader could not read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdentifiersNotRead {
    #[serde(rename = "PositionsNotRead")]
    pub positions_not_read: Option<Vec<i32>>,
}

/// `CFX.Sensor.Identification.IdentifyUnitsRequest`: read the units now. No fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IdentifyUnitsRequest {}

/// `CFX.Sensor.Identification.IdentifyUnitsResponse`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdentifyUnitsResponse {
    #[serde(rename = "Result")]
    pub result: RequestResult,
    #[serde(rename = "PrimaryIdentifier")]
    pub primary_identifier: Option<String>,
    #[serde(rename = "HermesIdentifier")]
    pub hermes_identifier: Option<String>,
    #[serde(rename = "Units")]
    pub units: Option<Vec<UnitPosition>>,
}

/// `CFX.EndpointConnected`: an endpoint came online, with the address it takes requests on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EndpointConnected {
    #[serde(rename = "CFXHandle")]
    pub cfx_handle: Option<String>,
    #[serde(rename = "RequestNetworkUri")]
    pub request_network_uri: Option<String>,
    #[serde(rename = "RequestTargetAddress")]
    pub request_target_address: Option<String>,
}

/// `CFX.EndpointShuttingDown`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EndpointShuttingDown {
    #[serde(rename = "CFXHandle")]
    pub cfx_handle: Option<String>,
}

/// `CFX.Heartbeat`: sent at a fixed frequency while the endpoint runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Heartbeat {
    #[serde(rename = "CFXHandle")]
    pub cfx_handle: Option<String>,
    #[serde(rename = "HeartbeatFrequency")]
    pub heartbeat_frequency: TimeSpan,
    #[serde(rename = "ActiveFaults")]
    pub active_faults: Option<Vec<Fault>>,
    /// Kept as JSON (`ActiveRecipe`s).
    #[serde(rename = "ActiveRecipes")]
    pub active_recipes: Value,
}

/// `CFX.GetEndpointInformationRequest`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GetEndpointInformationRequest {
    #[serde(rename = "CFXHandle")]
    pub cfx_handle: Option<String>,
}

/// `CFX.GetEndpointInformationResponse`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GetEndpointInformationResponse {
    #[serde(rename = "Result")]
    pub result: RequestResult,
    #[serde(rename = "EndpointInformation")]
    pub endpoint_information: Option<Endpoint>,
}

/// `CFX.AreYouThereRequest`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AreYouThereRequest {
    #[serde(rename = "CFXHandle")]
    pub cfx_handle: Option<String>,
}

/// `CFX.AreYouThereResponse`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AreYouThereResponse {
    #[serde(rename = "Result")]
    pub result: RequestResult,
    #[serde(rename = "CFXHandle")]
    pub cfx_handle: Option<String>,
    #[serde(rename = "RequestNetworkUri")]
    pub request_network_uri: Option<String>,
    #[serde(rename = "RequestTargetAddress")]
    pub request_target_address: Option<String>,
}

/// `CFX.NotSupportedResponse`: the endpoint does not handle that request.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotSupportedResponse {
    #[serde(rename = "RequestResult")]
    pub request_result: RequestResult,
}

/// Whether a message is published, or asked and answered point to point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MessageKind {
    Event,
    Request,
    Response,
}

/// What this crate knows about one message type.
#[derive(Clone, Copy, Debug)]
pub struct MessageSpec {
    /// The full name, `CFX.ResourcePerformance.FaultOccurred`.
    pub name: &'static str,
    pub kind: MessageKind,
    /// For a request, its response's name.
    pub response: Option<&'static str>,
    /// The body's fields.
    pub fields: &'static [Field],
}

impl MessageSpec {
    /// The name without its namespace: `FaultOccurred`.
    pub fn short_name(&self) -> &'static str {
        short_name(self.name)
    }

    /// The namespace, which CFX calls the topic: `CFX.ResourcePerformance`.
    pub fn topic(&self) -> &'static str {
        self.name
            .rsplit_once('.')
            .map_or(self.name, |(topic, _)| topic)
    }

    /// The `$type` the SDK writes for this body.
    pub fn type_name(&self) -> String {
        format!("{}, CFX", self.name)
    }
}

/// `CFX.Production.WorkStarted` → `WorkStarted`.
pub fn short_name(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(_, short)| short)
}

macro_rules! bodies {
    ($($variant:ident => $name:literal, $kind:ident, $response:expr, $fields:expr;)+) => {
        /// A message body: typed when this crate knows the message, JSON otherwise.
        // Bodies are built once and moved into an envelope; boxing the larger ones would only add noise.
        #[allow(clippy::large_enum_variant)]
        #[derive(Clone, Debug, PartialEq)]
        pub enum Body {
            $($variant($variant),)+
            /// A message this crate does not type: its name and body.
            Other { name: String, body: Value },
        }

        /// Every message this crate types, with its schema.
        pub const MESSAGES: &[MessageSpec] = &[
            $(MessageSpec {
                name: $name,
                kind: MessageKind::$kind,
                response: $response,
                fields: $fields,
            },)+
        ];

        impl Body {
            pub fn message_name(&self) -> &str {
                match self {
                    $(Self::$variant(_) => $name,)+
                    Self::Other { name, .. } => name,
                }
            }

            /// The body as the SDK writes it: `$type` first, then the fields in the SDK's order.
            pub fn to_value(&self) -> Value {
                let fields = match self {
                    $(Self::$variant(body) => serde_json::to_value(body),)+
                    Self::Other { body, .. } => return body.clone(),
                };
                let mut out = Map::new();
                out.insert("$type".into(), Value::String(format!("{}, CFX", self.message_name())));
                if let Ok(Value::Object(fields)) = fields {
                    out.extend(fields);
                }
                Value::Object(out)
            }

            /// Read a body by its message name. A name this crate does not type gives [`Body::Other`]; a body that
            /// does not fit its type is an error (validate first for the details).
            pub fn from_value(name: &str, body: Value) -> Result<Self, serde_json::Error> {
                let mut body = body;
                if let Value::Object(map) = &mut body {
                    map.remove("$type");
                }
                match name {
                    $($name => serde_json::from_value(body).map(Self::$variant),)+
                    _ => Ok(Self::Other { name: name.to_owned(), body }),
                }
            }
        }

        impl Serialize for Body {
            /// The SDK's form: `$type` first, then the fields in the SDK's order.
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                #[derive(Serialize)]
                struct Typed<'a, T> {
                    #[serde(rename = "$type")]
                    type_name: String,
                    #[serde(flatten)]
                    body: &'a T,
                }
                match self {
                    $(Self::$variant(body) => Typed {
                        type_name: format!("{}, CFX", $name),
                        body,
                    }
                    .serialize(serializer),)+
                    Self::Other { body, .. } => body.serialize(serializer),
                }
            }
        }

        $(impl From<$variant> for Body {
            fn from(body: $variant) -> Self {
                Self::$variant(body)
            }
        })+
    };
}

bodies! {
    StationStateChanged => "CFX.ResourcePerformance.StationStateChanged", Event, None, schema::STATION_STATE_CHANGED;
    FaultOccurred => "CFX.ResourcePerformance.FaultOccurred", Event, None, schema::FAULT_OCCURRED;
    FaultCleared => "CFX.ResourcePerformance.FaultCleared", Event, None, schema::FAULT_CLEARED;
    WorkStarted => "CFX.Production.WorkStarted", Event, None, schema::WORK_STARTED;
    WorkCompleted => "CFX.Production.WorkCompleted", Event, None, schema::WORK_COMPLETED;
    UnitsProcessed => "CFX.Production.Processing.UnitsProcessed", Event, None, schema::UNITS_PROCESSED;
    MaterialsInstalled => "CFX.Production.Assembly.MaterialsInstalled", Event, None, schema::MATERIALS_INSTALLED;
    IdentifiersRead => "CFX.Sensor.Identification.IdentifiersRead", Event, None, schema::IDENTIFIERS_READ;
    IdentifiersNotRead => "CFX.Sensor.Identification.IdentifiersNotRead", Event, None, schema::IDENTIFIERS_NOT_READ;
    IdentifyUnitsRequest => "CFX.Sensor.Identification.IdentifyUnitsRequest", Request,
        Some("CFX.Sensor.Identification.IdentifyUnitsResponse"), schema::EMPTY;
    IdentifyUnitsResponse => "CFX.Sensor.Identification.IdentifyUnitsResponse", Response, None,
        schema::IDENTIFY_UNITS_RESPONSE;
    EndpointConnected => "CFX.EndpointConnected", Event, None, schema::ENDPOINT_CONNECTED;
    EndpointShuttingDown => "CFX.EndpointShuttingDown", Event, None, schema::HANDLE_ONLY;
    Heartbeat => "CFX.Heartbeat", Event, None, schema::HEARTBEAT;
    GetEndpointInformationRequest => "CFX.GetEndpointInformationRequest", Request,
        Some("CFX.GetEndpointInformationResponse"), schema::HANDLE_ONLY;
    GetEndpointInformationResponse => "CFX.GetEndpointInformationResponse", Response, None,
        schema::GET_ENDPOINT_INFORMATION_RESPONSE;
    AreYouThereRequest => "CFX.AreYouThereRequest", Request, Some("CFX.AreYouThereResponse"), schema::HANDLE_ONLY;
    AreYouThereResponse => "CFX.AreYouThereResponse", Response, None, schema::ARE_YOU_THERE_RESPONSE;
    NotSupportedResponse => "CFX.NotSupportedResponse", Response, None, schema::NOT_SUPPORTED_RESPONSE;
}

/// The spec of a message by its full name.
pub fn spec_for(name: &str) -> Option<&'static MessageSpec> {
    MESSAGES.iter().find(|spec| spec.name == name)
}

/// The spec of a message by its name in any case. The SDK resolves message names with `Type.GetType`, which is
/// case-sensitive, so this only helps say what was meant.
pub fn spec_ignoring_case(name: &str) -> Option<&'static MessageSpec> {
    MESSAGES
        .iter()
        .find(|spec| spec.name.eq_ignore_ascii_case(name))
}

impl Body {
    pub fn spec(&self) -> Option<&'static MessageSpec> {
        spec_for(self.message_name())
    }

    pub fn short_name(&self) -> &str {
        short_name(self.message_name())
    }

    pub fn kind(&self) -> Option<MessageKind> {
        self.spec().map(|spec| spec.kind)
    }
}
