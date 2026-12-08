//! The sample messages of the SDK interop harness (`interop/sdk/Program.cs`, `Samples()`), built here as Voltrus
//! types with the same values. The SDK's JSON of each (`tests/fixtures/sdk`) must read back as exactly these, and
//! these, written by Voltrus, must read in the SDK without losing a field.

#![allow(dead_code)]

use std::collections::BTreeMap;

use mt_cfx::enums::*;
use mt_cfx::messages::*;
use mt_cfx::structures::*;
use mt_cfx::time::{TimeSpan, Timestamp};
use mt_cfx::{Body, Envelope};
use uuid::Uuid;

pub const AT: &str = "2026-12-08T11:25:18.4+07:00";

fn id(text: &str) -> Uuid {
    Uuid::parse_str(text).expect("sample GUID")
}

pub fn at() -> Timestamp {
    Timestamp::parse(AT).expect("sample time").0
}

pub fn fault() -> Fault {
    Fault {
        transaction_id: Some(id("0b9f3a52-4f43-4b8a-9d55-0f6d1c2e7a01")),
        cause: FaultCause::MechanicalFailure,
        severity: FaultSeverity::Error,
        fault_code: Some("RF-CONV-017".into()),
        fault_occurrence_id: id("6f1c1b4e-9a63-4c4f-a0a3-6d3b8e2f9c10"),
        lane: Some(1),
        stage: Some(Stage {
            stage_sequence: 11,
            stage_name: Some("Cooling".into()),
            stage_type: StageType::Work,
        }),
        side_location: SideLocation::Left,
        access_type: AccessType::Local,
        description: Some("Conveyor jam at the oven exit".into()),
        description_translations: Some(BTreeMap::from([(
            "de".into(),
            "Förderbandstau am Ofenausgang".into(),
        )])),
        occurred_at: at(),
        due_date_time: None,
    }
}

pub fn units() -> Vec<UnitPosition> {
    vec![
        UnitPosition {
            unit_identifier: Some("PCB-00042-1".into()),
            position_number: 1,
            position_name: Some("Circuit 1".into()),
            x: 60.0,
            y: 40.0,
            z: None,
            rotation: 0.0,
            flip_x: false,
            flip_y: false,
            status: UnitStatus::Pass,
        },
        UnitPosition {
            unit_identifier: Some("PCB-00042-2".into()),
            position_number: 2,
            position_name: Some("Circuit 2".into()),
            x: 170.0,
            y: 40.0,
            z: Some(1.6),
            rotation: 180.0,
            flip_x: true,
            flip_y: false,
            status: UnitStatus::Fail,
        },
    ]
}

pub fn endpoint(handle: &str) -> Endpoint {
    Endpoint {
        cfx_handle: Some(handle.into()),
        cfx_version: Some("2.1".into()),
        request_network_uri: Some("amqp://127.0.0.1:5673".into()),
        request_target_address: Some(handle.into()),
        unique_identifier: Some("SDK-0001".into()),
        friendly_name: Some("SDK interop endpoint".into()),
        vendor: Some("IPC CFX SDK".into()),
        model_number: Some("INTEROP-1".into()),
        serial_number: Some("SN-0001".into()),
        software_version: Some("2.1.1".into()),
        firmware_version: Some("1.0".into()),
        operating_system: OperatingSystem::UbuntuLinux,
        operating_system_platform: OperatingSystemPlatform::Platform64bit,
        operating_system_version: Some("22.04".into()),
        stages: Some(vec![StageInformation {
            stage: Some(Stage {
                stage_sequence: 1,
                stage_name: Some("Head 1".into()),
                stage_type: StageType::Work,
            }),
        }]),
        number_of_lanes: 2,
        hermes_information: Some(HermesInformation {
            enabled: true,
            version: Some("1.6".into()),
        }),
        operating_requirements: Some(OperatingRequirements {
            minimum_humidity: 30.0,
            maximum_humidity: 70.0,
            minimum_temperature: 18.0,
            maximum_temperature: 28.0,
        }),
        supported_topics: Some(vec![SupportedTopic {
            topic_name: Some("CFX.ResourcePerformance".into()),
            topic_support_type: TopicSupportType::Publisher,
            supported_messages: Some(vec!["StationStateChanged".into(), "FaultOccurred".into()]),
        }]),
        supported_pcb_dimensions: Some(DimensionalConstraints {
            minimum_length: 50.0,
            maximum_length: 510.0,
            minimum_width: 50.0,
            maximum_width: 460.0,
            maximum_thickness: 4.0,
            ..DimensionalConstraints::default()
        }),
        sleep_states: Some(vec![SleepState {
            sleep_name: Some("Idle".into()),
            power_saving: 0.35,
            wakeup_time: TimeSpan::from_millis(15_000),
        }]),
    }
}

const TRANSACTION: &str = "2e5c6b1a-7d0f-4c3e-8a9b-1c2d3e4f5a6b";

fn result(result: StatusResult, code: i32, message: Option<&str>) -> RequestResult {
    RequestResult {
        result,
        result_code: code,
        message: message.map(str::to_owned),
    }
}

/// The samples by their short name, in the harness's order.
pub fn samples() -> Vec<(&'static str, Body)> {
    vec![
        (
            "StationStateChanged",
            StationStateChanged {
                old_state: ResourceState(2202),
                old_state_duration: Some(TimeSpan::from_millis(4520)),
                new_state: ResourceState(1100),
                related_fault: None,
            }
            .into(),
        ),
        ("FaultOccurred", FaultOccurred { fault: fault() }.into()),
        (
            "FaultCleared",
            FaultCleared {
                fault_occurrence_id: id("6f1c1b4e-9a63-4c4f-a0a3-6d3b8e2f9c10"),
                operator: Some(Operator {
                    operator_identifier: Some("OP-0042".into()),
                    actor_type: ActorType::Human,
                    last_name: Some("Lee".into()),
                    first_name: Some("Sam".into()),
                    login_name: Some("slee".into()),
                }),
            }
            .into(),
        ),
        (
            "WorkStarted",
            WorkStarted {
                primary_identifier: Some("PCB-00042".into()),
                hermes_identifier: Some("H-00000042".into()),
                transaction_id: id(TRANSACTION),
                lane: Some(1),
                unit_count: 2,
                units: Some(units()),
                recipe_name: Some("CTRL-BOARD-A".into()),
                revision: Some("C".into()),
                relevant_surface: Surface::PrimarySurface,
                work_order_identifier: Some(WorkOrderIdentifier {
                    work_order_id: Some("WO-2026-0917".into()),
                    batch: Some("B-12".into()),
                }),
            }
            .into(),
        ),
        (
            "WorkCompleted",
            WorkCompleted {
                transaction_id: id(TRANSACTION),
                result: WorkResult::Failed,
                primary_identifier: Some("PCB-00042".into()),
                hermes_identifier: Some("H-00000042".into()),
                unit_count: 2,
                units: Some(units()),
                performance_impacts: Some(vec![PerformanceImpact {
                    cause: PerformanceImpactCause::LowFeederSpeed,
                }]),
            }
            .into(),
        ),
        (
            "UnitsProcessed",
            UnitsProcessed {
                transaction_id: id(TRANSACTION),
                overall_result: ProcessingResult::Failed,
                common_process_data: serde_json::Value::Null,
                unit_process_data: Some(vec![
                    ProcessedUnit {
                        unit_identifier: Some("PCB-00042-1".into()),
                        unit_position_number: Some(1),
                        unit_result: ProcessingResult::Succeeded,
                        unit_process_data: serde_json::Value::Null,
                    },
                    ProcessedUnit {
                        unit_identifier: Some("PCB-00042-2".into()),
                        unit_position_number: Some(2),
                        unit_result: ProcessingResult::Failed,
                        unit_process_data: serde_json::Value::Null,
                    },
                ]),
            }
            .into(),
        ),
        (
            "MaterialsInstalled",
            MaterialsInstalled {
                transaction_id: id(TRANSACTION),
                installed_materials: Some(vec![InstalledMaterial {
                    unit_identifier: Some("PCB-00042-1".into()),
                    unit_position_number: Some(1),
                    quantity_installed: 24.0,
                    quantity_non_installed: 1.0,
                    material: Some(MaterialPackage {
                        unique_identifier: Some("REEL-CAP-0402-100N-003".into()),
                        internal_part_number: Some("CAP-0402-100N".into()),
                        quantity: 4976.0,
                        batch_id: Some("LOT-2611".into()),
                        ..MaterialPackage::default()
                    }),
                    carrier_location: serde_json::Value::Null,
                    installed_components: Some(vec![InstalledComponent {
                        reference_designator: Some("C101".into()),
                        installed_unit_identifier: Some("PCB-00042-1".into()),
                        installation_time: Some(at()),
                        stage: None,
                        electrical_test: serde_json::Value::Null,
                        tests: serde_json::Value::Null,
                    }]),
                    non_installed_components: serde_json::json!([]),
                    reference_part_number: None,
                }]),
            }
            .into(),
        ),
        (
            "IdentifiersRead",
            IdentifiersRead {
                primary_identifier: Some("PCB-00042".into()),
                hermes_identifier: Some("H-00000042".into()),
                units: Some(units()),
            }
            .into(),
        ),
        (
            "IdentifiersNotRead",
            IdentifiersNotRead {
                positions_not_read: Some(vec![2]),
            }
            .into(),
        ),
        ("IdentifyUnitsRequest", IdentifyUnitsRequest {}.into()),
        (
            "IdentifyUnitsResponse",
            IdentifyUnitsResponse {
                result: result(StatusResult::Success, 0, Some("OK")),
                primary_identifier: Some("PCB-00042".into()),
                hermes_identifier: None,
                units: Some(units()),
            }
            .into(),
        ),
        (
            "EndpointConnected",
            EndpointConnected {
                cfx_handle: Some("SDK.LINE.PLACER".into()),
                request_network_uri: Some("amqp://127.0.0.1:5673".into()),
                request_target_address: Some("SDK.LINE.PLACER".into()),
            }
            .into(),
        ),
        (
            "EndpointShuttingDown",
            EndpointShuttingDown {
                cfx_handle: Some("SDK.LINE.PLACER".into()),
            }
            .into(),
        ),
        (
            "Heartbeat",
            Heartbeat {
                cfx_handle: Some("SDK.LINE.PLACER".into()),
                heartbeat_frequency: TimeSpan::from_millis(10_000),
                active_faults: Some(vec![fault()]),
                active_recipes: serde_json::Value::Null,
            }
            .into(),
        ),
        (
            "GetEndpointInformationRequest",
            GetEndpointInformationRequest {
                cfx_handle: Some("SDK.LINE.PLACER".into()),
            }
            .into(),
        ),
        (
            "GetEndpointInformationResponse",
            GetEndpointInformationResponse {
                result: result(StatusResult::Success, 0, None),
                endpoint_information: Some(endpoint("SDK.LINE.PLACER")),
            }
            .into(),
        ),
        (
            "AreYouThereRequest",
            AreYouThereRequest {
                cfx_handle: Some("SDK.LINE.PLACER".into()),
            }
            .into(),
        ),
        (
            "AreYouThereResponse",
            AreYouThereResponse {
                result: result(StatusResult::Success, 0, None),
                cfx_handle: Some("SDK.LINE.PLACER".into()),
                request_network_uri: Some("amqp://127.0.0.1:5673".into()),
                request_target_address: Some("SDK.LINE.PLACER".into()),
            }
            .into(),
        ),
        (
            "NotSupportedResponse",
            NotSupportedResponse {
                request_result: result(StatusResult::Failed, -1, Some("Not supported")),
            }
            .into(),
        ),
    ]
}

/// A sample wrapped as the harness wraps it (`Wrap`).
pub fn envelope(short: &str, body: Body) -> Envelope {
    let mut envelope = Envelope::new("SDK.LINE.PLACER", body).at(at());
    envelope.unique_id = id("9a1d2c3b-4e5f-4a6b-8c7d-0e1f2a3b4c5d");
    if short.ends_with("Request") {
        envelope.target = Some("VOLTRUS.LINE.AOI01".into());
        envelope.request_id = Some("REQUEST-1f2e3d4c-5b6a-4978-8695-a4b3c2d1e0f9".into());
    }
    if short.ends_with("Response") {
        envelope.target = Some("VOLTRUS.TOOLS".into());
        envelope.request_id = Some("REQUEST-1f2e3d4c-5b6a-4978-8695-a4b3c2d1e0f9".into());
    }
    envelope
}

pub fn sample(short: &str) -> Envelope {
    let body = samples()
        .into_iter()
        .find(|(name, _)| *name == short)
        .map(|(_, body)| body)
        .unwrap_or_else(|| panic!("no sample {short}"));
    envelope(short, body)
}

pub fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/sdk/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path}: {err}"))
}
