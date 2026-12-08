//! CFX data structures shared by several messages (`CFX.Structures` in the SDK). Field names and order follow
//! the SDK, so what Voltrus writes looks like what an SDK endpoint writes.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::enums::{
    AccessType, ActorType, FaultCause, FaultSeverity, OperatingSystem, OperatingSystemPlatform,
    PerformanceImpactCause, ProcessingResult, SideLocation, StageType, StatusResult, Surface,
    TopicSupportType, UnitStatus, WorkResult,
};
use crate::time::{TimeSpan, Timestamp};

macro_rules! default_enum {
    ($($name:ident => $variant:ident),+ $(,)?) => {
        $(impl Default for $name {
            fn default() -> Self {
                Self::$variant
            }
        })+
    };
}

default_enum!(
    FaultCause => MechanicalFailure,
    FaultSeverity => Information,
    SideLocation => Unknown,
    AccessType => Unknown,
    ProcessingResult => Succeeded,
    StatusResult => Success,
    UnitStatus => Pass,
    ActorType => Human,
    StageType => Work,
    PerformanceImpactCause => AlternativeTrackUsed,
    TopicSupportType => Publisher,
    OperatingSystem => Other,
    OperatingSystemPlatform => Other,
    WorkResult => Completed,
    Surface => Unspecified,
);

impl Default for crate::enums::ResourceState {
    fn default() -> Self {
        Self(1000)
    }
}

impl Default for Timestamp {
    fn default() -> Self {
        Self::from_millis(0)
    }
}

/// A stage (zone, head, station) of a machine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stage {
    #[serde(rename = "StageSequence")]
    pub stage_sequence: i32,
    #[serde(rename = "StageName")]
    pub stage_name: Option<String>,
    #[serde(rename = "StageType")]
    pub stage_type: StageType,
}

/// A fault an endpoint reports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fault {
    #[serde(rename = "TransactionID")]
    pub transaction_id: Option<Uuid>,
    #[serde(rename = "Cause")]
    pub cause: FaultCause,
    #[serde(rename = "Severity")]
    pub severity: FaultSeverity,
    #[serde(rename = "FaultCode")]
    pub fault_code: Option<String>,
    #[serde(rename = "FaultOccurrenceId")]
    pub fault_occurrence_id: Uuid,
    #[serde(rename = "Lane")]
    pub lane: Option<i32>,
    #[serde(rename = "Stage")]
    pub stage: Option<Stage>,
    #[serde(rename = "SideLocation")]
    pub side_location: SideLocation,
    #[serde(rename = "AccessType")]
    pub access_type: AccessType,
    #[serde(rename = "Description")]
    pub description: Option<String>,
    #[serde(rename = "DescriptionTranslations")]
    pub description_translations: Option<std::collections::BTreeMap<String, String>>,
    #[serde(rename = "OccurredAt")]
    pub occurred_at: Timestamp,
    #[serde(rename = "DueDateTime")]
    pub due_date_time: Option<Timestamp>,
}

impl Default for Fault {
    fn default() -> Self {
        Self {
            transaction_id: None,
            cause: FaultCause::MechanicalFailure,
            severity: FaultSeverity::Information,
            fault_code: None,
            fault_occurrence_id: Uuid::nil(),
            lane: None,
            stage: None,
            side_location: SideLocation::Unknown,
            access_type: AccessType::Unknown,
            description: None,
            description_translations: None,
            occurred_at: Timestamp::default(),
            due_date_time: None,
        }
    }
}

/// A person or system acting on an endpoint.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Operator {
    #[serde(rename = "OperatorIdentifier")]
    pub operator_identifier: Option<String>,
    #[serde(rename = "ActorType")]
    pub actor_type: ActorType,
    #[serde(rename = "LastName")]
    pub last_name: Option<String>,
    #[serde(rename = "FirstName")]
    pub first_name: Option<String>,
    #[serde(rename = "LoginName")]
    pub login_name: Option<String>,
}

/// One unit (board, panel position) and where it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnitPosition {
    #[serde(rename = "UnitIdentifier")]
    pub unit_identifier: Option<String>,
    #[serde(rename = "PositionNumber")]
    pub position_number: i32,
    #[serde(rename = "PositionName")]
    pub position_name: Option<String>,
    #[serde(rename = "X")]
    pub x: f64,
    #[serde(rename = "Y")]
    pub y: f64,
    #[serde(rename = "Z")]
    pub z: Option<f64>,
    #[serde(rename = "Rotation")]
    pub rotation: f64,
    #[serde(rename = "FlipX")]
    pub flip_x: bool,
    #[serde(rename = "FlipY")]
    pub flip_y: bool,
    #[serde(rename = "Status")]
    pub status: UnitStatus,
}

/// One unit's processing result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProcessedUnit {
    #[serde(rename = "UnitIdentifier")]
    pub unit_identifier: Option<String>,
    #[serde(rename = "UnitPositionNumber")]
    pub unit_position_number: Option<i32>,
    #[serde(rename = "UnitResult")]
    pub unit_result: ProcessingResult,
    /// Polymorphic in the SDK (`$type`): kept as JSON.
    #[serde(rename = "UnitProcessData")]
    pub unit_process_data: Value,
}

/// Why work was slower than it could have been.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceImpact {
    #[serde(rename = "Cause")]
    pub cause: PerformanceImpactCause,
}

/// The work order a unit of work belongs to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkOrderIdentifier {
    #[serde(rename = "WorkOrderId")]
    pub work_order_id: Option<String>,
    #[serde(rename = "Batch")]
    pub batch: Option<String>,
}

/// The result of a request.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestResult {
    #[serde(rename = "Result")]
    pub result: StatusResult,
    #[serde(rename = "ResultCode")]
    pub result_code: i32,
    #[serde(rename = "Message")]
    pub message: Option<String>,
}

impl RequestResult {
    pub fn success() -> Self {
        Self::default()
    }

    pub fn failed(code: i32, message: impl Into<String>) -> Self {
        Self {
            result: StatusResult::Failed,
            result_code: code,
            message: Some(message.into()),
        }
    }
}

/// A stage of an endpoint, as its information lists it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageInformation {
    #[serde(rename = "Stage")]
    pub stage: Option<Stage>,
}

/// Whether the endpoint speaks IPC-HERMES-9852 to its neighbours.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HermesInformation {
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    #[serde(rename = "Version")]
    pub version: Option<String>,
}

/// The ambient conditions an endpoint needs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OperatingRequirements {
    #[serde(rename = "MinimumHumidity")]
    pub minimum_humidity: f64,
    #[serde(rename = "MaximumHumidity")]
    pub maximum_humidity: f64,
    #[serde(rename = "MinimumTemperature")]
    pub minimum_temperature: f64,
    #[serde(rename = "MaximumTemperature")]
    pub maximum_temperature: f64,
}

/// A CFX topic an endpoint publishes or consumes, and which of its messages.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SupportedTopic {
    #[serde(rename = "TopicName")]
    pub topic_name: Option<String>,
    #[serde(rename = "TopicSupportType")]
    pub topic_support_type: TopicSupportType,
    #[serde(rename = "SupportedMessages")]
    pub supported_messages: Option<Vec<String>>,
}

/// The boards an endpoint takes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DimensionalConstraints {
    #[serde(rename = "MinimumLength")]
    pub minimum_length: f64,
    #[serde(rename = "MaximumLength")]
    pub maximum_length: f64,
    #[serde(rename = "MinimumWidth")]
    pub minimum_width: f64,
    #[serde(rename = "MaximumWidth")]
    pub maximum_width: f64,
    #[serde(rename = "MinimumHeight")]
    pub minimum_height: f64,
    #[serde(rename = "MaximumHeight")]
    pub maximum_height: f64,
    #[serde(rename = "MinimumWeight")]
    pub minimum_weight: f64,
    #[serde(rename = "MaximumWeight")]
    pub maximum_weight: f64,
    #[serde(rename = "MinimumThickness")]
    pub minimum_thickness: f64,
    #[serde(rename = "MaximumThickness")]
    pub maximum_thickness: f64,
}

/// A power-saving state an endpoint can sleep in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SleepState {
    #[serde(rename = "SleepName")]
    pub sleep_name: Option<String>,
    #[serde(rename = "PowerSaving")]
    pub power_saving: f64,
    #[serde(rename = "WakeupTime")]
    pub wakeup_time: TimeSpan,
}

/// Everything an endpoint says about itself (`GetEndpointInformationResponse`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Endpoint {
    #[serde(rename = "CFXHandle")]
    pub cfx_handle: Option<String>,
    #[serde(rename = "CFXVersion")]
    pub cfx_version: Option<String>,
    #[serde(rename = "RequestNetworkUri")]
    pub request_network_uri: Option<String>,
    #[serde(rename = "RequestTargetAddress")]
    pub request_target_address: Option<String>,
    #[serde(rename = "UniqueIdentifier")]
    pub unique_identifier: Option<String>,
    #[serde(rename = "FriendlyName")]
    pub friendly_name: Option<String>,
    #[serde(rename = "Vendor")]
    pub vendor: Option<String>,
    #[serde(rename = "ModelNumber")]
    pub model_number: Option<String>,
    #[serde(rename = "SerialNumber")]
    pub serial_number: Option<String>,
    #[serde(rename = "SoftwareVersion")]
    pub software_version: Option<String>,
    #[serde(rename = "FirmwareVersion")]
    pub firmware_version: Option<String>,
    #[serde(rename = "OperatingSystem")]
    pub operating_system: OperatingSystem,
    #[serde(rename = "OperatingSystemPlatform")]
    pub operating_system_platform: OperatingSystemPlatform,
    #[serde(rename = "OperatingSystemVersion")]
    pub operating_system_version: Option<String>,
    #[serde(rename = "Stages")]
    pub stages: Option<Vec<StageInformation>>,
    #[serde(rename = "NumberOfLanes")]
    pub number_of_lanes: i32,
    #[serde(rename = "HermesInformation")]
    pub hermes_information: Option<HermesInformation>,
    #[serde(rename = "OperatingRequirements")]
    pub operating_requirements: Option<OperatingRequirements>,
    #[serde(rename = "SupportedTopics")]
    pub supported_topics: Option<Vec<SupportedTopic>>,
    #[serde(rename = "SupportedPCBDimensions")]
    pub supported_pcb_dimensions: Option<DimensionalConstraints>,
    #[serde(rename = "SleepStates")]
    pub sleep_states: Option<Vec<SleepState>>,
}

/// A material package (reel, tray, tube) and how much of it is left.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialPackage {
    #[serde(rename = "UniqueIdentifier")]
    pub unique_identifier: Option<String>,
    #[serde(rename = "InternalPartNumber")]
    pub internal_part_number: Option<String>,
    #[serde(rename = "InternalPackageName")]
    pub internal_package_name: Option<String>,
    #[serde(rename = "Quantity")]
    pub quantity: f64,
    #[serde(rename = "LeadingMaterialPackage")]
    pub leading_material_package: Option<Box<MaterialPackage>>,
    #[serde(rename = "BatchId")]
    pub batch_id: Option<String>,
    #[serde(rename = "BatchMaterialPackage")]
    pub batch_material_package: Option<Box<MaterialPackage>>,
    #[serde(rename = "GreyZone")]
    pub grey_zone: f64,
}

/// A component placed on a unit.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstalledComponent {
    #[serde(rename = "ReferenceDesignator")]
    pub reference_designator: Option<String>,
    #[serde(rename = "InstalledUnitIdentifier")]
    pub installed_unit_identifier: Option<String>,
    #[serde(rename = "InstallationTime")]
    pub installation_time: Option<Timestamp>,
    #[serde(rename = "Stage")]
    pub stage: Option<Stage>,
    /// Kept as JSON (`ComponentElectricalTest`).
    #[serde(rename = "ElectricalTest")]
    pub electrical_test: Value,
    /// Kept as JSON (`ComponentTests`).
    #[serde(rename = "Tests")]
    pub tests: Value,
}

/// Material installed on (placed onto) a unit, from one package.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstalledMaterial {
    #[serde(rename = "UnitIdentifier")]
    pub unit_identifier: Option<String>,
    #[serde(rename = "UnitPositionNumber")]
    pub unit_position_number: Option<i32>,
    #[serde(rename = "QuantityInstalled")]
    pub quantity_installed: f64,
    #[serde(rename = "QuantityNonInstalled")]
    pub quantity_non_installed: f64,
    #[serde(rename = "Material")]
    pub material: Option<MaterialPackage>,
    /// Kept as JSON (`MaterialCarrierLocation`: feeder, slot, carrier).
    #[serde(rename = "CarrierLocation")]
    pub carrier_location: Value,
    #[serde(rename = "InstalledComponents")]
    pub installed_components: Option<Vec<InstalledComponent>>,
    /// Kept as JSON (`NonInstalledComponent`s: rejects with their reasons).
    #[serde(rename = "NonInstalledComponents")]
    pub non_installed_components: Value,
    #[serde(rename = "ReferencePartNumber")]
    pub reference_part_number: Option<String>,
}
