//! The shape of CFX messages, field by field, and a validator that reports every problem at once with the JSON
//! path it is at (`MessageBody.Fault.Severity`).
//!
//! What counts as an error follows what the SDK (Newtonsoft.Json) does with the message:
//!
//! - **Error**: the SDK would fail to read it (a wrong type, a null where the SDK has a value type, an enum name
//!   it does not define), or the message means nothing as sent (a fault without its occurrence id, a state change
//!   without the new state, a state or enum number CFX does not define, which the SDK passes through unchecked).
//! - **Warning**: the SDK reads it, but not as the sender likely meant (a missing field the SDK always writes is
//!   read as its default; a field name in another case; a time without an offset).
//! - **Note**: allowed variations (an enum written as a number, fields CFX 2.1 does not define).

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::enums::{
    AccessType, ActorType, EnumForm, FaultCause, FaultSeverity, OperatingSystem,
    OperatingSystemPlatform, PerformanceImpactCause, ProcessingResult, ResourceState, SideLocation,
    StageType, StateForm, StatusResult, Surface, TopicSupportType, UnitStatus, WorkResult,
};
use crate::time::{TimeSpan, Timestamp};

/// How bad a problem is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Severity {
    Note,
    Warning,
    Error,
}

impl Severity {
    pub fn name(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// One problem with a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub severity: Severity,
    /// Where it is: `MessageBody.Units[2].PositionNumber`; empty for the whole message.
    pub path: String,
    pub message: String,
}

impl Issue {
    pub fn new(severity: Severity, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity,
            path: path.into(),
            message: message.into(),
        }
    }

    pub fn error(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(Severity::Error, path, message)
    }

    pub fn warning(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, path, message)
    }

    pub fn note(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(Severity::Note, path, message)
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}: {}", self.severity.name(), self.message)
        } else {
            write!(
                f,
                "{}: {}: {}",
                self.severity.name(),
                self.path,
                self.message
            )
        }
    }
}

/// The type of a field.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Str,
    /// A 32-bit integer.
    Int,
    /// A double.
    Num,
    Bool,
    /// A GUID.
    Guid,
    /// An ISO 8601 date-time.
    DateTime,
    /// A .NET `TimeSpan`.
    TimeSpan,
    /// An enum, with its member names and how the SDK writes it.
    Enum(&'static [&'static str], EnumForm),
    /// A [`ResourceState`].
    State,
    Object(&'static [Field]),
    List(&'static Kind),
    /// A dictionary of strings.
    Dict,
    /// Any JSON: polymorphic SDK types kept as they are.
    Any,
}

impl Kind {
    fn describe(&self) -> &'static str {
        match self {
            Self::Str => "a string",
            Self::Int => "an integer",
            Self::Num => "a number",
            Self::Bool => "true or false",
            Self::Guid => "a GUID",
            Self::DateTime => "an ISO 8601 date-time",
            Self::TimeSpan => "a duration (hh:mm:ss.fffffff)",
            Self::Enum(..) => "an enum value",
            Self::State => "a resource state",
            Self::Object(_) => "an object",
            Self::List(_) => "a list",
            Self::Dict => "an object of strings",
            Self::Any => "any value",
        }
    }

    /// Whether the SDK's type is a .NET value type (which cannot be null).
    fn is_value_type(&self) -> bool {
        matches!(
            self,
            Self::Int
                | Self::Num
                | Self::Bool
                | Self::Guid
                | Self::DateTime
                | Self::TimeSpan
                | Self::Enum(..)
                | Self::State
        )
    }
}

/// How much a message needs a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// The message means nothing without it: missing or null is an error.
    Must,
    /// The SDK always writes it: missing is a warning (read as its default).
    Should,
    /// Optional.
    May,
}

/// One field of a CFX object.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    pub need: Need,
    /// A nullable value type (`int?`, `Guid?`, `TimeSpan?`): null is allowed even though the kind is a value.
    pub nullable: bool,
}

const fn field(name: &'static str, kind: Kind, need: Need) -> Field {
    Field {
        name,
        kind,
        need,
        nullable: false,
    }
}

const fn must(name: &'static str, kind: Kind) -> Field {
    field(name, kind, Need::Must)
}

const fn should(name: &'static str, kind: Kind) -> Field {
    field(name, kind, Need::Should)
}

const fn may(name: &'static str, kind: Kind) -> Field {
    field(name, kind, Need::May)
}

/// An optional nullable value type (`int?`, `Guid?`, `DateTime?`).
const fn may_null(name: &'static str, kind: Kind) -> Field {
    Field {
        name,
        kind,
        need: Need::May,
        nullable: true,
    }
}

const fn named(names: &'static [&'static str]) -> Kind {
    Kind::Enum(names, EnumForm::Name)
}

const fn numbered(names: &'static [&'static str]) -> Kind {
    Kind::Enum(names, EnumForm::Number)
}

pub const STAGE: &[Field] = &[
    should("StageSequence", Kind::Int),
    may("StageName", Kind::Str),
    may("StageType", named(StageType::NAMES)),
];

pub const FAULT: &[Field] = &[
    may_null("TransactionID", Kind::Guid),
    should("Cause", named(FaultCause::NAMES)),
    should("Severity", named(FaultSeverity::NAMES)),
    should("FaultCode", Kind::Str),
    must("FaultOccurrenceId", Kind::Guid),
    may_null("Lane", Kind::Int),
    may("Stage", Kind::Object(STAGE)),
    may("SideLocation", named(SideLocation::NAMES)),
    may("AccessType", named(AccessType::NAMES)),
    may("Description", Kind::Str),
    may("DescriptionTranslations", Kind::Dict),
    should("OccurredAt", Kind::DateTime),
    may_null("DueDateTime", Kind::DateTime),
];

pub const OPERATOR: &[Field] = &[
    may("OperatorIdentifier", Kind::Str),
    may("ActorType", named(ActorType::NAMES)),
    may("LastName", Kind::Str),
    may("FirstName", Kind::Str),
    may("LoginName", Kind::Str),
];

pub const UNIT_POSITION: &[Field] = &[
    should("UnitIdentifier", Kind::Str),
    should("PositionNumber", Kind::Int),
    may("PositionName", Kind::Str),
    may("X", Kind::Num),
    may("Y", Kind::Num),
    may_null("Z", Kind::Num),
    may("Rotation", Kind::Num),
    may("FlipX", Kind::Bool),
    may("FlipY", Kind::Bool),
    may("Status", named(UnitStatus::NAMES)),
];

pub const PROCESSED_UNIT: &[Field] = &[
    should("UnitIdentifier", Kind::Str),
    may_null("UnitPositionNumber", Kind::Int),
    should("UnitResult", named(ProcessingResult::NAMES)),
    may("UnitProcessData", Kind::Any),
];

pub const PERFORMANCE_IMPACT: &[Field] = &[should("Cause", named(PerformanceImpactCause::NAMES))];

pub const WORK_ORDER_IDENTIFIER: &[Field] =
    &[may("WorkOrderId", Kind::Str), may("Batch", Kind::Str)];

pub const REQUEST_RESULT: &[Field] = &[
    must("Result", named(StatusResult::NAMES)),
    should("ResultCode", Kind::Int),
    may("Message", Kind::Str),
];

pub const STAGE_INFORMATION: &[Field] = &[may("Stage", Kind::Object(STAGE))];

pub const HERMES_INFORMATION: &[Field] = &[may("Enabled", Kind::Bool), may("Version", Kind::Str)];

pub const OPERATING_REQUIREMENTS: &[Field] = &[
    may("MinimumHumidity", Kind::Num),
    may("MaximumHumidity", Kind::Num),
    may("MinimumTemperature", Kind::Num),
    may("MaximumTemperature", Kind::Num),
];

pub const SUPPORTED_TOPIC: &[Field] = &[
    should("TopicName", Kind::Str),
    may("TopicSupportType", named(TopicSupportType::NAMES)),
    may("SupportedMessages", Kind::List(&Kind::Str)),
];

pub const DIMENSIONAL_CONSTRAINTS: &[Field] = &[
    may("MinimumLength", Kind::Num),
    may("MaximumLength", Kind::Num),
    may("MinimumWidth", Kind::Num),
    may("MaximumWidth", Kind::Num),
    may("MinimumHeight", Kind::Num),
    may("MaximumHeight", Kind::Num),
    may("MinimumWeight", Kind::Num),
    may("MaximumWeight", Kind::Num),
    may("MinimumThickness", Kind::Num),
    may("MaximumThickness", Kind::Num),
];

pub const SLEEP_STATE: &[Field] = &[
    may("SleepName", Kind::Str),
    may("PowerSaving", Kind::Num),
    may("WakeupTime", Kind::TimeSpan),
];

pub const ENDPOINT: &[Field] = &[
    should("CFXHandle", Kind::Str),
    should("CFXVersion", Kind::Str),
    may("RequestNetworkUri", Kind::Str),
    may("RequestTargetAddress", Kind::Str),
    may("UniqueIdentifier", Kind::Str),
    may("FriendlyName", Kind::Str),
    may("Vendor", Kind::Str),
    may("ModelNumber", Kind::Str),
    may("SerialNumber", Kind::Str),
    may("SoftwareVersion", Kind::Str),
    may("FirmwareVersion", Kind::Str),
    may("OperatingSystem", numbered(OperatingSystem::NAMES)),
    may(
        "OperatingSystemPlatform",
        numbered(OperatingSystemPlatform::NAMES),
    ),
    may("OperatingSystemVersion", Kind::Str),
    may("Stages", Kind::List(&Kind::Object(STAGE_INFORMATION))),
    may("NumberOfLanes", Kind::Int),
    may("HermesInformation", Kind::Object(HERMES_INFORMATION)),
    may(
        "OperatingRequirements",
        Kind::Object(OPERATING_REQUIREMENTS),
    ),
    may(
        "SupportedTopics",
        Kind::List(&Kind::Object(SUPPORTED_TOPIC)),
    ),
    may(
        "SupportedPCBDimensions",
        Kind::Object(DIMENSIONAL_CONSTRAINTS),
    ),
    may("SleepStates", Kind::List(&Kind::Object(SLEEP_STATE))),
];

/// A material package. Its nested packages (leading, batch) are kept as JSON.
pub const MATERIAL_PACKAGE: &[Field] = &[
    should("UniqueIdentifier", Kind::Str),
    should("InternalPartNumber", Kind::Str),
    may("InternalPackageName", Kind::Str),
    may("Quantity", Kind::Num),
    may("LeadingMaterialPackage", Kind::Any),
    may("BatchId", Kind::Str),
    may("BatchMaterialPackage", Kind::Any),
    may("GreyZone", Kind::Num),
];

pub const INSTALLED_COMPONENT: &[Field] = &[
    should("ReferenceDesignator", Kind::Str),
    may("InstalledUnitIdentifier", Kind::Str),
    may_null("InstallationTime", Kind::DateTime),
    may("Stage", Kind::Object(STAGE)),
    may("ElectricalTest", Kind::Any),
    may("Tests", Kind::Any),
];

pub const INSTALLED_MATERIAL: &[Field] = &[
    should("UnitIdentifier", Kind::Str),
    may_null("UnitPositionNumber", Kind::Int),
    should("QuantityInstalled", Kind::Num),
    may("QuantityNonInstalled", Kind::Num),
    should("Material", Kind::Object(MATERIAL_PACKAGE)),
    may("CarrierLocation", Kind::Any),
    may(
        "InstalledComponents",
        Kind::List(&Kind::Object(INSTALLED_COMPONENT)),
    ),
    may("NonInstalledComponents", Kind::Any),
    may("ReferencePartNumber", Kind::Str),
];

pub const EMPTY: &[Field] = &[];

pub const STATION_STATE_CHANGED: &[Field] = &[
    should("OldState", Kind::State),
    Field {
        name: "OldStateDuration",
        kind: Kind::TimeSpan,
        need: Need::Should,
        nullable: true,
    },
    must("NewState", Kind::State),
    may("RelatedFault", Kind::Object(FAULT)),
];

pub const FAULT_OCCURRED: &[Field] = &[must("Fault", Kind::Object(FAULT))];

pub const FAULT_CLEARED: &[Field] = &[
    must("FaultOccurrenceId", Kind::Guid),
    may("Operator", Kind::Object(OPERATOR)),
];

pub const WORK_STARTED: &[Field] = &[
    should("PrimaryIdentifier", Kind::Str),
    may("HermesIdentifier", Kind::Str),
    must("TransactionID", Kind::Guid),
    may_null("Lane", Kind::Int),
    should("UnitCount", Kind::Int),
    may("Units", Kind::List(&Kind::Object(UNIT_POSITION))),
    may("RecipeName", Kind::Str),
    may("Revision", Kind::Str),
    may("RelevantSurface", named(Surface::NAMES)),
    may("WorkOrderIdentifier", Kind::Object(WORK_ORDER_IDENTIFIER)),
];

pub const WORK_COMPLETED: &[Field] = &[
    must("TransactionID", Kind::Guid),
    must("Result", named(WorkResult::NAMES)),
    should("PrimaryIdentifier", Kind::Str),
    may("HermesIdentifier", Kind::Str),
    should("UnitCount", Kind::Int),
    may("Units", Kind::List(&Kind::Object(UNIT_POSITION))),
    may(
        "PerformanceImpacts",
        Kind::List(&Kind::Object(PERFORMANCE_IMPACT)),
    ),
];

pub const UNITS_PROCESSED: &[Field] = &[
    must("TransactionId", Kind::Guid),
    must("OverallResult", named(ProcessingResult::NAMES)),
    may("CommonProcessData", Kind::Any),
    should("UnitProcessData", Kind::List(&Kind::Object(PROCESSED_UNIT))),
];

pub const MATERIALS_INSTALLED: &[Field] = &[
    must("TransactionId", Kind::Guid),
    must(
        "InstalledMaterials",
        Kind::List(&Kind::Object(INSTALLED_MATERIAL)),
    ),
];

pub const IDENTIFIERS_READ: &[Field] = &[
    should("PrimaryIdentifier", Kind::Str),
    may("HermesIdentifier", Kind::Str),
    may("Units", Kind::List(&Kind::Object(UNIT_POSITION))),
];

pub const IDENTIFIERS_NOT_READ: &[Field] = &[should("PositionsNotRead", Kind::List(&Kind::Int))];

pub const IDENTIFY_UNITS_RESPONSE: &[Field] = &[
    must("Result", Kind::Object(REQUEST_RESULT)),
    should("PrimaryIdentifier", Kind::Str),
    may("HermesIdentifier", Kind::Str),
    may("Units", Kind::List(&Kind::Object(UNIT_POSITION))),
];

pub const ENDPOINT_CONNECTED: &[Field] = &[
    must("CFXHandle", Kind::Str),
    should("RequestNetworkUri", Kind::Str),
    should("RequestTargetAddress", Kind::Str),
];

pub const HANDLE_ONLY: &[Field] = &[should("CFXHandle", Kind::Str)];

pub const HEARTBEAT: &[Field] = &[
    must("CFXHandle", Kind::Str),
    should("HeartbeatFrequency", Kind::TimeSpan),
    may("ActiveFaults", Kind::List(&Kind::Object(FAULT))),
    may("ActiveRecipes", Kind::Any),
];

pub const GET_ENDPOINT_INFORMATION_RESPONSE: &[Field] = &[
    must("Result", Kind::Object(REQUEST_RESULT)),
    should("EndpointInformation", Kind::Object(ENDPOINT)),
];

pub const ARE_YOU_THERE_RESPONSE: &[Field] = &[
    must("Result", Kind::Object(REQUEST_RESULT)),
    should("CFXHandle", Kind::Str),
    may("RequestNetworkUri", Kind::Str),
    may("RequestTargetAddress", Kind::Str),
];

pub const NOT_SUPPORTED_RESPONSE: &[Field] = &[must("RequestResult", Kind::Object(REQUEST_RESULT))];

/// `parent.name`, or `name` at the top.
pub(crate) fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}.{name}")
    }
}

/// Check an object's fields. Unknown fields (other than `$type`) are listed in one note.
pub fn check_object(
    map: &Map<String, Value>,
    fields: &[Field],
    path: &str,
    issues: &mut Vec<Issue>,
) {
    for field in fields {
        let here = join(path, field.name);
        let value = match map.get(field.name) {
            Some(value) => Some(value),
            None => match map
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(field.name))
            {
                Some((key, value)) => {
                    issues.push(Issue::warning(
                        join(path, key),
                        format!(
                            "written “{key}”: the SDK reads it, but CFX names it “{}”",
                            field.name
                        ),
                    ));
                    Some(value)
                }
                None => None,
            },
        };
        match value {
            Some(value) => check_value(value, field, &here, issues),
            None => match field.need {
                Need::Must => issues.push(Issue::error(here, "missing")),
                Need::Should => issues.push(Issue::warning(
                    here,
                    "missing: the SDK always writes it and reads a missing one as its default",
                )),
                Need::May => {}
            },
        }
    }
    let unknown: Vec<&str> = map
        .keys()
        .filter(|key| {
            key.as_str() != "$type"
                && !fields
                    .iter()
                    .any(|field| field.name.eq_ignore_ascii_case(key))
        })
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() && !fields.is_empty() {
        issues.push(Issue::note(
            path,
            format!(
                "fields CFX 2.1 does not define here: {}",
                unknown.join(", ")
            ),
        ));
    }
}

fn check_value(value: &Value, field: &Field, path: &str, issues: &mut Vec<Issue>) {
    if value.is_null() {
        if field.need == Need::Must {
            issues.push(Issue::error(
                path,
                format!("is null: it must be {}", field.kind.describe()),
            ));
        } else if field.kind.is_value_type() && !field.nullable {
            issues.push(Issue::error(
                path,
                format!(
                    "is null: the SDK cannot read null here, it must be {}",
                    field.kind.describe()
                ),
            ));
        }
        return;
    }
    check_kind(value, &field.kind, path, issues);
}

fn check_kind(value: &Value, kind: &Kind, path: &str, issues: &mut Vec<Issue>) {
    let wrong = |issues: &mut Vec<Issue>| {
        issues.push(Issue::error(
            path,
            format!("{} is not {}", short(value), kind.describe()),
        ));
    };
    match kind {
        Kind::Any => {}
        Kind::Str => match value {
            Value::String(_) => {}
            Value::Number(_) | Value::Bool(_) => issues.push(Issue::warning(
                path,
                format!("{} is not a string: the SDK reads it as text", short(value)),
            )),
            _ => wrong(issues),
        },
        Kind::Int => match value {
            Value::Number(number) => {
                if !number.as_i64().is_some_and(|n| i32::try_from(n).is_ok()) {
                    wrong(issues);
                }
            }
            Value::String(text) if text.trim().parse::<i32>().is_ok() => issues.push(Issue::warning(
                path,
                format!("{} is a string: the SDK reads it as a number", short(value)),
            )),
            _ => wrong(issues),
        },
        Kind::Num => match value {
            Value::Number(_) => {}
            Value::String(text) if text.trim().parse::<f64>().is_ok() => issues.push(Issue::warning(
                path,
                format!("{} is a string: the SDK reads it as a number", short(value)),
            )),
            _ => wrong(issues),
        },
        Kind::Bool => match value {
            Value::Bool(_) => {}
            Value::String(text) if matches!(text.trim().to_ascii_lowercase().as_str(), "true" | "false") => {
                issues.push(Issue::warning(path, format!("{} is a string: write true or false", short(value))));
            }
            _ => wrong(issues),
        },
        Kind::Guid => match value {
            Value::String(text) if uuid::Uuid::parse_str(text.trim()).is_ok() => {}
            _ => wrong(issues),
        },
        Kind::DateTime => match value {
            Value::String(text) => match Timestamp::parse(text) {
                Some((_, true)) => issues.push(Issue::warning(
                    path,
                    format!("{} has no time zone offset: readers take it as their own local time", short(value)),
                )),
                Some((_, false)) => {}
                None => wrong(issues),
            },
            _ => wrong(issues),
        },
        Kind::TimeSpan => match value {
            Value::String(text) if TimeSpan::parse(text).is_some() => {}
            _ => wrong(issues),
        },
        Kind::Enum(names, form) => check_enum(value, names, *form, path, issues),
        Kind::State => match ResourceState::read(value) {
            Some((_, StateForm::CodeString)) => {}
            Some((state, StateForm::Number)) => issues.push(Issue::note(
                path,
                format!("written as the number {}: the SDK reads it, and writes the string \"{}\"", state.0, state.0),
            )),
            Some((state, StateForm::Member)) => issues.push(Issue::note(
                path,
                format!("written as the member name: the SDK reads it, and writes \"{}\"", state.0),
            )),
            Some((state, StateForm::Legacy)) => issues.push(Issue::note(
                path,
                format!("a code from an older CFX version, read as \"{}\"", state.0),
            )),
            None => issues.push(Issue::error(
                path,
                format!(
                    "{} is not a resource state CFX defines (SEMI E10 codes such as \"1100\" or \"5300\"); the SDK passes an unknown number through",
                    short(value)
                ),
            )),
        },
        Kind::Object(fields) => match value {
            Value::Object(map) => check_object(map, fields, path, issues),
            _ => wrong(issues),
        },
        Kind::List(item) => match value {
            Value::Array(items) => {
                for (index, element) in items.iter().enumerate() {
                    let here = format!("{path}[{index}]");
                    if element.is_null() {
                        if item.is_value_type() {
                            issues.push(Issue::error(here, "is null: the SDK cannot read null here"));
                        }
                    } else {
                        check_kind(element, item, &here, issues);
                    }
                }
            }
            _ => wrong(issues),
        },
        Kind::Dict => match value {
            Value::Object(map) => {
                for (key, entry) in map {
                    if !(entry.is_string() || entry.is_null()) {
                        issues.push(Issue::error(join(path, key), format!("{} is not a string", short(entry))));
                    }
                }
            }
            _ => wrong(issues),
        },
    }
}

fn check_enum(value: &Value, names: &[&str], form: EnumForm, path: &str, issues: &mut Vec<Issue>) {
    let list = || names.join(", ");
    match value {
        Value::String(text) => {
            let text = text.trim();
            if names.contains(&text) {
                return;
            }
            if names.iter().any(|name| name.eq_ignore_ascii_case(text)) {
                return;
            }
            if let Ok(index) = text.parse::<usize>()
                && index < names.len()
            {
                issues.push(Issue::note(
                    path,
                    format!("“{text}” is read as {}", names[index]),
                ));
                return;
            }
            issues.push(Issue::error(
                path,
                format!("“{text}” is not one of {}", list()),
            ));
        }
        Value::Number(number) => match number.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(index) if index < names.len() => {
                if form == EnumForm::Name {
                    issues.push(Issue::note(
                        path,
                        format!("written as the number {index}: the SDK reads it as {}, and writes the name", names[index]),
                    ));
                }
            }
            _ => issues.push(Issue::error(
                path,
                format!(
                    "{number} is not one of {}; the SDK passes it on as an undefined value",
                    list()
                ),
            )),
        },
        _ => issues.push(Issue::error(
            path,
            format!("{} is not one of {}", short(value), list()),
        )),
    }
}

/// A value, shortened for a message.
pub(crate) fn short(value: &Value) -> String {
    let text = value.to_string();
    if text.chars().count() > 40 {
        let cut: String = text.chars().take(37).collect();
        format!("{cut}…")
    } else {
        text
    }
}

/// The fields of the envelope.
pub const ENVELOPE: &[Field] = &[
    must("MessageName", Kind::Str),
    should("Version", Kind::Str),
    must("TimeStamp", Kind::DateTime),
    must("UniqueID", Kind::Guid),
    should("Source", Kind::Str),
    may("Target", Kind::Str),
    may("RequestID", Kind::Str),
    must("MessageBody", Kind::Any),
];
