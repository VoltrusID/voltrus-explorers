//! CFX enumerations.
//!
//! The SDK marks most of its enums with Newtonsoft's `StringEnumConverter`, so they are written as their names
//! (`"Error"`) and read from a name (any case) or a number. A few (`OperatingSystem`, `OperatingSystemPlatform`)
//! have no converter and are written as numbers. [`ResourceState`] has its own converter: written as the code
//! string (`"1100"`), read from that string, the number, or the member name.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use serde_json::Value;

/// How an enum is written on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnumForm {
    /// Its member name (`StringEnumConverter`).
    Name,
    /// Its index (no converter).
    Number,
}

macro_rules! cfx_enum {
    ($(#[$meta:meta])* $name:ident, $form:ident { $($variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const NAMES: &'static [&'static str] = &[$(stringify!($variant)),+];
            pub const ALL: &'static [$name] = &[$($name::$variant),+];
            pub const FORM: EnumForm = EnumForm::$form;

            pub fn name(self) -> &'static str {
                Self::NAMES[self as usize]
            }

            /// A member by name, any case (as Newtonsoft reads them).
            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| v.name().eq_ignore_ascii_case(name.trim()))
            }

            pub fn from_index(index: i64) -> Option<Self> {
                usize::try_from(index).ok().and_then(|i| Self::ALL.get(i).copied())
            }

            fn from_json(value: &Value) -> Option<Self> {
                match value {
                    Value::String(text) => Self::from_name(text),
                    Value::Number(number) => number.as_i64().and_then(Self::from_index),
                    _ => None,
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                match Self::FORM {
                    EnumForm::Name => serializer.serialize_str(self.name()),
                    EnumForm::Number => serializer.serialize_u64(*self as u64),
                }
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = Value::deserialize(deserializer)?;
                Self::from_json(&value).ok_or_else(|| {
                    de::Error::custom(format!("{value} is not a {}", stringify!($name)))
                })
            }
        }
    };
}

cfx_enum!(
    /// What caused a fault.
    FaultCause,
    Name {
        LoadError,
        UnloadError,
        AutoSafetyStop,
        SafetyStop,
        QualityCheck,
        RemoteStop,
        MechanicalFailure,
        SoftwareFailure,
        PowerFailure,
        MissingDocumentation,
        Refill,
        MsdExpired,
        MaterialExpired,
        MissingComponent,
        ElectricalFailure,
        ServicesFailure,
        ProcessError,
        RejectedComponent,
    }
);
cfx_enum!(
    /// How serious a fault is.
    FaultSeverity,
    Name {
        Information,
        Warning,
        Error,
        Alarm
    }
);
cfx_enum!(
    /// Which side of a machine a fault is on.
    SideLocation,
    Name {
        Unknown,
        Right,
        Left,
        Both
    }
);
cfx_enum!(
    /// Whether a fault can be handled locally or remotely.
    AccessType,
    Name {
        Unknown,
        Ignore,
        Local,
        Remote
    }
);
cfx_enum!(
    /// How a unit of work ended.
    WorkResult,
    Name {
        Completed,
        Failed,
        Aborted,
        Skipped
    }
);
cfx_enum!(
    /// The result of processing units.
    ProcessingResult,
    Name {
        Succeeded,
        Failed,
        Error,
        Aborted,
        Skipped
    }
);
cfx_enum!(
    /// The result of a request.
    StatusResult,
    Name {
        Success,
        PartialSuccess,
        Failed,
        Warning
    }
);
cfx_enum!(
    /// Which side of a board work was done on.
    Surface,
    Name {
        Unspecified,
        PrimarySurface,
        SecondarySurface
    }
);
cfx_enum!(
    /// A unit's status in a panel.
    UnitStatus,
    Name {
        Pass,
        Fail,
        Scrap,
        Skip
    }
);
cfx_enum!(
    /// Who an operator is.
    ActorType,
    Name {
        Human,
        Robot,
        RemoteSystem
    }
);
cfx_enum!(
    /// What a stage of a machine does.
    StageType,
    Name { Work, Buffer }
);
cfx_enum!(
    /// Why work was slower than it could have been.
    PerformanceImpactCause,
    Name {
        AlternativeTrackUsed,
        DeactivatedSegmentOnHead,
        VisionSystemDumpAlwaysActivated,
        AdditionalImageAcquisition,
        LowFeederSpeed,
        GangPickNoParallelPick,
    }
);
cfx_enum!(
    /// Whether an endpoint publishes or consumes a topic.
    TopicSupportType,
    Name {
        Publisher,
        Consumer,
        PublisherConsumer
    }
);
cfx_enum!(
    /// The operating system an endpoint runs on. The SDK writes it as a number.
    OperatingSystem,
    Number {
        Other,
        OtherEmbedded,
        WindowsXP,
        Windows7,
        WindowsVista,
        Windows8,
        Windows10,
        WindowsServer2008,
        WindowsServer2008R2,
        WindowsServer2012,
        WindowsServer2016,
        WindowsCE,
        WindowsEmbedded,
        WindowsCompact,
        WindowsIoTCore,
        UbuntuLinux,
        FedoraLinux,
        LinuxMint,
        PCLinuxOS,
        DebianLinux,
        OtherLinux,
        AppleMacOS,
        AppleIOS,
        Raspbian,
        Windows11,
    }
);
cfx_enum!(
    /// The processor platform an endpoint runs on. The SDK writes it as a number.
    OperatingSystemPlatform,
    Number {
        Other,
        Platform32bit,
        Platform64bit,
        ARM32,
        ARM64
    }
);

/// A SEMI E10 / E58 resource state, by its CFX code. The first digit is the state group: 1 productive,
/// 2 standby, 3 engineering, 4 scheduled downtime, 5 unscheduled downtime, 6 non-scheduled time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ResourceState(pub u16);

/// The state group of a [`ResourceState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StateGroup {
    Productive,
    Standby,
    Engineering,
    ScheduledDowntime,
    UnscheduledDowntime,
    NonScheduled,
}

impl StateGroup {
    pub const ALL: [StateGroup; 6] = [
        Self::Productive,
        Self::Standby,
        Self::Engineering,
        Self::ScheduledDowntime,
        Self::UnscheduledDowntime,
        Self::NonScheduled,
    ];

    /// The SEMI E10 abbreviation.
    pub fn code(self) -> &'static str {
        match self {
            Self::Productive => "PRD",
            Self::Standby => "SBY",
            Self::Engineering => "ENG",
            Self::ScheduledDowntime => "SDT",
            Self::UnscheduledDowntime => "USD",
            Self::NonScheduled => "NST",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Productive => "Productive",
            Self::Standby => "Standby",
            Self::Engineering => "Engineering",
            Self::ScheduledDowntime => "Scheduled downtime",
            Self::UnscheduledDowntime => "Unscheduled downtime",
            Self::NonScheduled => "Non-scheduled",
        }
    }

    /// Whether the equipment is up: productive, standby or engineering (E10 uptime).
    pub fn is_up(self) -> bool {
        matches!(self, Self::Productive | Self::Standby | Self::Engineering)
    }
}

impl ResourceState {
    /// Every code the SDK defines, with its member name.
    pub const KNOWN: &'static [(u16, &'static str)] = &[
        (1000, "PRD"),
        (1100, "PRD_RegularWork"),
        (1200, "PRD_WorkForThirdParties"),
        (1300, "PRD_Rework"),
        (1400, "PRD_Engineering"),
        (2000, "SBY"),
        (2100, "SBY_NoOperator"),
        (2200, "SBY_NoProduct"),
        (2201, "SBY_NoProductBlocked"),
        (2202, "SBY_NoProductStarved"),
        (2300, "SBY_NoSupportTool"),
        (2400, "SBY_AssociatedClusterModuleDown"),
        (2500, "SBY_NoHost"),
        (3000, "ENG"),
        (3100, "ENG_ProcessExperiments"),
        (3200, "ENG_EquipmentExperiments"),
        (4000, "SDT"),
        (4100, "SDT_UserMaintenanceDelay"),
        (4200, "SDT_SuppliedMaintenanceDelay"),
        (4300, "SDT_PreventiveMaintenance"),
        (4400, "SDT_ChangeOfConsumables"),
        (4500, "SDT_Setup"),
        (4600, "SDT_ProductionTest"),
        (4700, "SDT_FacilitiesRelated"),
        (5000, "USD"),
        (5100, "USD_UserMaintentanceDelay"),
        (5200, "USD_SuppliedMaintenanceDelay"),
        (5300, "USD_Repair"),
        (5400, "USD_OutOfSpecInputMaterial"),
        (5500, "USD_ChangeOfConsumables"),
        (5600, "USD_FacilitiesRelated"),
        (6000, "NST"),
        (6100, "NST_UnworkedShifts"),
        (6200, "NST_EquipmentInstallation"),
        (6300, "NST_EquipmentModifications"),
        (6400, "NST_OfflineTraining"),
        (6500, "NST_ShutdownAndStartup"),
    ];

    pub const PRODUCTIVE: Self = Self(1100);
    pub const STANDBY_NO_PRODUCT: Self = Self(2200);
    pub const STANDBY_STARVED: Self = Self(2202);
    pub const ENGINEERING: Self = Self(3000);
    pub const SETUP: Self = Self(4500);
    pub const UNSCHEDULED_REPAIR: Self = Self(5300);
    pub const UNSCHEDULED: Self = Self(5000);
    pub const NON_SCHEDULED: Self = Self(6000);

    pub fn code(self) -> u16 {
        self.0
    }

    pub fn is_known(self) -> bool {
        Self::KNOWN.iter().any(|(code, _)| *code == self.0)
    }

    /// The SDK's member name, e.g. `SBY_NoProductStarved`.
    pub fn member(self) -> Option<&'static str> {
        Self::KNOWN
            .iter()
            .find(|(code, _)| *code == self.0)
            .map(|(_, name)| *name)
    }

    pub fn group(self) -> Option<StateGroup> {
        match self.0 / 1000 {
            1 => Some(StateGroup::Productive),
            2 => Some(StateGroup::Standby),
            3 => Some(StateGroup::Engineering),
            4 => Some(StateGroup::ScheduledDowntime),
            5 => Some(StateGroup::UnscheduledDowntime),
            6 => Some(StateGroup::NonScheduled),
            _ => None,
        }
    }

    /// `1100 PRD_RegularWork`, or the bare code when the SDK does not name it.
    pub fn label(self) -> String {
        match self.member() {
            Some(member) => format!("{} {member}", self.0),
            None => self.0.to_string(),
        }
    }

    /// Read a state the way the SDK's converter does: the code as a string or number, the member name (any case),
    /// or the legacy `22A0` / `22B0` codes. Returns the state and how it was written.
    pub fn read(value: &Value) -> Option<(Self, StateForm)> {
        match value {
            Value::String(text) => {
                let text = text.trim();
                match text.to_ascii_uppercase().as_str() {
                    "22A0" => return Some((Self(2201), StateForm::Legacy)),
                    "22B0" => return Some((Self(2202), StateForm::Legacy)),
                    _ => {}
                }
                if let Ok(code) = text.parse::<u16>() {
                    let state = Self(code);
                    return state.is_known().then_some((state, StateForm::CodeString));
                }
                Self::KNOWN
                    .iter()
                    .find(|(_, name)| name.eq_ignore_ascii_case(text))
                    .map(|(code, _)| (Self(*code), StateForm::Member))
            }
            Value::Number(number) => {
                let code = u16::try_from(number.as_u64()?).ok()?;
                let state = Self(code);
                state.is_known().then_some((state, StateForm::Number))
            }
            _ => None,
        }
    }
}

/// How a [`ResourceState`] was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateForm {
    /// `"1100"`: what the SDK writes.
    CodeString,
    /// `1100`: the SDK reads it (Newtonsoft takes an enum's value).
    Number,
    /// `"PRD_RegularWork"`: the SDK reads it.
    Member,
    /// `"22A0"` / `"22B0"`, codes of older CFX versions.
    Legacy,
}

impl std::fmt::Display for ResourceState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label())
    }
}

impl Serialize for ResourceState {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for ResourceState {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::read(&value)
            .map(|(state, _)| state)
            .ok_or_else(|| de::Error::custom(format!("{value} is not a resource state")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn named_enums_write_names_and_read_names_or_numbers() {
        assert_eq!(
            serde_json::to_value(FaultSeverity::Error).ok(),
            Some(json!("Error"))
        );
        assert_eq!(
            serde_json::from_value::<FaultSeverity>(json!("error")).ok(),
            Some(FaultSeverity::Error)
        );
        assert_eq!(
            serde_json::from_value::<FaultSeverity>(json!(2)).ok(),
            Some(FaultSeverity::Error)
        );
        assert!(serde_json::from_value::<FaultSeverity>(json!("Critical")).is_err());
        assert!(serde_json::from_value::<FaultSeverity>(json!(9)).is_err());
        assert_eq!(
            serde_json::to_value(OperatingSystem::UbuntuLinux).ok(),
            Some(json!(15))
        );
    }

    #[test]
    fn resource_states_write_the_code_string_and_read_every_sdk_form() {
        assert_eq!(
            serde_json::to_value(ResourceState(2202)).ok(),
            Some(json!("2202"))
        );
        for (value, form) in [
            (json!("1100"), StateForm::CodeString),
            (json!(1100), StateForm::Number),
            (json!("prd_regularwork"), StateForm::Member),
        ] {
            assert_eq!(
                ResourceState::read(&value),
                Some((ResourceState(1100), form))
            );
        }
        assert_eq!(
            ResourceState::read(&json!("22B0")),
            Some((ResourceState(2202), StateForm::Legacy))
        );
        assert_eq!(ResourceState::read(&json!(1234)), None);
        assert_eq!(
            ResourceState(5300).group(),
            Some(StateGroup::UnscheduledDowntime)
        );
        assert_eq!(ResourceState(2202).label(), "2202 SBY_NoProductStarved");
    }
}
