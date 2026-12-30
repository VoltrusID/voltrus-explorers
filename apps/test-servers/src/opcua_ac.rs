//! OPC UA Alarms & Conditions and Historical Access for the public OPC UA server (opcua.rs).
//!
//! Conditions (folder `Alarms`, an event notifier; events also go to the Server object):
//! - `Alarms.FilterHeadloss1..3` (ExclusiveLevelAlarmType, High at 2.3 m): a filter's headloss
//!   climbs until the plant backwashes it, so each one goes active and clears again every few
//!   tens of minutes.
//! - `Alarms.P101B_Trip` (OffNormalAlarmType): intake pump P-101B trips, about every five minutes.
//! - `Alarms.ClearwellLevel` (Low 35 % / High 85 %) and `Alarms.ChlorineResidual` (Low 0.5 /
//!   High 2.0 mg/L), ExclusiveLevelAlarmType.
//! - `Alarms.DemoCycle` (OffNormalAlarmType): active for 60 s every 4 min, so there is always
//!   something to acknowledge.
//!
//! Acknowledge, Confirm and AddComment (the AcknowledgeableConditionType / ConditionType methods,
//! called on the condition), ConditionRefresh and ConditionRefresh2 work. The conditions are shared
//! by everyone; an acknowledgement holds until the condition goes active again. Enable and Disable
//! are refused (it would switch the alarm off for every visitor).
//!
//! History: 14 plant variables are sampled every 10 s into rings of 24 h (8640 samples each, about
//! 1 MB in all), from when the server started. HistoryRead raw (with bounds and continuation
//! points), at time (interpolated) and processed (Interpolative, Average, Minimum, Maximum, Range,
//! Count, Start, End); event history (the last 500 condition events) on the Server object and on
//! `Alarms`.
//!
//! The ns=0 methods (ConditionRefresh, Acknowledge, ...) belong to the core node manager, so it is
//! wrapped ([`Wrap`]) to answer them; the demo node manager is wrapped to answer history reads.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use opcua::nodes::{
    DefaultTypeTree, Event, EventField, EventNotifier, ParsedEventFilter, ReferenceDirection,
};
use opcua::server::address_space::{NodeType, ObjectBuilder, VariableBuilder};
use opcua::server::diagnostics::NamespaceMetadata;
use opcua::server::node_manager::{
    AddNodeItem, AddReferenceItem, BrowseNode, BrowsePathItem, DeleteNodeItem, DeleteReferenceItem,
    DynNodeManager, ExternalReferenceRequest, HistoryNode, HistoryUpdateNode, MethodCall,
    MonitoredItemRef, MonitoredItemUpdateRef, NodeManager, NodeManagerBuilder, QueryRequest,
    ReadNode, RegisterNodeItem, RequestContext, ServerContext, WriteNode,
};
use opcua::server::{ContinuationPoint, CreateMonitoredItem, SubscriptionCache};
use opcua::types::{
    AttributeId, ByteString, DataTypeId, DataValue, DateTime, HistoryData, HistoryEvent,
    HistoryEventFieldList, LocalizedText, MethodId, MonitoringMode, NodeId, NumericRange, ObjectId,
    ObjectTypeId, QualifiedName, ReadAnnotationDataDetails, ReadAtTimeDetails, ReadEventDetails,
    ReadProcessedDetails, ReadRawModifiedDetails, ReferenceTypeId, StatusCode, TimestampsToReturn,
    UAString, VariableTypeId, Variant,
};

use crate::plant::{self, TAGS};

/// Seconds between history samples, samples per ring (24 h).
pub const SAMPLE_SECS: u64 = 10;
const RING: usize = (24 * 3600 / SAMPLE_SECS) as usize;
const EVENT_RING: usize = 500;
/// Most values one HistoryRead returns per node before a continuation point.
const MAX_VALUES: usize = 2000;
const MAX_INTERVALS: usize = 1000;

/// Historized plant tags.
pub const HISTORIZED: &[&str] = &[
    "intake_flow",
    "raw_turbidity",
    "clarifier_turbidity",
    "filter1_headloss",
    "filter2_headloss",
    "filter3_headloss",
    "filtered_flow",
    "clearwell_level",
    "chlorine_residual",
    "treated_ph",
    "distribution_pressure",
    "output_flow",
    "power_kw",
    "p101b_fault",
];

#[derive(Clone, Copy)]
enum Kind {
    /// Off-normal: active while the tag is on (or the demo cycle runs).
    OffNormal,
    /// Exclusive level alarm with optional low and high limits.
    Level { low: Option<f64>, high: Option<f64> },
}

struct Def {
    key: &'static str,
    name: &'static str,
    /// Plant tag the condition watches; "" = the demo cycle.
    tag: &'static str,
    source_name: &'static str,
    kind: Kind,
    severity: u16,
    what: &'static str,
}

const DEFS: &[Def] = &[
    Def {
        key: "FilterHeadloss1",
        name: "Filter F-301 headloss high",
        tag: "filter1_headloss",
        source_name: "F-301",
        kind: Kind::Level {
            low: None,
            high: Some(2.3),
        },
        severity: 500,
        what: "Filter F-301 headloss",
    },
    Def {
        key: "FilterHeadloss2",
        name: "Filter F-302 headloss high",
        tag: "filter2_headloss",
        source_name: "F-302",
        kind: Kind::Level {
            low: None,
            high: Some(2.3),
        },
        severity: 500,
        what: "Filter F-302 headloss",
    },
    Def {
        key: "FilterHeadloss3",
        name: "Filter F-303 headloss high",
        tag: "filter3_headloss",
        source_name: "F-303",
        kind: Kind::Level {
            low: None,
            high: Some(2.3),
        },
        severity: 500,
        what: "Filter F-303 headloss",
    },
    Def {
        key: "P101B_Trip",
        name: "Intake pump P-101B trip",
        tag: "p101b_fault",
        source_name: "P-101B",
        kind: Kind::OffNormal,
        severity: 700,
        what: "Intake pump P-101B",
    },
    Def {
        key: "ClearwellLevel",
        name: "Clearwell T-401 level",
        tag: "clearwell_level",
        source_name: "T-401",
        kind: Kind::Level {
            low: Some(35.0),
            high: Some(85.0),
        },
        severity: 600,
        what: "Clearwell T-401 level",
    },
    Def {
        key: "ChlorineResidual",
        name: "Free chlorine residual AT-402",
        tag: "chlorine_residual",
        source_name: "AT-402",
        kind: Kind::Level {
            low: Some(0.5),
            high: Some(2.0),
        },
        severity: 800,
        what: "Free chlorine residual",
    },
    Def {
        key: "DemoCycle",
        name: "Demo alarm (60 s every 4 min)",
        tag: "",
        source_name: "Demo",
        kind: Kind::OffNormal,
        severity: 300,
        what: "Demo alarm",
    },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Limit {
    Low,
    High,
}

struct Cond {
    active: bool,
    limit: Option<Limit>,
    acked: bool,
    confirmed: bool,
    severity: u16,
    last_severity: u16,
    message: String,
    comment: String,
    comment_time: DateTime,
    client_user: String,
    time: DateTime,
    active_time: DateTime,
    acked_time: DateTime,
    input: f64,
    recent_ids: VecDeque<ByteString>,
}

impl Cond {
    fn new(def: &Def) -> Self {
        let now = DateTime::now();
        Self {
            active: false,
            limit: None,
            acked: true,
            confirmed: true,
            severity: def.severity,
            last_severity: def.severity,
            message: format!("{}: normal", def.what),
            comment: String::new(),
            comment_time: now,
            client_user: String::new(),
            time: now,
            active_time: now,
            acked_time: now,
            input: 0.0,
            recent_ids: VecDeque::new(),
        }
    }

    fn retain(&self) -> bool {
        self.active || !self.acked || !self.confirmed
    }
}

/// One condition event, a snapshot of the condition when it was raised.
pub struct CondEvent {
    event_id: ByteString,
    event_type: NodeId,
    level: bool,
    source_node: NodeId,
    source_name: UAString,
    time: DateTime,
    receive_time: DateTime,
    message: LocalizedText,
    severity: u16,
    condition_id: NodeId,
    condition_name: UAString,
    retain: bool,
    acked: bool,
    confirmed: bool,
    active: bool,
    active_time: DateTime,
    acked_time: DateTime,
    limit: Option<Limit>,
    high: Option<f64>,
    low: Option<f64>,
    comment: LocalizedText,
    comment_time: DateTime,
    client_user: UAString,
    last_severity: u16,
    input_node: NodeId,
}

fn lt(text: &str) -> Variant {
    Variant::from(LocalizedText::new("en", text))
}

impl CondEvent {
    /// The event types this event is an instance of (supertypes included).
    fn of_type(&self, type_id: &NodeId) -> bool {
        let base: [ObjectTypeId; 4] = [
            ObjectTypeId::BaseEventType,
            ObjectTypeId::ConditionType,
            ObjectTypeId::AcknowledgeableConditionType,
            ObjectTypeId::AlarmConditionType,
        ];
        let level: [ObjectTypeId; 3] = [
            ObjectTypeId::LimitAlarmType,
            ObjectTypeId::ExclusiveLimitAlarmType,
            ObjectTypeId::ExclusiveLevelAlarmType,
        ];
        let discrete: [ObjectTypeId; 2] = [
            ObjectTypeId::DiscreteAlarmType,
            ObjectTypeId::OffNormalAlarmType,
        ];
        base.iter().any(|t| type_id == t)
            || if self.level {
                level.iter().any(|t| type_id == t)
            } else {
                discrete.iter().any(|t| type_id == t)
            }
    }
}

impl EventField for CondEvent {
    fn get_value(
        &self,
        attribute_id: AttributeId,
        _index_range: &NumericRange,
        path: &[QualifiedName],
    ) -> Variant {
        if attribute_id == AttributeId::NodeId {
            return if path.is_empty() {
                Variant::from(self.condition_id.clone())
            } else {
                Variant::Empty
            };
        }
        if attribute_id != AttributeId::Value || path.iter().any(|q| q.namespace_index != 0) {
            return Variant::Empty;
        }
        let names: Vec<&str> = path.iter().map(|q| q.name.as_ref()).collect();
        let state = |on: bool, yes: &str, no: &str| lt(if on { yes } else { no });
        match names.as_slice() {
            ["EventId"] => Variant::from(self.event_id.clone()),
            ["EventType"] => Variant::from(self.event_type.clone()),
            ["SourceNode"] => Variant::from(self.source_node.clone()),
            ["SourceName"] => Variant::from(self.source_name.clone()),
            ["Time"] => Variant::from(self.time),
            ["ReceiveTime"] => Variant::from(self.receive_time),
            ["Message"] => Variant::from(self.message.clone()),
            ["Severity"] => Variant::from(self.severity),
            ["ConditionClassId"] => {
                Variant::from(NodeId::from(ObjectTypeId::ProcessConditionClassType))
            }
            ["ConditionClassName"] => lt("Process"),
            ["ConditionName"] => Variant::from(self.condition_name.clone()),
            ["BranchId"] => Variant::from(NodeId::null()),
            ["Retain"] => Variant::from(self.retain),
            ["EnabledState"] => lt("Enabled"),
            ["EnabledState", "Id"] => Variant::from(true),
            ["EnabledState", "EffectiveDisplayName"] => lt("Enabled"),
            ["Quality"] => Variant::from(StatusCode::Good),
            ["Quality", "SourceTimestamp"] => Variant::from(self.time),
            ["LastSeverity"] => Variant::from(self.last_severity),
            ["LastSeverity", "SourceTimestamp"] => Variant::from(self.time),
            ["Comment"] => Variant::from(self.comment.clone()),
            ["Comment", "SourceTimestamp"] => Variant::from(self.comment_time),
            ["ClientUserId"] => Variant::from(self.client_user.clone()),
            ["AckedState"] => state(self.acked, "Acknowledged", "Unacknowledged"),
            ["AckedState", "Id"] => Variant::from(self.acked),
            ["AckedState", "TransitionTime"] => Variant::from(self.acked_time),
            ["ConfirmedState"] => state(self.confirmed, "Confirmed", "Unconfirmed"),
            ["ConfirmedState", "Id"] => Variant::from(self.confirmed),
            ["ActiveState"] => state(self.active, "Active", "Inactive"),
            ["ActiveState", "Id"] => Variant::from(self.active),
            ["ActiveState", "TransitionTime"] => Variant::from(self.active_time),
            ["ActiveState", "EffectiveDisplayName"] => match (self.active, self.limit) {
                (true, Some(Limit::High)) => lt("High active"),
                (true, Some(Limit::Low)) => lt("Low active"),
                (true, None) => lt("Active"),
                (false, _) => lt("Inactive"),
            },
            ["InputNode"] => Variant::from(self.input_node.clone()),
            ["SuppressedOrShelved"] => Variant::from(false),
            ["NormalState"] if !self.level => Variant::from(self.input_node.clone()),
            ["HighLimit"] if self.level => self.high.map(Variant::from).unwrap_or(Variant::Empty),
            ["LowLimit"] if self.level => self.low.map(Variant::from).unwrap_or(Variant::Empty),
            ["LimitState", "CurrentState"] if self.level => match self.limit {
                Some(Limit::High) if self.active => lt("High"),
                Some(Limit::Low) if self.active => lt("Low"),
                _ => Variant::Empty,
            },
            ["LimitState", "CurrentState", "Id"] if self.level => match self.limit {
                Some(Limit::High) if self.active => {
                    Variant::from(NodeId::from(ObjectId::ExclusiveLimitStateMachineType_High))
                }
                Some(Limit::Low) if self.active => {
                    Variant::from(NodeId::from(ObjectId::ExclusiveLimitStateMachineType_Low))
                }
                _ => Variant::Empty,
            },
            _ => Variant::Empty,
        }
    }
}

impl Event for CondEvent {
    fn get_field(
        &self,
        type_definition_id: &NodeId,
        attribute_id: AttributeId,
        index_range: &NumericRange,
        browse_path: &[QualifiedName],
    ) -> Variant {
        if self.of_type(type_definition_id) {
            self.get_value(attribute_id, index_range, browse_path)
        } else {
            Variant::Empty
        }
    }

    fn time(&self) -> &DateTime {
        &self.time
    }

    fn event_type_id(&self) -> &NodeId {
        &self.event_type
    }
}

/// One historized variable: (unix seconds, value) every [`SAMPLE_SECS`].
struct Series {
    node: NodeId,
    digital: bool,
    ring: VecDeque<(u32, f32)>,
}

/// State shared by the wrappers and the update loop.
pub struct Ext {
    ns: OnceLock<u16>,
    conds: Mutex<Vec<Cond>>,
    events: Mutex<VecDeque<Arc<CondEvent>>>,
    series: Mutex<Vec<Series>>,
    last_sample: Mutex<u64>,
    next_id: Mutex<u64>,
    started: std::time::Instant,
}

/// unix seconds <-> OPC UA DateTime (100 ns ticks since 1601).
const EPOCH_DIFF_SECS: i64 = 11_644_473_600;

fn dt_from_unix(secs: f64) -> DateTime {
    DateTime::from(((secs + EPOCH_DIFF_SECS as f64) * 1e7) as i64)
}

fn unix_from_dt(dt: &DateTime) -> Option<f64> {
    if dt.is_null() {
        return None;
    }
    Some(dt.ticks() as f64 / 1e7 - EPOCH_DIFF_SECS as f64)
}

impl Ext {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            ns: OnceLock::new(),
            conds: Mutex::new(DEFS.iter().map(Cond::new).collect()),
            events: Mutex::new(VecDeque::new()),
            series: Mutex::new(Vec::new()),
            last_sample: Mutex::new(0),
            next_id: Mutex::new(0),
            started: std::time::Instant::now(),
        })
    }

    fn ns(&self) -> u16 {
        *self.ns.get().unwrap_or(&2)
    }

    fn cond_id(&self, i: usize) -> NodeId {
        NodeId::new(self.ns(), format!("Alarms.{}", DEFS[i].key))
    }

    fn alarms_folder(&self) -> NodeId {
        NodeId::new(self.ns(), "Alarms")
    }

    fn source(&self, i: usize) -> NodeId {
        let def = &DEFS[i];
        if def.tag.is_empty() {
            self.alarms_folder()
        } else {
            NodeId::new(self.ns(), format!("WTP.{}", def.tag))
        }
    }

    fn new_event_id(&self) -> ByteString {
        let mut n = self.next_id.lock().unwrap();
        *n += 1;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let mut id = nanos.to_be_bytes().to_vec();
        id.extend(n.to_be_bytes());
        ByteString::from(id)
    }

    /// Build the event for condition `i` in its current state (and remember its id).
    fn snapshot(&self, i: usize, c: &mut Cond) -> Arc<CondEvent> {
        let def = &DEFS[i];
        let event_id = self.new_event_id();
        c.recent_ids.push_back(event_id.clone());
        while c.recent_ids.len() > 16 {
            c.recent_ids.pop_front();
        }
        let (level, event_type, high, low) = match def.kind {
            Kind::Level { low, high } => (
                true,
                NodeId::from(ObjectTypeId::ExclusiveLevelAlarmType),
                high,
                low,
            ),
            Kind::OffNormal => (
                false,
                NodeId::from(ObjectTypeId::OffNormalAlarmType),
                None,
                None,
            ),
        };
        Arc::new(CondEvent {
            event_id,
            event_type,
            level,
            source_node: self.source(i),
            source_name: UAString::from(def.source_name),
            time: c.time,
            receive_time: DateTime::now(),
            message: LocalizedText::new("en", &c.message),
            severity: c.severity,
            condition_id: self.cond_id(i),
            condition_name: UAString::from(def.name),
            retain: c.retain(),
            acked: c.acked,
            confirmed: c.confirmed,
            active: c.active,
            active_time: c.active_time,
            acked_time: c.acked_time,
            limit: c.limit,
            high,
            low,
            comment: LocalizedText::new("en", &c.comment),
            comment_time: c.comment_time,
            client_user: UAString::from(c.client_user.as_str()),
            last_severity: c.last_severity,
            input_node: self.source(i),
        })
    }

    fn record(&self, ev: &Arc<CondEvent>) {
        let mut evs = self.events.lock().unwrap();
        evs.push_back(ev.clone());
        while evs.len() > EVENT_RING {
            evs.pop_front();
        }
    }

    fn notify(&self, subs: &SubscriptionCache, evs: &[Arc<CondEvent>]) {
        if evs.is_empty() {
            return;
        }
        let folder = self.alarms_folder();
        subs.notify_events(evs.iter().map(|e| (&**e as &dyn Event, &folder)));
    }

    /// Variable values of the condition objects (for Read and data subscriptions).
    fn state_values(&self, i: usize, c: &Cond) -> Vec<(NodeId, Variant)> {
        let base = format!("Alarms.{}", DEFS[i].key);
        let id = |s: &str| NodeId::new(self.ns(), format!("{base}.{s}"));
        let state = |on: bool, yes: &str, no: &str| lt(if on { yes } else { no });
        vec![
            (id("Retain"), Variant::from(c.retain())),
            (id("ActiveState"), state(c.active, "Active", "Inactive")),
            (id("ActiveState.Id"), Variant::from(c.active)),
            (
                id("AckedState"),
                state(c.acked, "Acknowledged", "Unacknowledged"),
            ),
            (id("AckedState.Id"), Variant::from(c.acked)),
            (
                id("ConfirmedState"),
                state(c.confirmed, "Confirmed", "Unconfirmed"),
            ),
            (id("ConfirmedState.Id"), Variant::from(c.confirmed)),
            (id("Severity"), Variant::from(c.severity)),
            (id("Message"), lt(&c.message)),
            (id("Comment"), lt(&c.comment)),
            (
                id("LastEventId"),
                Variant::from(c.recent_ids.back().cloned().unwrap_or_default()),
            ),
        ]
    }

    /// Evaluate the conditions against the plant once a second. Returns the events to send and the
    /// changed condition variables.
    pub fn evaluate(&self, values: &[f32], subs: &SubscriptionCache) -> Vec<(NodeId, Variant)> {
        let mut out_events = Vec::new();
        let mut changed = Vec::new();
        let secs = self.started.elapsed().as_secs();
        let mut conds = self.conds.lock().unwrap();
        for (i, def) in DEFS.iter().enumerate() {
            let c = &mut conds[i];
            let v = if def.tag.is_empty() {
                0.0
            } else {
                plant::index_of(def.tag)
                    .map(|k| f64::from(values[k]))
                    .unwrap_or(0.0)
            };
            c.input = v;
            let (active, limit) = match def.kind {
                Kind::OffNormal if def.tag.is_empty() => (secs % 240 >= 180, None),
                Kind::OffNormal => (v >= 0.5, None),
                Kind::Level { low, high } => {
                    // A little hysteresis so a value sitting on the limit does not chatter.
                    let hy = |l: f64| l.abs() * 0.02;
                    let was = c.active.then_some(c.limit).flatten();
                    let hi =
                        high.is_some_and(|h| v > h || (was == Some(Limit::High) && v > h - hy(h)));
                    let lo =
                        low.is_some_and(|l| v < l || (was == Some(Limit::Low) && v < l + hy(l)));
                    if hi {
                        (true, Some(Limit::High))
                    } else if lo {
                        (true, Some(Limit::Low))
                    } else {
                        (false, None)
                    }
                }
            };
            if active == c.active && limit == c.limit {
                continue;
            }
            let now = DateTime::now();
            c.time = now;
            c.active_time = now;
            c.last_severity = c.severity;
            if active {
                c.acked = false;
                c.confirmed = false;
                c.acked_time = now;
                c.comment.clear();
                c.client_user.clear();
                c.message = match limit {
                    Some(Limit::High) => format!("{} high: {v:.2}", def.what),
                    Some(Limit::Low) => format!("{} low: {v:.2}", def.what),
                    None if def.tag.is_empty() => "Demo alarm active: acknowledge me".to_owned(),
                    None => format!("{} tripped", def.what),
                };
                c.severity = def.severity;
            } else {
                c.message = if def.tag.is_empty() {
                    "Demo alarm returned to normal".to_owned()
                } else {
                    format!("{}: back to normal ({v:.2})", def.what)
                };
                c.severity = def.severity.saturating_sub(200).max(100);
            }
            c.active = active;
            c.limit = limit;
            let ev = self.snapshot(i, c);
            self.record(&ev);
            out_events.push(ev);
            changed.extend(self.state_values(i, c));
        }
        drop(conds);
        self.notify(subs, &out_events);
        changed
    }

    /// Store a history sample of every historized tag (every [`SAMPLE_SECS`]).
    pub fn sample(&self, values: &[f32]) {
        let now = plant::unix_secs();
        {
            let mut last = self.last_sample.lock().unwrap();
            if now / SAMPLE_SECS == *last / SAMPLE_SECS {
                return;
            }
            *last = now;
        }
        let mut series = self.series.lock().unwrap();
        if series.is_empty() {
            for key in HISTORIZED {
                let digital = TAGS.iter().any(|t| t.key == *key && t.digital);
                series.push(Series {
                    node: NodeId::new(self.ns(), format!("WTP.{key}")),
                    digital,
                    ring: VecDeque::with_capacity(RING),
                });
            }
        }
        for (s, key) in series.iter_mut().zip(HISTORIZED) {
            let Some(k) = plant::index_of(key) else {
                continue;
            };
            if s.ring.len() >= RING {
                s.ring.pop_front();
            }
            s.ring.push_back((now as u32, values[k]));
        }
    }

    /// Call one of the condition methods. `None` = not ours.
    fn call(&self, context: &RequestContext, call: &mut MethodCall) -> Option<()> {
        let method = call.method_id().clone();
        let object = call.object_id().clone();
        let is = |m: MethodId| method == NodeId::from(m);
        if is(MethodId::ConditionType_ConditionRefresh)
            || is(MethodId::ConditionType_ConditionRefresh2)
        {
            let Some(Variant::UInt32(sub)) = call.arguments().first().cloned() else {
                call.set_status(StatusCode::BadInvalidArgument);
                return Some(());
            };
            let owned = context
                .subscriptions
                .get_session_subscriptions(context.session_id)
                .map(|s| s.lock().get(sub).is_some())
                .unwrap_or(false);
            if !owned {
                call.set_status(StatusCode::BadSubscriptionIdInvalid);
                return Some(());
            }
            self.refresh(&context.subscriptions);
            call.set_outputs(vec![]);
            call.set_status(StatusCode::Good);
            return Some(());
        }
        let methods = [
            MethodId::AcknowledgeableConditionType_Acknowledge,
            MethodId::AcknowledgeableConditionType_Confirm,
            MethodId::ConditionType_AddComment,
            MethodId::ConditionType_Enable,
            MethodId::ConditionType_Disable,
        ];
        if !methods.iter().any(|m| is(*m)) {
            return None;
        }
        let i = (0..DEFS.len()).find(|&i| self.cond_id(i) == object)?;
        if is(MethodId::ConditionType_Enable) || is(MethodId::ConditionType_Disable) {
            // Shared by every visitor: nobody may switch an alarm off for the others.
            call.set_status(StatusCode::BadUserAccessDenied);
            return Some(());
        }
        let args = call.arguments().to_vec();
        let (Some(Variant::ByteString(event_id)), comment) =
            (args.first().cloned(), args.get(1).cloned())
        else {
            call.set_status(StatusCode::BadInvalidArgument);
            return Some(());
        };
        let comment = match comment {
            Some(Variant::LocalizedText(t)) => {
                t.text.as_ref().chars().take(200).collect::<String>()
            }
            Some(Variant::String(s)) => s.as_ref().chars().take(200).collect(),
            _ => String::new(),
        };
        let user = match &context.token {
            t if t.is_anonymous() => "anonymous".to_owned(),
            t => t.0.clone(),
        };
        let mut conds = self.conds.lock().unwrap();
        let c = &mut conds[i];
        if !c.recent_ids.contains(&event_id) {
            call.set_status(StatusCode::BadEventIdUnknown);
            return Some(());
        }
        let now = DateTime::now();
        if is(MethodId::AcknowledgeableConditionType_Acknowledge) {
            if c.acked {
                call.set_status(StatusCode::BadConditionBranchAlreadyAcked);
                return Some(());
            }
            c.acked = true;
            c.acked_time = now;
        } else if is(MethodId::AcknowledgeableConditionType_Confirm) {
            if c.confirmed {
                call.set_status(StatusCode::BadConditionBranchAlreadyConfirmed);
                return Some(());
            }
            if !c.acked {
                call.set_status(StatusCode::BadInvalidState);
                return Some(());
            }
            c.confirmed = true;
        }
        if !comment.is_empty() || is(MethodId::ConditionType_AddComment) {
            c.comment = comment;
            c.comment_time = now;
        }
        c.client_user = user;
        c.time = now;
        let ev = self.snapshot(i, c);
        drop(conds);
        self.record(&ev);
        self.notify(&context.subscriptions, &[ev]);
        call.set_outputs(vec![]);
        call.set_status(StatusCode::Good);
        Some(())
    }

    /// RefreshStartEvent, every retained condition, RefreshEndEvent. Sent to every event
    /// subscription on the Server object (the stack has no way to pick one subscription).
    fn refresh(&self, subs: &SubscriptionCache) {
        let server: NodeId = ObjectId::Server.into();
        let mk = |t: ObjectTypeId, msg: &str| {
            opcua::nodes::BaseEventType::new_now(t, self.new_event_id(), msg)
                .set_source_node(server.clone())
                .set_source_name(UAString::from("Server"))
        };
        let start = mk(ObjectTypeId::RefreshStartEventType, "Refresh start");
        let end = mk(ObjectTypeId::RefreshEndEventType, "Refresh end");
        let states: Vec<Arc<CondEvent>> = {
            let mut conds = self.conds.lock().unwrap();
            let mut out = Vec::new();
            for (i, c) in conds.iter_mut().enumerate() {
                if c.retain() {
                    out.push(self.snapshot(i, c));
                }
            }
            out
        };
        let mut items: Vec<(&dyn Event, &NodeId)> = vec![(&start, &server)];
        items.extend(states.iter().map(|e| (&**e as &dyn Event, &server)));
        items.push((&end, &server));
        subs.notify_events(items.into_iter());
    }

    fn series_index(&self, node: &NodeId) -> Option<usize> {
        let s = self.series.lock().unwrap();
        s.iter().position(|s| &s.node == node)
    }

    fn data_value(digital: bool, secs: f64, v: f32, status: StatusCode) -> DataValue {
        let t = dt_from_unix(secs);
        DataValue {
            value: Some(if digital {
                Variant::Boolean(v >= 0.5)
            } else {
                Variant::Double(f64::from(v))
            }),
            status: Some(status),
            source_timestamp: Some(t),
            server_timestamp: Some(t),
            ..Default::default()
        }
    }

    fn no_data(secs: f64, status: StatusCode) -> DataValue {
        let t = dt_from_unix(secs);
        DataValue {
            value: None,
            status: Some(status),
            source_timestamp: Some(t),
            server_timestamp: Some(t),
            ..Default::default()
        }
    }

    fn read_raw(&self, d: &ReadRawModifiedDetails, node: &mut HistoryNode) {
        if d.is_read_modified {
            node.set_status(StatusCode::BadHistoryOperationUnsupported);
            return;
        }
        let Some(k) = self.series_index(node.node_id()) else {
            node.set_status(StatusCode::BadHistoryOperationUnsupported);
            return;
        };
        let (mut start, end) = (unix_from_dt(&d.start_time), unix_from_dt(&d.end_time));
        let reverse = match (start, end) {
            (Some(s), Some(e)) => s > e,
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (None, None) => {
                node.set_status(StatusCode::BadHistoryOperationInvalid);
                return;
            }
        };
        if (start.is_none() || end.is_none()) && d.num_values_per_node == 0 {
            node.set_status(StatusCode::BadHistoryOperationInvalid);
            return;
        }
        let mut first_page = true;
        if let Some(cp) = node.continuation_point()
            && let Some(at) = cp.get::<f64>()
        {
            start = Some(*at);
            first_page = false;
        }
        let limit = match d.num_values_per_node as usize {
            0 => MAX_VALUES,
            n => n.min(MAX_VALUES),
        };
        let series = self.series.lock().unwrap();
        let s = &series[k];
        let in_range = |t: f64| -> bool {
            match (start, end, reverse) {
                (Some(a), Some(b), false) => t >= a && t <= b,
                (Some(a), Some(b), true) => t <= a && t >= b,
                (Some(a), None, _) => t >= a,
                (None, Some(b), _) => t <= b,
                (None, None, _) => false,
            }
        };
        let mut picked: Vec<(f64, f32)> = Vec::new();
        let mut more = None;
        let iter: Box<dyn Iterator<Item = &(u32, f32)>> = if reverse {
            Box::new(s.ring.iter().rev())
        } else {
            Box::new(s.ring.iter())
        };
        for &(t, v) in iter {
            let t = f64::from(t);
            if !in_range(t) {
                continue;
            }
            if picked.len() == limit {
                more = Some(t);
                break;
            }
            picked.push((t, v));
        }
        let mut values: Vec<DataValue> = Vec::new();
        if d.return_bounds
            && first_page
            && let Some(a) = start
        {
            // The value at or before the start (forward), or at or after it (reverse).
            let bound = if reverse {
                s.ring.iter().find(|(t, _)| f64::from(*t) >= a)
            } else {
                s.ring.iter().rev().find(|(t, _)| f64::from(*t) <= a)
            };
            match bound {
                Some(&(t, v)) if picked.first().is_none_or(|p| p.0 != f64::from(t)) => values.push(
                    Self::data_value(s.digital, f64::from(t), v, StatusCode::Good),
                ),
                Some(_) => {}
                None => values.push(Self::no_data(a, StatusCode::BadBoundNotFound)),
            }
        }
        values.extend(
            picked
                .iter()
                .map(|&(t, v)| Self::data_value(s.digital, t, v, StatusCode::Good)),
        );
        if d.return_bounds
            && more.is_none()
            && let Some(b) = end
        {
            let bound = if reverse {
                s.ring.iter().rev().find(|(t, _)| f64::from(*t) <= b)
            } else {
                s.ring.iter().find(|(t, _)| f64::from(*t) >= b)
            };
            match bound {
                Some(&(t, v)) if picked.last().is_none_or(|p| p.0 != f64::from(t)) => values.push(
                    Self::data_value(s.digital, f64::from(t), v, StatusCode::Good),
                ),
                Some(_) => {}
                None => values.push(Self::no_data(b, StatusCode::BadBoundNotFound)),
            }
        }
        if let Some(next) = more {
            node.set_next_continuation_point(Some(ContinuationPoint::new(Box::new(next))));
        }
        let status = if values.is_empty() {
            StatusCode::GoodNoData
        } else if more.is_some() {
            StatusCode::GoodMoreData
        } else {
            StatusCode::Good
        };
        node.set_result(HistoryData {
            data_values: Some(values),
        });
        node.set_status(status);
    }

    /// Value at `t`: linear between samples (stepped for on/off tags); `None` outside the history.
    fn interpolate(s: &Series, t: f64) -> Option<f32> {
        let after = s.ring.iter().position(|(ts, _)| f64::from(*ts) >= t)?;
        let (t1, v1) = s.ring[after];
        if f64::from(t1) == t || after == 0 {
            return (f64::from(t1) == t).then_some(v1);
        }
        let (t0, v0) = s.ring[after - 1];
        if s.digital {
            return Some(v0);
        }
        let f = (t - f64::from(t0)) / (f64::from(t1) - f64::from(t0));
        Some(v0 + (v1 - v0) * f as f32)
    }

    fn read_at_time(&self, d: &ReadAtTimeDetails, node: &mut HistoryNode) {
        let Some(k) = self.series_index(node.node_id()) else {
            node.set_status(StatusCode::BadHistoryOperationUnsupported);
            return;
        };
        let times = d.req_times.clone().unwrap_or_default();
        if times.len() > MAX_VALUES {
            node.set_status(StatusCode::BadTooManyOperations);
            return;
        }
        let series = self.series.lock().unwrap();
        let s = &series[k];
        let values = times
            .iter()
            .map(|dt| {
                let t = unix_from_dt(dt).unwrap_or(0.0);
                match Self::interpolate(s, t) {
                    Some(v) => Self::data_value(s.digital, t, v, StatusCode::Good),
                    None => Self::no_data(t, StatusCode::BadNoData),
                }
            })
            .collect();
        node.set_result(HistoryData {
            data_values: Some(values),
        });
        node.set_status(StatusCode::Good);
    }

    fn read_processed(&self, d: &ReadProcessedDetails, aggregate: &NodeId, node: &mut HistoryNode) {
        let Some(k) = self.series_index(node.node_id()) else {
            node.set_status(StatusCode::BadHistoryOperationUnsupported);
            return;
        };
        let (Some(start), Some(end)) = (unix_from_dt(&d.start_time), unix_from_dt(&d.end_time))
        else {
            node.set_status(StatusCode::BadHistoryOperationInvalid);
            return;
        };
        let (lo, hi) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let step = if d.processing_interval <= 0.0 {
            hi - lo
        } else {
            d.processing_interval / 1000.0
        };
        if step <= 0.0 || ((hi - lo) / step).ceil() as usize > MAX_INTERVALS {
            node.set_status(StatusCode::BadInvalidArgument);
            return;
        }
        let agg = |id: ObjectId| aggregate == &NodeId::from(id);
        let known = [
            ObjectId::AggregateFunction_Interpolative,
            ObjectId::AggregateFunction_Average,
            ObjectId::AggregateFunction_Minimum,
            ObjectId::AggregateFunction_Maximum,
            ObjectId::AggregateFunction_Range,
            ObjectId::AggregateFunction_Count,
            ObjectId::AggregateFunction_Start,
            ObjectId::AggregateFunction_End,
        ];
        if !known.iter().any(|a| agg(*a)) {
            node.set_status(StatusCode::BadAggregateNotSupported);
            return;
        }
        let series = self.series.lock().unwrap();
        let s = &series[k];
        let mut values = Vec::new();
        let mut t = lo;
        while t < hi {
            let t_end = (t + step).min(hi);
            let inside: Vec<f32> = s
                .ring
                .iter()
                .filter(|(ts, _)| f64::from(*ts) >= t && f64::from(*ts) < t_end)
                .map(|(_, v)| *v)
                .collect();
            let number = |v: f64| DataValue {
                value: Some(Variant::Double(v)),
                status: Some(StatusCode::Good),
                source_timestamp: Some(dt_from_unix(t)),
                server_timestamp: Some(dt_from_unix(t)),
                ..Default::default()
            };
            let dv = if agg(ObjectId::AggregateFunction_Interpolative) {
                match Self::interpolate(s, t) {
                    Some(v) => number(f64::from(v)),
                    None => Self::no_data(t, StatusCode::BadNoData),
                }
            } else if agg(ObjectId::AggregateFunction_Count) {
                DataValue {
                    value: Some(Variant::Int32(inside.len() as i32)),
                    status: Some(StatusCode::Good),
                    source_timestamp: Some(dt_from_unix(t)),
                    server_timestamp: Some(dt_from_unix(t)),
                    ..Default::default()
                }
            } else if inside.is_empty() {
                Self::no_data(t, StatusCode::BadNoData)
            } else {
                let min = inside.iter().cloned().fold(f32::INFINITY, f32::min);
                let max = inside.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
                let v = if agg(ObjectId::AggregateFunction_Average) {
                    inside.iter().map(|v| f64::from(*v)).sum::<f64>() / inside.len() as f64
                } else if agg(ObjectId::AggregateFunction_Minimum) {
                    f64::from(min)
                } else if agg(ObjectId::AggregateFunction_Maximum) {
                    f64::from(max)
                } else if agg(ObjectId::AggregateFunction_Range) {
                    f64::from(max - min)
                } else if agg(ObjectId::AggregateFunction_Start) {
                    f64::from(inside[0])
                } else {
                    f64::from(inside[inside.len() - 1])
                };
                number(v)
            };
            values.push(dv);
            t = t_end;
        }
        node.set_result(HistoryData {
            data_values: Some(values),
        });
        node.set_status(StatusCode::Good);
    }

    fn read_events(&self, context: &RequestContext, d: &ReadEventDetails, node: &mut HistoryNode) {
        let (start, end) = (unix_from_dt(&d.start_time), unix_from_dt(&d.end_time));
        let reverse = match (start, end) {
            (Some(s), Some(e)) => s > e,
            (None, Some(_)) => true,
            _ => false,
        };
        let type_tree = context.type_tree.read();
        let (_, filter) = ParsedEventFilter::new(d.filter.clone(), &*type_tree as &DefaultTypeTree);
        let filter = match filter {
            Ok(f) => f,
            Err(e) => {
                node.set_status(e);
                return;
            }
        };
        let limit = match d.num_values_per_node as usize {
            0 => EVENT_RING,
            n => n.min(EVENT_RING),
        };
        let skip = node
            .continuation_point()
            .and_then(|cp| cp.get::<usize>().copied())
            .unwrap_or(0);
        let evs = self.events.lock().unwrap();
        let in_range = |t: f64| match (start, end, reverse) {
            (Some(a), Some(b), false) => t >= a && t <= b,
            (Some(a), Some(b), true) => t <= a && t >= b,
            (Some(a), None, _) => t >= a,
            (None, Some(b), _) => t <= b,
            (None, None, _) => true,
        };
        let matching: Vec<&Arc<CondEvent>> = {
            let it: Box<dyn Iterator<Item = &Arc<CondEvent>>> = if reverse {
                Box::new(evs.iter().rev())
            } else {
                Box::new(evs.iter())
            };
            it.filter(|e| unix_from_dt(&e.time).is_some_and(in_range))
                .collect()
        };
        let mut out = Vec::new();
        for e in matching.iter().skip(skip) {
            if out.len() == limit {
                node.set_next_continuation_point(Some(ContinuationPoint::new(Box::new(
                    skip + out.len(),
                ))));
                break;
            }
            if let Some(fields) = filter.evaluate(&***e as &dyn Event, 0, &*type_tree) {
                out.push(HistoryEventFieldList {
                    event_fields: fields.event_fields,
                });
            }
        }
        node.set_result(HistoryEvent { events: Some(out) });
        node.set_status(StatusCode::Good);
    }
}

/// Add the `Alarms` folder and the condition objects to the demo address space.
pub fn add_nodes(ext: &Ext, space: &mut opcua::server::address_space::AddressSpace, ns: u16) {
    let _ = ext.ns.set(ns);
    let objects: NodeId = ObjectId::ObjectsFolder.into();
    let folder = ext.alarms_folder();
    ObjectBuilder::new(&folder, QualifiedName::new(ns, "Alarms"), "Alarms")
        .description("Alarms & Conditions of the demo plant: acknowledge them, read their history")
        .is_folder()
        .event_notifier(EventNotifier::SUBSCRIBE_TO_EVENTS | EventNotifier::HISTORY_READ)
        .organized_by(objects)
        .insert(space);
    let conds = ext.conds.lock().unwrap();
    for (i, def) in DEFS.iter().enumerate() {
        let id = ext.cond_id(i);
        let type_id = match def.kind {
            Kind::Level { .. } => ObjectTypeId::ExclusiveLevelAlarmType,
            Kind::OffNormal => ObjectTypeId::OffNormalAlarmType,
        };
        let mut b = ObjectBuilder::new(&id, QualifiedName::new(ns, def.key), def.name)
            .description(def.name)
            .has_type_definition(type_id)
            .component_of(folder.clone());
        if !def.tag.is_empty() {
            b = b.reference(
                ext.source(i),
                ReferenceTypeId::HasCondition,
                ReferenceDirection::Inverse,
            );
        }
        b.insert(space);
        let base = format!("Alarms.{}", def.key);
        let prop = |space: &mut opcua::server::address_space::AddressSpace,
                    parent: &NodeId,
                    name: &str,
                    key: &str,
                    dt: DataTypeId,
                    value: Variant| {
            VariableBuilder::new(
                &NodeId::new(ns, key.to_owned()),
                QualifiedName::new(0, name),
                name,
            )
            .data_type(dt)
            .value(value)
            .property_of(parent.clone())
            .has_type_definition(VariableTypeId::PropertyType)
            .insert(space);
        };
        let comp = |space: &mut opcua::server::address_space::AddressSpace,
                    name: &str,
                    dt: DataTypeId,
                    value: Variant| {
            let vid = NodeId::new(ns, format!("{base}.{name}"));
            VariableBuilder::new(&vid, QualifiedName::new(0, name), name)
                .data_type(dt)
                .value(value)
                .component_of(id.clone())
                .has_type_definition(VariableTypeId::BaseDataVariableType)
                .insert(space);
            vid
        };
        prop(
            space,
            &id,
            "ConditionName",
            &format!("{base}.ConditionName"),
            DataTypeId::String,
            Variant::from(def.name),
        );
        prop(
            space,
            &id,
            "Retain",
            &format!("{base}.Retain"),
            DataTypeId::Boolean,
            Variant::from(false),
        );
        prop(
            space,
            &id,
            "InputNode",
            &format!("{base}.InputNode"),
            DataTypeId::NodeId,
            Variant::from(ext.source(i)),
        );
        prop(
            space,
            &id,
            "LastEventId",
            &format!("{base}.LastEventId"),
            DataTypeId::ByteString,
            Variant::from(ByteString::null()),
        );
        for (name, yes, on) in [
            ("ActiveState", "Inactive", false),
            ("AckedState", "Acknowledged", true),
            ("ConfirmedState", "Confirmed", true),
            ("EnabledState", "Enabled", true),
        ] {
            let vid = comp(space, name, DataTypeId::LocalizedText, lt(yes));
            prop(
                space,
                &vid,
                "Id",
                &format!("{base}.{name}.Id"),
                DataTypeId::Boolean,
                Variant::from(on),
            );
        }
        comp(
            space,
            "Severity",
            DataTypeId::UInt16,
            Variant::from(conds[i].severity),
        );
        comp(
            space,
            "Message",
            DataTypeId::LocalizedText,
            lt(&conds[i].message),
        );
        comp(space, "Comment", DataTypeId::LocalizedText, lt(""));
        if let Kind::Level { low, high } = def.kind {
            if let Some(h) = high {
                prop(
                    space,
                    &id,
                    "HighLimit",
                    &format!("{base}.HighLimit"),
                    DataTypeId::Double,
                    Variant::from(h),
                );
            }
            if let Some(l) = low {
                prop(
                    space,
                    &id,
                    "LowLimit",
                    &format!("{base}.LowLimit"),
                    DataTypeId::Double,
                    Variant::from(l),
                );
            }
        }
    }
}

/// What a wrapper adds to the node manager inside it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// ns=0: the condition methods and event history on the Server object.
    Core,
    /// The demo namespace: data history and event history on `Alarms`.
    Demo,
}

pub struct WrapBuilder {
    pub inner: Box<dyn NodeManagerBuilder>,
    pub ext: Arc<Ext>,
    pub role: Role,
    /// The inner node manager, once built (opcua.rs needs the demo one).
    pub out: Arc<OnceLock<Arc<DynNodeManager>>>,
}

impl NodeManagerBuilder for WrapBuilder {
    fn build(self: Box<Self>, context: ServerContext) -> Arc<DynNodeManager> {
        let inner = self.inner.build(context);
        let _ = self.out.set(inner.clone());
        Arc::new(Wrap {
            inner,
            ext: self.ext,
            role: self.role,
        })
    }
}

pub struct Wrap {
    inner: Arc<DynNodeManager>,
    ext: Arc<Ext>,
    role: Role,
}

#[async_trait]
impl NodeManager for Wrap {
    fn owns_node(&self, id: &NodeId) -> bool {
        self.inner.owns_node(id)
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn owns_server_events(&self) -> bool {
        self.role == Role::Core
    }
    fn handle_new_node(&self, parent_id: &opcua::types::ExpandedNodeId) -> bool {
        self.inner.handle_new_node(parent_id)
    }
    fn namespaces_for_user(&self, context: &RequestContext) -> Vec<NamespaceMetadata> {
        self.inner.namespaces_for_user(context)
    }
    async fn init(&self, type_tree: &mut DefaultTypeTree, context: ServerContext) {
        self.inner.init(type_tree, context).await;
        if self.role == Role::Core {
            // The Server object also answers event history.
            if let Ok(core) = self
                .inner
                .clone()
                .into_any_arc()
                .downcast::<opcua::server::node_manager::memory::CoreNodeManager>()
            {
                let space = core.address_space().clone();
                let mut space = space.write();
                if let Some(NodeType::Object(o)) = space.find_mut(&NodeId::from(ObjectId::Server)) {
                    o.set_event_notifier(o.event_notifier() | EventNotifier::HISTORY_READ);
                }
            }
        }
    }
    async fn resolve_external_references(
        &self,
        context: &RequestContext,
        items: &mut [&mut ExternalReferenceRequest],
    ) {
        self.inner.resolve_external_references(context, items).await
    }
    async fn read(
        &self,
        context: &RequestContext,
        max_age: f64,
        timestamps_to_return: TimestampsToReturn,
        nodes_to_read: &mut [&mut ReadNode],
    ) -> Result<(), StatusCode> {
        self.inner
            .read(context, max_age, timestamps_to_return, nodes_to_read)
            .await
    }
    async fn history_read_raw_modified(
        &self,
        context: &RequestContext,
        details: &ReadRawModifiedDetails,
        nodes: &mut [&mut HistoryNode],
        timestamps_to_return: TimestampsToReturn,
    ) -> Result<(), StatusCode> {
        if self.role != Role::Demo {
            return self
                .inner
                .history_read_raw_modified(context, details, nodes, timestamps_to_return)
                .await;
        }
        for node in nodes.iter_mut() {
            self.ext.read_raw(details, node);
        }
        Ok(())
    }
    async fn history_read_processed(
        &self,
        context: &RequestContext,
        details: &ReadProcessedDetails,
        nodes: &mut [&mut HistoryNode],
        timestamps_to_return: TimestampsToReturn,
    ) -> Result<(), StatusCode> {
        if self.role != Role::Demo {
            return self
                .inner
                .history_read_processed(context, details, nodes, timestamps_to_return)
                .await;
        }
        let aggregates = details.aggregate_type.clone().unwrap_or_default();
        if aggregates.is_empty() {
            return Err(StatusCode::BadAggregateListMismatch);
        }
        let same_length = aggregates.len() == nodes.len();
        for (i, node) in nodes.iter_mut().enumerate() {
            let agg = if same_length {
                &aggregates[i]
            } else {
                &aggregates[0]
            };
            self.ext.read_processed(details, agg, node);
        }
        Ok(())
    }
    async fn history_read_at_time(
        &self,
        context: &RequestContext,
        details: &ReadAtTimeDetails,
        nodes: &mut [&mut HistoryNode],
        timestamps_to_return: TimestampsToReturn,
    ) -> Result<(), StatusCode> {
        if self.role != Role::Demo {
            return self
                .inner
                .history_read_at_time(context, details, nodes, timestamps_to_return)
                .await;
        }
        for node in nodes.iter_mut() {
            self.ext.read_at_time(details, node);
        }
        Ok(())
    }
    async fn history_read_events(
        &self,
        context: &RequestContext,
        details: &ReadEventDetails,
        nodes: &mut [&mut HistoryNode],
        timestamps_to_return: TimestampsToReturn,
    ) -> Result<(), StatusCode> {
        let folder = self.ext.alarms_folder();
        let server: NodeId = ObjectId::Server.into();
        let mut rest: Vec<&mut HistoryNode> = Vec::new();
        for node in nodes.iter_mut() {
            let ours = match self.role {
                Role::Core => node.node_id() == &server,
                Role::Demo => node.node_id() == &folder,
            };
            if ours {
                self.ext.read_events(context, details, node);
            } else {
                rest.push(node);
            }
        }
        if rest.is_empty() {
            return Ok(());
        }
        let mut rest: Vec<&mut HistoryNode> = rest;
        self.inner
            .history_read_events(context, details, &mut rest, timestamps_to_return)
            .await
    }
    async fn history_read_annotations(
        &self,
        context: &RequestContext,
        details: &ReadAnnotationDataDetails,
        nodes: &mut [&mut HistoryNode],
        timestamps_to_return: TimestampsToReturn,
    ) -> Result<(), StatusCode> {
        self.inner
            .history_read_annotations(context, details, nodes, timestamps_to_return)
            .await
    }
    async fn write(
        &self,
        context: &RequestContext,
        nodes_to_write: &mut [&mut WriteNode],
    ) -> Result<(), StatusCode> {
        self.inner.write(context, nodes_to_write).await
    }
    async fn history_update(
        &self,
        context: &RequestContext,
        nodes: &mut [&mut HistoryUpdateNode],
    ) -> Result<(), StatusCode> {
        self.inner.history_update(context, nodes).await
    }
    async fn browse(
        &self,
        context: &RequestContext,
        nodes_to_browse: &mut [BrowseNode],
    ) -> Result<(), StatusCode> {
        self.inner.browse(context, nodes_to_browse).await
    }
    async fn translate_browse_paths_to_node_ids(
        &self,
        context: &RequestContext,
        nodes: &mut [&mut BrowsePathItem],
    ) -> Result<(), StatusCode> {
        self.inner
            .translate_browse_paths_to_node_ids(context, nodes)
            .await
    }
    async fn register_nodes(
        &self,
        context: &RequestContext,
        nodes: &mut [&mut RegisterNodeItem],
    ) -> Result<(), StatusCode> {
        self.inner.register_nodes(context, nodes).await
    }
    async fn unregister_nodes(
        &self,
        context: &RequestContext,
        nodes: &[&NodeId],
    ) -> Result<(), StatusCode> {
        self.inner.unregister_nodes(context, nodes).await
    }
    async fn create_monitored_items(
        &self,
        context: &RequestContext,
        items: &mut [&mut CreateMonitoredItem],
    ) -> Result<(), StatusCode> {
        self.inner.create_monitored_items(context, items).await
    }
    async fn modify_monitored_items(
        &self,
        context: &RequestContext,
        items: &[&MonitoredItemUpdateRef],
    ) {
        self.inner.modify_monitored_items(context, items).await
    }
    async fn set_monitoring_mode(
        &self,
        context: &RequestContext,
        mode: MonitoringMode,
        items: &[&MonitoredItemRef],
    ) {
        self.inner.set_monitoring_mode(context, mode, items).await
    }
    async fn delete_monitored_items(&self, context: &RequestContext, items: &[&MonitoredItemRef]) {
        self.inner.delete_monitored_items(context, items).await
    }
    async fn query(
        &self,
        context: &RequestContext,
        request: &mut QueryRequest,
    ) -> Result<(), StatusCode> {
        self.inner.query(context, request).await
    }
    async fn call(
        &self,
        context: &RequestContext,
        methods_to_call: &mut [&mut MethodCall],
    ) -> Result<(), StatusCode> {
        if self.role != Role::Core {
            return self.inner.call(context, methods_to_call).await;
        }
        let mut rest: Vec<&mut MethodCall> = Vec::new();
        for call in methods_to_call.iter_mut() {
            if self.ext.call(context, call).is_none() {
                rest.push(call);
            }
        }
        if rest.is_empty() {
            return Ok(());
        }
        self.inner.call(context, &mut rest).await
    }
    async fn add_nodes(
        &self,
        context: &RequestContext,
        nodes_to_add: &mut [&mut AddNodeItem],
    ) -> Result<(), StatusCode> {
        self.inner.add_nodes(context, nodes_to_add).await
    }
    async fn add_references(
        &self,
        context: &RequestContext,
        references_to_add: &mut [&mut AddReferenceItem],
    ) -> Result<(), StatusCode> {
        self.inner.add_references(context, references_to_add).await
    }
    async fn delete_nodes(
        &self,
        context: &RequestContext,
        nodes_to_delete: &mut [&mut DeleteNodeItem],
    ) -> Result<(), StatusCode> {
        self.inner.delete_nodes(context, nodes_to_delete).await
    }
    async fn delete_node_references(
        &self,
        context: &RequestContext,
        to_delete: &[&DeleteNodeItem],
    ) {
        self.inner.delete_node_references(context, to_delete).await
    }
    async fn delete_references(
        &self,
        context: &RequestContext,
        references_to_delete: &mut [&mut DeleteReferenceItem],
    ) -> Result<(), StatusCode> {
        self.inner
            .delete_references(context, references_to_delete)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_ring_is_bounded_and_interpolates() {
        let mut s = Series {
            node: NodeId::new(2, "x"),
            digital: false,
            ring: VecDeque::new(),
        };
        s.ring.push_back((100, 1.0));
        s.ring.push_back((110, 3.0));
        assert_eq!(Ext::interpolate(&s, 105.0), Some(2.0));
        assert_eq!(Ext::interpolate(&s, 100.0), Some(1.0));
        assert_eq!(Ext::interpolate(&s, 99.0), None);
        assert_eq!(Ext::interpolate(&s, 111.0), None);
        assert_eq!(RING, 8640);
    }

    #[test]
    fn time_conversion_round_trips() {
        let t = 1_767_000_000.0;
        assert!((unix_from_dt(&dt_from_unix(t)).unwrap() - t).abs() < 1e-3);
    }

    #[test]
    fn condition_event_fields() {
        let ext = Ext::new();
        let _ = ext.ns.set(2);
        let mut conds = ext.conds.lock().unwrap();
        conds[0].active = true;
        conds[0].acked = false;
        conds[0].limit = Some(Limit::High);
        let ev = ext.snapshot(0, &mut conds[0]);
        let q = |s: &[&str]| {
            s.iter()
                .map(|n| QualifiedName::new(0, *n))
                .collect::<Vec<_>>()
        };
        let f = |t: ObjectTypeId, p: &[&str]| {
            ev.get_field(&t.into(), AttributeId::Value, &NumericRange::None, &q(p))
        };
        assert_eq!(
            f(
                ObjectTypeId::AcknowledgeableConditionType,
                &["AckedState", "Id"]
            ),
            Variant::from(false)
        );
        assert_eq!(
            f(ObjectTypeId::AlarmConditionType, &["ActiveState", "Id"]),
            Variant::from(true)
        );
        assert_eq!(
            f(ObjectTypeId::ConditionType, &["Retain"]),
            Variant::from(true)
        );
        assert_eq!(
            f(
                ObjectTypeId::ExclusiveLimitAlarmType,
                &["LimitState", "CurrentState"]
            ),
            lt("High")
        );
        assert_eq!(
            f(ObjectTypeId::OffNormalAlarmType, &["NormalState"]),
            Variant::Empty
        );
        assert_eq!(
            ev.get_field(
                &ObjectTypeId::ConditionType.into(),
                AttributeId::NodeId,
                &NumericRange::None,
                &[]
            ),
            Variant::from(NodeId::new(2, "Alarms.FilterHeadloss1"))
        );
    }
}
