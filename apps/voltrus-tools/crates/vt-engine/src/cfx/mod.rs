//! IPC-CFX on `mt-cfx`: a client session (subscribe to broker or endpoint addresses, show every message decoded
//! and checked, stations as points, point-to-point requests) and an SMT line simulator served as CFX endpoints.

pub(crate) mod client;
pub(crate) mod simulator;
pub mod tls;

use mt_cfx::Decoded;
use mt_cfx::amqp::MessageInfo;
use vt_protocol::{
    CfxIssue, CfxMessage, CfxSeverity, CfxStation, Direction, PointInfo, Quality, Reading,
    TrafficFrame,
};

use crate::emit::now_ms;

/// Longest JSON one message keeps for the app.
const MAX_JSON: usize = 64 * 1024;

pub(crate) fn severity(severity: mt_cfx::Severity) -> CfxSeverity {
    match severity {
        mt_cfx::Severity::Note => CfxSeverity::Note,
        mt_cfx::Severity::Warning => CfxSeverity::Warning,
        mt_cfx::Severity::Error => CfxSeverity::Error,
    }
}

/// The message as the app shows it: envelope fields, pretty JSON and its issues.
pub(crate) fn message(
    decoded: &Decoded,
    info: &MessageInfo,
    direction: Direction,
    address: &str,
) -> CfxMessage {
    let mut json = if decoded.raw.is_null() {
        String::new()
    } else {
        serde_json::to_string_pretty(&decoded.raw).unwrap_or_default()
    };
    if json.len() > MAX_JSON {
        let mut cut = MAX_JSON;
        while !json.is_char_boundary(cut) {
            cut -= 1;
        }
        json.truncate(cut);
        json.push_str("\n… (cut)");
    }
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    CfxMessage {
        at_ms: now_ms(),
        direction,
        address: address.to_owned(),
        name: text(&decoded.message_name),
        source: text(&decoded.source),
        target: text(&decoded.target),
        request_id: text(&decoded.request_id),
        unique_id: text(&decoded.unique_id),
        time_stamp: decoded
            .raw
            .get("TimeStamp")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        subject: info.subject.clone().unwrap_or_default(),
        encoding: info.content_encoding.clone().unwrap_or_default(),
        bytes: u32::try_from(info.size).unwrap_or(u32::MAX),
        json,
        issues: decoded
            .issues
            .iter()
            .map(|issue| CfxIssue {
                severity: severity(issue.severity),
                path: issue.path.clone(),
                message: issue.message.clone(),
            })
            .collect(),
        valid: decoded.is_valid(),
    }
}

/// A message sent by this side (a request, a publish, the simulator's own), as the app shows it.
pub(crate) fn sent(envelope: &mt_cfx::Envelope, address: &str) -> CfxMessage {
    let json = envelope.to_json();
    let decoded = mt_cfx::decode(&json).remove(0);
    let info = MessageInfo {
        subject: Some(format!(
            "{}.{}",
            envelope.source.clone().unwrap_or_default(),
            envelope.message_name()
        )),
        size: json.len(),
        ..MessageInfo::default()
    };
    message(&decoded, &info, Direction::Tx, address)
}

/// `LINE1.SMT.PLACER01` → `PLACER01`: the last part names a station in tight places.
pub(crate) fn short_handle(handle: &str) -> &str {
    handle.rsplit_once('.').map_or(handle, |(_, last)| last)
}

/// The traffic view's line for a message.
pub(crate) fn traffic(message: &CfxMessage) -> TrafficFrame {
    let errors = message.count(CfxSeverity::Error);
    let warnings = message.count(CfxSeverity::Warning);
    let mut summary = format!(
        "{} · {}",
        short_handle(&message.source),
        message.short_name()
    );
    if errors > 0 {
        summary.push_str(&format!(
            "  ✗ {errors} error{}",
            if errors == 1 { "" } else { "s" }
        ));
    } else if warnings > 0 {
        summary.push_str(&format!(
            "  ! {warnings} warning{}",
            if warnings == 1 { "" } else { "s" }
        ));
    }
    let detail = match message
        .issues
        .iter()
        .find(|issue| issue.severity == CfxSeverity::Error)
    {
        Some(issue) if issue.path.is_empty() => issue.message.clone(),
        Some(issue) => format!("{}: {}", issue.path, issue.message),
        None => {
            let mut parts = vec![message.address.clone()];
            if !message.subject.is_empty() {
                parts.push(message.subject.clone());
            }
            if !message.encoding.is_empty() {
                parts.push(message.encoding.clone());
            }
            parts.join(" · ")
        }
    };
    TrafficFrame {
        at_ms: message.at_ms,
        direction: message.direction,
        summary,
        detail,
        bytes: message.bytes,
    }
}

/// Points per station, in order.
pub(crate) const STATION_POINTS: [(&str, &str, &str); 7] = [
    ("State", "ResourceState", ""),
    ("Completed", "Count", ""),
    ("Failed", "Count", ""),
    ("Cycle", "Seconds", "s"),
    ("Availability", "Percent", "%"),
    ("OEE", "Percent", "%"),
    ("Open faults", "Count", ""),
];

/// The points of the `index`-th station, with ids from `first`.
pub(crate) fn station_points(handle: &str, first: u32) -> Vec<PointInfo> {
    STATION_POINTS
        .iter()
        .zip(first..)
        .map(|((name, data_type, unit), id)| PointInfo {
            id,
            name: format!("{} › {name}", short_handle(handle)),
            address: handle.to_owned(),
            data_type: (*data_type).to_owned(),
            unit: (*unit).to_owned(),
            writable: false,
            boolean: false,
            states: Vec::new(),
        })
        .collect()
}

fn reading(value: Option<f64>) -> Reading {
    match value {
        Some(value) if value.is_finite() => Reading {
            value,
            raw: [0; 4],
            raw_len: 0,
            quality: Quality::Good,
        },
        _ => Reading {
            value: f64::NAN,
            raw: [0; 4],
            raw_len: 0,
            quality: Quality::Good,
        },
    }
}

/// A station's point readings, aligned with [`STATION_POINTS`].
pub(crate) fn station_readings(station: &CfxStation) -> [Reading; 7] {
    [
        match station.state {
            Some(code) => reading(Some(f64::from(code))),
            None => Reading::bad(),
        },
        reading(Some(station.work_completed as f64)),
        reading(Some(station.work_failed as f64)),
        reading(station.last_cycle_ms.map(|ms| ms as f64 / 1000.0)),
        reading(station.availability.map(|a| a * 100.0)),
        reading(station.oee.map(|o| o * 100.0)),
        reading(Some(station.faults.len() as f64)),
    ]
}

/// What the app shows of a station.
pub(crate) fn station(station: &mt_cfx::station::Station, now_ms: i64) -> CfxStation {
    let oee = station.oee(now_ms);
    let endpoint = station.endpoint.as_ref();
    let text = |value: Option<&Option<String>>| value.and_then(Clone::clone).unwrap_or_default();
    CfxStation {
        handle: station.handle.clone(),
        state: station.state.map(|state| state.code()),
        state_name: station
            .state
            .and_then(|state| state.member())
            .unwrap_or_default()
            .to_owned(),
        group: station
            .state
            .and_then(|state| state.group())
            .map(|group| group.code().to_owned())
            .unwrap_or_default(),
        online: station.online,
        faults: station
            .active_faults
            .iter()
            .map(|fault| vt_protocol::CfxFault {
                code: fault.fault_code.clone().unwrap_or_default(),
                severity: fault.severity.name().to_owned(),
                description: fault.description.clone().unwrap_or_default(),
                occurred: fault.occurred_at.to_iso(),
            })
            .collect(),
        work_started: station.work_started,
        work_completed: station.work_completed,
        work_failed: station.work_failed + station.work_aborted,
        units_passed: station.units_passed,
        units_failed: station.units_failed,
        last_cycle_ms: station.last_cycle_ms(),
        ideal_cycle_ms: station.ideal_cycle(),
        availability: oee.availability,
        performance: oee.performance,
        quality: oee.quality,
        oee: oee.oee,
        group_ms: station.group_ms_at(now_ms),
        request_uri: station.request_uri.clone().unwrap_or_default(),
        request_address: station.request_address.clone().unwrap_or_default(),
        friendly_name: text(endpoint.map(|e| &e.friendly_name)),
        vendor: text(endpoint.map(|e| &e.vendor)),
        model: text(endpoint.map(|e| &e.model_number)),
        serial: text(endpoint.map(|e| &e.serial_number)),
        software_version: text(endpoint.map(|e| &e.software_version)),
        last_identifier: station.last_identifier.clone().unwrap_or_default(),
        messages: station.messages,
    }
}

/// The stations of a tracker, by handle, as the app shows them, and the point readings of all of them in the
/// order they were added (`order`).
pub(crate) fn snapshot(
    stations: &mt_cfx::station::Stations,
    order: &[String],
    now_ms: i64,
) -> (Vec<CfxStation>, Vec<Reading>) {
    let mut shown = Vec::with_capacity(order.len());
    let mut readings = Vec::with_capacity(order.len() * STATION_POINTS.len());
    for handle in order {
        if let Some(found) = stations.get(handle) {
            let view = station(found, now_ms);
            readings.extend(station_readings(&view));
            shown.push(view);
        }
    }
    (shown, readings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_message_names_its_first_error_in_the_traffic_view() {
        let (json, _, _) = mt_cfx::sim::broken_message(0, "LINE1.SMT.REFLOW01", 1_765_000_000_000);
        let decoded = mt_cfx::decode(&json).remove(0);
        let shown = message(&decoded, &MessageInfo::default(), Direction::Rx, "cfx");
        assert!(!shown.valid);
        let line = traffic(&shown);
        assert!(
            line.summary
                .starts_with("REFLOW01 · StationStateChanged  ✗ "),
            "{}",
            line.summary
        );
        assert!(line.detail.starts_with("MessageBody."), "{}", line.detail);
    }

    #[test]
    fn stations_become_seven_points_each() {
        let points = station_points("LINE1.SMT.AOI01", 7);
        assert_eq!(points.len(), 7);
        assert_eq!(points[0].id, 7);
        assert_eq!(points[5].name, "AOI01 › OEE");
        assert_eq!(points[5].unit, "%");
    }
}
