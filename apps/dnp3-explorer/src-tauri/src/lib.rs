use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::Mutex;

use mt_dnp3::{
    Dnp3Client, Dnp3Config, Dnp3Point, Dnp3PointReading, Dnp3Value, ControlObject, ControlRequest, Crob,
    OutstationConfig, OutstationEvent, OutstationLogEntry, OutstationState, PollResponse, TrafficRecord,
    Dnp3Simulation, describe_asdu, flag_names, point_readings,
    start_outstation_server_with_tap, start_simulation, stop_simulation,
};
use mt_dnp3::types::SimDnp3Profile;
use mt_protocol::ProtocolClient;
use tauri::Emitter;

struct MasterState {
    client: Arc<Mutex<Option<Dnp3Client>>>,
}

struct OutstationServerState {
    state: Option<Arc<std::sync::Mutex<OutstationState>>>,
    shutdown_tx: Option<tokio::sync::watch::Sender<bool>>,
    log_rx: Option<tokio::sync::mpsc::UnboundedReceiver<OutstationLogEntry>>,
    sim_running: Option<Arc<AtomicBool>>,
    sim_values: Option<Arc<std::sync::Mutex<Vec<f64>>>>,
}

struct AppState {
    master: MasterState,
    outstation: Arc<Mutex<OutstationServerState>>,
}

// ── Frames, polls and events seen by the UI ──

/// One application fragment or link frame, as the frame log shows it.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FrameEvent {
    /// "master" or "outstation": which side of the app saw it.
    side: &'static str,
    at_ms: u64,
    /// Sent by this side.
    sent: bool,
    /// Octets on the wire, link headers and CRCs included.
    octets: usize,
    /// The application fragment in hex; empty for link-layer service frames.
    hex: String,
    summary: String,
}

fn frame_event(side: &'static str, record: &TrafficRecord) -> FrameEvent {
    let summary = if record.asdu.is_empty() {
        format!("link function {:#04x}", record.link.function)
    } else {
        describe_asdu(&record.asdu)
    };
    FrameEvent {
        side,
        at_ms: now_ms(),
        sent: record.sent,
        octets: record.octets,
        hex: record.asdu.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "),
        summary,
    }
}

/// A tap whose frames are emitted to the UI as `dnp3-frame` events.
fn frame_tap(app: &tauri::AppHandle, side: &'static str) -> mt_dnp3::TrafficTap {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<TrafficRecord>();
    let app = app.clone();
    tokio::spawn(async move {
        while let Some(record) = rx.recv().await {
            app.emit("dnp3-frame", frame_event(side, &record)).ok();
        }
    });
    tx
}

/// What one poll reported beyond the values: the outstation's internal indications, the events
/// it carried (for the sequence-of-events list) and any part it could not decode.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PollEvent {
    iin: Vec<&'static str>,
    events: Vec<SoeEntry>,
    issues: Vec<String>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SoeEntry {
    group: u8,
    variation: u8,
    index: u16,
    value: f64,
    flags: Vec<&'static str>,
    /// Time stamp the outstation gave the event (ms since the Unix epoch), if any.
    time: Option<u64>,
    /// When this master received it.
    received_ms: u64,
}

fn poll_event(response: &PollResponse) -> PollEvent {
    let received_ms = now_ms();
    PollEvent {
        iin: response.iin.names(),
        events: response
            .points
            .iter()
            .filter(|p| p.event)
            .map(|p| SoeEntry {
                group: p.group,
                variation: p.variation,
                index: p.index,
                value: p.value,
                flags: p.flags.map(|f| flag_names(p.group, f)).unwrap_or_default(),
                time: p.time,
                received_ms,
            })
            .collect(),
        issues: response.issues.clone(),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ── Master commands ──

#[tauri::command]
async fn connect(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    config: Dnp3Config,
) -> Result<(), String> {
    let client = Dnp3Client::connect_with_tap(config, Some(frame_tap(&app, "master")))
        .await
        .map_err(|e| e.to_string())?;
    *state.master.client.lock().await = Some(client);
    Ok(())
}

/// Integrity poll mapped onto the point list: value, variation, flags and the time of the latest
/// event per point. The IIN and the events go to the UI as a `dnp3-poll` event.
#[tauri::command]
async fn read_tags(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    tags: Vec<Dnp3Point>,
) -> Result<Vec<Dnp3PointReading>, String> {
    let guard = state.master.client.lock().await;
    let client = guard.as_ref().ok_or("Not connected")?;
    let response = client.integrity_poll().await.map_err(|e| e.to_string())?;
    app.emit("dnp3-poll", poll_event(&response)).ok();
    Ok(point_readings(&tags, &response.points))
}

/// Event poll of one class. Returns the configured points it reported; the events and the IIN go
/// to the UI as a `dnp3-poll` event.
#[tauri::command]
async fn event_scan(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    class: u8,
    tags: Vec<Dnp3Point>,
) -> Result<Vec<Dnp3Value>, String> {
    let guard = state.master.client.lock().await;
    let client = guard.as_ref().ok_or("Not connected")?;
    let response = client
        .poll_classes(class == 1, class == 2, class == 3)
        .await
        .map_err(|e| e.to_string())?;
    app.emit("dnp3-poll", poll_event(&response)).ok();
    Ok(point_readings(&tags, &response.points)
        .into_iter()
        .filter(|r| !r.value.is_nan())
        .map(|r| Dnp3Value { point: r.point, value: r.value })
        .collect())
}

#[tauri::command]
async fn time_sync(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let guard = state.master.client.lock().await;
    let client = guard.as_ref().ok_or("Not connected")?;
    client.time_sync().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn cold_restart(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let guard = state.master.client.lock().await;
    let client = guard.as_ref().ok_or("Not connected")?;
    client.cold_restart().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn warm_restart(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let guard = state.master.client.lock().await;
    let client = guard.as_ref().ok_or("Not connected")?;
    client.warm_restart().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn freeze_counters(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let guard = state.master.client.lock().await;
    let client = guard.as_ref().ok_or("Not connected")?;
    client.freeze_counters().await.map_err(|e| e.to_string())
}

/// Operate a control relay output block (Group 12 Var 1) on the connected outstation, either as a
/// DIRECT OPERATE or as SELECT followed by OPERATE.
#[tauri::command]
async fn control_crob(
    state: tauri::State<'_, AppState>,
    index: u16,
    code: u8,
    count: u8,
    on_time_ms: u32,
    off_time_ms: u32,
    select_before_operate: bool,
) -> Result<(), String> {
    let request = ControlRequest {
        index,
        object: ControlObject::Crob(Crob { code, count, on_time_ms, off_time_ms }),
    };
    run_control(&state, &request, select_before_operate).await
}

/// Operate an analog output (Group 41 Var 3, float32), as DIRECT OPERATE or SELECT then OPERATE.
#[tauri::command]
async fn control_analog(
    state: tauri::State<'_, AppState>,
    index: u16,
    value: f64,
    select_before_operate: bool,
) -> Result<(), String> {
    let request = ControlRequest {
        index,
        object: ControlObject::AnalogOutput(value as f32),
    };
    run_control(&state, &request, select_before_operate).await
}

async fn run_control(
    state: &tauri::State<'_, AppState>,
    request: &ControlRequest,
    select_before_operate: bool,
) -> Result<(), String> {
    let guard = state.master.client.lock().await;
    let client = guard.as_ref().ok_or("Not connected")?;
    let result = if select_before_operate {
        client.select_before_operate(request).await
    } else {
        client.direct_operate(request).await
    };
    result.map_err(|e| e.to_string())
}

#[tauri::command]
async fn write_tag(
    state: tauri::State<'_, AppState>,
    tag: Dnp3Point,
    value: Dnp3Value,
) -> Result<(), String> {
    let guard = state.master.client.lock().await;
    let client = guard.as_ref().ok_or("Not connected")?;
    client.write(&tag, value).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn disconnect(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let mut guard = state.master.client.lock().await;
    if let Some(client) = guard.take() {
        client.disconnect().await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ── Outstation commands ──

#[tauri::command]
async fn outstation_start(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    config: OutstationConfig,
) -> Result<(), String> {
    let (outstation_state, log_rx, shutdown_tx) =
        start_outstation_server_with_tap(config, Some(frame_tap(&app, "outstation")))
            .await
            .map_err(|e| e.to_string())?;

    {
        let mut os = state.outstation.lock().await;
        os.state = Some(outstation_state);
        os.shutdown_tx = Some(shutdown_tx);
        os.log_rx = Some(log_rx);
    }

    // Forward outstation logs to Tauri events
    let app_clone = app.clone();
    let os_arc = state.outstation.clone();
    tokio::spawn(async move {
        let mut rx = {
            let mut os = os_arc.lock().await;
            os.log_rx.take()
        };
        if let Some(ref mut rx) = rx {
            while let Some(entry) = rx.recv().await {
                app_clone.emit("outstation-log", &entry).ok();
            }
        }
    });

    Ok(())
}

#[tauri::command]
async fn outstation_stop(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let mut os = state.outstation.lock().await;
    if let Some(tx) = os.shutdown_tx.take() {
        let _ = tx.send(true);
    }
    os.state = None;
    os.log_rx = None;
    Ok(())
}

#[tauri::command]
async fn outstation_read_points(
    state: tauri::State<'_, AppState>,
) -> Result<(Vec<f64>, Vec<bool>, Vec<f64>), String> {
    let os = state.outstation.lock().await;
    let data = os.state.as_ref().ok_or("Outstation not running")?;
    let data = data.lock().unwrap();
    Ok((
        data.analog_values.clone(),
        data.binary_values.clone(),
        data.counter_values.clone(),
    ))
}

#[tauri::command]
async fn outstation_read_events(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<OutstationEvent>, String> {
    let os = state.outstation.lock().await;
    let data = os.state.as_ref().ok_or("Outstation not running")?;
    let data = data.lock().unwrap();
    Ok(data.events.iter().cloned().collect())
}

#[tauri::command]
async fn outstation_write_analog(
    state: tauri::State<'_, AppState>,
    index: usize,
    value: f64,
) -> Result<(), String> {
    let os = state.outstation.lock().await;
    let data = os.state.as_ref().ok_or("Outstation not running")?;
    let mut data = data.lock().unwrap();
    if index < data.analog_values.len() {
        data.analog_values[index] = value;
        data.detect_events();
        Ok(())
    } else {
        Err(format!("Index {} out of range", index))
    }
}

#[tauri::command]
async fn outstation_write_binary(
    state: tauri::State<'_, AppState>,
    index: usize,
    value: bool,
) -> Result<(), String> {
    let os = state.outstation.lock().await;
    let data = os.state.as_ref().ok_or("Outstation not running")?;
    let mut data = data.lock().unwrap();
    if index < data.binary_values.len() {
        data.binary_values[index] = value;
        data.detect_events();
        Ok(())
    } else {
        Err(format!("Index {} out of range", index))
    }
}

/// Event buffer and freeze state of the simulated outstation.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OutstationStatus {
    buffered_events: usize,
    event_capacity: usize,
    overflow: bool,
    frozen_at: Option<u64>,
    /// Points whose flags are not plainly ONLINE: (static group, index, flag names).
    flagged: Vec<(u8, u16, Vec<&'static str>)>,
}

#[tauri::command]
async fn outstation_status(state: tauri::State<'_, AppState>) -> Result<OutstationStatus, String> {
    let os = state.outstation.lock().await;
    let data = os.state.as_ref().ok_or("Outstation not running")?;
    let data = data.lock().unwrap();
    let mut flagged = Vec::new();
    for (group, len) in [(1u8, data.binary_values.len()), (20, data.counter_values.len()), (30, data.analog_values.len())] {
        for index in 0..len.min(u16::MAX as usize) as u16 {
            let flags = data.flags(group, index);
            if flags != mt_dnp3::objects::flag::ONLINE {
                flagged.push((group, index, flag_names(group, flags)));
            }
        }
    }
    Ok(OutstationStatus {
        buffered_events: data.events.len(),
        event_capacity: data.event_capacity,
        overflow: data.event_overflow,
        frozen_at: data.frozen_at,
        flagged,
    })
}

/// Set a simulated point's flags octet (for example COMM_LOST, or ONLINE to clear), as a field
/// outstation reports a point going offline or being forced. The change is an event.
#[tauri::command]
async fn outstation_set_flags(
    state: tauri::State<'_, AppState>,
    group: u8,
    index: u16,
    flags: u8,
) -> Result<(), String> {
    let os = state.outstation.lock().await;
    let data = os.state.as_ref().ok_or("Outstation not running")?;
    if data.lock().unwrap().set_flags(group, index, flags) {
        Ok(())
    } else {
        Err(format!("No point g{group} index {index}"))
    }
}

/// How many events the simulated outstation buffers before it reports an overflow (IIN2.3).
#[tauri::command]
async fn outstation_set_event_capacity(
    state: tauri::State<'_, AppState>,
    capacity: usize,
) -> Result<(), String> {
    if capacity == 0 {
        return Err("The event buffer needs room for at least one event".into());
    }
    let os = state.outstation.lock().await;
    let data = os.state.as_ref().ok_or("Outstation not running")?;
    data.lock().unwrap().event_capacity = capacity;
    Ok(())
}

// ── Simulation commands ──

#[tauri::command]
async fn sim_start(
    state: tauri::State<'_, AppState>,
    profile: SimDnp3Profile,
    interval_ms: u64,
) -> Result<(), String> {
    let os = state.outstation.lock().await;
    let os_state = os.state.as_ref().ok_or("Outstation not running")?;
    let sim = Dnp3Simulation::new(profile);
    let (running, shared_values) = start_simulation(sim, os_state.clone(), interval_ms);
    drop(os);

    let mut os = state.outstation.lock().await;
    os.sim_running = Some(running);
    os.sim_values = Some(shared_values);
    Ok(())
}

#[tauri::command]
async fn sim_stop(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let mut os = state.outstation.lock().await;
    if let Some(ref running) = os.sim_running.take() {
        stop_simulation(running);
    }
    Ok(())
}

#[tauri::command]
async fn sim_read_values(state: tauri::State<'_, AppState>) -> Result<Vec<f64>, String> {
    let os = state.outstation.lock().await;
    let sv = os.sim_values.as_ref().ok_or("No profile loaded")?;
    let v = sv.lock().unwrap();
    Ok(v.clone())
}

#[tauri::command]
async fn sim_load_profile(
    state: tauri::State<'_, AppState>,
    profile: SimDnp3Profile,
) -> Result<(), String> {
    let mut os = state.outstation.lock().await;
    if let Some(ref running) = os.sim_running.take() {
        stop_simulation(running);
    }
    let os_state = os.state.as_ref().ok_or("Outstation not running")?;
    let sim = Dnp3Simulation::new(profile);
    sim.write_to_outstation(os_state);
    os.sim_values = Some(Arc::new(std::sync::Mutex::new(sim.values)));
    Ok(())
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/c", "start", "", &url])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn run() {
    let context = tauri::generate_context!();
    // The direct-download DMG runs without the App Sandbox: bring over the settings of a sandboxed copy first.
    #[cfg(all(target_os = "macos", feature = "updater"))]
    mt_update::migrate::from_sandbox_container(&context.config().identifier).log();
    mt_store::setup(mt_update::register(tauri::Builder::default()), include_str!("../store.json"))
        // Native save panel + writes to the path the user picked (the only file access the sandboxed
        // App Store build has), used by the log export.
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .manage(AppState {
            master: MasterState {
                client: Arc::new(Mutex::new(None)),
            },
            outstation: Arc::new(Mutex::new(OutstationServerState {
                state: None,
                shutdown_tx: None,
                log_rx: None,
                sim_running: None,
                sim_values: None,
            })),
        })
        .invoke_handler(tauri::generate_handler![
            connect, read_tags, event_scan, time_sync, cold_restart, warm_restart,
            freeze_counters, write_tag, control_crob, control_analog, disconnect,
            outstation_start, outstation_stop, outstation_read_points, outstation_read_events,
            outstation_write_analog, outstation_write_binary,
            outstation_status, outstation_set_flags, outstation_set_event_capacity,
            sim_start, sim_stop, sim_load_profile, sim_read_values,
            open_url,
            mt_store::request_review, mt_store::store_status, mt_store::store_purchase, mt_store::store_restore,
            mt_store::usage_ping_state, mt_store::usage_ping_set, mt_store::usage_limit_hit, mt_store::report_problem, mt_store::report_problem_link,
            mt_update::update_supported, mt_update::update_check, mt_update::update_download, mt_update::update_install, mt_update::update_open_download, mt_store::tools_info, mt_store::tools_open,
        ])
        .run(context)
        .expect("error while running tauri application");
}
