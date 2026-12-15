//! The `voltrus` binary against a simulator in this process, the way a
//! person runs it.

mod common;

use std::fs;

use serde_json::Value;
use vt_app_core::Workspace;
use vt_protocol::{ModbusLink, ModbusMasterSpec, SessionSpec};

/// Sold builds (the App Store and licence-key CI jobs) have no licence in a
/// fresh home: every command but `licence` is refused with exit code 3.
fn sold() -> bool {
    vt_store::sells()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn reads_a_modbus_range_as_json_and_csv() {
    let (_engine, _events, port) = common::modbus_simulator();
    let home = tempfile::tempdir().unwrap();
    let target = format!("tcp://127.0.0.1:{port}");
    let output = common::voltrus(
        home.path(),
        &[
            "read", "modbus", &target, "--unit", "1", "--hr", "0..4", "--type", "f32", "-o", "json",
        ],
    );
    if sold() {
        assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
        assert!(stderr(&output).contains("Voltrus Tools Pro"));
        return;
    }
    assert!(output.status.success(), "{}", stderr(&output));
    let rows: Value = serde_json::from_str(&stdout(&output)).unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], "HR 0");
    assert_eq!(rows[1]["name"], "HR 2");
    assert_eq!(rows[0]["type"], "Float32");
    assert_eq!(rows[0]["quality"], "good");

    let output = common::voltrus(
        home.path(),
        &[
            "read",
            "modbus",
            &target,
            "--coil",
            "0+3",
            "--samples",
            "2",
            "--interval",
            "100",
            "-o",
            "csv",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "time,name,address,type,value,text,unit,quality,raw"
    );
    // Two samples of three coils, one header.
    assert_eq!(lines.len(), 7, "{text}");
    assert!(lines[1].contains(",COIL 0,000001,Bool,"));
}

#[test]
fn a_write_without_yes_sends_nothing_and_with_yes_is_written_and_logged() {
    let (_engine, _events, port) = common::modbus_simulator();
    let home = tempfile::tempdir().unwrap();
    let target = format!("127.0.0.1:{port}");
    let write = |yes: bool| {
        let mut args = vec![
            "write", "modbus", &target, "--hr", "10", "--type", "f32", "--value", "55.5",
        ];
        if yes {
            args.push("--yes");
        }
        common::voltrus(home.path(), &args)
    };
    let dry = write(false);
    if sold() {
        assert_eq!(dry.status.code(), Some(3));
        return;
    }
    assert_eq!(dry.status.code(), Some(2), "{}", stderr(&dry));
    assert!(
        stderr(&dry).contains("Value:   55.5 → registers 425E 0000"),
        "{}",
        stderr(&dry)
    );
    assert!(stderr(&dry).contains("Nothing was sent"));
    let read = || {
        let output = common::voltrus(
            home.path(),
            &[
                "read", "modbus", &target, "--hr", "10", "--type", "f32", "-o", "json",
            ],
        );
        assert!(output.status.success(), "{}", stderr(&output));
        let rows: Value = serde_json::from_str(&stdout(&output)).unwrap();
        rows[0]["value"].as_f64()
    };
    assert_eq!(read(), Some(0.0));
    let written = write(true);
    assert!(written.status.success(), "{}", stderr(&written));
    assert_eq!(read(), Some(55.5));
    let log_dir = common::data_dir(home.path()).join("cli");
    if log_dir.exists() {
        let log: String = fs::read_dir(&log_dir)
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert!(log.contains("\"action\":\"write\""), "{log}");
        assert!(log.contains("\"outcome\":\"written\""), "{log}");
    } else {
        // Windows keeps its data folder where HOME doesn't move it.
        if !cfg!(windows) {
            panic!("no log in {}", log_dir.display());
        }
    }
}

#[test]
fn an_unreachable_device_fails_with_its_reason() {
    if sold() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    // A port nothing listens on.
    let port = common::free_port();
    let output = common::voltrus(
        home.path(),
        &[
            "--timeout",
            "1500",
            "read",
            "modbus",
            &format!("127.0.0.1:{port}"),
            "--hr",
            "0",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(!stderr(&output).is_empty());
}

#[test]
fn bad_arguments_exit_with_two() {
    let home = tempfile::tempdir().unwrap();
    let output = common::voltrus(
        home.path(),
        &["read", "modbus", "host", "--hr", "0", "--type", "u128"],
    );
    // Sold builds refuse before reading the arguments' values.
    assert!(
        matches!(output.status.code(), Some(2 | 3)),
        "{:?}",
        output.status
    );
    let output = common::voltrus(home.path(), &["read", "nope"]);
    assert_eq!(output.status.code(), Some(2));
}

#[cfg(not(windows))]
#[test]
fn lists_saved_connections_without_touching_the_workspace() {
    let home = tempfile::tempdir().unwrap();
    let dir = common::data_dir(home.path());
    fs::create_dir_all(&dir).unwrap();
    let mut workspace = Workspace::default();
    workspace.add_connection(
        "Boiler PLC",
        SessionSpec::ModbusMaster(ModbusMasterSpec {
            link: ModbusLink::Tcp {
                host: "10.1.2.3".into(),
                port: 502,
            },
            ..ModbusMasterSpec::default()
        }),
    );
    let text = serde_json::to_string_pretty(&workspace).unwrap();
    fs::write(dir.join("workspace.json"), &text).unwrap();
    let output = common::voltrus(home.path(), &["connections", "list", "-o", "json"]);
    if sold() {
        assert_eq!(output.status.code(), Some(3));
        return;
    }
    assert!(output.status.success(), "{}", stderr(&output));
    let list: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(list[0]["name"], "Boiler PLC");
    assert_eq!(list[0]["protocol"], "modbus");
    assert!(
        list[0]["address"]
            .as_str()
            .unwrap()
            .contains("10.1.2.3:502")
    );
    assert_eq!(
        fs::read_to_string(dir.join("workspace.json")).unwrap(),
        text
    );
}

#[test]
fn the_licence_command_always_answers() {
    let home = tempfile::tempdir().unwrap();
    let output = common::voltrus(home.path(), &["licence", "-o", "json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let licence: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(licence["cli"], !sold());
}

#[test]
fn simulator_templates_are_listed() {
    let home = tempfile::tempdir().unwrap();
    let output = common::voltrus(home.path(), &["sim", "list", "-o", "json"]);
    if sold() {
        assert_eq!(output.status.code(), Some(3));
        return;
    }
    let list: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert!(list.as_array().unwrap().iter().any(|t| t["id"] == "pm5560"));
}

/// `voltrus demo` runs in every licence (a fresh home has none in sold builds): its simulators
/// start on 127.0.0.1, every watched point turns good (--until-live stops it then; a fresh home
/// makes its OPC UA certificates first), and it stops with the watch list saved as a report.
#[test]
fn the_demo_shows_live_points_and_stops_cleanly() {
    let _demo = demo_lock();
    let home = tempfile::tempdir().unwrap();
    let report = home.path().join("demo.csv");
    let output = common::voltrus(
        home.path(),
        &[
            "demo",
            "--seconds",
            "120",
            "--until-live",
            "--refresh",
            "500",
            "-o",
            "ndjson",
            "--report",
            report.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    // The OPC UA client library prints progress lines of its own.
    let last: Value = stdout(&output)
        .lines()
        .rfind(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).unwrap())
        .expect("a watch list");
    let rows = last["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 9, "{last}");
    for row in rows {
        assert_eq!(row["quality"], "Good", "{row}");
        assert!(row["device"].as_str().unwrap().starts_with("Demo · "));
    }
    assert_eq!(rows[0]["point"], "Line 3 count");
    assert_eq!(rows[0]["address"], "40001");
    let csv = fs::read_to_string(&report).unwrap();
    assert!(csv.starts_with("device,endpoint,protocol,point,address,"));
    assert!(csv.contains("Demo · Line 3 PLC (Modbus),127.0.0.1:"));
}

/// `voltrus demo` runs one at a time: each picks free loopback ports, and two picking at once
/// could pick the same.
fn demo_lock() -> std::sync::MutexGuard<'static, ()> {
    static DEMO: std::sync::Mutex<()> = std::sync::Mutex::new(());
    DEMO.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A home whose demo ran once: a fresh home makes its OPC UA certificates first, which can take
/// longer than a timed run's stale threshold.
fn warm_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("a temporary home");
    let output = common::voltrus(
        home.path(),
        &[
            "demo",
            "--no-fault",
            "--until-live",
            "--seconds",
            "120",
            "-o",
            "ndjson",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    home
}

/// The last watch list `voltrus demo -o ndjson` printed.
fn last_watch_list(output: &std::process::Output) -> Value {
    stdout(output)
        .lines()
        .rfind(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).expect("JSON"))
        .expect("a watch list")
}

/// `voltrus demo --fault-after`: the scripted fault fires on time, the MQTT gateway's topic goes
/// quiet and only its row turns stale; every other row stays good. Both the watch list and
/// stderr say it is scripted.
#[test]
fn the_demo_fault_stales_only_the_gateway_row() {
    let _demo = demo_lock();
    let home = warm_home();
    let output = common::voltrus(
        home.path(),
        &[
            "demo",
            "--fault-after",
            "4",
            "--stale",
            "3",
            "--seconds",
            "12",
            "--refresh",
            "500",
            "-o",
            "ndjson",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("voltrus: Scripted fault: the MQTT gateway stopped at "),
        "{}",
        stderr(&output)
    );
    let last = last_watch_list(&output);
    let fault = last["fault"].as_str().unwrap();
    assert!(
        fault.starts_with("Scripted fault: the MQTT gateway stopped at "),
        "{fault}"
    );
    assert!(fault.contains("line3/gateway/ac_power"), "{fault}");
    let rows = last["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 9, "{last}");
    for row in rows {
        let quality = row["quality"].as_str().unwrap();
        if row["point"].as_str().unwrap().ends_with("/ac_power") {
            assert!(quality.starts_with("Stale since "), "{row}");
            assert!(quality.ends_with(" UTC"), "{row}");
        } else {
            assert_eq!(quality, "Good", "{row}");
        }
    }
}

/// `voltrus demo --no-fault` keeps every row live past when the fault would fire, and says so at
/// the start; the default run says when the gateway will stop. `--no-fault` with
/// `--fault-after` is a usage error.
#[test]
fn the_demo_runs_without_its_fault() {
    let _demo = demo_lock();
    let home = warm_home();
    let output = common::voltrus(
        home.path(),
        &[
            "demo",
            "--no-fault",
            "--stale",
            "3",
            "--seconds",
            "9",
            "-o",
            "ndjson",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let last = last_watch_list(&output);
    assert!(last["fault"].is_null(), "{last}");
    let rows = last["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 9, "{last}");
    for row in rows {
        assert_eq!(row["quality"], "Good", "{row}");
    }

    let output = common::voltrus(
        home.path(),
        &["demo", "--seconds", "2", "--no-s7", "-o", "table"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("Scripted fault: the MQTT gateway stops at "),
        "{text}"
    );
    assert!(text.contains("--no-fault runs without it"), "{text}");

    let output = common::voltrus(
        home.path(),
        &["demo", "--no-fault", "--fault-after", "5", "--seconds", "1"],
    );
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("--fault-after"),
        "{}",
        stderr(&output)
    );
}

/// Three `voltrus demo` started at the same moment, each in a warm home, for a short run: all
/// pick the same usual ports, two find some taken and pick again, and every row of each is Good
/// well within the run. Before, the ones that lost picked the same next ports as each other and
/// waited out a close timeout for every simulator that had already stopped, so a 9 s run ended
/// before its clients opened (every row "Connecting…"; seen on Windows CI).
#[test]
fn demos_started_together_turn_every_row_good_in_a_short_run() {
    let _demo = demo_lock();
    let homes = [(); 3].map(|()| warm_home());
    let busy = Busy::start();
    let demos: Vec<std::process::Child> = homes
        .iter()
        .map(|home| {
            std::process::Command::new(env!("CARGO_BIN_EXE_voltrus"))
                .args(["demo", "--no-fault", "--seconds", "9", "-o", "ndjson"])
                .env("HOME", home.path())
                .env("XDG_DATA_HOME", home.path().join(".local/share"))
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("run voltrus")
        })
        .collect();
    let outputs: Vec<std::process::Output> = demos
        .into_iter()
        .map(|demo| demo.wait_with_output().expect("voltrus ran"))
        .collect();
    drop(busy);
    for output in &outputs {
        assert!(output.status.success(), "{}", stderr(output));
        assert!(
            !stderr(output).contains("voltrus: Demo · "),
            "{}",
            stderr(output)
        );
        let last = last_watch_list(output);
        let rows = last["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 9, "{last}");
        for row in rows {
            assert_eq!(row["quality"], "Good", "{row}");
        }
    }
}

/// `voltrus demo`'s very first watch list (a fresh home: its OPC UA server makes its keys first)
/// already lists all 9 rows, device and point named, and every row without a value says
/// "Connecting…" (the OPC UA ones among them), not "—", "Waiting" or "Bad". Then every row turns
/// Good. The launch film records these first seconds.
#[test]
fn the_demo_lists_every_row_as_connecting_from_its_first_frame() {
    let _demo = demo_lock();
    let home = tempfile::tempdir().expect("a temporary home");
    let output = common::voltrus(
        home.path(),
        &[
            "demo",
            "--no-fault",
            "--until-live",
            "--seconds",
            "120",
            "--refresh",
            "200",
            "-o",
            "ndjson",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let lists: Vec<Value> = stdout(&output)
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).expect("JSON"))
        .collect();
    let first = lists.first().expect("a watch list");
    let rows = first["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 9, "{first}");
    let mut opcua = 0;
    for row in rows {
        assert!(
            row["device"]
                .as_str()
                .is_some_and(|device| device.starts_with("Demo · ")),
            "{row}"
        );
        assert!(
            row["point"].as_str().is_some_and(|point| !point.is_empty()),
            "{row}"
        );
        if row["value"] == "—" {
            assert_eq!(row["quality"], "Connecting…", "{row}");
        } else {
            assert_eq!(row["quality"], "Good", "{row}");
        }
        if row["device"] == "Demo · Plant (OPC UA)" {
            opcua += 1;
            assert_eq!(row["quality"], "Connecting…", "{row}");
            assert!(
                row["point"]
                    .as_str()
                    .is_some_and(|point| point.starts_with("Reactor › ")),
                "{row}"
            );
        }
    }
    assert_eq!(opcua, 2, "{first}");
    let gateway: Vec<&str> = rows
        .iter()
        .filter(|row| row["device"] == "Demo · Gateway (MQTT)")
        .filter_map(|row| row["point"].as_str())
        .collect();
    assert_eq!(
        gateway,
        ["line3/gateway/ac_power", "line3/gateway/dc_power"],
        "{first}"
    );
    for list in &lists {
        for row in list["rows"].as_array().expect("rows") {
            assert_ne!(row["quality"], "Bad", "{list}");
        }
    }
    let last = lists.last().expect("a watch list");
    let rows = last["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 9, "{last}");
    for row in rows {
        assert_eq!(row["quality"], "Good", "{row}");
    }
}

/// Busy threads on every core until dropped, which stops and joins them.
struct Busy {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Busy {
    fn start() -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let cores = std::thread::available_parallelism().map_or(2, std::num::NonZero::get);
        let threads = (0..cores)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut n: u64 = 0;
                    while !stop.load(Ordering::Relaxed) {
                        n = std::hint::black_box(n.wrapping_mul(6_364_136_223_846_793_005) + 1);
                    }
                })
            })
            .collect();
        Self { stop, threads }
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// Two `voltrus demo` started at the same moment on a busy computer, each in a fresh home (so
/// each makes its OPC UA keys first): both pick the same free ports, so one finds them taken
/// and picks again, and each one's clients read its own simulators. Within 30 s every row of
/// both is Good, and none says Bad on the way: rows wait ("Connecting…") until a value comes. Seen on a
/// MacBook Air (a demo with 4 of 9 rows good) and on macOS CI (an OPC UA row read Bad).
#[test]
fn two_demos_at_once_on_a_busy_computer_turn_every_row_good() {
    let _demo = demo_lock();
    let homes = [(); 2].map(|()| tempfile::tempdir().expect("a temporary home"));
    let busy = Busy::start();
    let demos: Vec<std::process::Child> = homes
        .iter()
        .map(|home| {
            let report = home.path().join("demo.csv");
            std::process::Command::new(env!("CARGO_BIN_EXE_voltrus"))
                // Both run the whole time, so each holds its ports while the other picks.
                .args(["demo", "--no-fault", "--seconds", "30"])
                .args(["--refresh", "200", "-o", "ndjson", "--report"])
                .arg(&report)
                .env("HOME", home.path())
                .env("XDG_DATA_HOME", home.path().join(".local/share"))
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("run voltrus")
        })
        .collect();
    let outputs: Vec<std::process::Output> = demos
        .into_iter()
        .map(|demo| demo.wait_with_output().expect("voltrus ran"))
        .collect();
    drop(busy);
    let mut endpoints = Vec::new();
    for (output, home) in outputs.iter().zip(&homes) {
        assert!(output.status.success(), "{}", stderr(output));
        // Simulators that failed to start are reported as `voltrus: <device>: <why>`.
        assert!(
            !stderr(output).contains("voltrus: Demo · "),
            "{}",
            stderr(output)
        );
        let lists: Vec<Value> = stdout(output)
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str(line).expect("JSON"))
            .collect();
        for list in &lists {
            for row in list["rows"].as_array().expect("rows") {
                assert_ne!(row["quality"], "Bad", "{list}");
            }
        }
        let last = lists.last().expect("a watch list");
        let rows = last["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 9, "{last}");
        for row in rows {
            assert_eq!(row["quality"], "Good", "{row}");
        }
        let report = fs::read_to_string(home.path().join("demo.csv")).expect("the report");
        // Every value the watch list recorded, from the first, was good (quality is a record's
        // last field; OPC UA texts span lines).
        assert!(report.contains(",good\n"), "{report}");
        for line in report.lines() {
            assert!(!line.ends_with(",bad"), "{line}");
        }
        let mut own: Vec<String> = report
            .lines()
            .filter(|line| line.starts_with("Demo · "))
            .filter_map(|line| line.split(',').nth(1).map(str::to_owned))
            .collect();
        own.sort();
        own.dedup();
        endpoints.push(own);
    }
    assert!(
        endpoints[0]
            .iter()
            .all(|endpoint| !endpoints[1].contains(endpoint)),
        "each demo reads its own simulators: {endpoints:?}"
    );
}

/// The engine's OPC UA plant simulator on a free loopback port.
fn opcua_simulator() -> (
    vt_engine::EngineHandle,
    async_channel::Receiver<vt_protocol::Event>,
    u16,
) {
    use std::time::{Duration, Instant};
    use vt_protocol::{EventKind, OpcuaServerSpec, SessionId, SessionState};
    let (engine, events) = vt_engine::start().expect("engine");
    let port = common::free_port();
    let session = SessionId(1);
    engine.send(vt_protocol::Command::Open {
        session,
        spec: SessionSpec::OpcuaServer(OpcuaServerSpec {
            port,
            ..OpcuaServerSpec::default()
        }),
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(event) if event.session == session => match event.kind {
                EventKind::State(SessionState::Listening { .. }) => return (engine, events, port),
                EventKind::State(SessionState::Closed { error }) => {
                    panic!("simulator stopped: {error:?}")
                }
                _ => {}
            },
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    panic!("the OPC UA simulator didn't start");
}

/// `voltrus opcua inventory` is free in every licence (a sold build with no licence included):
/// it writes CSV or JSON, says when a limit cut it short, and explains a bad root.
#[test]
fn opcua_inventory_writes_csv_and_json_in_any_licence() {
    let (_engine, _events, port) = opcua_simulator();
    let home = tempfile::tempdir().unwrap();
    let endpoint = format!("opc.tcp://127.0.0.1:{port}");
    let csv = home.path().join("plant.csv");
    let output = common::voltrus(
        home.path(),
        &[
            "opcua",
            "inventory",
            &endpoint,
            "-o",
            csv.to_str().unwrap(),
            "-q",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("as CSV"), "{}", stdout(&output));
    let text = fs::read_to_string(&csv).unwrap();
    assert!(text.starts_with("node_id,node_id_nsu,browse_path,browse_path_nsu,"));
    let temperature = text
        .lines()
        .find(|line| line.starts_with("ns=2;s=Plant.Reactor.Temperature,"))
        .unwrap_or_else(|| panic!("no reactor temperature in\n{text}"));
    assert!(
        temperature.contains("nsu=urn:voltrus:plant;s=Plant.Reactor.Temperature"),
        "{temperature}"
    );
    assert!(temperature.contains(",Variable,Double,"), "{temperature}");

    // --format json overrides the extension; --max-nodes cuts it short and says so.
    let json = home.path().join("plant.data");
    let output = common::voltrus(
        home.path(),
        &[
            "opcua",
            "inventory",
            &endpoint,
            "--output",
            json.to_str().unwrap(),
            "--format",
            "json",
            "--max-nodes",
            "5",
            "-q",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("--max-nodes 5"),
        "{}",
        stdout(&output)
    );
    let document: Value = serde_json::from_str(&fs::read_to_string(&json).unwrap()).unwrap();
    assert_eq!(document["nodes"].as_array().unwrap().len(), 5);
    assert_eq!(document["truncated"], true);
    assert_eq!(document["namespaces"][2], "urn:voltrus:plant");
    assert_eq!(document["endpoint"], endpoint);

    // A root the server doesn't have: exit code 1 and why; no file.
    let none = home.path().join("none.csv");
    let output = common::voltrus(
        home.path(),
        &[
            "opcua",
            "inventory",
            &endpoint,
            "-o",
            none.to_str().unwrap(),
            "--root",
            "nsu=urn:nope;s=X",
            "-q",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains("urn:nope"), "{}", stderr(&output));
    assert!(!none.exists());

    // Table or ndjson are not file formats.
    let output = common::voltrus(
        home.path(),
        &[
            "opcua",
            "inventory",
            &endpoint,
            "-o",
            "x.csv",
            "--format",
            "ndjson",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
}

/// `voltrus drawings read` is free in every licence; `drift` exits 4 when the PLC differs.
#[test]
fn drawings_read_and_drift() {
    let home = tempfile::tempdir().unwrap();
    let lab = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../crates/mt-drawings/tests/fixtures/voltrus-lab.qet");
    let output = common::voltrus(
        home.path(),
        &["drawings", "read", lab.to_str().unwrap(), "--format", "csv"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.starts_with("tag,type,address,"), "{text}");
    assert!(text.contains("S1,DI,I0.0,"), "{text}");

    let plc = home.path().join("PLC tags.csv");
    fs::write(
        &plc,
        "Name;Data Type;Logical Address;Comment\nS1;Bool;%I0.0;Start\nS2;Bool;%I0.1;Stop\n\
         AUTO_MAN;Bool;%I0.2;Auto\nS0;Bool;%I0.4;E-stop\nH1;Bool;%Q0.0;Run\nH2;Bool;%Q0.1;Warn\n",
    )
    .unwrap();
    let output = common::voltrus(
        home.path(),
        &[
            "drawings",
            "drift",
            lab.to_str().unwrap(),
            "--plc",
            plc.to_str().unwrap(),
            "--differences",
            "--format",
            "json",
        ],
    );
    // Sold builds without a licence refuse it (exit 3); source builds compare (exit 4: drift).
    match output.status.code() {
        Some(3) => assert!(stderr(&output).contains("Pro"), "{}", stderr(&output)),
        Some(4) => {
            let rows: Value = serde_json::from_str(&stdout(&output)).unwrap();
            let statuses: Vec<&str> = rows
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["status"].as_str().unwrap())
                .collect();
            assert_eq!(
                statuses,
                vec!["name-differs", "address-differs", "only-in-drawing"],
                "{rows}"
            );
        }
        other => panic!("exit {other:?}: {}", stderr(&output)),
    }
}
