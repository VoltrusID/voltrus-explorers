//! What a CFX consumer learns about each endpoint from its messages: its resource state and time in each state
//! group, its open faults, the work it did and how it ended, cycle times, and a simple OEE.
//!
//! Every duration comes from the messages' `TimeStamp`s (when things happened), not from when they arrived, so
//! a delayed or replayed stream gives the same answer.
//!
//! The OEE here is the textbook one, stated so it can be checked:
//!
//! - **availability** = up time (productive + standby + engineering, SEMI E10) / (observed time − non-scheduled);
//! - **performance** = ideal cycle × units completed / productive time, at most 1. The ideal cycle is the one set
//!   for the station or, when none is set, the fastest cycle seen so far: CFX does not carry it;
//! - **quality** = completed / (completed + failed + aborted) from `WorkCompleted` results;
//! - **OEE** = availability × performance × quality.

use std::collections::{BTreeMap, HashMap, VecDeque};

use uuid::Uuid;

use crate::enums::{ResourceState, StateGroup, WorkResult};
use crate::envelope::Envelope;
use crate::messages::Body;
use crate::structures::{Endpoint, Fault};

/// How many recent cycle times a station keeps.
pub const CYCLE_WINDOW: usize = 50;

/// One endpoint, as seen from its messages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Station {
    pub handle: String,
    pub state: Option<ResourceState>,
    /// When the current state began (ms since the epoch, from the message).
    pub state_since_ms: Option<i64>,
    /// Closed time per state group, in the order of [`StateGroup::ALL`].
    pub group_ms: [u64; 6],
    /// The first and last message times.
    pub first_ms: Option<i64>,
    pub last_ms: Option<i64>,
    pub work_started: u64,
    pub work_completed: u64,
    pub work_failed: u64,
    pub work_aborted: u64,
    pub units_passed: u64,
    pub units_failed: u64,
    pub components_installed: f64,
    /// Work started and not yet completed: transaction id → start time.
    open_work: HashMap<Uuid, i64>,
    /// Recent cycle times (start to completion of one transaction), newest last.
    pub cycles_ms: VecDeque<u64>,
    /// Faults that occurred and have not been cleared, oldest first.
    pub active_faults: Vec<Fault>,
    pub faults_total: u64,
    /// What it said about itself: `EndpointConnected` or a `GetEndpointInformationResponse`.
    pub endpoint: Option<Endpoint>,
    pub request_uri: Option<String>,
    pub request_address: Option<String>,
    pub online: bool,
    pub last_identifier: Option<String>,
    /// Set by the user: the cycle the station is designed for. Without it the fastest cycle seen stands in.
    pub ideal_cycle_ms: Option<u64>,
    pub messages: u64,
}

/// Availability, performance, quality and their product, each 0..=1 when known.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Oee {
    pub availability: Option<f64>,
    pub performance: Option<f64>,
    pub quality: Option<f64>,
    pub oee: Option<f64>,
}

fn group_index(group: StateGroup) -> usize {
    StateGroup::ALL
        .iter()
        .position(|g| *g == group)
        .unwrap_or(0)
}

impl Station {
    pub fn new(handle: impl Into<String>) -> Self {
        Self {
            handle: handle.into(),
            ..Self::default()
        }
    }

    /// Take one valid message from this station into account.
    pub fn apply(&mut self, envelope: &Envelope) {
        let at = envelope.time_stamp.millis();
        self.messages += 1;
        self.first_ms = Some(self.first_ms.map_or(at, |first| first.min(at)));
        self.last_ms = Some(self.last_ms.map_or(at, |last| last.max(at)));
        match &envelope.body {
            Body::StationStateChanged(change) => {
                match (self.state, self.state_since_ms) {
                    (Some(state), Some(since)) => self.credit(state, since, at),
                    _ => {
                        // The first state we hear of: count the old state's time the message reports.
                        if let (Some(duration), Some(group)) =
                            (change.old_state_duration, change.old_state.group())
                        {
                            let ms = u64::try_from(duration.0.as_millis()).unwrap_or(u64::MAX);
                            self.group_ms[group_index(group)] += ms;
                            let start = at.saturating_sub(i64::try_from(ms).unwrap_or(i64::MAX));
                            self.first_ms =
                                Some(self.first_ms.map_or(start, |first| first.min(start)));
                        }
                    }
                }
                self.state = Some(change.new_state);
                self.state_since_ms = Some(at);
            }
            Body::FaultOccurred(occurred) => {
                self.faults_total += 1;
                let id = occurred.fault.fault_occurrence_id;
                self.active_faults
                    .retain(|fault| fault.fault_occurrence_id != id);
                self.active_faults.push(occurred.fault.clone());
            }
            Body::FaultCleared(cleared) => {
                self.active_faults
                    .retain(|fault| fault.fault_occurrence_id != cleared.fault_occurrence_id);
            }
            Body::WorkStarted(work) => {
                self.work_started += 1;
                self.open_work.insert(work.transaction_id, at);
                if self.open_work.len() > 1000 {
                    // A station that never completes its work: forget the oldest.
                    if let Some(oldest) = self
                        .open_work
                        .iter()
                        .min_by_key(|(_, at)| **at)
                        .map(|(id, _)| *id)
                    {
                        self.open_work.remove(&oldest);
                    }
                }
            }
            Body::WorkCompleted(work) => {
                match work.result {
                    WorkResult::Completed => self.work_completed += 1,
                    WorkResult::Failed => self.work_failed += 1,
                    WorkResult::Aborted => self.work_aborted += 1,
                    WorkResult::Skipped => {}
                }
                if let Some(start) = self.open_work.remove(&work.transaction_id)
                    && let Ok(cycle) = u64::try_from(at - start)
                {
                    self.cycles_ms.push_back(cycle);
                    while self.cycles_ms.len() > CYCLE_WINDOW {
                        self.cycles_ms.pop_front();
                    }
                }
            }
            Body::UnitsProcessed(processed) => match &processed.unit_process_data {
                Some(units) if !units.is_empty() => {
                    for unit in units {
                        if unit.unit_result == crate::enums::ProcessingResult::Succeeded {
                            self.units_passed += 1;
                        } else {
                            self.units_failed += 1;
                        }
                    }
                }
                _ => {
                    if processed.overall_result == crate::enums::ProcessingResult::Succeeded {
                        self.units_passed += 1;
                    } else {
                        self.units_failed += 1;
                    }
                }
            },
            Body::MaterialsInstalled(installed) => {
                for material in installed.installed_materials.iter().flatten() {
                    self.components_installed += material.quantity_installed;
                }
            }
            Body::IdentifiersRead(read) => {
                self.last_identifier = read.primary_identifier.clone();
            }
            Body::IdentifyUnitsResponse(response) => {
                if response.primary_identifier.is_some() {
                    self.last_identifier = response.primary_identifier.clone();
                }
            }
            Body::EndpointConnected(connected) => {
                self.online = true;
                self.request_uri = connected.request_network_uri.clone();
                self.request_address = connected.request_target_address.clone();
            }
            Body::EndpointShuttingDown(_) => self.online = false,
            Body::Heartbeat(heartbeat) => {
                self.online = true;
                if let Some(faults) = &heartbeat.active_faults {
                    self.active_faults = faults.clone();
                }
            }
            Body::GetEndpointInformationResponse(response) => {
                if let Some(info) = &response.endpoint_information {
                    if info.request_network_uri.is_some() {
                        self.request_uri = info.request_network_uri.clone();
                    }
                    if info.request_target_address.is_some() {
                        self.request_address = info.request_target_address.clone();
                    }
                    self.endpoint = Some(info.clone());
                }
            }
            Body::AreYouThereResponse(response) => {
                self.online = true;
                if response.request_network_uri.is_some() {
                    self.request_uri = response.request_network_uri.clone();
                }
            }
            _ => {}
        }
    }

    fn credit(&mut self, state: ResourceState, since: i64, until: i64) {
        if let (Some(group), Ok(ms)) = (state.group(), u64::try_from(until - since)) {
            self.group_ms[group_index(group)] += ms;
        }
    }

    /// Time per state group up to `now_ms`, including the current state's open time.
    pub fn group_ms_at(&self, now_ms: i64) -> [u64; 6] {
        let mut out = self.group_ms;
        if let (Some(state), Some(since)) = (self.state, self.state_since_ms)
            && let (Some(group), Ok(ms)) = (state.group(), u64::try_from(now_ms - since))
        {
            out[group_index(group)] += ms;
        }
        out
    }

    /// The most recent cycle time.
    pub fn last_cycle_ms(&self) -> Option<u64> {
        self.cycles_ms.back().copied()
    }

    /// The mean of the recent cycle times.
    pub fn mean_cycle_ms(&self) -> Option<f64> {
        if self.cycles_ms.is_empty() {
            return None;
        }
        Some(self.cycles_ms.iter().sum::<u64>() as f64 / self.cycles_ms.len() as f64)
    }

    /// The cycle performance is measured against: the one set, or the fastest seen.
    pub fn ideal_cycle(&self) -> Option<u64> {
        self.ideal_cycle_ms
            .or_else(|| self.cycles_ms.iter().copied().min())
    }

    pub fn oee(&self, now_ms: i64) -> Oee {
        let groups = self.group_ms_at(now_ms);
        let total: u64 = groups.iter().sum();
        let scheduled = total.saturating_sub(groups[group_index(StateGroup::NonScheduled)]);
        let up: u64 = StateGroup::ALL
            .iter()
            .filter(|group| group.is_up())
            .map(|group| groups[group_index(*group)])
            .sum();
        let productive = groups[group_index(StateGroup::Productive)];
        let availability = (scheduled > 0).then(|| up as f64 / scheduled as f64);
        let performance = match self.ideal_cycle() {
            Some(ideal) if productive > 0 && self.work_completed + self.work_failed > 0 => {
                let done = (self.work_completed + self.work_failed) as f64;
                Some((ideal as f64 * done / productive as f64).min(1.0))
            }
            _ => None,
        };
        let finished = self.work_completed + self.work_failed + self.work_aborted;
        let quality = (finished > 0).then(|| self.work_completed as f64 / finished as f64);
        let oee = match (availability, performance, quality) {
            (Some(a), Some(p), Some(q)) => Some(a * p * q),
            _ => None,
        };
        Oee {
            availability,
            performance,
            quality,
            oee,
        }
    }
}

/// Every station heard from, by handle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stations {
    pub stations: BTreeMap<String, Station>,
}

impl Stations {
    /// Route a valid message to its source's station (requests and messages without a source are skipped).
    /// Returns the station's handle.
    pub fn apply(&mut self, envelope: &Envelope) -> Option<String> {
        let handle = envelope.source.as_deref()?.trim();
        if handle.is_empty() {
            return None;
        }
        let station = self
            .stations
            .entry(handle.to_owned())
            .or_insert_with(|| Station::new(handle));
        station.apply(envelope);
        Some(handle.to_owned())
    }

    pub fn get(&self, handle: &str) -> Option<&Station> {
        self.stations.get(handle)
    }
}
