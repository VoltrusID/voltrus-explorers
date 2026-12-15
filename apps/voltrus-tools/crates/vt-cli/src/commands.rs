//! What each command does, once the licence allows it.

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use serde_json::json;
use tokio::time::Instant;
use vt_protocol::{
    Area, Command as EngineCommand, DataType, Direction, EventKind, ModbusLink, ModbusMasterSpec,
    OpcuaEvent, OpcuaRequest, Protocol, RegisterBlock, SessionId, SessionSpec, SessionState,
    TrafficFrame, WordOrder,
};
use vt_store::Licence;

use crate::args::{
    Browse, Cli, Command, Connections, Drawings, InventoryArgs, Opcua, Read, Repeat, Scan, Sim,
    Subscribe, Write,
};
use crate::audit::{Audit, Origin};
use crate::driver::{Driver, Snapshot};
use crate::gate::{self, Use};
use crate::output::{self, Format, Printer, Row, csv_field, table};
use crate::time::rfc3339;
use crate::{specs, target, workspace};

/// A command that didn't do what was asked, and the exit code to say so.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: u8,
    pub message: String,
}

impl Failure {
    /// The device or the network: exit code 1.
    pub fn device(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
        }
    }

    /// Wrong arguments, or a write without --yes: exit code 2.
    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: message.into(),
        }
    }

    /// The licence doesn't include it: exit code 3.
    pub fn licence(message: impl Into<String>) -> Self {
        Self {
            code: 3,
            message: message.into(),
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::device(format!("Could not write the output: {error}"))
    }
}

/// What every command needs besides its arguments.
pub struct Context {
    pub licence: Licence,
    pub cloud: bool,
    pub format: Format,
    pub timeout: Duration,
    pub audit: Audit,
    /// `workspace.json`; `None` when this computer has no data folder.
    pub workspace: Option<PathBuf>,
}

impl Context {
    pub fn allow(&self, wanted: Use) -> Result<(), Failure> {
        gate::check(self.licence, wanted).map_err(Failure::licence)
    }
}

pub async fn run(cli: Cli, cx: &Context) -> Result<(), Failure> {
    match cli.command {
        Command::Opcua(Opcua::Inventory(args)) => {
            cx.allow(Use::Inventory)?;
            inventory(args, cli.format).await
        }
        Command::Read(read) => run_read(read, cx).await,
        Command::Browse(Browse::Opcua { server, node }) => {
            cx.allow(Use::Read(Protocol::Opcua))?;
            let spec = specs::opcua_client(&server, &[], 1000).map_err(Failure::usage)?;
            let mut driver = Driver::start().map_err(Failure::device)?;
            let children = browse(&mut driver, spec, &node, cx.timeout)
                .await
                .map_err(Failure::device)?;
            print_browse(&children, cx.format)
        }
        Command::Subscribe(Subscribe::Mqtt {
            broker,
            topic,
            count,
            user,
            password_env,
        }) => {
            cx.allow(Use::Read(Protocol::Mqtt))?;
            let spec = specs::mqtt_client(&broker, &topic, user.as_deref(), &password_env)
                .map_err(Failure::usage)?;
            subscribe(spec, count, cx).await
        }
        Command::Scan(scan) => {
            cx.allow(Use::Scan)?;
            run_scan(scan, cx).await
        }
        Command::Sim(Sim::List) => {
            cx.allow(Use::List)?;
            print_templates(cx.format)
        }
        Command::Sim(sim) => {
            cx.allow(Use::Simulate)?;
            run_sim(sim, cx).await
        }
        Command::Connections(Connections::List) => {
            cx.allow(Use::List)?;
            list_connections(cx)
        }
        Command::Write(write) => {
            cx.allow(Use::Write)?;
            run_write(write, cx).await
        }
        Command::Licence => print_licence(cx),
        Command::Mcp(args) => {
            cx.allow(Use::Mcp)?;
            crate::mcp::serve(args, cx).await
        }
        Command::Demo(args) => {
            cx.allow(Use::Demo)?;
            crate::demo::run(args, cx).await
        }
        Command::Drawings(Drawings::Read { files }) => {
            cx.allow(Use::Drawings)?;
            drawings_read(&files, cx.format)
        }
        Command::Drawings(Drawings::Drift {
            files,
            plc,
            differences,
        }) => {
            cx.allow(Use::Drift)?;
            drawings_drift(&files, &plc, differences, cx.format)
        }
    }
}

/// Reads drawing files the way the app's drawing sheet does.
fn read_drawings(files: &[PathBuf]) -> Result<vt_app_core::drawings::DrawingResult, Failure> {
    let mut loaded = Vec::new();
    for path in files {
        let bytes = std::fs::read(path)
            .map_err(|error| Failure::usage(format!("Cannot read {}: {error}", path.display())))?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        loaded.push((name, bytes));
    }
    let refs: Vec<(&str, &[u8])> = loaded
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    let result = vt_app_core::drawings::reader::read_files(&refs);
    for warning in &result.warnings {
        eprintln!("{}", issue_text(warning));
    }
    if result.points.is_empty() {
        let message = result
            .errors
            .iter()
            .map(issue_text)
            .collect::<Vec<_>>()
            .join("\n");
        return Err(Failure::device(message));
    }
    for error in &result.errors {
        eprintln!("{}", issue_text(error));
    }
    Ok(result)
}

fn issue_text(issue: &vt_app_core::drawings::reader::Issue) -> String {
    if issue.row == 0 {
        issue.message.clone()
    } else {
        format!("Row {}: {}", issue.row, issue.message)
    }
}

/// `voltrus drawings read`: one row per drawn PLC point.
fn drawings_read(files: &[PathBuf], format: Format) -> Result<(), Failure> {
    let result = read_drawings(files)?;
    let mut out = stdout();
    match format {
        Format::Json => writeln!(out, "{}", pretty(&result.points))?,
        Format::Ndjson => {
            for point in &result.points {
                writeln!(out, "{}", serde_json::to_string(point).unwrap_or_default())?;
            }
        }
        Format::Csv => write!(
            out,
            "{}",
            vt_app_core::drawings::reader::to_csv(&result.points).replace("\r\n", "\n")
        )?,
        Format::Table => {
            let rows: Vec<[String; 6]> = result
                .points
                .iter()
                .map(|p| {
                    [
                        p.tag.clone(),
                        p.point_type.as_str().to_owned(),
                        p.address.clone(),
                        p.description.clone(),
                        p.reference.page.clone(),
                        p.reference.device.clone(),
                    ]
                })
                .collect();
            table(
                &mut out,
                &["TAG", "TYPE", "ADDRESS", "DESCRIPTION", "SHEET", "DEVICE"],
                &rows,
            )?;
            writeln!(
                out,
                "{} points from {} ({}){}",
                result.points.len(),
                files
                    .iter()
                    .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .collect::<Vec<_>>()
                    .join(", "),
                result.format.label(),
                if result.spares > 0 {
                    format!(", {} spare or unwired left out", result.spares)
                } else {
                    String::new()
                }
            )?;
        }
    }
    Ok(())
}

/// `voltrus drawings drift`: the drawing against a PLC tag table; exit code 4 when they differ.
fn drawings_drift(
    files: &[PathBuf],
    plc: &std::path::Path,
    differences_only: bool,
    format: Format,
) -> Result<(), Failure> {
    use vt_app_core::drawings::{PlcTag, PointType, drift, reader};
    let drawing = read_drawings(files)?;
    let table_file = read_drawings(&[plc.to_path_buf()])?;
    let tags: Vec<PlcTag> = table_file
        .points
        .iter()
        .map(|p| PlcTag {
            name: p.tag.clone(),
            address: p.address.clone(),
            data_type: match p.point_type {
                PointType::Di | PointType::Do => "Bool".to_owned(),
                PointType::Ai | PointType::Ao => "Int".to_owned(),
                PointType::Comm => String::new(),
            },
            description: p.description.clone(),
        })
        .collect();
    let mut result = drift(&drawing.points, &tags);
    if differences_only {
        result.rows.retain(|r| r.kind.differs());
    }
    let mut out = stdout();
    match format {
        Format::Csv => write!(
            out,
            "{}",
            reader::drift::to_csv(&result, &drawing.points, &tags).replace("\r\n", "\n")
        )?,
        Format::Json | Format::Ndjson => {
            let rows: Vec<serde_json::Value> = result
                .rows
                .iter()
                .map(|r| {
                    let d = r.drawing.and_then(|i| drawing.points.get(i));
                    let p = r.plc.and_then(|i| tags.get(i));
                    json!({
                        "status": r.kind,
                        "drawing_tag": d.map(|d| d.tag.clone()),
                        "drawing_address": d.map(|d| d.address.clone()),
                        "plc_tag": p.map(|p| p.name.clone()),
                        "plc_address": p.map(|p| p.address.clone()),
                        "note": r.note,
                        "page": d.map(|d| d.reference.page.clone()),
                        "device": d.map(|d| d.reference.device.clone()),
                    })
                })
                .collect();
            if format == Format::Json {
                writeln!(out, "{}", pretty(&rows))?;
            } else {
                for row in rows {
                    writeln!(out, "{row}")?;
                }
            }
        }
        Format::Table => {
            let rows: Vec<[String; 6]> = result
                .rows
                .iter()
                .map(|r| {
                    let d = r.drawing.and_then(|i| drawing.points.get(i));
                    let p = r.plc.and_then(|i| tags.get(i));
                    [
                        r.kind.label().to_owned(),
                        d.map(|d| d.tag.clone()).unwrap_or_default(),
                        d.map(|d| d.address.clone()).unwrap_or_default(),
                        p.map(|p| p.name.clone()).unwrap_or_default(),
                        p.map(|p| p.address.clone()).unwrap_or_default(),
                        r.note.clone(),
                    ]
                })
                .collect();
            table(
                &mut out,
                &[
                    "STATUS",
                    "DRAWING",
                    "ADDRESS",
                    "PLC TAG",
                    "PLC ADDRESS",
                    "NOTE",
                ],
                &rows,
            )?;
            writeln!(
                out,
                "{} of {} rows differ",
                result.differences(),
                result.rows.len()
            )?;
        }
    }
    if result.differences() > 0 {
        return Err(Failure {
            code: 4,
            message: String::new(),
        });
    }
    Ok(())
}

/// `voltrus opcua inventory`: walk the server's address space and write the file. Progress goes
/// to standard error (unless --quiet), the summary to standard output; Ctrl-C stops the walk and
/// writes nothing.
async fn inventory(args: InventoryArgs, format: Option<Format>) -> Result<(), Failure> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use vt_engine::opcua::inventory::{self as inv, InventoryFormat, InventoryOptions};

    let file_format = match format {
        None => inv::format_of(&args.output),
        Some(Format::Csv) => InventoryFormat::Csv,
        Some(Format::Json) => InventoryFormat::Json,
        Some(other) => {
            return Err(Failure::usage(format!(
                "An inventory is written as csv or json, not {other:?}"
            )));
        }
    };
    if args.max_depth == 0 || args.max_depth > inv::MAX_DEPTH_LIMIT {
        return Err(Failure::usage(format!(
            "--max-depth goes from 1 to {}",
            inv::MAX_DEPTH_LIMIT
        )));
    }
    if args.max_nodes == 0 || args.max_nodes > inv::MAX_NODES_LIMIT {
        return Err(Failure::usage(format!(
            "--max-nodes goes from 1 to {}",
            inv::MAX_NODES_LIMIT
        )));
    }
    if let Some(parent) = args
        .output
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        && !parent.is_dir()
    {
        return Err(Failure::usage(format!(
            "The folder {} does not exist",
            parent.display()
        )));
    }
    let spec = specs::opcua_client(&args.server, &[], 1000).map_err(Failure::usage)?;
    let options = InventoryOptions {
        root: args.root.clone().unwrap_or_default(),
        max_depth: args.max_depth,
        max_nodes: args.max_nodes,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let quiet = args.quiet;
    let interactive = io::IsTerminal::is_terminal(&io::stderr());
    let mut progress = move |step: inv::InventoryProgress| {
        if quiet {
            return;
        }
        let line = format!(
            "Browsing level {}: {} nodes found, {} to browse",
            step.depth, step.nodes, step.queued
        );
        if interactive {
            eprint!("\r\x1b[2K{line}");
        } else {
            eprintln!("{line}");
        }
    };
    if !quiet {
        eprintln!(
            "Reading the address space of {} (Browse and Read only)…",
            spec.endpoint
        );
    }
    let walk = inv::export(&spec, &options, &mut progress, &cancel);
    let stop = cancel.clone();
    let walked = tokio::select! {
        walked = walk => walked,
        _ = tokio::signal::ctrl_c() => {
            stop.store(true, Ordering::Relaxed);
            Err("Cancelled".to_owned())
        }
    };
    if !quiet && interactive {
        eprintln!();
    }
    let inventory = match walked {
        Ok(inventory) => inventory,
        Err(error) if error == "Cancelled" => {
            return Err(Failure::device("Cancelled; nothing was written"));
        }
        Err(error) => return Err(Failure::device(error)),
    };
    inv::write(&inventory, &args.output, file_format).map_err(|error| {
        Failure::device(format!("Cannot write {}: {error}", args.output.display()))
    })?;
    let variables = inventory
        .nodes
        .iter()
        .filter(|node| node.node_class == "Variable")
        .count();
    let mut out = stdout();
    writeln!(
        out,
        "Wrote {} nodes ({variables} variables, {} namespaces) to {} as {}",
        inventory.nodes.len(),
        inventory.namespaces.len(),
        args.output.display(),
        match file_format {
            InventoryFormat::Csv => "CSV",
            InventoryFormat::Json => "JSON",
        }
    )?;
    if inventory.truncated {
        writeln!(
            out,
            "Stopped at --max-nodes {}: the server has more nodes than the file lists",
            inventory.max_nodes
        )?;
    }
    Ok(())
}

fn stdout() -> io::StdoutLock<'static> {
    io::stdout().lock()
}

// ── Reads ────────────────────────────────────────────────────────────────

async fn run_read(read: Read, cx: &Context) -> Result<(), Failure> {
    let (spec, repeat, only) = match read {
        Read::Modbus { modbus, repeat } => {
            cx.allow(Use::Read(Protocol::Modbus))?;
            let spec = specs::modbus_master(&modbus, repeat.interval, cx.timeout.as_millis_u64())
                .map_err(Failure::usage)?;
            (SessionSpec::ModbusMaster(spec), repeat, Vec::new())
        }
        Read::Opcua {
            server,
            node,
            repeat,
        } => {
            cx.allow(Use::Read(Protocol::Opcua))?;
            let spec =
                specs::opcua_client(&server, &node, repeat.interval).map_err(Failure::usage)?;
            (SessionSpec::OpcuaClient(spec), repeat, Vec::new())
        }
        Read::S7 { plc, tag, repeat } => {
            cx.allow(Use::Read(Protocol::S7))?;
            let spec = specs::s7_client(&plc, &tag, repeat.interval, cx.timeout.as_millis_u64())
                .map_err(Failure::usage)?;
            (SessionSpec::S7Client(spec), repeat, Vec::new())
        }
        Read::Connection {
            name,
            point,
            repeat,
        } => {
            let spec = saved_spec(cx, &name)?;
            cx.allow(Use::Read(spec.protocol()))?;
            (spec, repeat, point)
        }
    };
    let mut driver = Driver::start().map_err(Failure::device)?;
    read_points(&mut driver, spec, repeat, &only, cx).await
}

/// A saved connection's spec, with its secrets, for reading.
pub fn saved_spec(cx: &Context, name: &str) -> Result<SessionSpec, Failure> {
    let path = cx
        .workspace
        .as_deref()
        .ok_or_else(|| Failure::device("This computer has no Voltrus Tools data folder"))?;
    let saved = workspace::load(path, true).map_err(Failure::device)?;
    let connection = workspace::find(&saved, name).map_err(Failure::usage)?;
    if connection.spec.role() != vt_protocol::Role::Client {
        return Err(Failure::usage(format!(
            "“{}” is a simulator; start it with `voltrus sim`, or in Voltrus Tools",
            connection.name
        )));
    }
    Ok(connection.spec.clone())
}

trait Millis {
    fn as_millis_u64(&self) -> u64;
}

impl Millis for Duration {
    fn as_millis_u64(&self) -> u64 {
        u64::try_from(self.as_millis()).unwrap_or(u64::MAX)
    }
}

/// Keep only the rows whose name or address is one of `only` (all when empty).
pub fn keep(rows: Vec<Row>, only: &[String]) -> Vec<Row> {
    if only.is_empty() {
        return rows;
    }
    rows.into_iter()
        .filter(|row| {
            only.iter().any(|wanted| {
                row.name.eq_ignore_ascii_case(wanted.trim())
                    || row.address.eq_ignore_ascii_case(wanted.trim())
            })
        })
        .collect()
}

async fn read_points(
    driver: &mut Driver,
    spec: SessionSpec,
    repeat: Repeat,
    only: &[String],
    cx: &Context,
) -> Result<(), Failure> {
    let mut printer = Printer::new(stdout(), stream_format(cx.format, repeat.count().is_none()));
    if repeat.count() == Some(1) {
        let snapshot = driver
            .snapshot(spec, cx.timeout)
            .await
            .map_err(Failure::device)?;
        let rows = keep(output::rows(&snapshot), only);
        if rows.is_empty() && !only.is_empty() {
            return Err(Failure::usage(
                "None of the points asked for is in that connection",
            ));
        }
        printer.rows(&rows)?;
        drop(printer.finish()?);
        return Ok(());
    }
    let first_wait = crate::driver::connect_wait(&spec, cx.timeout);
    let session = driver.open(spec);
    let mut left = repeat.count();
    let mut failed: Option<io::Error> = None;
    let result = {
        let frames = driver.frames(
            session,
            first_wait,
            |snapshot: &Snapshot| {
                if let Err(error) = printer.rows(&keep(output::rows(snapshot), only)) {
                    failed = Some(error);
                    return false;
                }
                match &mut left {
                    Some(left) => {
                        *left -= 1;
                        *left > 0
                    }
                    None => true,
                }
            },
            |note| eprintln!("voltrus: {note}"),
        );
        tokio::select! {
            result = frames => result,
            _ = tokio::signal::ctrl_c() => Ok(()),
        }
    };
    driver.close(session).await;
    if let Some(error) = failed {
        // A closed pipe (`| head`) is a normal way to stop.
        if error.kind() != io::ErrorKind::BrokenPipe {
            return Err(error.into());
        }
        return Ok(());
    }
    result.map_err(Failure::device)?;
    drop(printer.finish()?);
    Ok(())
}

/// JSON can't be written before the end of a stream that never ends:
/// endless output switches to NDJSON.
fn stream_format(format: Format, endless: bool) -> Format {
    if endless && format == Format::Json {
        Format::Ndjson
    } else {
        format
    }
}

/// One level of an OPC UA address space.
pub async fn browse(
    driver: &mut Driver,
    spec: vt_protocol::OpcuaClientSpec,
    node: &str,
    wait: Duration,
) -> Result<Vec<vt_protocol::OpcuaBrowseNode>, String> {
    let spec = SessionSpec::OpcuaClient(spec);
    let wait = crate::driver::connect_wait(&spec, wait);
    let session = driver.open(spec);
    let result = async {
        let deadline = Instant::now() + wait;
        let mut asked = false;
        while let Some(kind) = driver.next_event(session, deadline).await {
            match kind {
                EventKind::State(SessionState::Connected) if !asked => {
                    asked = true;
                    driver.send(EngineCommand::Opcua {
                        session,
                        request: OpcuaRequest::Browse {
                            node_id: node.to_owned(),
                        },
                    });
                }
                EventKind::State(SessionState::Reconnecting { reason, .. }) => return Err(reason),
                EventKind::State(SessionState::Closed { error }) => {
                    return Err(error.unwrap_or_else(|| "The session stopped".into()));
                }
                EventKind::Opcua(OpcuaEvent::Children { result, .. }) => return result,
                _ => {}
            }
        }
        Err(format!("No answer within {:.1} s", wait.as_secs_f64()))
    }
    .await;
    driver.close(session).await;
    result
}

fn print_browse(children: &[vt_protocol::OpcuaBrowseNode], format: Format) -> Result<(), Failure> {
    let mut out = stdout();
    match format {
        Format::Json => writeln!(out, "{}", pretty(&children))?,
        Format::Ndjson => {
            for child in children {
                writeln!(out, "{}", serde_json::to_string(child).unwrap_or_default())?;
            }
        }
        Format::Csv => {
            writeln!(out, "node_id,display_name,class,data_type,has_children")?;
            for child in children {
                writeln!(
                    out,
                    "{},{},{:?},{},{}",
                    csv_field(&child.node_id),
                    csv_field(&child.display_name),
                    child.class,
                    csv_field(&child.data_type),
                    child.has_children
                )?;
            }
        }
        Format::Table => {
            let rows: Vec<[String; 4]> = children
                .iter()
                .map(|child| {
                    [
                        format!(
                            "{}{}",
                            child.display_name,
                            if child.has_children { " ▸" } else { "" }
                        ),
                        format!("{:?}", child.class),
                        child.data_type.clone(),
                        child.node_id.clone(),
                    ]
                })
                .collect();
            table(&mut out, &["NAME", "CLASS", "TYPE", "NODE ID"], &rows)?;
        }
    }
    Ok(())
}

fn pretty<T: Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

// ── MQTT ─────────────────────────────────────────────────────────────────

/// One MQTT message as printed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Message {
    pub time: String,
    pub topic: String,
    pub qos: String,
    pub retained: bool,
    pub payload: String,
}

/// A received PUBLISH from the session's traffic: the summary is
/// `PUBLISH <topic>`, the detail `QoS n[ · retained] · <payload preview>`.
pub fn message(frame: &TrafficFrame) -> Option<Message> {
    if frame.direction != Direction::Rx {
        return None;
    }
    let topic = frame.summary.strip_prefix("PUBLISH ")?;
    let (qos, rest) = frame
        .detail
        .split_once(" · ")
        .unwrap_or((&frame.detail, ""));
    let (retained, payload) = match rest.strip_prefix("retained · ") {
        Some(payload) => (true, payload),
        None if rest == "retained" => (true, ""),
        None => (false, rest),
    };
    Some(Message {
        time: rfc3339(frame.at_ms),
        topic: topic.to_owned(),
        qos: qos.to_owned(),
        retained,
        payload: payload.to_owned(),
    })
}

async fn subscribe(
    spec: vt_protocol::MqttClientSpec,
    count: Option<u32>,
    cx: &Context,
) -> Result<(), Failure> {
    let mut driver = Driver::start().map_err(Failure::device)?;
    let session = driver.open(SessionSpec::MqttClient(spec));
    let format = stream_format(cx.format, count.is_none());
    let mut collected = Vec::new();
    let mut seen = 0u32;
    let mut header = false;
    let result: Result<(), Failure> = async {
        let mut connected = false;
        let connect_by = Instant::now() + cx.timeout;
        loop {
            let deadline = if connected {
                Instant::now() + Duration::from_secs(3600)
            } else {
                connect_by
            };
            let kind = tokio::select! {
                kind = driver.next_event(session, deadline) => kind,
                _ = tokio::signal::ctrl_c() => return Ok(()),
            };
            let Some(kind) = kind else {
                if connected {
                    continue;
                }
                return Err(Failure::device(format!(
                    "No answer from the broker within {:.1} s",
                    cx.timeout.as_secs_f64()
                )));
            };
            match kind {
                EventKind::State(SessionState::Connected) => connected = true,
                EventKind::State(SessionState::Reconnecting { reason, .. }) => {
                    if !connected {
                        return Err(Failure::device(reason));
                    }
                    eprintln!("voltrus: reconnecting: {reason}");
                }
                EventKind::State(SessionState::Closed { error }) => {
                    return match error {
                        Some(error) => Err(Failure::device(error)),
                        None => Ok(()),
                    };
                }
                EventKind::Traffic(frames) => {
                    for message in frames.iter().filter_map(message) {
                        print_message(&message, format, &mut header, &mut collected)?;
                        seen += 1;
                        if count.is_some_and(|count| seen >= count) {
                            return Ok(());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    .await;
    driver.close(session).await;
    if format == Format::Json {
        writeln!(stdout(), "{}", pretty(&collected))?;
    }
    result
}

fn print_message(
    message: &Message,
    format: Format,
    header: &mut bool,
    collected: &mut Vec<Message>,
) -> Result<(), Failure> {
    let mut out = stdout();
    match format {
        Format::Json => collected.push(message.clone()),
        Format::Ndjson => writeln!(
            out,
            "{}",
            serde_json::to_string(message).unwrap_or_default()
        )?,
        Format::Csv => {
            if !*header {
                writeln!(out, "time,topic,qos,retained,payload")?;
                *header = true;
            }
            writeln!(
                out,
                "{},{},{},{},{}",
                message.time,
                csv_field(&message.topic),
                message.qos,
                message.retained,
                csv_field(&message.payload)
            )?;
        }
        Format::Table => writeln!(
            out,
            "{}  {}{}  {}",
            message.time,
            message.topic,
            if message.retained { " (retained)" } else { "" },
            message.payload
        )?,
    }
    out.flush()?;
    Ok(())
}

// ── Scans ────────────────────────────────────────────────────────────────

/// What a scan found, as printed.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Found {
    Bacnet(Vec<vt_protocol::BacnetDeviceInfo>),
    Enip(Vec<vt_protocol::EnipDeviceInfo>),
}

pub async fn scan(
    driver: &mut Driver,
    command: EngineCommand,
    wait_ms: u64,
    timeout: Duration,
) -> Result<Found, String> {
    let session = match &command {
        EngineCommand::DiscoverBacnet { session, .. }
        | EngineCommand::DiscoverEnip { session, .. } => *session,
        _ => return Err("not a scan".into()),
    };
    driver.send(command);
    let deadline = Instant::now() + Duration::from_millis(wait_ms) + timeout;
    while let Some(kind) = driver.next_event(session, deadline).await {
        match kind {
            EventKind::BacnetDevices(result) => return result.map(Found::Bacnet),
            EventKind::EnipDevices(result) => return result.map(Found::Enip),
            _ => {}
        }
    }
    Err("The scan didn't finish".into())
}

async fn run_scan(scan_args: Scan, cx: &Context) -> Result<(), Failure> {
    let mut driver = Driver::start().map_err(Failure::device)?;
    let session = driver.next_id();
    let (command, wait) = match &scan_args {
        Scan::Bacnet { scan } => (
            EngineCommand::DiscoverBacnet {
                session,
                spec: specs::bacnet_discover(scan).map_err(Failure::usage)?,
            },
            scan.wait,
        ),
        Scan::Enip { scan } => (
            EngineCommand::DiscoverEnip {
                session,
                spec: specs::enip_discover(scan).map_err(Failure::usage)?,
            },
            scan.wait,
        ),
    };
    let found = scan(&mut driver, command, wait, cx.timeout)
        .await
        .map_err(Failure::device)?;
    print_found(&found, cx.format)
}

fn print_found(found: &Found, format: Format) -> Result<(), Failure> {
    let mut out = stdout();
    match (format, found) {
        (Format::Json, found) => writeln!(out, "{}", pretty(found))?,
        (Format::Ndjson, Found::Bacnet(devices)) => {
            for device in devices {
                writeln!(out, "{}", serde_json::to_string(device).unwrap_or_default())?;
            }
        }
        (Format::Ndjson, Found::Enip(devices)) => {
            for device in devices {
                writeln!(out, "{}", serde_json::to_string(device).unwrap_or_default())?;
            }
        }
        (Format::Csv, Found::Bacnet(devices)) => {
            writeln!(out, "instance,address,port,vendor")?;
            for d in devices {
                writeln!(
                    out,
                    "{},{},{},{}",
                    d.instance,
                    csv_field(&d.address),
                    d.port,
                    csv_field(&d.vendor)
                )?;
            }
        }
        (Format::Csv, Found::Enip(devices)) => {
            writeln!(
                out,
                "address,port,product,vendor,device_type,revision,serial"
            )?;
            for d in devices {
                writeln!(
                    out,
                    "{},{},{},{},{},{},{}",
                    csv_field(&d.address),
                    d.port,
                    csv_field(&d.product),
                    csv_field(&d.vendor),
                    csv_field(&d.device_type),
                    d.revision,
                    d.serial
                )?;
            }
        }
        (Format::Table, Found::Bacnet(devices)) => {
            if devices.is_empty() {
                writeln!(out, "No BACnet devices answered.")?;
            } else {
                let rows: Vec<[String; 3]> = devices
                    .iter()
                    .map(|d| {
                        [
                            d.instance.to_string(),
                            format!("{}:{}", d.address, d.port),
                            d.vendor.clone(),
                        ]
                    })
                    .collect();
                table(&mut out, &["DEVICE", "ADDRESS", "VENDOR"], &rows)?;
            }
        }
        (Format::Table, Found::Enip(devices)) => {
            if devices.is_empty() {
                writeln!(out, "No EtherNet/IP devices answered.")?;
            } else {
                let rows: Vec<[String; 5]> = devices
                    .iter()
                    .map(|d| {
                        [
                            format!("{}:{}", d.address, d.port),
                            d.product.clone(),
                            d.vendor.clone(),
                            d.revision.clone(),
                            d.serial.to_string(),
                        ]
                    })
                    .collect();
                table(
                    &mut out,
                    &["ADDRESS", "PRODUCT", "VENDOR", "REVISION", "SERIAL"],
                    &rows,
                )?;
            }
        }
    }
    Ok(())
}

// ── Simulators ───────────────────────────────────────────────────────────

/// A built-in template, as listed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Template {
    pub protocol: &'static str,
    pub id: String,
    pub name: String,
}

pub fn templates() -> Vec<Template> {
    let mut list: Vec<Template> = vt_engine::templates::modbus()
        .iter()
        .map(|profile| Template {
            protocol: "modbus",
            id: profile.id.clone(),
            name: format!("{} {}", profile.manufacturer, profile.model),
        })
        .collect();
    list.extend(vt_engine::templates::s7().iter().map(|template| Template {
        protocol: "s7",
        id: template.id.clone(),
        name: template.name.clone(),
    }));
    list.push(Template {
        protocol: "opcua",
        id: "plant".into(),
        name: "Simulated plant (folders, machines, methods)".into(),
    });
    list
}

fn print_templates(format: Format) -> Result<(), Failure> {
    let list = templates();
    let mut out = stdout();
    match format {
        Format::Json => writeln!(out, "{}", pretty(&list))?,
        Format::Ndjson => {
            for template in &list {
                writeln!(
                    out,
                    "{}",
                    serde_json::to_string(template).unwrap_or_default()
                )?;
            }
        }
        Format::Csv => {
            writeln!(out, "protocol,id,name")?;
            for t in &list {
                writeln!(
                    out,
                    "{},{},{}",
                    t.protocol,
                    csv_field(&t.id),
                    csv_field(&t.name)
                )?;
            }
        }
        Format::Table => {
            let rows: Vec<[String; 3]> = list
                .iter()
                .map(|t| [t.protocol.to_owned(), t.id.clone(), t.name.clone()])
                .collect();
            table(&mut out, &["PROTOCOL", "TEMPLATE", "DEVICE"], &rows)?;
        }
    }
    Ok(())
}

/// Start a simulator and wait until it listens; its address.
pub async fn start_simulator(
    driver: &mut Driver,
    spec: SessionSpec,
    wait: Duration,
) -> Result<(SessionId, String), String> {
    let session = driver.open(spec);
    let deadline = Instant::now() + wait;
    while let Some(kind) = driver.next_event(session, deadline).await {
        match kind {
            EventKind::State(SessionState::Listening { address }) => return Ok((session, address)),
            EventKind::State(SessionState::Closed { error }) => {
                return Err(error.unwrap_or_else(|| "The simulator stopped".into()));
            }
            _ => {}
        }
    }
    driver.close(session).await;
    Err("The simulator didn't start in time".into())
}

async fn run_sim(sim: Sim, cx: &Context) -> Result<(), Failure> {
    let (spec, what) = match sim {
        Sim::List => return print_templates(cx.format),
        Sim::Modbus {
            template,
            port,
            bind,
            unit,
            registers,
        } => {
            let what = match &template {
                Some(id) => format!("Modbus simulator ({id}), unit {unit}"),
                None => format!("Modbus simulator ({registers} registers), unit {unit}"),
            };
            let spec = specs::modbus_slave(template.as_deref(), &bind, port, unit, registers)
                .map_err(Failure::usage)?;
            (SessionSpec::ModbusSlave(spec), what)
        }
        Sim::Opcua { port, bind } => (
            SessionSpec::OpcuaServer(specs::opcua_server(&bind, port)),
            "OPC UA plant server (anonymous, or operator / voltrus)".to_owned(),
        ),
        Sim::Mqtt {
            port,
            bind,
            template,
            prefix,
        } => {
            let spec =
                specs::mqtt_broker(&bind, port, &template, &prefix).map_err(Failure::usage)?;
            let what = match &spec.template {
                Some(id) => format!("MQTT broker publishing {id} under {}/", spec.prefix),
                None => "MQTT broker".to_owned(),
            };
            (SessionSpec::MqttBroker(spec), what)
        }
        Sim::S7 {
            template,
            port,
            bind,
        } => {
            let spec =
                specs::s7_server(template.as_deref(), &bind, port).map_err(Failure::usage)?;
            let what = format!("S7 simulator ({})", spec.template);
            (SessionSpec::S7Server(spec), what)
        }
    };
    let mut driver = Driver::start().map_err(Failure::device)?;
    let (session, address) =
        start_simulator(&mut driver, spec, cx.timeout.max(Duration::from_secs(10)))
            .await
            .map_err(Failure::device)?;
    {
        let mut out = stdout();
        match cx.format {
            Format::Table => writeln!(out, "{what} listening on {address}. Ctrl-C to stop.")?,
            _ => writeln!(out, "{}", json!({"simulator": what, "listening": address}))?,
        }
        out.flush()?;
    }
    let stopped = async {
        loop {
            match driver
                .next_event(session, Instant::now() + Duration::from_secs(3600))
                .await
            {
                Some(EventKind::State(SessionState::Closed { error })) => return error,
                Some(EventKind::Log(entry)) if entry.level == vt_protocol::LogLevel::Error => {
                    eprintln!("voltrus: {}", entry.message);
                }
                _ => {}
            }
        }
    };
    let error = tokio::select! {
        error = stopped => error,
        _ = tokio::signal::ctrl_c() => None,
    };
    driver.close(session).await;
    match error {
        Some(error) => Err(Failure::device(error)),
        None => Ok(()),
    }
}

// ── Saved connections and the licence ────────────────────────────────────

fn list_connections(cx: &Context) -> Result<(), Failure> {
    let Some(path) = cx.workspace.as_deref() else {
        return Err(Failure::device(
            "This computer has no Voltrus Tools data folder",
        ));
    };
    let saved = workspace::load(path, false).map_err(Failure::device)?;
    let list: Vec<workspace::Summary> = saved
        .connections
        .iter()
        .map(|connection| workspace::summary(connection, true))
        .collect();
    let mut out = stdout();
    match cx.format {
        Format::Json => writeln!(out, "{}", pretty(&list))?,
        Format::Ndjson => {
            for item in &list {
                writeln!(out, "{}", serde_json::to_string(item).unwrap_or_default())?;
            }
        }
        Format::Csv => {
            writeln!(out, "id,name,protocol,role,address")?;
            for c in &list {
                writeln!(
                    out,
                    "{},{},{},{},{}",
                    c.id,
                    csv_field(&c.name),
                    c.protocol_name,
                    role_name(c.role),
                    csv_field(c.address.as_deref().unwrap_or(""))
                )?;
            }
        }
        Format::Table => {
            if list.is_empty() {
                writeln!(out, "No saved connections. Add them in Voltrus Tools.")?;
                return Ok(());
            }
            let rows: Vec<[String; 5]> = list
                .iter()
                .map(|c| {
                    [
                        c.id.to_string(),
                        c.name.clone(),
                        c.protocol_name.to_owned(),
                        role_name(c.role).to_owned(),
                        c.address.clone().unwrap_or_default(),
                    ]
                })
                .collect();
            table(
                &mut out,
                &["ID", "NAME", "PROTOCOL", "ROLE", "ADDRESS"],
                &rows,
            )?;
        }
    }
    Ok(())
}

pub fn role_name(role: vt_protocol::Role) -> &'static str {
    match role {
        vt_protocol::Role::Client => "client",
        vt_protocol::Role::Simulator => "simulator",
    }
}

/// The licence in words.
pub fn licence_text(licence: Licence) -> String {
    match licence {
        Licence::Unrestricted => "Source build: everything is unlocked".into(),
        Licence::NotStarted => "Community (the 14-day Pro trial hasn't been started)".into(),
        Licence::Trial { days_left, .. } => format!(
            "Pro trial, {days_left} day{} left",
            if days_left == 1 { "" } else { "s" }
        ),
        Licence::Expired => "Community (the trial has ended)".into(),
        Licence::Unlocked => "Voltrus Tools (one-time unlock)".into(),
        Licence::Pro {
            expires_at: Some(ends),
            grace,
            ..
        } => format!(
            "Pro until {}{}",
            vt_store::format_date(ends),
            if grace {
                " (renewal not confirmed yet)"
            } else {
                ""
            }
        ),
        Licence::Pro {
            expires_at: None, ..
        } => "Pro".into(),
        Licence::Fallback { cutoff } => format!(
            "Fallback licence: builds released up to {}",
            vt_store::format_date(cutoff)
        ),
    }
}

fn print_licence(cx: &Context) -> Result<(), Failure> {
    let allowed = gate::check(cx.licence, Use::Mcp).is_ok();
    let mut out = stdout();
    match cx.format {
        Format::Table => {
            writeln!(out, "Licence: {}", licence_text(cx.licence))?;
            writeln!(
                out,
                "Command-line tool and MCP server: {}",
                if allowed {
                    "included"
                } else {
                    "not included (Voltrus Tools Pro)"
                }
            )?;
        }
        _ => writeln!(
            out,
            "{}",
            json!({
                "licence": licence_text(cx.licence),
                "cli": allowed,
                "mcp": allowed,
                "cloud_services": cx.cloud,
            })
        )?,
    }
    Ok(())
}

// ── Writes ───────────────────────────────────────────────────────────────

/// Exactly what a write will send, before anything is sent.
#[derive(Clone, Debug, PartialEq)]
pub struct WritePlan {
    pub spec: SessionSpec,
    /// What the engine is told for point 0 of `spec`.
    pub request: WriteRequest,
    /// Lines for the person: target, point, value and its encoding.
    pub lines: Vec<String>,
    /// For the log.
    pub target: String,
    pub details: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WriteRequest {
    Number(f64),
    OpcuaText(String),
}

pub fn modbus_write_plan(
    target_text: &str,
    unit: u8,
    holding: Option<u16>,
    coil: Option<u16>,
    data_type: &str,
    order: &str,
    value: f64,
) -> Result<WritePlan, String> {
    let link = target::modbus_link(target_text)?;
    let (area, address) = match (holding, coil) {
        (Some(address), None) => (Area::Holding, address),
        (None, Some(address)) => (Area::Coil, address),
        _ => return Err("Write one --hr or one --coil".into()),
    };
    let (data_type, word_order) = if area.is_bit() {
        (DataType::U16, WordOrder::Big)
    } else {
        (target::data_type(data_type)?, target::word_order(order)?)
    };
    let encoding = if area.is_bit() {
        if value != 0.0 && value != 1.0 {
            return Err("A coil takes 0 or 1".into());
        }
        format!(
            "coil {}",
            if value != 0.0 {
                "ON (FF00)"
            } else {
                "OFF (0000)"
            }
        )
    } else {
        let register_type = modbus_register_type(data_type);
        mt_modbus::check_writable(value, &register_type)?;
        if u32::from(address) + u32::from(data_type.words()) > 65_536 {
            return Err(format!(
                "HR {address} as {} runs past address 65535",
                data_type.name()
            ));
        }
        let words =
            mt_modbus::value_to_words(value, &register_type, &modbus_endianness(word_order));
        format!(
            "register{} {}",
            if words.len() == 1 { "" } else { "s" },
            words
                .iter()
                .map(|w| format!("{w:04X}"))
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    let link_text = match &link {
        ModbusLink::Tcp { .. } => format!("Modbus TCP {link}"),
        ModbusLink::Rtu(_) => format!("Modbus RTU {link}"),
    };
    let name = format!("{} {address}", target::area_name(area).to_ascii_uppercase());
    let mut lines = vec![
        format!("Device:  {link_text}, unit {unit}"),
        format!(
            "Point:   {name} ({}), {}{}",
            area.modicon_label(address),
            if area.is_bit() {
                "Bool"
            } else {
                data_type.name()
            },
            if !area.is_bit() && data_type.words() > 1 {
                format!(", order {}", order.to_ascii_lowercase())
            } else {
                String::new()
            }
        ),
    ];
    lines.push(format!("Value:   {value} → {encoding}"));
    let target = link.to_string();
    let spec = SessionSpec::ModbusMaster(ModbusMasterSpec {
        link,
        unit_id: unit,
        poll_ms: 1000,
        timeout_ms: 3000,
        word_order,
        blocks: vec![RegisterBlock {
            name: name.clone(),
            area,
            start: address,
            count: 1,
            data_type,
            unit: String::new(),
            scale: 1.0,
            offset: 0.0,
        }],
    });
    Ok(WritePlan {
        spec,
        request: WriteRequest::Number(value),
        lines,
        details: json!({"protocol": "modbus", "unit": unit, "point": name, "value": value}),
        target,
    })
}

fn modbus_register_type(data_type: DataType) -> mt_modbus::RegisterType {
    match data_type {
        DataType::U16 => mt_modbus::RegisterType::Uint16,
        DataType::I16 => mt_modbus::RegisterType::Int16,
        DataType::U32 => mt_modbus::RegisterType::Uint32,
        DataType::I32 => mt_modbus::RegisterType::Int32,
        DataType::U64 => mt_modbus::RegisterType::Uint64,
        DataType::I64 => mt_modbus::RegisterType::Int64,
        DataType::F32 => mt_modbus::RegisterType::Float32,
        DataType::F64 => mt_modbus::RegisterType::Float64,
    }
}

fn modbus_endianness(order: WordOrder) -> mt_modbus::Endianness {
    match order {
        WordOrder::Big => mt_modbus::Endianness::Big,
        WordOrder::Little => mt_modbus::Endianness::Little,
        WordOrder::Swapped => mt_modbus::Endianness::Swapped,
        WordOrder::Reversed => mt_modbus::Endianness::Reversed,
    }
}

async fn run_write(write: Write, cx: &Context) -> Result<(), Failure> {
    let (plan, yes) = match write {
        Write::Connection {
            name,
            point,
            value,
            yes,
        } => return write_saved(cx, &name, &point, &value, yes).await,
        Write::Modbus {
            target,
            unit,
            holding,
            coil,
            data_type,
            order,
            value,
            yes,
        } => (
            modbus_write_plan(&target, unit, holding, coil, &data_type, &order, value)
                .map_err(Failure::usage)?,
            yes,
        ),
        Write::Opcua {
            server,
            node,
            value,
            yes,
        } => {
            let spec = specs::opcua_client(&server, std::slice::from_ref(&node), 1000)
                .map_err(Failure::usage)?;
            let lines = vec![
                format!(
                    "Server:  OPC UA {} (policy {}, mode {})",
                    spec.endpoint,
                    spec.policy.name(),
                    spec.mode.key()
                ),
                format!("Node:    {node}"),
                format!("Value:   {value} (as text, parsed for the variable's data type)"),
            ];
            let target = spec.endpoint.clone();
            (
                WritePlan {
                    spec: SessionSpec::OpcuaClient(spec),
                    request: WriteRequest::OpcuaText(value.clone()),
                    lines,
                    details: json!({"protocol": "opcua", "node": node, "value": value}),
                    target,
                },
                yes,
            )
        }
        Write::S7 {
            plc,
            tag,
            value,
            yes,
        } => {
            let spec = specs::s7_client(
                &plc,
                std::slice::from_ref(&tag),
                1000,
                cx.timeout.as_millis_u64(),
            )
            .map_err(Failure::usage)?;
            let kind = spec.tags[0].data_type;
            let lines = vec![
                format!(
                    "PLC:     Siemens S7 {}:{} rack {} slot {}",
                    spec.host, spec.port, spec.rack, spec.slot
                ),
                format!("Tag:     {} ({kind:?})", spec.tags[0].address),
                format!("Value:   {value}"),
            ];
            let target = format!("{}:{}", spec.host, spec.port);
            (
                WritePlan {
                    details: json!({"protocol": "s7", "tag": spec.tags[0].address.to_string(), "value": value}),
                    spec: SessionSpec::S7Client(spec),
                    request: WriteRequest::Number(value),
                    lines,
                    target,
                },
                yes,
            )
        }
    };
    let mut err = io::stderr().lock();
    writeln!(err, "This will write:")?;
    for line in &plan.lines {
        writeln!(err, "  {line}")?;
    }
    if !yes {
        writeln!(err, "Nothing was sent. Run it again with --yes to write.")?;
        return Err(Failure::usage(String::new()));
    }
    drop(err);
    let log = |outcome: &str| {
        if let Err(error) = cx.audit.record(
            Origin::Cli,
            "write",
            &plan.target,
            plan.details.clone(),
            outcome,
        ) {
            eprintln!("voltrus: {error}");
        }
    };
    let mut driver = Driver::start().map_err(Failure::device)?;
    match write_point(&mut driver, &plan, cx.timeout).await {
        Ok(before) => {
            log("written");
            let mut out = stdout();
            match cx.format {
                Format::Table => writeln!(
                    out,
                    "Written. It read {} before.",
                    before.map_or_else(
                        || "nothing".to_owned(),
                        |row| match row.value {
                            serde_json::Value::Null => "a bad value".to_owned(),
                            value => value.to_string(),
                        }
                    )
                )?,
                _ => writeln!(
                    out,
                    "{}",
                    json!({"written": true, "target": plan.target, "details": plan.details, "before": before.map(|row| row.value)})
                )?,
            }
            Ok(())
        }
        Err(error) => {
            log(&format!("failed: {error}"));
            Err(Failure::device(error))
        }
    }
}

/// A saved connection's point: connect, show it and its current value,
/// write only with `yes`.
async fn write_saved(
    cx: &Context,
    name: &str,
    point: &str,
    value: &str,
    yes: bool,
) -> Result<(), Failure> {
    let spec = saved_spec(cx, name)?;
    let opcua = matches!(spec, SessionSpec::OpcuaClient(_));
    let request = if opcua {
        WriteRequest::OpcuaText(value.to_owned())
    } else {
        WriteRequest::Number(
            value
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .ok_or_else(|| Failure::usage(format!("“{value}” is not a number")))?,
        )
    };
    let target = spec.address();
    let details = json!({"connection": name, "point": point, "value": value});
    let protocol = spec.protocol().name();
    let endpoint = spec.endpoint();
    let wait = crate::driver::connect_wait(&spec, cx.timeout);
    let mut driver = Driver::start().map_err(Failure::device)?;
    let session = driver.open(spec);
    let result: Result<(), Failure> = async {
        let snapshot = driver
            .first_frame(session, wait)
            .await
            .map_err(Failure::device)?;
        let index = snapshot
            .points
            .iter()
            .position(|info| {
                info.name.eq_ignore_ascii_case(point.trim())
                    || info.address.eq_ignore_ascii_case(point.trim())
            })
            .ok_or_else(|| Failure::usage(format!("“{name}” has no point “{point}”")))?;
        let info = &snapshot.points[index];
        let current = output::rows(&snapshot).swap_remove(index);
        {
            let mut err = io::stderr().lock();
            writeln!(err, "This will write:")?;
            writeln!(err, "  Device:  {name} ({protocol} {endpoint})")?;
            writeln!(
                err,
                "  Point:   {} ({}), {}",
                info.name, info.address, info.data_type
            )?;
            writeln!(err, "  Value:   {} → {value}", current.value)?;
            if !info.writable {
                return Err(Failure::usage(format!("{} is read-only", info.name)));
            }
            if !yes {
                writeln!(err, "Nothing was sent. Run it again with --yes to write.")?;
                return Err(Failure::usage(String::new()));
            }
        }
        let point_id = u32::try_from(index).unwrap_or(u32::MAX);
        driver.send(match &request {
            WriteRequest::Number(number) => EngineCommand::Write {
                session,
                point: point_id,
                value: *number,
            },
            WriteRequest::OpcuaText(text) => EngineCommand::Opcua {
                session,
                request: OpcuaRequest::Write {
                    point: point_id,
                    text: text.clone(),
                },
            },
        });
        let deadline = Instant::now() + cx.timeout;
        while let Some(kind) = driver.next_event(session, deadline).await {
            if let EventKind::Written { point, result } = kind
                && point == point_id
            {
                return result.map_err(Failure::device);
            }
        }
        Err(Failure::device(
            "The device didn't confirm the write in time; it may or may not have been written",
        ))
    }
    .await;
    driver.close(session).await;
    if yes {
        let outcome = match &result {
            Ok(()) => "written".to_owned(),
            Err(failure) => format!("failed: {}", failure.message),
        };
        if let Err(error) = cx
            .audit
            .record(Origin::Cli, "write", &target, details, &outcome)
        {
            eprintln!("voltrus: {error}");
        }
    }
    result?;
    writeln!(stdout(), "Written.")?;
    Ok(())
}

/// Connect, read the point's current value, write, wait for the answer.
pub async fn write_point(
    driver: &mut Driver,
    plan: &WritePlan,
    wait: Duration,
) -> Result<Option<Row>, String> {
    let wait = crate::driver::connect_wait(&plan.spec, wait);
    let session = driver.open(plan.spec.clone());
    let result = async {
        let snapshot = driver.first_frame(session, wait).await?;
        let before = output::rows(&snapshot).into_iter().next();
        if let Some(point) = snapshot.points.first()
            && !point.writable
        {
            return Err(format!("{} is read-only", point.name));
        }
        let command = match &plan.request {
            WriteRequest::Number(value) => EngineCommand::Write {
                session,
                point: 0,
                value: *value,
            },
            WriteRequest::OpcuaText(text) => EngineCommand::Opcua {
                session,
                request: OpcuaRequest::Write {
                    point: 0,
                    text: text.clone(),
                },
            },
        };
        driver.send(command);
        let deadline = Instant::now() + wait;
        while let Some(kind) = driver.next_event(session, deadline).await {
            if let EventKind::Written { point: 0, result } = kind {
                return result.map(|()| before);
            }
        }
        Err(
            "The device didn't confirm the write in time; it may or may not have been written"
                .into(),
        )
    }
    .await;
    driver.close(session).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_modbus_write_plan_shows_the_registers_it_sends() {
        let plan =
            modbus_write_plan("tcp://10.0.0.5", 1, Some(200), None, "f32", "abcd", 55.0).unwrap();
        assert_eq!(plan.lines[0], "Device:  Modbus TCP 10.0.0.5:502, unit 1");
        assert_eq!(
            plan.lines[1],
            "Point:   HR 200 (40201), Float32, order abcd"
        );
        assert_eq!(plan.lines[2], "Value:   55 → registers 425C 0000");
        let swapped = modbus_write_plan("h", 1, Some(0), None, "f32", "cdab", 55.0).unwrap();
        assert!(swapped.lines[2].ends_with("0000 425C"));
        let coil = modbus_write_plan("h", 1, None, Some(3), "u16", "abcd", 1.0).unwrap();
        assert!(coil.lines[2].contains("ON (FF00)"));
    }

    #[test]
    fn a_modbus_write_plan_refuses_values_the_type_cant_hold() {
        assert!(modbus_write_plan("h", 1, Some(0), None, "u16", "abcd", 70_000.0).is_err());
        assert!(modbus_write_plan("h", 1, Some(0), None, "u16", "abcd", 1.5).is_err());
        assert!(modbus_write_plan("h", 1, None, Some(0), "u16", "abcd", 2.0).is_err());
        assert!(modbus_write_plan("h", 1, Some(65_535), None, "f32", "abcd", 1.0).is_err());
    }

    #[test]
    fn mqtt_messages_come_from_received_publishes() {
        let frame = |direction, summary: &str, detail: &str| TrafficFrame {
            at_ms: 0,
            direction,
            summary: summary.into(),
            detail: detail.into(),
            bytes: 4,
        };
        let found = message(&frame(
            Direction::Rx,
            "PUBLISH plant/a",
            "QoS 1 · retained · 42.5",
        ))
        .unwrap();
        assert_eq!(found.topic, "plant/a");
        assert_eq!(found.qos, "QoS 1");
        assert!(found.retained);
        assert_eq!(found.payload, "42.5");
        let plain = message(&frame(Direction::Rx, "PUBLISH x", "QoS 0 · {\"a\": 1 · 2}")).unwrap();
        assert!(!plain.retained);
        assert_eq!(plain.payload, "{\"a\": 1 · 2}");
        assert!(message(&frame(Direction::Tx, "PUBLISH x", "QoS 0 · 1")).is_none());
        assert!(message(&frame(Direction::Rx, "SUBACK x", "granted QoS 0")).is_none());
    }

    #[test]
    fn point_filters_match_names_or_addresses() {
        let row = |name: &str, address: &str| Row {
            time: String::new(),
            name: name.into(),
            address: address.into(),
            data_type: String::new(),
            value: serde_json::Value::Null,
            text: None,
            unit: String::new(),
            quality: "good",
            raw: String::new(),
        };
        let rows = vec![row("Flow", "40001"), row("Level", "40003")];
        assert_eq!(keep(rows.clone(), &[]).len(), 2);
        assert_eq!(keep(rows.clone(), &["flow".into()])[0].name, "Flow");
        assert_eq!(keep(rows, &["40003".into()])[0].name, "Level");
    }

    #[test]
    fn every_licence_reads_in_words() {
        assert!(
            licence_text(Licence::Trial {
                ends: 0,
                days_left: 1
            })
            .ends_with("1 day left")
        );
        assert!(licence_text(Licence::Expired).contains("Community"));
        assert!(licence_text(Licence::Unrestricted).contains("Source build"));
    }
}
