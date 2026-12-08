//! A simulated SMT line of three CFX endpoints: a placement machine, a reflow oven and an AOI (automated optical
//! inspection) system with a barcode reader. Boards arrive at the placer every takt and flow through the line;
//! each station reports what a real one would:
//!
//! - `EndpointConnected` when it starts, `EndpointShuttingDown` when it stops, a `Heartbeat` every few seconds;
//! - `StationStateChanged` between productive (1100), starved (2202) and unscheduled repair (5300);
//! - `WorkStarted` / `WorkCompleted` per board, `MaterialsInstalled` from the placer, `IdentifiersRead` and
//!   `UnitsProcessed` (pass or fail) from the AOI;
//! - `FaultOccurred` / `FaultCleared`: a feeder running low on the placer now and then (a warning, it keeps
//!   working), a conveyor jam in the oven (an error: the oven stops for a while), and any fault raised by hand.
//!
//! Requests: `GetEndpointInformation` (full endpoint information), `AreYouThere`, `IdentifyUnits` (the AOI's
//! reader); anything else is answered with `NotSupportedResponse`, as the SDK does.
//!
//! The line is driven by the caller's clock ([`Line::tick`] with a time in ms) and a seeded generator, so a test
//! gets the same messages every run.

use std::collections::VecDeque;

use uuid::Uuid;

use crate::enums::{
    AccessType, FaultCause, FaultSeverity, OperatingSystem, OperatingSystemPlatform,
    ProcessingResult, ResourceState, SideLocation, StageType, StatusResult, Surface,
    TopicSupportType, UnitStatus, WorkResult,
};
use crate::envelope::{CFX_VERSION, Envelope};
use crate::messages::{
    AreYouThereResponse, Body, EndpointConnected, EndpointShuttingDown, FaultCleared,
    FaultOccurred, GetEndpointInformationResponse, Heartbeat, IdentifiersRead,
    IdentifyUnitsResponse, MaterialsInstalled, NotSupportedResponse, StationStateChanged,
    UnitsProcessed, WorkCompleted, WorkStarted,
};
use crate::structures::{
    DimensionalConstraints, Endpoint, Fault, HermesInformation, InstalledComponent,
    InstalledMaterial, MaterialPackage, OperatingRequirements, Operator, ProcessedUnit,
    RequestResult, SleepState, Stage, StageInformation, SupportedTopic, UnitPosition,
    WorkOrderIdentifier,
};
use crate::time::{TimeSpan, Timestamp};

/// The kind of machine a simulated station plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Machine {
    Placer,
    Reflow,
    Aoi,
}

impl Machine {
    pub const ALL: [Machine; 3] = [Self::Placer, Self::Reflow, Self::Aoi];

    /// The handle's last part.
    pub fn id(self) -> &'static str {
        match self {
            Self::Placer => "PLACER01",
            Self::Reflow => "REFLOW01",
            Self::Aoi => "AOI01",
        }
    }

    pub fn friendly_name(self) -> &'static str {
        match self {
            Self::Placer => "Placement machine (simulated)",
            Self::Reflow => "Reflow oven (simulated)",
            Self::Aoi => "AOI system (simulated)",
        }
    }

    fn model(self) -> &'static str {
        match self {
            Self::Placer => "SIM-PLACE-2",
            Self::Reflow => "SIM-REFLOW-10Z",
            Self::Aoi => "SIM-AOI-3D",
        }
    }

    /// The nominal cycle, ms.
    pub fn cycle_ms(self) -> u64 {
        match self {
            Self::Placer => 3_200,
            Self::Reflow => 3_500,
            Self::Aoi => 2_800,
        }
    }

    fn stages(self) -> Vec<(&'static str, StageType)> {
        match self {
            Self::Placer => vec![
                ("Input conveyor", StageType::Buffer),
                ("Head 1", StageType::Work),
                ("Head 2", StageType::Work),
            ],
            Self::Reflow => (1..=10)
                .map(|zone| (ZONES[zone - 1], StageType::Work))
                .chain([("Cooling", StageType::Work)])
                .collect(),
            Self::Aoi => vec![
                ("Barcode reader", StageType::Work),
                ("Inspection", StageType::Work),
            ],
        }
    }

    fn published(self) -> &'static [&'static str] {
        const COMMON: &[&str] = &[
            "CFX.EndpointConnected",
            "CFX.EndpointShuttingDown",
            "CFX.Heartbeat",
            "CFX.ResourcePerformance.StationStateChanged",
            "CFX.ResourcePerformance.FaultOccurred",
            "CFX.ResourcePerformance.FaultCleared",
            "CFX.Production.WorkStarted",
            "CFX.Production.WorkCompleted",
        ];
        match self {
            Self::Placer => &[
                "CFX.EndpointConnected",
                "CFX.EndpointShuttingDown",
                "CFX.Heartbeat",
                "CFX.ResourcePerformance.StationStateChanged",
                "CFX.ResourcePerformance.FaultOccurred",
                "CFX.ResourcePerformance.FaultCleared",
                "CFX.Production.WorkStarted",
                "CFX.Production.WorkCompleted",
                "CFX.Production.Assembly.MaterialsInstalled",
            ],
            Self::Reflow => COMMON,
            Self::Aoi => &[
                "CFX.EndpointConnected",
                "CFX.EndpointShuttingDown",
                "CFX.Heartbeat",
                "CFX.ResourcePerformance.StationStateChanged",
                "CFX.ResourcePerformance.FaultOccurred",
                "CFX.ResourcePerformance.FaultCleared",
                "CFX.Production.WorkStarted",
                "CFX.Production.WorkCompleted",
                "CFX.Production.Processing.UnitsProcessed",
                "CFX.Sensor.Identification.IdentifiersRead",
            ],
        }
    }
}

const ZONES: [&str; 10] = [
    "Zone 1", "Zone 2", "Zone 3", "Zone 4", "Zone 5", "Zone 6", "Zone 7", "Zone 8", "Zone 9",
    "Zone 10",
];

/// How a simulated line runs.
#[derive(Clone, Debug, PartialEq)]
pub struct LineOptions {
    /// Handle prefix: stations are `<prefix>.PLACER01` and so on.
    pub prefix: String,
    /// The URI requests reach the stations at, as `EndpointConnected` reports it.
    pub request_uri: String,
    /// A board enters the line every takt, ms.
    pub takt_ms: u64,
    /// Share of boards the AOI fails, 0..=1.
    pub aoi_fail_rate: f64,
    /// Extra placer cycle per board, ms (a slowly worn nozzle): 0 for none.
    pub placer_drift_ms: u64,
    /// Heartbeat period, ms; 0 for none.
    pub heartbeat_ms: u64,
    /// Random conveyor jams in the oven and feeder warnings on the placer.
    pub random_faults: bool,
    pub seed: u64,
}

impl Default for LineOptions {
    fn default() -> Self {
        Self {
            prefix: "LINE1.SMT".into(),
            request_uri: "amqp://127.0.0.1:5673".into(),
            takt_ms: 4_000,
            aoi_fail_rate: 0.06,
            placer_drift_ms: 0,
            heartbeat_ms: 10_000,
            random_faults: true,
            seed: 0x5eed_cf0f,
        }
    }
}

/// A small deterministic generator (SplitMix64).
#[derive(Clone, Debug)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 0..1.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn uuid(&mut self) -> Uuid {
        uuid::Builder::from_random_bytes(
            ((u128::from(self.next()) << 64) | u128::from(self.next())).to_be_bytes(),
        )
        .into_uuid()
    }

    /// `base` ± `spread` share.
    fn jitter(&mut self, base: u64, spread: f64) -> u64 {
        let factor = 1.0 + (self.unit() * 2.0 - 1.0) * spread;
        (base as f64 * factor).round().max(1.0) as u64
    }
}

#[derive(Clone, Debug)]
struct Board {
    serial: String,
    number: u64,
}

#[derive(Clone, Debug)]
struct Job {
    board: Board,
    transaction: Uuid,
    ends_ms: i64,
}

#[derive(Clone, Debug)]
struct OpenFault {
    fault: Fault,
    /// When it clears by itself; `None` for a fault raised by hand.
    clears_ms: Option<i64>,
    /// Whether it stops the station.
    stops: bool,
}

#[derive(Clone, Debug)]
struct Station {
    machine: Machine,
    handle: String,
    state: ResourceState,
    state_since_ms: i64,
    queue: VecDeque<Board>,
    job: Option<Job>,
    faults: Vec<OpenFault>,
    last_heartbeat_ms: i64,
    /// Boards it worked on (drives the placer's feeder and drift).
    worked: u64,
    last_board: Option<Board>,
}

impl Station {
    fn stopped(&self) -> bool {
        self.faults.iter().any(|fault| fault.stops)
    }
}

/// The simulated line.
#[derive(Clone, Debug)]
pub struct Line {
    options: LineOptions,
    stations: Vec<Station>,
    rng: Rng,
    running: bool,
    next_board_ms: i64,
    boards: u64,
    started: bool,
}

impl Line {
    pub fn new(options: LineOptions) -> Self {
        let stations = Machine::ALL
            .iter()
            .map(|machine| Station {
                machine: *machine,
                handle: format!("{}.{}", options.prefix, machine.id()),
                state: ResourceState::STANDBY_NO_PRODUCT,
                state_since_ms: 0,
                queue: VecDeque::new(),
                job: None,
                faults: Vec::new(),
                last_heartbeat_ms: 0,
                worked: 0,
                last_board: None,
            })
            .collect();
        Self {
            rng: Rng(options.seed),
            options,
            stations,
            running: true,
            next_board_ms: 0,
            boards: 0,
            started: false,
        }
    }

    pub fn options(&self) -> &LineOptions {
        &self.options
    }

    /// The stations' handles, in line order.
    pub fn handles(&self) -> Vec<String> {
        self.stations
            .iter()
            .map(|station| station.handle.clone())
            .collect()
    }

    pub fn handle(&self, machine: Machine) -> String {
        format!("{}.{}", self.options.prefix, machine.id())
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Stop feeding boards (the line runs empty and waits) or start again.
    pub fn set_running(&mut self, running: bool) {
        self.running = running;
    }

    pub fn set_aoi_fail_rate(&mut self, rate: f64) {
        self.options.aoi_fail_rate = rate.clamp(0.0, 1.0);
    }

    pub fn set_placer_drift_ms(&mut self, drift: u64) {
        self.options.placer_drift_ms = drift;
    }

    pub fn set_random_faults(&mut self, on: bool) {
        self.options.random_faults = on;
    }

    pub fn boards(&self) -> u64 {
        self.boards
    }

    /// The station's current state.
    pub fn state(&self, machine: Machine) -> ResourceState {
        self.station(machine)
            .map_or(ResourceState::UNSCHEDULED, |station| station.state)
    }

    /// Whether a fault raised by hand is open on the station.
    pub fn has_manual_fault(&self, machine: Machine) -> bool {
        self.station(machine)
            .is_some_and(|station| station.faults.iter().any(|fault| fault.clears_ms.is_none()))
    }

    fn station(&self, machine: Machine) -> Option<&Station> {
        self.stations
            .iter()
            .find(|station| station.machine == machine)
    }

    /// Bring the line up: every station connects and reports standby.
    pub fn start(&mut self, now_ms: i64) -> Vec<Envelope> {
        self.started = true;
        self.next_board_ms = now_ms;
        let mut out = Vec::new();
        for index in 0..self.stations.len() {
            let handle = self.stations[index].handle.clone();
            out.push(self.emit(
                index,
                now_ms,
                EndpointConnected {
                    cfx_handle: Some(handle.clone()),
                    request_network_uri: Some(self.options.request_uri.clone()),
                    request_target_address: Some(handle),
                },
            ));
            self.stations[index].state_since_ms = now_ms;
            self.stations[index].last_heartbeat_ms = now_ms;
            out.push(self.emit(
                index,
                now_ms,
                StationStateChanged {
                    old_state: ResourceState::NON_SCHEDULED,
                    old_state_duration: Some(TimeSpan::default()),
                    new_state: ResourceState::STANDBY_NO_PRODUCT,
                    related_fault: None,
                },
            ));
        }
        out
    }

    /// Take the line down: every station says it is shutting down.
    pub fn shutdown(&mut self, now_ms: i64) -> Vec<Envelope> {
        (0..self.stations.len())
            .map(|index| {
                let handle = self.stations[index].handle.clone();
                self.emit(
                    index,
                    now_ms,
                    EndpointShuttingDown {
                        cfx_handle: Some(handle),
                    },
                )
            })
            .collect()
    }

    fn emit(&mut self, index: usize, at_ms: i64, body: impl Into<Body>) -> Envelope {
        let mut envelope = Envelope::new(self.stations[index].handle.clone(), body)
            .at(Timestamp::local_from_millis(at_ms));
        envelope.unique_id = self.rng.uuid();
        envelope
    }

    /// Run the line up to `now_ms` and return what its stations published, in time order.
    pub fn tick(&mut self, now_ms: i64) -> Vec<Envelope> {
        let mut out = Vec::new();
        if !self.started {
            out.extend(self.start(now_ms));
        }
        // Step through the events due by now, earliest first, so every message carries the time it happened.
        loop {
            let next = self.next_event();
            match next {
                Some((at, event)) if at <= now_ms => self.run_event(at, event, &mut out),
                _ => break,
            }
        }
        if self.options.heartbeat_ms > 0 {
            let period = i64::try_from(self.options.heartbeat_ms).unwrap_or(i64::MAX);
            for index in 0..self.stations.len() {
                if now_ms - self.stations[index].last_heartbeat_ms >= period {
                    self.stations[index].last_heartbeat_ms = now_ms;
                    let station = &self.stations[index];
                    let body = Heartbeat {
                        cfx_handle: Some(station.handle.clone()),
                        heartbeat_frequency: TimeSpan::from_millis(self.options.heartbeat_ms),
                        active_faults: Some(
                            station
                                .faults
                                .iter()
                                .map(|fault| fault.fault.clone())
                                .collect(),
                        ),
                        active_recipes: serde_json::Value::Null,
                    };
                    out.push(self.emit(index, now_ms, body));
                }
            }
        }
        out
    }

    fn next_event(&self) -> Option<(i64, Event)> {
        let mut best: Option<(i64, Event)> = None;
        let mut offer = |at: i64, event: Event| {
            if best.as_ref().is_none_or(|(when, _)| at < *when) {
                best = Some((at, event));
            }
        };
        if self.running {
            offer(self.next_board_ms, Event::BoardArrives);
        }
        for (index, station) in self.stations.iter().enumerate() {
            if let Some(job) = &station.job
                && !station.stopped()
            {
                offer(job.ends_ms, Event::JobEnds(index));
            }
            for (fault, open) in station.faults.iter().enumerate() {
                if let Some(at) = open.clears_ms {
                    offer(at, Event::FaultClears(index, fault));
                }
            }
        }
        best
    }

    fn run_event(&mut self, at: i64, event: Event, out: &mut Vec<Envelope>) {
        match event {
            Event::BoardArrives => {
                self.boards += 1;
                let number = self.boards;
                self.stations[0].queue.push_back(Board {
                    serial: format!("PCB-{number:05}"),
                    number,
                });
                self.next_board_ms =
                    at + i64::try_from(self.rng.jitter(self.options.takt_ms, 0.03)).unwrap_or(0);
                self.try_start(0, at, out);
            }
            Event::JobEnds(index) => self.finish(index, at, out),
            Event::FaultClears(index, fault) => {
                let open = self.stations[index].faults.remove(fault);
                out.push(self.emit(
                    index,
                    at,
                    FaultCleared {
                        fault_occurrence_id: open.fault.fault_occurrence_id,
                        operator: Some(Operator {
                            operator_identifier: Some("OP-0042".into()),
                            actor_type: crate::enums::ActorType::Human,
                            last_name: None,
                            first_name: None,
                            login_name: Some("operator1".into()),
                        }),
                    },
                ));
                if open.stops && !self.stations[index].stopped() {
                    // Back to work, or waiting for a board.
                    let next = if self.stations[index].job.is_some() {
                        // The job resumes: push its end out by the time it stood still.
                        let stood = at - open.fault.occurred_at.millis();
                        if let Some(job) = &mut self.stations[index].job {
                            job.ends_ms += stood.max(0);
                        }
                        ResourceState::PRODUCTIVE
                    } else {
                        ResourceState::STANDBY_STARVED
                    };
                    self.change_state(index, at, next, None, out);
                    self.try_start(index, at, out);
                }
            }
        }
    }

    fn change_state(
        &mut self,
        index: usize,
        at: i64,
        state: ResourceState,
        fault: Option<Fault>,
        out: &mut Vec<Envelope>,
    ) {
        let station = &mut self.stations[index];
        if station.state == state {
            return;
        }
        let old = station.state;
        let duration = u64::try_from(at - station.state_since_ms).unwrap_or(0);
        station.state = state;
        station.state_since_ms = at;
        out.push(self.emit(
            index,
            at,
            StationStateChanged {
                old_state: old,
                old_state_duration: Some(TimeSpan::from_millis(duration)),
                new_state: state,
                related_fault: fault,
            },
        ));
    }

    fn try_start(&mut self, index: usize, at: i64, out: &mut Vec<Envelope>) {
        let station = &self.stations[index];
        if station.job.is_some() || station.stopped() {
            return;
        }
        let Some(board) = self.stations[index].queue.pop_front() else {
            self.change_state(index, at, ResourceState::STANDBY_STARVED, None, out);
            return;
        };
        let machine = self.stations[index].machine;
        let transaction = self.rng.uuid();
        let mut cycle = self.rng.jitter(machine.cycle_ms(), 0.04);
        if machine == Machine::Placer {
            cycle += self.options.placer_drift_ms * self.stations[index].worked;
        }
        self.change_state(index, at, ResourceState::PRODUCTIVE, None, out);
        if machine == Machine::Aoi {
            out.push(self.emit(
                index,
                at,
                IdentifiersRead {
                    primary_identifier: Some(board.serial.clone()),
                    hermes_identifier: None,
                    units: Some(units(&board, None)),
                },
            ));
        }
        out.push(self.emit(
            index,
            at,
            WorkStarted {
                primary_identifier: Some(board.serial.clone()),
                hermes_identifier: Some(format!("H-{:08}", board.number)),
                transaction_id: transaction,
                lane: Some(1),
                unit_count: 2,
                units: Some(units(&board, None)),
                recipe_name: Some("CTRL-BOARD-A".into()),
                revision: Some("C".into()),
                relevant_surface: Surface::PrimarySurface,
                work_order_identifier: Some(WorkOrderIdentifier {
                    work_order_id: Some("WO-2026-0917".into()),
                    batch: Some("B-12".into()),
                }),
            },
        ));
        let station = &mut self.stations[index];
        station.job = Some(Job {
            board,
            transaction,
            ends_ms: at + i64::try_from(cycle).unwrap_or(0),
        });
        station.worked += 1;
        // Random faults start with the work they interrupt.
        if self.options.random_faults {
            let worked = self.stations[index].worked;
            match machine {
                Machine::Placer if worked % 23 == 12 => {
                    self.raise(index, at, FaultKind::FeederLow, out);
                }
                Machine::Reflow if self.rng.unit() < 0.03 => {
                    self.raise(index, at + 600, FaultKind::ConveyorJam, out);
                }
                _ => {}
            }
        }
    }

    fn finish(&mut self, index: usize, at: i64, out: &mut Vec<Envelope>) {
        let Some(job) = self.stations[index].job.take() else {
            return;
        };
        let machine = self.stations[index].machine;
        let failed = machine == Machine::Aoi && self.rng.unit() < self.options.aoi_fail_rate;
        match machine {
            Machine::Placer => {
                let feeder = 1 + (job.board.number % 8);
                out.push(self.emit(
                    index,
                    at,
                    MaterialsInstalled {
                        transaction_id: job.transaction,
                        installed_materials: Some(
                            [("C101", "CAP-0402-100N", 24.0), ("R12", "RES-0402-10K", 18.0), ("U3", "IC-QFN32-MCU", 1.0)]
                                .iter()
                                .enumerate()
                                .map(|(slot, (designator, part, quantity))| InstalledMaterial {
                                    unit_identifier: Some(format!("{}-1", job.board.serial)),
                                    unit_position_number: Some(1),
                                    quantity_installed: *quantity,
                                    quantity_non_installed: 0.0,
                                    material: Some(MaterialPackage {
                                        unique_identifier: Some(format!("REEL-{part}-{:03}", feeder + slot as u64)),
                                        internal_part_number: Some((*part).to_owned()),
                                        internal_package_name: None,
                                        quantity: 5000.0 - (job.board.number as f64 * quantity) % 5000.0,
                                        leading_material_package: None,
                                        batch_id: Some("LOT-2611".into()),
                                        batch_material_package: None,
                                        grey_zone: 0.0,
                                    }),
                                    carrier_location: serde_json::json!({
                                        "LocationIdentifier": format!("F{}", feeder + slot as u64),
                                        "LocationName": format!("Feeder slot {}", feeder + slot as u64),
                                    }),
                                    installed_components: Some(vec![InstalledComponent {
                                        reference_designator: Some((*designator).to_owned()),
                                        installed_unit_identifier: Some(format!("{}-1", job.board.serial)),
                                        installation_time: Some(Timestamp::local_from_millis(at)),
                                        stage: None,
                                        electrical_test: serde_json::Value::Null,
                                        tests: serde_json::Value::Null,
                                    }]),
                                    non_installed_components: serde_json::Value::Null,
                                    reference_part_number: None,
                                })
                                .collect(),
                        ),
                    },
                ));
            }
            Machine::Aoi => {
                let result = if failed {
                    ProcessingResult::Failed
                } else {
                    ProcessingResult::Succeeded
                };
                out.push(
                    self.emit(
                        index,
                        at,
                        UnitsProcessed {
                            transaction_id: job.transaction,
                            overall_result: result,
                            common_process_data: serde_json::Value::Null,
                            unit_process_data: Some(
                                (1..=2)
                                    .map(|position| ProcessedUnit {
                                        unit_identifier: Some(format!(
                                            "{}-{position}",
                                            job.board.serial
                                        )),
                                        unit_position_number: Some(position),
                                        unit_result: if failed && position == 2 {
                                            ProcessingResult::Failed
                                        } else {
                                            ProcessingResult::Succeeded
                                        },
                                        unit_process_data: serde_json::Value::Null,
                                    })
                                    .collect(),
                            ),
                        },
                    ),
                );
            }
            Machine::Reflow => {}
        }
        out.push(self.emit(
            index,
            at,
            WorkCompleted {
                transaction_id: job.transaction,
                result: if failed {
                    WorkResult::Failed
                } else {
                    WorkResult::Completed
                },
                primary_identifier: Some(job.board.serial.clone()),
                hermes_identifier: Some(format!("H-{:08}", job.board.number)),
                unit_count: 2,
                units: Some(units(&job.board, failed.then_some(2))),
                performance_impacts: None,
            },
        ));
        self.stations[index].last_board = Some(job.board.clone());
        if index + 1 < self.stations.len() {
            self.stations[index + 1].queue.push_back(job.board);
            self.try_start(index + 1, at, out);
        }
        self.try_start(index, at, out);
    }

    fn raise(&mut self, index: usize, at: i64, kind: FaultKind, out: &mut Vec<Envelope>) {
        let (cause, severity, code, description, stops, lasts) = match kind {
            FaultKind::FeederLow => (
                FaultCause::Refill,
                FaultSeverity::Warning,
                "PL-FDR-LOW",
                "Feeder 7: fewer than 200 components left",
                false,
                Some(5_000),
            ),
            FaultKind::ConveyorJam => (
                FaultCause::MechanicalFailure,
                FaultSeverity::Error,
                "RF-CONV-017",
                "Conveyor jam at the oven exit",
                true,
                Some(9_000),
            ),
            FaultKind::Manual => (
                FaultCause::MechanicalFailure,
                FaultSeverity::Alarm,
                "SIM-MANUAL",
                "Fault raised from Voltrus Tools",
                true,
                None,
            ),
        };
        let fault = Fault {
            transaction_id: self.stations[index].job.as_ref().map(|job| job.transaction),
            cause,
            severity,
            fault_code: Some(code.into()),
            fault_occurrence_id: self.rng.uuid(),
            lane: Some(1),
            stage: Some(Stage {
                stage_sequence: 1,
                stage_name: Some(
                    match self.stations[index].machine {
                        Machine::Placer => "Head 1",
                        Machine::Reflow => "Cooling",
                        Machine::Aoi => "Inspection",
                    }
                    .into(),
                ),
                stage_type: StageType::Work,
            }),
            side_location: SideLocation::Unknown,
            access_type: AccessType::Local,
            description: Some(description.into()),
            description_translations: None,
            occurred_at: Timestamp::local_from_millis(at),
            due_date_time: None,
        };
        out.push(self.emit(
            index,
            at,
            FaultOccurred {
                fault: fault.clone(),
            },
        ));
        self.stations[index].faults.push(OpenFault {
            fault: fault.clone(),
            clears_ms: lasts.map(|ms: i64| at + ms),
            stops,
        });
        if stops {
            self.change_state(
                index,
                at,
                ResourceState::UNSCHEDULED_REPAIR,
                Some(fault),
                out,
            );
        }
    }

    /// Raise a fault on a station by hand: it stops until [`Line::clear_manual_fault`].
    pub fn raise_manual_fault(&mut self, machine: Machine, now_ms: i64) -> Vec<Envelope> {
        let mut out = Vec::new();
        if let Some(index) = self
            .stations
            .iter()
            .position(|station| station.machine == machine)
            && !self.has_manual_fault(machine)
        {
            self.raise(index, now_ms, FaultKind::Manual, &mut out);
        }
        out
    }

    /// Clear the faults raised by hand on a station.
    pub fn clear_manual_fault(&mut self, machine: Machine, now_ms: i64) -> Vec<Envelope> {
        let mut out = Vec::new();
        if let Some(index) = self
            .stations
            .iter()
            .position(|station| station.machine == machine)
        {
            for open in &mut self.stations[index].faults {
                if open.clears_ms.is_none() {
                    open.clears_ms = Some(now_ms);
                }
            }
            out.extend(self.tick(now_ms));
        }
        out
    }

    /// Answer a request sent to one of the stations, as its endpoint would.
    pub fn respond(&mut self, request: &Envelope, now_ms: i64) -> Envelope {
        let target = request.target.clone().unwrap_or_default();
        let index = self
            .stations
            .iter()
            .position(|station| station.handle.eq_ignore_ascii_case(target.trim()))
            .unwrap_or(0);
        let station = &self.stations[index];
        let handle = station.handle.clone();
        let body: Body = match &request.body {
            Body::GetEndpointInformationRequest(_) => GetEndpointInformationResponse {
                result: RequestResult::success(),
                endpoint_information: Some(self.endpoint_information(index)),
            }
            .into(),
            Body::AreYouThereRequest(_) => AreYouThereResponse {
                result: RequestResult::success(),
                cfx_handle: Some(handle.clone()),
                request_network_uri: Some(self.options.request_uri.clone()),
                request_target_address: Some(handle.clone()),
            }
            .into(),
            Body::IdentifyUnitsRequest(_) if station.machine == Machine::Aoi => {
                let board = station
                    .job
                    .as_ref()
                    .map(|job| &job.board)
                    .or(station.last_board.as_ref());
                match board {
                    Some(board) => IdentifyUnitsResponse {
                        result: RequestResult::success(),
                        primary_identifier: Some(board.serial.clone()),
                        hermes_identifier: None,
                        units: Some(units(board, None)),
                    },
                    None => IdentifyUnitsResponse {
                        result: RequestResult::failed(1, "No board under the reader"),
                        ..IdentifyUnitsResponse::default()
                    },
                }
                .into()
            }
            other => NotSupportedResponse {
                request_result: RequestResult {
                    result: StatusResult::Failed,
                    result_code: -1,
                    message: Some(format!(
                        "{} is not supported by {handle}",
                        other.short_name()
                    )),
                },
            }
            .into(),
        };
        let mut response =
            Envelope::response(request, handle, body).at(Timestamp::local_from_millis(now_ms));
        response.unique_id = self.rng.uuid();
        response
    }

    fn endpoint_information(&self, index: usize) -> Endpoint {
        let station = &self.stations[index];
        let machine = station.machine;
        Endpoint {
            cfx_handle: Some(station.handle.clone()),
            cfx_version: Some(CFX_VERSION.into()),
            request_network_uri: Some(self.options.request_uri.clone()),
            request_target_address: Some(station.handle.clone()),
            unique_identifier: Some(format!("SIM-{}-0001", machine.id())),
            friendly_name: Some(machine.friendly_name().into()),
            vendor: Some("Voltrus simulator".into()),
            model_number: Some(machine.model().into()),
            serial_number: Some(format!("SN-{}-2611", machine.id())),
            software_version: Some(env!("CARGO_PKG_VERSION").into()),
            firmware_version: Some("1.0.0".into()),
            operating_system: OperatingSystem::OtherLinux,
            operating_system_platform: OperatingSystemPlatform::Platform64bit,
            operating_system_version: Some("6.12".into()),
            stages: Some(
                machine
                    .stages()
                    .into_iter()
                    .enumerate()
                    .map(|(sequence, (name, kind))| StageInformation {
                        stage: Some(Stage {
                            stage_sequence: i32::try_from(sequence + 1).unwrap_or(i32::MAX),
                            stage_name: Some(name.into()),
                            stage_type: kind,
                        }),
                    })
                    .collect(),
            ),
            number_of_lanes: 1,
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
                topic_name: Some("CFX".into()),
                topic_support_type: TopicSupportType::PublisherConsumer,
                supported_messages: Some(
                    machine
                        .published()
                        .iter()
                        .map(|name| (*name).to_owned())
                        .collect(),
                ),
            }]),
            supported_pcb_dimensions: Some(DimensionalConstraints {
                minimum_length: 50.0,
                maximum_length: 510.0,
                minimum_width: 50.0,
                maximum_width: 460.0,
                minimum_height: 0.0,
                maximum_height: 25.0,
                minimum_weight: 0.0,
                maximum_weight: 3.0,
                minimum_thickness: 0.4,
                maximum_thickness: 4.0,
            }),
            sleep_states: Some(vec![SleepState {
                sleep_name: Some("Conveyor idle".into()),
                power_saving: 0.35,
                wakeup_time: TimeSpan::from_millis(15_000),
            }]),
        }
    }
}

/// A broken message, for showing what validation reports: the `n`-th of a few kinds, from `handle`, stamped
/// `at_ms`. Returns its text, its MessageName and what is wrong with it.
pub fn broken_message(n: u64, handle: &str, at_ms: i64) -> (String, &'static str, &'static str) {
    let time = Timestamp::local_from_millis(at_ms).to_iso();
    let id = uuid::Uuid::new_v4();
    match n % 3 {
        0 => (
            serde_json::json!({
                "MessageName": "CFX.ResourcePerformance.StationStateChanged",
                "Version": "2.1",
                "TimeStamp": time,
                "UniqueID": id.to_string(),
                "Source": handle,
                "Target": null,
                "RequestID": null,
                "MessageBody": {
                    "$type": "CFX.ResourcePerformance.StationStateChanged, CFX",
                    "OldState": "1100",
                    "OldStateDuration": "4.5 seconds",
                    "NewState": "9999",
                    "RelatedFault": null
                }
            })
            .to_string(),
            "CFX.ResourcePerformance.StationStateChanged",
            "an undefined state code and a duration that is not hh:mm:ss",
        ),
        1 => (
            serde_json::json!({
                "MessageName": "CFX.ResourcePerformance.FaultOccurred",
                "Version": "2.1",
                "TimeStamp": time,
                "UniqueID": id.to_string(),
                "Source": handle,
                "MessageBody": {
                    "$type": "CFX.ResourcePerformance.FaultOccurred, CFX",
                    "Fault": {
                        "Cause": "MechanicalFailure",
                        "Severity": "Critical",
                        "FaultCode": "RF-HEAT-03",
                        "FaultOccurrenceId": null,
                        "Lane": "one",
                        "OccurredAt": time
                    }
                }
            })
            .to_string(),
            "CFX.ResourcePerformance.FaultOccurred",
            "a severity CFX does not define, a null occurrence id and text in the lane",
        ),
        _ => (
            serde_json::json!({
                "MessageName": "CFX.Production.WorkCompleted",
                "Version": "2.1",
                "TimeStamp": Timestamp::local_from_millis(at_ms).0.naive_local().format("%Y-%m-%dT%H:%M:%S%.3f").to_string(),
                "UniqueID": id.to_string(),
                "Source": handle,
                "MessageBody": {
                    "$type": "CFX.Production.WorkStarted, CFX",
                    "TransactionID": "not-a-guid",
                    "Result": "Completed",
                    "UnitCount": 3,
                    "Units": []
                }
            })
            .to_string(),
            "CFX.Production.WorkCompleted",
            "a $type that disagrees with the name, a bad transaction id, a wrong unit count and a time without its offset",
        ),
    }
}

#[derive(Clone, Copy, Debug)]
enum Event {
    BoardArrives,
    JobEnds(usize),
    FaultClears(usize, usize),
}

#[derive(Clone, Copy, Debug)]
enum FaultKind {
    FeederLow,
    ConveyorJam,
    Manual,
}

fn units(board: &Board, failed_position: Option<i32>) -> Vec<UnitPosition> {
    (1..=2)
        .map(|position| UnitPosition {
            unit_identifier: Some(format!("{}-{position}", board.serial)),
            position_number: position,
            position_name: Some(format!("Circuit {position}")),
            x: 60.0 + 110.0 * f64::from(position - 1),
            y: 40.0,
            z: None,
            rotation: 0.0,
            flip_x: false,
            flip_y: false,
            status: if failed_position == Some(position) {
                UnitStatus::Fail
            } else {
                UnitStatus::Pass
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::station::Stations;

    #[test]
    fn a_line_runs_boards_through_three_stations_and_every_message_validates() {
        let mut line = Line::new(LineOptions::default());
        let mut stations = Stations::default();
        let mut names = std::collections::BTreeSet::new();
        let start = 1_765_000_000_000;
        let mut all = line.start(start);
        for step in 1..=600 {
            all.extend(line.tick(start + step * 500));
        }
        assert!(line.boards() > 60, "{} boards", line.boards());
        for envelope in &all {
            let decoded = crate::decode(&envelope.to_json()).remove(0);
            assert!(
                decoded.is_valid(),
                "{}: {:?}",
                envelope.message_name(),
                decoded.issues
            );
            assert!(
                decoded.issues.is_empty(),
                "{}: {:?}",
                envelope.message_name(),
                decoded.issues
            );
            assert_eq!(decoded.envelope.as_ref(), Some(envelope));
            names.insert(envelope.short_name().to_owned());
            stations.apply(envelope);
        }
        for name in [
            "EndpointConnected",
            "StationStateChanged",
            "WorkStarted",
            "WorkCompleted",
            "MaterialsInstalled",
            "IdentifiersRead",
            "UnitsProcessed",
            "FaultOccurred",
            "FaultCleared",
            "Heartbeat",
        ] {
            assert!(names.contains(name), "no {name} in {names:?}");
        }
        let now = start + 600 * 500;
        let aoi = stations.get("LINE1.SMT.AOI01").expect("AOI reported");
        assert!(aoi.work_completed > 40);
        assert!(aoi.work_failed > 0, "the AOI fails some boards");
        let oee = aoi.oee(now);
        let quality = oee.quality.expect("quality");
        assert!((0.8..1.0).contains(&quality), "{quality}");
        let placer = stations.get("LINE1.SMT.PLACER01").expect("placer reported");
        assert!(placer.components_installed > 1000.0);
        assert!(placer.oee(now).availability.is_some_and(|a| a > 0.99));
        // Timestamps never go backwards per station.
        for handle in line.handles() {
            let times: Vec<i64> = all
                .iter()
                .filter(|envelope| envelope.source.as_deref() == Some(handle.as_str()))
                .map(|envelope| envelope.time_stamp.millis())
                .collect();
            assert!(times.windows(2).all(|pair| pair[0] <= pair[1]), "{handle}");
        }
    }

    #[test]
    fn a_manual_fault_stops_a_station_until_it_is_cleared() {
        let mut line = Line::new(LineOptions {
            random_faults: false,
            ..LineOptions::default()
        });
        let start = 1_765_000_000_000;
        line.tick(start);
        line.tick(start + 10_000);
        let raised = line.raise_manual_fault(Machine::Reflow, start + 10_000);
        assert_eq!(
            line.state(Machine::Reflow),
            ResourceState::UNSCHEDULED_REPAIR
        );
        assert!(raised.iter().any(|e| e.short_name() == "FaultOccurred"));
        let during = line.tick(start + 30_000);
        assert!(
            !during.iter().any(|e| e.short_name() == "WorkCompleted"
                && e.source.as_deref() == Some("LINE1.SMT.REFLOW01")),
            "a stopped oven completes nothing"
        );
        let cleared = line.clear_manual_fault(Machine::Reflow, start + 30_000);
        assert!(cleared.iter().any(|e| e.short_name() == "FaultCleared"));
        assert_ne!(
            line.state(Machine::Reflow),
            ResourceState::UNSCHEDULED_REPAIR
        );
    }

    #[test]
    fn broken_messages_are_errors_every_time() {
        for n in 0..3 {
            let (json, name, _) = broken_message(n, "LINE1.SMT.REFLOW01", 1_765_000_000_000);
            let decoded = crate::decode(&json).remove(0);
            assert!(!decoded.is_valid(), "{n}");
            assert!(decoded.errors().count() >= 2, "{n}: {:?}", decoded.issues);
            assert_eq!(decoded.message_name.as_deref(), Some(name));
        }
    }

    #[test]
    fn requests_are_answered_like_an_sdk_endpoint() {
        let mut line = Line::new(LineOptions::default());
        line.tick(1_765_000_000_000);
        let request = Envelope::request(
            "VOLTRUS.TOOLS",
            "LINE1.SMT.REFLOW01",
            crate::messages::GetEndpointInformationRequest {
                cfx_handle: Some("LINE1.SMT.REFLOW01".into()),
            },
        );
        let response = line.respond(&request, 1_765_000_001_000);
        assert_eq!(response.request_id, request.request_id);
        assert_eq!(response.target.as_deref(), Some("VOLTRUS.TOOLS"));
        assert_eq!(response.source.as_deref(), Some("LINE1.SMT.REFLOW01"));
        let Body::GetEndpointInformationResponse(info) = &response.body else {
            panic!("{response:?}");
        };
        let endpoint = info.endpoint_information.as_ref().expect("information");
        assert_eq!(endpoint.stages.as_ref().map(Vec::len), Some(11));
        let unsupported = line.respond(
            &Envelope::request(
                "VOLTRUS.TOOLS",
                "LINE1.SMT.AOI01",
                Body::Other {
                    name: "CFX.Production.GetActiveRecipeRequest".into(),
                    body: serde_json::json!({}),
                },
            ),
            1_765_000_001_000,
        );
        assert_eq!(unsupported.short_name(), "NotSupportedResponse");
    }
}
