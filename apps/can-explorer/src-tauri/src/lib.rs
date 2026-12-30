pub mod core;
mod smoke;

use std::collections::HashMap;
use std::sync::Arc;

use mt_can::log::Marker;
use mt_can::obd::{Addressing, Pid, Route, TroubleCodes};
use mt_can::uds::{Custom, DataValue, Fault};
use mt_can::protocols::Layer;
use mt_can::sim::{SimAction, SimState};
use mt_can::{InterfaceConfig, PortInfo};
use tauri::{Emitter, Manager};

use mt_can::analysis::{Activity, Comparison, FieldSpec, IdDetails, SmoothSearch, SmoothSignal, ToggleBit};

use crate::core::{
    BridgeRequest, ConnInfo, Core, DbcView, FlashFile, FrameIn, FrameView, FuzzRequest, ObdPoll, ObdScan, Part, RecordInfo, ReplayInfo, ReplayRequest, RuleIn, SaveRequest, Side, SideInfo, Source, TraceIdView, TraceInfo, UdsReply,
};

type State<'a> = tauri::State<'a, Arc<Core>>;

#[tauri::command]
fn can_list_ports(core: State<'_>) -> Result<Vec<PortInfo>, String> {
    core.list_ports()
}

#[tauri::command]
async fn can_list_gsusb(core: State<'_>) -> Result<Vec<mt_can::gsusb::GsUsbDevice>, String> {
    core.list_gsusb().await
}

/// PEAK PCAN channels (Windows); an error says to install PEAK's driver when PCANBasic.dll is missing.
#[tauri::command]
fn can_list_pcan() -> Result<Vec<mt_can::pcan::PcanChannel>, String> {
    mt_can::pcan::list_channels().map_err(|e| e.to_string())
}

#[tauri::command]
fn can_list_socketcan(core: State<'_>) -> Vec<String> {
    core.list_socketcan()
}

#[tauri::command]
async fn can_connect(core: State<'_>, config: InterfaceConfig) -> Result<ConnInfo, String> {
    core.connect(config).await
}

#[tauri::command]
async fn can_find_bitrate(core: State<'_>, config: InterfaceConfig, rates: Vec<u32>) -> Result<mt_can::bus::BitrateSearch, String> {
    core.find_bitrate(config, rates).await
}

#[tauri::command]
async fn can_disconnect(core: State<'_>) -> Result<(), String> {
    core.disconnect().await;
    Ok(())
}

#[tauri::command]
async fn can_send(core: State<'_>, frame: FrameIn) -> Result<(), String> {
    core.send(frame).await
}

#[tauri::command]
async fn can_send_text(core: State<'_>, text: String) -> Result<(), String> {
    core.send_text(text).await
}

#[tauri::command]
async fn can_periodic_start(core: State<'_>, key: String, frame: FrameIn, period_ms: Option<f64>, count: Option<u64>) -> Result<(), String> {
    core.periodic_start(key, frame, period_ms, count).await
}

#[tauri::command]
async fn can_periodic_stop(core: State<'_>, key: String) -> Result<(), String> {
    core.periodic_stop(&key).await;
    Ok(())
}

#[tauri::command]
async fn can_set_layer(core: State<'_>, layer: Layer) -> Result<(), String> {
    core.set_layer(layer).await;
    Ok(())
}

#[tauri::command]
async fn dbc_load(core: State<'_>, name: String, text: String, add: Option<bool>) -> Result<DbcView, String> {
    core.dbc_open(name, text, add.unwrap_or(false)).await
}

#[tauri::command]
async fn dbc_new(core: State<'_>) -> Result<DbcView, String> {
    core.dbc_new().await
}

#[tauri::command]
async fn dbc_unload(core: State<'_>, file: usize) -> Result<Option<DbcView>, String> {
    Ok(core.dbc_unload(file).await)
}

#[tauri::command]
async fn dbc_change(core: State<'_>, file: usize, old: Option<u32>, message: Option<mt_can::dbcedit::MessageEdit>) -> Result<DbcView, String> {
    core.dbc_change(file, old, message).await
}

#[tauri::command]
async fn dbc_file(core: State<'_>, file: usize) -> Result<DbcView, String> {
    core.dbc_file(file).await
}

#[tauri::command]
async fn dbc_save(core: State<'_>, file: usize, path: String) -> Result<DbcView, String> {
    core.dbc_save(file, path).await
}

#[tauri::command]
async fn dbc_load_sim(core: State<'_>) -> Result<DbcView, String> {
    core.dbc_load_sim().await
}

#[tauri::command]
fn dbc_sim_text(core: State<'_>) -> String {
    core.sim_dbc_text().to_string()
}

#[tauri::command]
async fn dbc_clear(core: State<'_>) -> Result<(), String> {
    core.dbc_clear().await;
    Ok(())
}

#[tauri::command]
async fn dbc_encode(core: State<'_>, message: String, values: HashMap<String, mt_can::dbc::PhysValue>) -> Result<FrameView, String> {
    core.dbc_encode(message, values).await
}

#[tauri::command]
async fn trace_decode(core: State<'_>, text: String) -> Result<Vec<FrameView>, String> {
    core.decode_frames(text).await
}

#[tauri::command]
async fn trace_open(core: State<'_>, name: String, text: String) -> Result<TraceInfo, String> {
    core.trace_open(name, text).await
}

#[tauri::command]
async fn trace_open_path(core: State<'_>, path: String) -> Result<TraceInfo, String> {
    core.trace_open_path(path).await
}

#[tauri::command]
async fn analyze_details(core: State<'_>, source: Source, key: u32) -> Result<Option<IdDetails>, String> {
    core.details(source, key).await
}

#[tauri::command]
async fn analyze_series(core: State<'_>, source: Source, key: u32, field: FieldSpec) -> Result<Vec<(u64, f64)>, String> {
    core.series(source, key, field).await
}

#[tauri::command]
async fn analyze_smooth(core: State<'_>, source: Source, search: SmoothSearch) -> Result<Vec<SmoothSignal>, String> {
    core.find_smooth(source, search).await
}

#[tauri::command]
async fn analyze_toggles(core: State<'_>, source: Source, times: usize) -> Result<Vec<ToggleBit>, String> {
    core.find_toggles(source, times).await
}

#[tauri::command]
async fn analyze_activity(core: State<'_>, source: Source, bins: usize) -> Result<Activity, String> {
    core.activity(source, bins).await
}

#[tauri::command]
async fn compare_run(core: State<'_>) -> Result<Comparison, String> {
    core.compare().await
}

#[tauri::command]
fn compare_sides(core: State<'_>) -> [SideInfo; 2] {
    core.sides()
}

#[tauri::command]
async fn compare_add_file(core: State<'_>, side: Side, path: String) -> Result<Vec<String>, String> {
    core.side_add_file(side, path).await
}

#[tauri::command]
async fn compare_capture(core: State<'_>, side: Side, on: bool) -> Result<(), String> {
    core.side_capture(side, on).await
}

#[tauri::command]
fn compare_clear(core: State<'_>, side: Side) {
    core.side_clear(side);
}

/// The values OBD-II control units can be asked for.
#[tauri::command]
fn obd_pids() -> Vec<Pid> {
    mt_can::obd::pids()
}

#[tauri::command]
async fn obd_scan(core: State<'_>) -> Result<ObdScan, String> {
    core.obd_scan().await
}

#[tauri::command]
async fn obd_codes(core: State<'_>, addressing: Addressing) -> Result<TroubleCodes, String> {
    core.obd_codes(addressing).await
}

#[tauri::command]
async fn obd_start(core: State<'_>, poll: ObdPoll) -> Result<(), String> {
    core.obd_start(poll).await
}

#[tauri::command]
async fn obd_stop(core: State<'_>) -> Result<(), String> {
    core.obd_stop().await;
    Ok(())
}

#[tauri::command]
async fn uds_find(core: State<'_>, ext: bool) -> Result<Vec<Route>, String> {
    core.uds_find(ext).await
}

#[tauri::command]
async fn uds_read(core: State<'_>, route: Route, range: Option<(u16, u16)>) -> Result<Vec<DataValue>, String> {
    core.uds_read(route, range).await
}

#[tauri::command]
async fn uds_faults(core: State<'_>, route: Route) -> Result<Option<Vec<Fault>>, String> {
    core.uds_faults(route).await
}

#[tauri::command]
async fn uds_raw(core: State<'_>, route: Route, request: String, confirmed: bool) -> Result<UdsReply, String> {
    core.uds_raw(route, request, confirmed).await
}

#[tauri::command]
async fn uds_start(core: State<'_>, values: Vec<Custom>, rate: f64) -> Result<(), String> {
    core.uds_start(values, rate).await
}

#[tauri::command]
async fn uds_stop(core: State<'_>) -> Result<(), String> {
    core.uds_stop().await;
    Ok(())
}

/// The parts of a firmware file.
#[tauri::command]
async fn flash_file(core: State<'_>, path: String, address: String) -> Result<FlashFile, String> {
    core.flash_file(&path, &address).await
}

/// Writes a firmware file into a control unit; ends when that is done. Steps go out as `can-flash`.
#[tauri::command]
async fn flash_start(core: State<'_>, path: String, address: String, plan: mt_can::flash::Plan, confirmed: bool) -> Result<(), String> {
    core.flash_start(&path, &address, plan, confirmed).await
}

#[tauri::command]
fn flash_key(core: State<'_>, key: String) -> Result<(), String> {
    core.flash_key(&key)
}

#[tauri::command]
fn flash_stop(core: State<'_>) {
    core.flash_stop();
}

#[tauri::command]
async fn rules_start(core: State<'_>, rules: Vec<RuleIn>) -> Result<(), String> {
    core.rules_start(rules).await
}

/// What is wrong with a rule, if anything.
#[tauri::command]
fn rule_check(rule: RuleIn) -> Option<String> {
    rule.rule().err()
}

#[tauri::command]
async fn rules_stop(core: State<'_>) -> Result<(), String> {
    core.rules_stop().await;
    Ok(())
}

#[tauri::command]
async fn fuzz_start(core: State<'_>, request: FuzzRequest) -> Result<Option<u64>, String> {
    core.fuzz_start(request).await
}

#[tauri::command]
async fn fuzz_stop(core: State<'_>) -> Result<(), String> {
    core.fuzz_stop().await;
    Ok(())
}

#[tauri::command]
async fn bridge_start(core: State<'_>, request: BridgeRequest) -> Result<String, String> {
    core.bridge_start(request).await
}

#[tauri::command]
async fn bridge_stop(core: State<'_>) -> Result<(), String> {
    core.bridge_stop().await;
    Ok(())
}

#[tauri::command]
async fn marker_add(core: State<'_>, text: String) -> Result<Marker, String> {
    core.marker_add(text).await
}

#[tauri::command]
async fn analyze_parts(core: State<'_>, source: Source) -> Result<Vec<Part>, String> {
    core.parts(source).await
}

#[tauri::command]
async fn compare_add_part(core: State<'_>, side: Side, source: Source, name: String, from_ts: u64, to_ts: u64) -> Result<usize, String> {
    core.side_add_part(side, source, name, from_ts, to_ts).await
}

#[tauri::command]
fn live_clear(core: State<'_>) {
    core.live_clear();
}

#[tauri::command]
fn live_len(core: State<'_>) -> usize {
    core.live_len()
}

#[tauri::command]
async fn trace_save(core: State<'_>, request: SaveRequest) -> Result<u64, String> {
    core.save_frames(request).await
}

#[tauri::command]
async fn trace_page(core: State<'_>, start: usize, count: usize) -> Result<Vec<FrameView>, String> {
    core.trace_page(start, count).await
}

#[tauri::command]
async fn trace_ids(core: State<'_>) -> Result<Vec<TraceIdView>, String> {
    core.trace_ids().await
}

#[tauri::command]
async fn trace_close(core: State<'_>) -> Result<(), String> {
    core.trace_close().await;
    Ok(())
}

#[tauri::command]
async fn record_start(core: State<'_>, path: String) -> Result<(), String> {
    core.record_start(path).await
}

#[tauri::command]
async fn record_stop(core: State<'_>) -> Result<Option<RecordInfo>, String> {
    Ok(core.record_stop().await)
}

#[tauri::command]
async fn replay_start(core: State<'_>, request: ReplayRequest) -> Result<ReplayInfo, String> {
    core.replay_start(request).await
}

#[tauri::command]
async fn replay_stop(core: State<'_>) -> Result<(), String> {
    core.replay_stop().await;
    Ok(())
}

#[tauri::command]
async fn sim_start(core: State<'_>, ifname: Option<String>) -> Result<(), String> {
    core.sim_start(ifname).await
}

#[tauri::command]
async fn sim_stop(core: State<'_>) -> Result<(), String> {
    core.sim_stop().await;
    Ok(())
}

#[tauri::command]
async fn sim_state(core: State<'_>) -> Result<Option<SimState>, String> {
    core.sim_state().await
}

#[tauri::command]
async fn sim_action(core: State<'_>, action: SimAction) -> Result<(), String> {
    core.sim_action(action).await
}

/// Opens an https page (the privacy policy) in the system browser.
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Only https links can be opened.".into());
    }
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let program = "xdg-open";
    std::process::Command::new(program).arg(&url).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// `--smoke [file]` or `--smoke-license [file]`: a headless self-test instead of the app (see `mt_store::smoke`).
pub fn smoke_from_args(args: &[String]) -> Option<i32> {
    let version = serde_json::from_str::<serde_json::Value>(include_str!("../tauri.conf.json"))
        .ok()
        .and_then(|c| c["version"].as_str().map(str::to_string))
        .unwrap_or_default();
    mt_store::smoke::run_from_args(args, "CAN Explorer", &version, include_str!("../store.json"), smoke::selftest)
}

pub fn run() {
    let context = tauri::generate_context!();
    // The DMG with the updater runs without the App Sandbox: bring the settings of the sandboxed 1.1.x over first.
    #[cfg(all(target_os = "macos", feature = "updater"))]
    mt_update::migrate::from_sandbox_container(&context.config().identifier).log();
    mt_store::setup(mt_update::register(tauri::Builder::default()), include_str!("../store.json"))
        // Native open and save panels plus reads and writes of the paths the user picked (the only file
        // access the sandboxed build has): DBC files, trace import, export and recording.
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .setup(|app| {
            let handle = app.handle().clone();
            app.manage(Arc::new(Core::new(Arc::new(move |event, payload| {
                let _ = handle.emit(event, payload);
            }))));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            can_list_ports, can_list_gsusb, can_list_pcan, can_list_socketcan, can_connect, can_find_bitrate, can_disconnect, can_send, can_send_text,
            can_periodic_start, can_periodic_stop, can_set_layer,
            dbc_load, dbc_new, dbc_unload, dbc_change, dbc_file, dbc_save, dbc_load_sim, dbc_sim_text, dbc_clear, dbc_encode, trace_decode,
            trace_open_path, trace_save, analyze_details, analyze_series, analyze_smooth, analyze_toggles, analyze_activity,
            compare_run, compare_sides, compare_add_file, compare_capture, compare_clear, live_clear, live_len,
            obd_pids, obd_scan, obd_codes, obd_start, obd_stop,
            uds_find, uds_read, uds_faults, uds_raw, uds_start, uds_stop,
            flash_file, flash_start, flash_key, flash_stop,
            rules_start, rule_check, rules_stop, fuzz_start, fuzz_stop, bridge_start, bridge_stop, marker_add, analyze_parts, compare_add_part,
            trace_open, trace_page, trace_ids, trace_close, record_start, record_stop,
            replay_start, replay_stop,
            sim_start, sim_stop, sim_state, sim_action,
            open_url,
            mt_store::request_review, mt_store::store_status, mt_store::store_purchase, mt_store::store_restore,
            mt_store::store_activate, mt_store::store_deactivate, mt_store::usage_ping_state, mt_store::usage_ping_set, mt_store::usage_limit_hit, mt_store::report_problem, mt_store::report_problem_link, mt_store::tools_info, mt_store::tools_open,
            mt_update::update_supported, mt_update::update_check, mt_update::update_download, mt_update::update_install, mt_update::update_open_download,
        ])
        .build(context)
        .expect("error while building tauri application")
        .run(|app, event| match event {
            // Leave the adapter closed when the app goes away: an SLCAN adapter left open keeps
            // acknowledging (and a CANable keeps its channel open), a gs_usb channel keeps running.
            tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::Destroyed, .. } if label == "main" => close_bus(app),
            tauri::RunEvent::Exit => close_bus(app),
            _ => {}
        });
}

/// Disconnects the bus (SLCAN `C`, gs_usb mode reset), waiting at most 3 s.
fn close_bus(app: &tauri::AppHandle) {
    let Some(core) = app.try_state::<Arc<Core>>() else { return };
    let core = core.inner().clone();
    tauri::async_runtime::block_on(async move {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), core.disconnect()).await;
    });
}
