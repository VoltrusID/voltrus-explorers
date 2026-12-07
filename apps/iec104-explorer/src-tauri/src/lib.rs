//! IEC 104 Explorer: Tauri commands over `mt-iec104`. The master and the simulator report what
//! they do as events: `iec104-frame` (every frame, decoded), `iec104-event` (master) and
//! `iec104-station` (simulator).

use std::sync::Arc;

use mt_iec104::elements::Cp56Time2a;
use mt_iec104::{
    Apdu, Asdu, CommandOutcome, CommandPhase, CommandRequest, CommandStep, ControlPoint,
    FrameReader, FrameRecord, Master, MasterConfig, Outstation, OutstationConfig, OutstationHandle,
    Point, Sizes, describe_frame,
};
use serde::Serialize;
use tauri::Emitter;
use tokio::sync::Mutex;

#[derive(Default)]
struct AppState {
    master: Arc<Mutex<Option<Master>>>,
    station: Arc<Mutex<Option<OutstationHandle>>>,
}

/// A frame for the frame log.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FrameEvent {
    /// "master" or "station": which side of the app saw it.
    side: &'static str,
    at_ms: i64,
    #[serde(flatten)]
    record: FrameRecord,
    hex: String,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn frame_tap(app: &tauri::AppHandle, side: &'static str) -> mt_iec104::FrameTap {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<FrameRecord>();
    let app = app.clone();
    tokio::spawn(async move {
        while let Some(record) = rx.recv().await {
            let hex = hex(&record.octets);
            app.emit(
                "iec104-frame",
                FrameEvent {
                    side,
                    at_ms: now_ms(),
                    record,
                    hex,
                },
            )
            .ok();
        }
    });
    tx
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn master(state: &tauri::State<'_, AppState>) -> Result<Master, String> {
    state
        .master
        .lock()
        .await
        .clone()
        .ok_or_else(|| "Not connected".to_string())
}

// ── Master ──

#[tauri::command]
async fn connect(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    config: MasterConfig,
) -> Result<(), String> {
    if let Some(old) = state.master.lock().await.take() {
        old.close();
    }
    let (master, mut events) = Master::connect(config, Some(frame_tap(&app, "master")))
        .await
        .map_err(err)?;
    *state.master.lock().await = Some(master);
    let slot = state.master.clone();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            let closed = matches!(event, mt_iec104::MasterEvent::Closed { .. });
            app.emit("iec104-event", &event).ok();
            if closed {
                slot.lock().await.take();
                break;
            }
        }
    });
    Ok(())
}

#[tauri::command]
async fn disconnect(state: tauri::State<'_, AppState>) -> Result<(), String> {
    if let Some(m) = state.master.lock().await.take() {
        m.close();
    }
    Ok(())
}

#[tauri::command]
async fn start_dt(state: tauri::State<'_, AppState>) -> Result<(), String> {
    master(&state).await?.start_dt().map_err(err)
}

#[tauri::command]
async fn stop_dt(state: tauri::State<'_, AppState>) -> Result<(), String> {
    master(&state).await?.stop_dt().map_err(err)
}

#[tauri::command]
async fn test_fr(state: tauri::State<'_, AppState>) -> Result<(), String> {
    master(&state).await?.test_fr().map_err(err)
}

#[tauri::command]
async fn interrogation(state: tauri::State<'_, AppState>, ca: u16, qoi: u8) -> Result<(), String> {
    master(&state).await?.interrogation(ca, qoi).map_err(err)
}

#[tauri::command]
async fn counter_interrogation(
    state: tauri::State<'_, AppState>,
    ca: u16,
    qcc: u8,
) -> Result<(), String> {
    master(&state)
        .await?
        .counter_interrogation(ca, qcc)
        .map_err(err)
}

#[tauri::command]
async fn read_point(state: tauri::State<'_, AppState>, ca: u16, ioa: u32) -> Result<(), String> {
    master(&state).await?.read(ca, ioa).map_err(err)
}

/// Clock synchronisation with this computer's time, as read `offset_minutes` from UTC (the zone the
/// station keeps its clock in).
#[tauri::command]
async fn clock_sync(
    state: tauri::State<'_, AppState>,
    ca: u16,
    offset_minutes: i32,
) -> Result<String, String> {
    let time = Cp56Time2a::from_unix_ms(now_ms(), offset_minutes);
    let reply = master(&state)
        .await?
        .clock_sync(ca, time, 15_000)
        .await
        .map_err(err)?;
    Ok(reply.cot.to_string())
}

#[tauri::command]
async fn test_command(
    state: tauri::State<'_, AppState>,
    ca: u16,
    counter: u16,
) -> Result<String, String> {
    let reply = master(&state)
        .await?
        .test_command(ca, counter, 15_000)
        .await
        .map_err(err)?;
    Ok(reply.cot.to_string())
}

/// A whole command: select (when asked), execute, then the termination.
#[tauri::command]
async fn command(
    state: tauri::State<'_, AppState>,
    request: CommandRequest,
) -> Result<CommandOutcome, String> {
    Ok(master(&state).await?.command(&request).await)
}

/// One phase of a command (select, execute or cancel), for select and execute as two steps.
#[tauri::command]
async fn command_phase(
    state: tauri::State<'_, AppState>,
    request: CommandRequest,
    phase: CommandPhase,
) -> Result<CommandStep, String> {
    master(&state)
        .await?
        .command_phase(&request, phase)
        .await
        .map_err(err)
}

/// Decode pasted hex: whole frames (from 0x68) one per line, or a bare ASDU.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Decoded {
    summary: String,
    asdu: Option<Asdu>,
}

#[tauri::command]
fn decode_hex(text: String) -> Result<Vec<Decoded>, String> {
    decode_hex_text(&text, Sizes::IEC104)
}

fn decode_hex_text(text: &str, sizes: Sizes) -> Result<Vec<Decoded>, String> {
    let cleaned: String = text
        .split(|c: char| c.is_whitespace() || c == ',' || c == ':' || c == '-')
        .map(|t| t.trim_start_matches("0x").trim_start_matches("0X"))
        .collect();
    if cleaned.is_empty() {
        return Ok(Vec::new());
    }
    if !cleaned.len().is_multiple_of(2) || !cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Not hex: use pairs of hex digits, separated or not".into());
    }
    let bytes: Vec<u8> = (0..cleaned.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&cleaned[i..i + 2], 16).unwrap_or(0))
        .collect();
    if bytes[0] != mt_iec104::apci::START {
        return match Asdu::decode(&bytes, sizes) {
            Ok(asdu) => Ok(vec![Decoded {
                summary: format!("ASDU {}", asdu.summary()),
                asdu: Some(asdu),
            }]),
            Err(e) => Err(format!("Not a frame (no 0x68 start) and not an ASDU: {e}")),
        };
    }
    let mut reader = FrameReader::new();
    reader.push(&bytes);
    let mut out = Vec::new();
    loop {
        match reader.next_frame() {
            Ok(Some(frame)) => {
                let (_, summary) = describe_frame(&frame, sizes);
                let asdu = Apdu::decode(&frame)
                    .ok()
                    .filter(|a| !a.asdu.is_empty())
                    .and_then(|a| Asdu::decode(&a.asdu, sizes).ok());
                out.push(Decoded { summary, asdu });
            }
            Ok(None) => break,
            Err(e) => {
                out.push(Decoded {
                    summary: format!("stopped: {e}"),
                    asdu: None,
                });
                break;
            }
        }
    }
    Ok(out)
}

// ── Controlled station simulator ──

#[tauri::command]
async fn station_start(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    config: OutstationConfig,
) -> Result<u16, String> {
    if let Some(old) = state.station.lock().await.take() {
        old.stop();
    }
    let (handle, mut events) = Outstation::start(config, Some(frame_tap(&app, "station")))
        .await
        .map_err(err)?;
    let port = handle.local_addr().port();
    *state.station.lock().await = Some(handle);
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            app.emit("iec104-station", &event).ok();
        }
    });
    Ok(port)
}

#[tauri::command]
async fn station_stop(state: tauri::State<'_, AppState>) -> Result<(), String> {
    if let Some(h) = state.station.lock().await.take() {
        h.stop();
    }
    Ok(())
}

async fn station(state: &tauri::State<'_, AppState>) -> Result<OutstationHandle, String> {
    state
        .station
        .lock()
        .await
        .clone()
        .ok_or_else(|| "Simulator not running".to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StationStatus {
    points: Vec<Point>,
    controls: Vec<ControlPoint>,
    started_connections: usize,
    buffered_events: usize,
}

#[tauri::command]
async fn station_status(state: tauri::State<'_, AppState>) -> Result<StationStatus, String> {
    let s = station(&state).await?;
    Ok(StationStatus {
        points: s.points(),
        controls: s.controls(),
        started_connections: s.started_connections(),
        buffered_events: s.buffered_events(),
    })
}

#[tauri::command]
async fn station_set_value(
    state: tauri::State<'_, AppState>,
    ca: u16,
    ioa: u32,
    value: f64,
) -> Result<(), String> {
    if station(&state).await?.set_value(ca, ioa, value) {
        Ok(())
    } else {
        Err(format!("No point CA {ca} IOA {ioa}"))
    }
}

#[tauri::command]
async fn station_set_quality(
    state: tauri::State<'_, AppState>,
    ca: u16,
    ioa: u32,
    quality: u8,
) -> Result<(), String> {
    if station(&state).await?.set_quality(ca, ioa, quality) {
        Ok(())
    } else {
        Err(format!("No point CA {ca} IOA {ioa}"))
    }
}

#[tauri::command]
async fn station_set_refuse(
    state: tauri::State<'_, AppState>,
    ca: u16,
    ioa: u32,
    refuse: bool,
) -> Result<(), String> {
    if station(&state).await?.set_refuse(ca, ioa, refuse) {
        Ok(())
    } else {
        Err(format!("No command CA {ca} IOA {ioa}"))
    }
}

#[tauri::command]
async fn station_faults(
    state: tauri::State<'_, AppState>,
    withhold_acks: bool,
    ignore_testfr: bool,
) -> Result<(), String> {
    let s = station(&state).await?;
    s.set_withhold_acks(withhold_acks);
    s.set_ignore_testfr(ignore_testfr);
    Ok(())
}

#[tauri::command]
async fn station_burst(state: tauri::State<'_, AppState>, count: usize) -> Result<usize, String> {
    Ok(station(&state).await?.event_burst(count.min(10_000)))
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    std::process::Command::new("open")
        .arg(&url)
        .spawn()
        .map_err(err)?;
    #[cfg(target_os = "windows")]
    std::process::Command::new("cmd")
        .args(["/c", "start", "", &url])
        .spawn()
        .map_err(err)?;
    #[cfg(target_os = "linux")]
    std::process::Command::new("xdg-open")
        .arg(&url)
        .spawn()
        .map_err(err)?;
    Ok(())
}

pub fn run() {
    let context = tauri::generate_context!();
    #[cfg(all(target_os = "macos", feature = "updater"))]
    mt_update::migrate::from_sandbox_container(&context.config().identifier).log();
    mt_store::setup(
        mt_update::register(tauri::Builder::default()),
        include_str!("../store.json"),
    )
    .plugin(tauri_plugin_dialog::init())
    .plugin(tauri_plugin_fs::init())
    .manage(AppState::default())
    .invoke_handler(tauri::generate_handler![
        connect,
        disconnect,
        start_dt,
        stop_dt,
        test_fr,
        interrogation,
        counter_interrogation,
        read_point,
        clock_sync,
        test_command,
        command,
        command_phase,
        decode_hex,
        station_start,
        station_stop,
        station_status,
        station_set_value,
        station_set_quality,
        station_set_refuse,
        station_faults,
        station_burst,
        open_url,
        mt_store::request_review,
        mt_store::store_status,
        mt_store::store_purchase,
        mt_store::store_restore,
        mt_store::usage_ping_state,
        mt_store::usage_ping_set,
        mt_store::usage_limit_hit,
        mt_store::report_problem,
        mt_store::report_problem_link,
        mt_update::update_supported,
        mt_update::update_check,
        mt_update::update_download,
        mt_update::update_install,
        mt_update::update_open_download,
        mt_store::tools_info,
        mt_store::tools_open,
    ])
    .run(context)
    .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the frontend reads (model.ts `MasterEvent`, `Asdu`, `FrameEvent`) is what the crate sends.
    #[test]
    fn events_serialise_in_the_shape_the_frontend_reads() {
        use mt_iec104::{Cot, MasterEvent, ObjectData, TypeId};
        let asdu = Asdu::single(
            TypeId::M_DP_TB_1,
            Cot::new(3),
            1,
            1001,
            ObjectData::Double {
                value: mt_iec104::Dpi::On,
                quality: 0x80,
            },
            Some(Cp56Time2a::from_unix_ms(0, 0)),
        );
        let v = serde_json::to_value(MasterEvent::Asdu(asdu)).unwrap();
        assert_eq!(v["type"], "asdu");
        assert_eq!(v["typeId"], 31);
        assert_eq!(v["cot"]["cause"], 3);
        assert_eq!(v["objects"][0]["kind"], "double");
        assert_eq!(v["objects"][0]["value"], "on");
        assert_eq!(v["objects"][0]["quality"], 0x80);
        assert_eq!(v["objects"][0]["time"]["year"], 70);
        let closed = serde_json::to_value(MasterEvent::Closed { reason: "x".into() }).unwrap();
        assert_eq!(closed, serde_json::json!({"type": "closed", "reason": "x"}));
        let frame = FrameEvent {
            side: "master",
            at_ms: 1,
            record: FrameRecord {
                sent: true,
                octets: vec![0x68, 4, 7, 0, 0, 0],
                apci: Some(mt_iec104::Apci::U {
                    function: mt_iec104::UFunction::StartDtAct,
                }),
                summary: "U STARTDT act".into(),
            },
            hex: "68 04 07 00 00 00".into(),
        };
        let v = serde_json::to_value(frame).unwrap();
        assert_eq!(
            (
                v["atMs"].as_i64(),
                v["sent"].as_bool(),
                v["summary"].as_str()
            ),
            (Some(1), Some(true), Some("U STARTDT act"))
        );
        assert_eq!(v["apci"]["format"], "u");
    }

    /// The JSON the frontend sends (templates.ts `templateConfig`, App.tsx connect and command)
    /// deserialises into the crate's types.
    #[test]
    fn frontend_json_matches_the_crate_types() {
        let station: OutstationConfig = serde_json::from_str(
            r#"{"bindAddr":"0.0.0.0","port":2404,
                "points":[{"ca":1,"ioa":1001,"name":"CB","value":{"kind":"double","value":"on"},"quality":0,"timeTagged":true,"deadband":0,"group":1,"cyclic":false},
                          {"ca":1,"ioa":5001,"name":"kWh","value":{"kind":"counter","value":1250000},"quality":0,"timeTagged":true,"deadband":0,"group":1,"cyclic":false}],
                "controls":[{"ca":1,"ioa":2001,"name":"CB","typeId":46,"selectRequired":true,"feedbackIoa":1001,"refuse":false,"operateMs":400}]}"#,
        )
        .unwrap();
        assert_eq!(
            station.points[0].value,
            mt_iec104::PointValue::Double(mt_iec104::Dpi::On)
        );
        assert_eq!(station.controls[0].feedback_ioa, Some(1001));
        let master: MasterConfig = serde_json::from_str(
            r#"{"host":"10.0.0.5","port":2404,"originator":3,"autoStart":true,
                "session":{"k":12,"w":8,"t0Ms":30000,"t1Ms":15000,"t2Ms":10000,"t3Ms":20000,"strict":false}}"#,
        )
        .unwrap();
        assert_eq!(
            (
                master.originator,
                master.session.t1_ms,
                master.session.strict
            ),
            (3, 15_000, false)
        );
        let request: CommandRequest = serde_json::from_str(
            r#"{"ca":1,"ioa":2001,"command":{"kind":"double","on":true},"mode":"selectExecute","timeTag":false,"qu":0,"actconTimeoutMs":15000,"acttermTimeoutMs":30000}"#,
        )
        .unwrap();
        assert_eq!(request.type_id(), mt_iec104::TypeId::C_DC_NA_1);
        assert_eq!(request.actterm_timeout_ms, 30_000);
        let phase: CommandPhase = serde_json::from_str(r#""cancel""#).unwrap();
        assert_eq!(phase, CommandPhase::Cancel);
    }

    #[test]
    fn pasted_hex_decodes_frames_and_bare_asdus() {
        let frames =
            "68 04 07 00 00 00\n68 12 0a 00 02 00 0d 01 03 00 01 00 65 00 00 33 33 a3 41 00";
        let out = decode_hex_text(frames, Sizes::IEC104).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].summary, "U STARTDT act");
        assert_eq!(
            out[1].summary,
            "I(5,1) M_ME_NC_1 (13) spont CA 1: IOA 101 = 20.4"
        );
        assert!(out[1].asdu.is_some());
        let asdu = decode_hex_text(
            "0x0D,0x01,0x03,0x00,0x01,0x00,0x65,0x00,0x00,0x33,0x33,0xA3,0x41,0x00",
            Sizes::IEC104,
        )
        .unwrap();
        assert!(asdu[0].summary.starts_with("ASDU M_ME_NC_1"));
        assert!(decode_hex_text("68 0", Sizes::IEC104).is_err());
        assert!(decode_hex_text("zz", Sizes::IEC104).is_err());
        let cut = decode_hex_text("68 04 07 00 00 00 68 02", Sizes::IEC104).unwrap();
        assert!(cut[1].summary.starts_with("stopped"));
    }
}
