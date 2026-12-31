//! Interaction tests: the app in a gpui test window with the real engine behind it, driven by
//! simulated clicks, drags and typing on the rendered elements (found by their debug selectors,
//! which `vt-ui`'s controls take from their element ids). The historian is read from the built-in
//! demo historian, in a folder of each test's own.

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point,
};
use vt_app_core::{ConnectionId, PaneId, PaneView, Workspace};
use vt_protocol::{HistorianSpec, SessionState};
use vt_store::Licence;
use vt_ui::theme::ThemeCatalog;

use crate::model::historian::{HistorianLimit, Preset};
use crate::model::licence::{Sheet, Upsell};
use crate::model::{AppModel, Boot};

mod demo_sockets;

/// The demo historian's clock in the fixed-clock tests: 2026-12-01 12:00 UTC.
const END: i64 = 1_796_126_400_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// How long a test waits for the engine (real time).
const PATIENCE: Duration = Duration::from_secs(30);

/// The app's window, as `main` opens it, without a saved workspace.
fn open(cx: &mut TestAppContext) -> (Entity<AppModel>, &mut VisualTestContext) {
    let catalog = Rc::new(ThemeCatalog::bundled());
    let initial = catalog.resolve("", true);
    cx.update(|cx| {
        vt_ui::init(initial, cx);
        cx.bind_keys(crate::actions::key_bindings());
    });
    let (engine, events) = vt_engine::start().expect("the engine starts");
    let boot = Boot {
        workspace: Workspace::default(),
        store: None,
        secrets: None,
        migrate: false,
        notice: None,
    };
    let (model, cx) = cx.add_window_view(move |window, cx| {
        let mut model = AppModel::new(boot, engine, events, catalog, window, cx);
        model.apply_theme(window, cx);
        model
    });
    (model, cx)
}

/// Community: what a sold build runs once the trial is over.
fn community(model: &Entity<AppModel>, cx: &mut VisualTestContext) {
    model.update(cx, |model, cx| model.apply_licence(Licence::Expired, cx));
    dismiss(model, cx);
}

/// Closes the licence sheet, as its ✕ does.
fn dismiss(model: &Entity<AppModel>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        model.update(cx, |model, cx| model.close_licence_sheet(window, cx));
    });
    cx.run_until_parked();
}

/// The demo historian in `dir`, its clock stopped at `end` (or running, `None`), in the focused
/// pane with `view`. Returns the connection and its pane.
fn historian(
    model: &Entity<AppModel>,
    dir: &Path,
    end: Option<i64>,
    view: PaneView,
    cx: &mut VisualTestContext,
) -> (ConnectionId, PaneId) {
    let connection = model.update(cx, |model, cx| {
        let mut spec = HistorianSpec::demo();
        spec.db.database = dir.to_string_lossy().into_owned();
        spec.demo_end_ms = end;
        let connection = model
            .start_historian_demo_with(spec, cx)
            .expect("the demo historian starts");
        model.set_view(view, cx);
        connection
    });
    let pane = pane_of(model, connection, cx);
    wait(cx, "the historian connects and lists its tags", |cx| {
        model.read_with(cx, |model, _| {
            model
                .historian
                .states
                .get(&connection)
                .is_some_and(|state| matches!(state.browse, Some(Ok(_))))
        })
    });
    (connection, pane)
}

fn pane_of(model: &Entity<AppModel>, connection: ConnectionId, cx: &VisualTestContext) -> PaneId {
    model.read_with(cx, |model, _| {
        model
            .workspace
            .panes
            .iter()
            .find(|pane| pane.connection == connection)
            .map(|pane| pane.id)
            .expect("the connection has a pane")
    })
}

/// "Try demo" tests that run at once, each on ports of its own: two that find the same port free
/// would both start a broker there, and the client of the one that lost reads the other's topics.
/// nextest gives each test a process, so the claim is a locked file, which the system lets go of
/// when the test ends, however it ends.
fn demo_lock() -> std::fs::File {
    /// Tests at once, and the ports of each protocol each one has.
    const SLOTS: u16 = 5;
    const PORTS: u16 = 8;
    /// Above the first ports of the ranges, which the other tests' simulators take.
    const FIRST: u16 = 40;
    loop {
        for slot in 0..SLOTS {
            let path = std::env::temp_dir().join(format!("voltrus-tools-demo-test-{slot}.lock"));
            let file = std::fs::File::create(path).expect("a lock file");
            match file.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => continue,
                Err(std::fs::TryLockError::Error(error)) => panic!("locking the ports: {error}"),
            }
            let own = FIRST + slot * PORTS..FIRST + (slot + 1) * PORTS;
            let others = [5020..5100_u16, 4840..4940, 1883..1984, 1102..1200]
                .into_iter()
                .flat_map(|range| {
                    let own = range.start + own.start..range.start + own.end;
                    range.filter(move |port| !own.contains(port))
                })
                .collect();
            crate::model::tour::TEST_PORTS_TAKEN.with(|ports| *ports.borrow_mut() = others);
            return file;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Demo tests running at once never get the same port, even while it is still free.
#[test]
fn demo_tests_have_ports_of_their_own() {
    let mut given = std::collections::BTreeSet::new();
    let mut locks = Vec::new();
    for _ in 0..2 {
        locks.push(demo_lock());
        let taken = crate::model::tour::TEST_PORTS_TAKEN.with(|ports| ports.borrow().clone());
        let ports = vt_app_core::demo::Ports::free(&taken).expect("free ports");
        for port in [ports.modbus, ports.opcua, ports.mqtt, ports.s7] {
            assert!(given.insert(port), "{port} was given twice");
        }
    }
}

/// A BACnet simulator saved by 1.6.2 or older has no "Listen on". It starts on this computer only,
/// says so once with a way to change it, and keeps the choice.
#[gpui::test]
fn an_older_bacnet_simulator_stays_on_this_computer_and_says_so(cx: &mut TestAppContext) {
    use vt_protocol::SessionSpec;

    let (model, cx) = open(cx);
    let port = std::net::UdpSocket::bind(("127.0.0.1", 0))
        .and_then(|socket| socket.local_addr())
        .expect("a free port")
        .port();
    let saved = format!(r#"{{"port":{port},"device_instance":1001,"template":"ahu"}}"#);
    let spec = serde_json::from_str(&saved).expect("a spec saved by 1.6.2");
    let connection = model.update(cx, |model, cx| {
        let connection = model
            .workspace
            .add_connection("Old air handler", SessionSpec::BacnetDevice(spec));
        model.connect(connection, cx);
        connection
    });
    wait(cx, "the simulator listens", |cx| {
        model.read_with(cx, |model, _| {
            model
                .live
                .get(&connection)
                .is_some_and(|live| live.state.is_live())
        })
    });
    model.update(cx, |model, cx| {
        let toast = model.toast.take().expect("the change is said");
        assert!(
            toast.message.contains("this computer only"),
            "{}",
            toast.message
        );
        assert_eq!(
            toast.action,
            Some(crate::model::ToastAction::Edit(connection))
        );
        let saved = model.workspace.connection(connection).expect("saved");
        assert!(
            matches!(&saved.spec, SessionSpec::BacnetDevice(device) if device.bind == "127.0.0.1"),
            "{:?}",
            saved.spec
        );
        model.connect(connection, cx);
        assert!(model.toast.is_none(), "said once");
    });
}

/// Runs the app until `done`, letting the engine (real threads, real time) answer meanwhile.
fn wait(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(start.elapsed() < PATIENCE, "timed out waiting until {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits until no historian read is running or queued for `connection`.
fn settle(model: &Entity<AppModel>, connection: ConnectionId, cx: &mut VisualTestContext) {
    wait(cx, "the historian's reads finish", |cx| {
        model.read_with(cx, |model, _| {
            model
                .historian
                .states
                .get(&connection)
                .is_some_and(|state| state.running.is_none() && state.progress.is_none())
        })
    });
}

fn bounds(cx: &mut VisualTestContext, selector: String) -> Bounds<Pixels> {
    cx.run_until_parked();
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("nothing rendered as {selector}"))
}

fn click(cx: &mut VisualTestContext, selector: String) {
    let center = bounds(cx, selector).center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

/// Types `text` into `input`, replacing what it held.
fn type_into(cx: &mut VisualTestContext, input: &Entity<vt_ui::text_input::TextInput>, text: &str) {
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.set_text("", cx);
            input.focus(window);
        });
    });
    cx.run_until_parked();
    cx.simulate_input(text);
    cx.run_until_parked();
}

fn state<R>(
    model: &Entity<AppModel>,
    connection: ConnectionId,
    cx: &VisualTestContext,
    read: impl FnOnce(&crate::model::historian::HistorianState) -> R,
) -> R {
    model.read_with(cx, |model, _| {
        read(
            model
                .historian
                .states
                .get(&connection)
                .expect("historian state"),
        )
    })
}

fn picked(
    model: &Entity<AppModel>,
    connection: ConnectionId,
    cx: &VisualTestContext,
) -> Vec<String> {
    state(model, connection, cx, |state| {
        state.picked.iter().map(|tag| tag.path.clone()).collect()
    })
}

fn sheet(model: &Entity<AppModel>, cx: &VisualTestContext) -> Option<Sheet> {
    model.read_with(cx, |model, _| model.licensing.sheet)
}

/// The x of `fraction` across the chart's plot area, and a y inside it.
fn on_plot(
    model: &Entity<AppModel>,
    connection: ConnectionId,
    fraction: f32,
    cx: &VisualTestContext,
) -> Point<Pixels> {
    let plot = state(model, connection, cx, |state| state.plot.get()).expect("the chart painted");
    point(
        plot.left() + plot.size.width * fraction,
        plot.top() + plot.size.height * 0.5,
    )
}

#[gpui::test]
fn picking_tags_searches_and_community_stops_at_three(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (model, cx) = open(cx);
    community(&model, cx);
    // A running clock: Community's week is counted back from now.
    let (connection, _) = historian(&model, dir.path(), None, PaneView::Points, cx);
    model.update(cx, |model, _| {
        if let Some(state) = model.historian.states.get_mut(&connection) {
            state.picked.clear();
        }
    });

    // The tree starts with its single top folder open; a click opens a folder below it.
    let rows = |cx: &VisualTestContext| {
        state(&model, connection, cx, |state| {
            state
                .tree()
                .iter()
                .map(|row| match row {
                    crate::model::historian::TreeRow::Folder { path, .. } => format!("{path}/"),
                    crate::model::historian::TreeRow::Tag { tag, .. } => tag.path.clone(),
                })
                .collect::<Vec<_>>()
        })
    };
    let tree = rows(cx);
    assert_eq!(tree.first().map(String::as_str), Some("Line1/"), "{tree:?}");
    let pump = tree
        .iter()
        .position(|row| row == "Line1/Pump1/")
        .expect("the pump's folder");
    click(cx, format!("historian-row-{pump}"));
    let tree = rows(cx);
    let pressure = tree
        .iter()
        .position(|row| row == "Line1/Pump1/Pressure")
        .expect("the folder opened");
    click(cx, format!("historian-row-{pressure}"));
    assert_eq!(picked(&model, connection, cx), ["Line1/Pump1/Pressure"]);

    // Search lists the matching tags flat.
    let search = model.read_with(cx, |model, _| {
        model
            .historian
            .search
            .get(&connection)
            .cloned()
            .expect("search field")
    });
    type_into(cx, &search, "Line1/");
    wait(cx, "the search answers", |cx| {
        state(
            &model,
            connection,
            cx,
            |state| matches!(&state.found, Some(Ok(tags)) if !tags.is_empty()),
        )
    });
    let found: Vec<String> = state(&model, connection, cx, |state| match &state.found {
        Some(Ok(tags)) => tags.iter().map(|tag| tag.path.clone()).collect(),
        _ => Vec::new(),
    });
    assert!(found.contains(&"Line1/Tank1/Level".to_owned()), "{found:?}");
    let row = |path: &str| {
        found
            .iter()
            .position(|found| found == path)
            .unwrap_or_else(|| panic!("{path} in {found:?}"))
    };
    click(cx, format!("historian-row-{}", row("Line1/Tank1/Level")));
    click(cx, format!("historian-row-{}", row("Line1/Pump1/Running")));
    assert_eq!(picked(&model, connection, cx).len(), 3);
    assert_eq!(sheet(&model, cx), None);

    // A fourth tag is Pro: the upsell opens and nothing is added.
    click(
        cx,
        format!("historian-row-{}", row("Line1/Motor1/Temperature")),
    );
    assert_eq!(picked(&model, connection, cx).len(), 3);
    assert_eq!(
        sheet(&model, cx),
        Some(Sheet::Upsell(Upsell::Historian(HistorianLimit::Tags)))
    );
    dismiss(&model, cx);

    // Clicking a picked tag takes it off again.
    click(cx, format!("historian-row-{}", row("Line1/Pump1/Running")));
    assert_eq!(
        picked(&model, connection, cx),
        ["Line1/Pump1/Pressure", "Line1/Tank1/Level"]
    );
}

#[gpui::test]
fn presets_drag_to_zoom_the_cursor_and_stepping(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (model, cx) = open(cx);
    let (connection, pane) = historian(&model, dir.path(), Some(END), PaneView::Trend, cx);
    settle(&model, connection, cx);

    // 24 h: the fourth preset.
    click(cx, format!("historian-presets-{}-segment-3", pane.0));
    let (start, end, preset) = state(&model, connection, cx, |s| (s.start_ms, s.end_ms, s.preset));
    assert_eq!(
        (start, end, preset),
        (END - DAY, END, Some(Preset::Hours24))
    );
    settle(&model, connection, cx);
    let charted = state(&model, connection, cx, |s| {
        (s.charted, s.series.first().map(|series| series.len()))
    });
    assert_eq!(charted.0, Some((END - DAY, END)));
    assert!(
        charted.1.is_some_and(|n| n > 100),
        "pressure line: {charted:?}"
    );

    // The cursor follows the pointer and reads the time under it.
    let middle = on_plot(&model, connection, 0.5, cx);
    cx.simulate_mouse_move(middle, None, Modifiers::none());
    let cursor = state(&model, connection, cx, |s| s.cursor).expect("a cursor");
    #[allow(clippy::cast_precision_loss)]
    let expected = (END - DAY / 2) as f64;
    assert!(
        (cursor - expected).abs() < 5.0 * 60_000.0,
        "{cursor} vs {expected}"
    );
    let value = state(&model, connection, cx, |s| {
        s.series[0].value_at(cursor).map(|(_, v)| v)
    });
    assert!(
        value.is_some_and(|v| (2.0..6.0).contains(&v)),
        "pressure at the cursor: {value:?}"
    );

    // Dragging from a quarter to three quarters zooms to that span; the preset goes.
    let from = on_plot(&model, connection, 0.25, cx);
    let to = on_plot(&model, connection, 0.75, cx);
    cx.simulate_mouse_move(from, None, Modifiers::none());
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    let drag = state(&model, connection, cx, |s| s.drag);
    assert!(drag.is_some(), "the selection shows while dragging");
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let (start, end, preset, drag) = state(&model, connection, cx, |s| {
        (s.start_ms, s.end_ms, s.preset, s.drag)
    });
    assert_eq!(preset, None);
    assert_eq!(drag, None);
    let near = |a: i64, b: i64| (a - b).abs() < 10 * 60_000;
    assert!(near(start, END - DAY * 3 / 4), "start {start}");
    assert!(near(end, END - DAY / 4), "end {end}");
    settle(&model, connection, cx);

    // A click without a drag leaves the range alone.
    let here = on_plot(&model, connection, 0.5, cx);
    cx.simulate_click(here, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        state(&model, connection, cx, |s| (s.start_ms, s.end_ms)),
        (start, end)
    );

    // ◂ steps one range back; ▸ forward again, never past the demo's clock.
    let span = end - start;
    click(cx, format!("historian-back-{}", pane.0));
    assert_eq!(
        state(&model, connection, cx, |s| (s.start_ms, s.end_ms)),
        (start - span, end - span)
    );
    click(cx, format!("historian-forward-{}", pane.0));
    click(cx, format!("historian-forward-{}", pane.0));
    click(cx, format!("historian-forward-{}", pane.0));
    assert_eq!(state(&model, connection, cx, |s| s.end_ms), END);

    // The demo's stopped clock can't follow.
    click(cx, format!("historian-follow-{}", pane.0));
    assert!(!state(&model, connection, cx, |s| s.follow));
}

#[gpui::test]
fn community_reads_only_the_last_week(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (model, cx) = open(cx);
    community(&model, cx);
    // A running clock: Community's week is counted back from now.
    let (connection, pane) = historian(&model, dir.path(), None, PaneView::Trend, cx);
    settle(&model, connection, cx);
    click(cx, format!("historian-presets-{}-segment-4", pane.0));
    assert_eq!(
        state(&model, connection, cx, |s| s.preset),
        Some(Preset::Days7)
    );
    assert_eq!(sheet(&model, cx), None);
    click(cx, format!("historian-presets-{}-segment-5", pane.0));
    assert_eq!(
        sheet(&model, cx),
        Some(Sheet::Upsell(Upsell::Historian(HistorianLimit::Range)))
    );
    assert_eq!(
        state(&model, connection, cx, |s| s.preset),
        Some(Preset::Days7)
    );
}

#[gpui::test]
fn export_writes_the_csv_through_the_save_panel(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = tempfile::tempdir().expect("tempdir");
    let csv = out.path().join("pump.csv");
    let (model, cx) = open(cx);
    let (connection, pane) = historian(&model, dir.path(), Some(END), PaneView::Trend, cx);
    settle(&model, connection, cx);
    click(cx, format!("historian-presets-{}-segment-1", pane.0));
    settle(&model, connection, cx);

    click(cx, format!("historian-export-{}", pane.0));
    assert!(cx.did_prompt_for_new_path(), "the save panel opens");
    let target = csv.clone();
    cx.simulate_new_path_selection(move |_| Some(target));
    wait(cx, "the export ends", |cx| {
        state(&model, connection, cx, |s| {
            s.export.as_ref().is_some_and(|job| job.result.is_some())
        })
    });
    let result = state(&model, connection, cx, |s| {
        s.export.as_ref().and_then(|j| j.result.clone())
    });
    let rows = match result {
        Some(Ok(rows)) => rows,
        other => panic!("the export failed: {other:?}"),
    };
    // An hour of three tags: 120 pressure rows, 60 level rows and the running state's.
    assert!(rows >= 180, "{rows} rows");
    let text = std::fs::read_to_string(&csv).expect("the CSV was written");
    let mut lines = text.lines();
    let header = lines.next().expect("a header");
    assert!(
        header.contains("Line1/Pump1/Pressure") || header.contains("tag"),
        "{header}"
    );
    assert!(lines.count() as u64 >= rows / 3, "rows in the file");

    // Dismissing the result clears it; Community gets the upsell instead of the panel.
    click(cx, format!("historian-export-close-{}", pane.0));
    assert!(state(&model, connection, cx, |s| s.export.is_none()));
    community(&model, cx);
    click(cx, format!("historian-export-{}", pane.0));
    assert_eq!(
        sheet(&model, cx),
        Some(Sheet::Upsell(Upsell::Historian(HistorianLimit::Export)))
    );
}

#[gpui::test]
fn saved_tag_sets_save_load_and_delete(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (model, cx) = open(cx);
    let (connection, pane) = historian(&model, dir.path(), Some(END), PaneView::Points, cx);
    let three = picked(&model, connection, cx);
    assert_eq!(three.len(), 3);

    click(cx, format!("historian-sets-{}", pane.0));
    assert!(state(&model, connection, cx, |s| s.sets_open));
    let name = model.read_with(cx, |model, _| model.historian.set_name.clone());
    type_into(cx, &name, "Pump line");
    click(cx, "historian-save-set".to_owned());
    let sets = |cx: &VisualTestContext| {
        model.read_with(cx, |model, _| {
            match model.workspace.connection(connection).map(|c| &c.spec) {
                Some(vt_protocol::SessionSpec::HistorianClient(spec)) => spec
                    .tag_sets
                    .iter()
                    .map(|set| (set.name.clone(), set.tags.len()))
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            }
        })
    };
    assert_eq!(sets(cx), [("Pump line".to_owned(), 3)]);

    // Take two tags off, then load the set: all three are back and the panel closes.
    let tags = state(&model, connection, cx, |s| s.picked.clone());
    model.update(cx, |model, cx| {
        model.historian_pick(connection, tags[1].clone(), cx);
        model.historian_pick(connection, tags[2].clone(), cx);
    });
    assert_eq!(picked(&model, connection, cx).len(), 1);
    click(cx, "historian-set-0".to_owned());
    assert_eq!(picked(&model, connection, cx), three);
    assert!(!state(&model, connection, cx, |s| s.sets_open));

    // Delete it.
    click(cx, format!("historian-sets-{}", pane.0));
    click(cx, "historian-set-delete-0".to_owned());
    assert!(sets(cx).is_empty());

    // Community: the sets are Pro.
    click(cx, format!("historian-sets-{}", pane.0));
    assert!(!state(&model, connection, cx, |s| s.sets_open));
    community(&model, cx);
    click(cx, format!("historian-sets-{}", pane.0));
    assert!(!state(&model, connection, cx, |s| s.sets_open));
    assert_eq!(
        sheet(&model, cx),
        Some(Sheet::Upsell(Upsell::Historian(HistorianLimit::TagSets)))
    );
}

#[gpui::test]
fn compare_with_the_demo_line_agrees_and_follow_toggles(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (model, cx) = open(cx);
    // The running demo historian (it goes on storing) and the line PLC serving the same signals.
    let (connection, pane) = historian(&model, dir.path(), None, PaneView::Trend, cx);
    let (client, simulator) = model.update(cx, |model, cx| {
        let line = model.start_historian_line(cx).expect("the line PLC starts");
        for other in [line.0, line.1] {
            if let Some(pane) = model
                .workspace
                .panes
                .iter()
                .find(|pane| pane.connection == other)
                .map(|pane| pane.id)
            {
                model.workspace.close_pane(pane);
            }
        }
        model.focus_pane(pane, cx);
        line
    });
    wait(cx, "the line PLC's client reads its points", |cx| {
        model.read_with(cx, |model, _| {
            model.live.get(&client).is_some_and(|live| {
                live.state == SessionState::Connected && !live.points.is_empty()
            })
        })
    });
    settle(&model, connection, cx);

    // Follow is on for a running clock; a click stops it, another starts it at now again.
    assert!(state(&model, connection, cx, |s| s.follow));
    click(cx, format!("historian-follow-{}", pane.0));
    assert!(!state(&model, connection, cx, |s| s.follow));
    click(cx, format!("historian-follow-{}", pane.0));
    let (follow, end) = state(&model, connection, cx, |s| (s.follow, s.end_ms));
    assert!(follow);
    assert!((crate::model::historian::wall_ms() - end).abs() < 5_000);
    // 15 min.
    click(cx, format!("historian-presets-{}-segment-0", pane.0));
    settle(&model, connection, cx);

    // Compare with live: the picker lists the open connections' points.
    click(cx, format!("historian-compare-{}", pane.0));
    assert!(state(&model, connection, cx, |s| s.picking_compare));
    click(cx, format!("compare-{}-0", client.0));
    let compare = state(&model, connection, cx, |s| s.compare.clone()).expect("comparing");
    assert_eq!((compare.source, compare.point, compare.tag), (client, 0, 0));
    assert!(!state(&model, connection, cx, |s| s.picking_compare));

    // The historian stores every 30 s and the PLC moves every second: within 0.2 bar.
    let tolerance = model.read_with(cx, |model, _| model.historian.tolerance.clone());
    type_into(cx, &tolerance, "0.2");
    let tolerance = state(&model, connection, cx, |s| {
        s.compare.as_ref().map(|c| c.tolerance)
    });
    assert_eq!(tolerance, Some(0.2));
    wait(cx, "live samples to compare", |cx| {
        model.read_with(cx, |model, _| {
            model
                .historian_compare_stats(connection)
                .is_some_and(|stats| stats.compared >= 8)
        })
    });
    let stats = model
        .read_with(cx, |model, _| model.historian_compare_stats(connection))
        .expect("stats");
    assert!(
        stats.within.is_some_and(|within| within >= 90.0),
        "historian and live agree: {stats:?}"
    );
    assert!(stats.mean_abs.is_some_and(|mean| mean < 0.15), "{stats:?}");
    assert!(!stats.stale, "{stats:?}");

    // The tank level against its stored tag; taking off the tag before it keeps the pair.
    model.update(cx, |model, cx| {
        model.historian_compare(connection, client, 1, 1, cx)
    });
    let pressure = state(&model, connection, cx, |s| s.picked[0].clone());
    model.update(cx, |model, cx| {
        model.historian_pick(connection, pressure, cx)
    });
    let compare = state(&model, connection, cx, |s| s.compare.clone()).expect("still comparing");
    assert_eq!(compare.tag, 0);
    assert_eq!(picked(&model, connection, cx)[0], "Line1/Tank1/Level");

    // Turning Follow off ends the compare (it needs the live window).
    click(cx, format!("historian-follow-{}", pane.0));
    assert!(state(&model, connection, cx, |s| s.compare.is_none()));
    let _ = simulator;
}

#[gpui::test]
fn community_compare_opens_the_upsell(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (model, cx) = open(cx);
    community(&model, cx);
    let (connection, pane) = historian(&model, dir.path(), None, PaneView::Trend, cx);
    settle(&model, connection, cx);
    click(cx, format!("historian-compare-{}", pane.0));
    assert!(!state(&model, connection, cx, |s| s.picking_compare));
    assert_eq!(
        sheet(&model, cx),
        Some(Sheet::Upsell(Upsell::Historian(HistorianLimit::Compare)))
    );
}

/// The palette's mode while it is open.
fn palette_mode(
    model: &Entity<AppModel>,
    cx: &VisualTestContext,
) -> Option<crate::model::palette::Mode> {
    model.read_with(cx, |model, _| match &model.overlay {
        crate::model::Overlay::Palette(palette) => Some(palette.mode),
        _ => None,
    })
}

fn new_menu_role(model: &Entity<AppModel>, cx: &VisualTestContext) -> Option<vt_protocol::Role> {
    model.read_with(cx, |model, _| match model.overlay {
        crate::model::Overlay::NewMenu { role, .. } => Some(role),
        _ => None,
    })
}

/// File › New Tab (⌘T) and the tab strip's "+" are one command, the new-tab
/// picker; ⌘N and ⇧⌘N open the sidebar's protocol menus, ⌘K the palette
/// and ⌘, Settings (Ctrl off macOS).
#[gpui::test]
fn the_plus_button_and_the_shortcuts_run_the_menu_commands(cx: &mut TestAppContext) {
    use crate::model::palette::Mode;
    use vt_protocol::Role;

    let (model, cx) = open(cx);
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let close = |model: &Entity<AppModel>, cx: &mut VisualTestContext| {
        cx.update(|window, cx| model.update(cx, |model, cx| model.close_overlay(window, cx)));
        cx.run_until_parked();
    };

    click(cx, "open".into());
    assert_eq!(
        palette_mode(&model, cx),
        Some(Mode::Open),
        "the + opens the new-tab picker"
    );
    close(&model, cx);

    cx.simulate_keystrokes(&format!("{primary}-t"));
    cx.run_until_parked();
    assert_eq!(palette_mode(&model, cx), Some(Mode::Open), "so does ⌘T");
    close(&model, cx);

    cx.simulate_keystrokes(&format!("{primary}-k"));
    cx.run_until_parked();
    assert_eq!(palette_mode(&model, cx), Some(Mode::Commands));
    close(&model, cx);

    cx.simulate_keystrokes(&format!("{primary}-n"));
    cx.run_until_parked();
    assert_eq!(new_menu_role(&model, cx), Some(Role::Client));
    close(&model, cx);

    click(cx, "new-simulator".into());
    assert_eq!(
        new_menu_role(&model, cx),
        Some(Role::Simulator),
        "the sidebar's +"
    );
    close(&model, cx);
    cx.simulate_keystrokes(&format!("{primary}-shift-n"));
    cx.run_until_parked();
    assert_eq!(new_menu_role(&model, cx), Some(Role::Simulator), "and ⇧⌘N");
    close(&model, cx);

    cx.simulate_keystrokes(&format!("{primary}-,"));
    cx.run_until_parked();
    assert_eq!(sheet(&model, cx), Some(Sheet::Settings));
}

/// Start simulator and Connect take the keyboard focus when clicked, then disappear as the session
/// starts: the shortcuts still work.
#[gpui::test]
fn shortcuts_work_after_the_clicked_button_disappears(cx: &mut TestAppContext) {
    use vt_protocol::{ModbusLink, ModbusMasterSpec, ModbusSlaveSpec, SessionSpec};

    let (model, cx) = open(cx);
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let port = loopback_port();
    let master = ModbusMasterSpec {
        link: ModbusLink::Tcp {
            host: "127.0.0.1".into(),
            port,
        },
        ..ModbusMasterSpec::default()
    };
    let slave = ModbusSlaveSpec {
        port,
        ..ModbusSlaveSpec::default()
    };
    for (name, spec) in [
        ("Simulator", SessionSpec::ModbusSlave(slave)),
        ("Client", SessionSpec::ModbusMaster(master)),
    ] {
        let connection = model.update(cx, |model, cx| {
            let connection = model.workspace.add_connection(name, spec);
            model.open_connection(connection, cx);
            connection
        });
        let pane = pane_of(&model, connection, cx);
        click(cx, format!("empty-connect-{}", pane.0));
        // The button shows only while no session runs.
        wait(cx, "the session runs", |cx| {
            model.read_with(cx, |model, _| {
                model
                    .live
                    .get(&connection)
                    .is_some_and(|live| live.state.is_live())
            })
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();

        let inspector = |cx: &VisualTestContext| {
            model.read_with(cx, |model, _| model.workspace.ui.inspector_open)
        };
        let before = inspector(cx);
        cx.simulate_keystrokes(&format!("{primary}-i"));
        assert_ne!(inspector(cx), before, "{name}: the inspector toggles");
        cx.simulate_keystrokes(&format!("{primary}-k"));
        cx.run_until_parked();
        assert_eq!(
            palette_mode(&model, cx),
            Some(crate::model::palette::Mode::Commands),
            "{name}: the palette opens"
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(palette_mode(&model, cx), None);
    }
}

/// When the focused element disappears, the sheet in front gets the keyboard, not the panes
/// behind it.
#[gpui::test]
fn lost_focus_goes_to_the_sheet_in_front(cx: &mut TestAppContext) {
    use crate::model::Overlay;
    use crate::model::editor::EditorKind;
    use gpui::Focusable as _;

    let (model, cx) = open(cx);
    // An element that is not drawn, as a button that just disappeared.
    let lose = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| window.focus(&cx.focus_handle()));
        cx.run_until_parked();
    };

    lose(cx);
    cx.update(|window, cx| assert!(model.read(cx).focus.is_focused(window)));

    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.open_editor(EditorKind::BacnetDevice, None, window, cx);
        });
    });
    cx.run_until_parked();
    lose(cx);
    cx.update(|window, cx| {
        let Overlay::Editor(editor) = &model.read(cx).overlay else {
            panic!("the editor is open");
        };
        assert!(editor.name.focus_handle(cx).is_focused(window));
    });

    model.update(cx, |model, cx| {
        model.open_licence_sheet(Sheet::Settings, cx);
    });
    cx.run_until_parked();
    lose(cx);
    cx.update(|window, cx| assert!(model.read(cx).licensing.focus.is_focused(window)));
}

/// The simulator menu lists every simulator, and in the smallest window it
/// stays inside the window: its list scrolls.
#[gpui::test]
fn the_new_simulator_menu_fits_the_smallest_window(cx: &mut TestAppContext) {
    let (_model, cx) = open(cx);
    cx.simulate_resize(gpui::size(gpui::px(960.0), gpui::px(600.0)));
    cx.run_until_parked();
    click(cx, "new-simulator".into());
    let menu = bounds(cx, "new-menu".into());
    assert!(
        menu.bottom() <= gpui::px(600.0),
        "menu ends at {:?}",
        menu.bottom()
    );
    assert!(menu.top() >= gpui::px(0.0));
}

/// A toast for a long connection name in the smallest window: inside the
/// window and above the status bar, at most 420 wide, its text wrapped
/// inside it (two or three lines) and the name shortened in the middle.
/// A message too long for three lines is cut, not drawn past the border.
#[gpui::test]
fn a_long_toast_fits_the_smallest_window(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    let (width, height) = (gpui::px(960.0), gpui::px(600.0));
    cx.simulate_resize(gpui::size(width, height));
    demo(&model, "toast-long", cx);
    let check = |cx: &mut VisualTestContext, lines: f32| {
        let toast = bounds(cx, "toast".into());
        let text = bounds(cx, "toast-message".into());
        let status_top = height - vt_ui::theme::STATUS_BAR_HEIGHT;
        assert!(
            toast.left() >= gpui::px(0.0),
            "toast starts at {:?}",
            toast.left()
        );
        assert!(toast.right() <= width, "toast ends at {:?}", toast.right());
        assert!(toast.top() >= gpui::px(0.0));
        assert!(
            toast.bottom() <= status_top,
            "toast covers the status bar: {toast:?}"
        );
        assert!(
            toast.size.width <= gpui::px(420.0),
            "toast is {:?} wide",
            toast.size.width
        );
        assert!(
            text.left() >= toast.left() && text.right() <= toast.right(),
            "{text:?} in {toast:?}"
        );
        assert!(
            text.top() >= toast.top() && text.bottom() <= toast.bottom(),
            "{text:?} in {toast:?}"
        );
        // Wrapped, not on one clipped line; never more than three lines.
        assert!(
            text.size.height <= gpui::px(18.0 * 3.0 + 0.5),
            "text is {:?} high",
            text.size.height
        );
        assert!(
            text.size.height >= gpui::px(18.0 * lines - 0.5),
            "text is {:?} high",
            text.size.height
        );
        toast
    };
    let toast = check(cx, 1.0);
    let action = bounds(cx, "toast-action".into());
    assert!(
        toast.contains(&action.center()),
        "the Connect button is in the toast"
    );
    let shown = model.read_with(cx, |model, _| {
        model.toast.as_ref().map(|toast| toast.message.to_string())
    });
    let shown = shown.expect("a toast");
    assert!(
        !shown.contains("Press"),
        "the button replaces the wording: {shown}"
    );

    let long = format!(
        "The licence server no longer accepts the licence key on “{}”, so it was removed. \
         Activate it again, or write to support@voltrus.id. {}",
        crate::demo::TOAST_LONG_NAME,
        "This sentence only makes the message longer than three lines of the toast. ".repeat(4)
    );
    model.update(cx, |model, cx| model.show_toast(long, true, cx));
    check(cx, 3.0);
}

/// A toast's button does what it says: Connect starts the added connection
/// and closes the toast.
#[gpui::test]
fn the_toast_button_connects(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    demo(&model, "toast-long", cx);
    let added = model.read_with(cx, |model, _| {
        model
            .workspace
            .connections
            .iter()
            .find(|saved| saved.name == crate::demo::TOAST_LONG_NAME)
            .map(|saved| saved.id)
            .expect("the long-named connection")
    });
    assert!(!model.read_with(cx, |model, _| model.is_running(added)));
    click(cx, "toast-action".into());
    assert!(
        model.read_with(cx, |model, _| model.toast.is_none()),
        "the toast closes"
    );
    wait(cx, "the added connection connects", |cx| {
        model.read_with(cx, |model, _| {
            model
                .live
                .get(&added)
                .is_some_and(|live| live.state == SessionState::Connected)
        })
    });
}

fn demo(model: &Entity<AppModel>, scenario: &str, cx: &mut VisualTestContext) {
    let scenario = crate::demo::Scenario::parse(scenario).expect("a scenario");
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            crate::demo::apply(model, scenario, window, cx)
        });
    });
    cx.run_until_parked();
}

/// Remote sites: the join card shows the console's steps; "I've joined"
/// marks the site and connects nothing; "New connection here" opens the
/// editor on the site's network, unsaved.
#[gpui::test]
fn joining_a_remote_site_connects_nothing(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    demo(&model, "remote-sites", cx);
    bounds(cx, "remote-card".into());
    let address = |cx: &VisualTestContext| {
        model.read_with(cx, |model, _| {
            model
                .workspace
                .connections
                .iter()
                .map(|c| c.spec.address())
                .collect::<Vec<_>>()
        })
    };
    model.read_with(cx, |model, _| {
        let plc = model.workspace.connections[0].spec.address();
        assert_eq!(
            model.remote_site_for(&plc).map(|s| s.name.as_str()),
            Some("Plant A gateway")
        );
        assert!(model.remote_site_for("127.0.0.1:502").is_none());
    });
    let before = address(cx);

    click(cx, "remote-joined".into());
    model.read_with(cx, |model, _| {
        assert!(model.remote_joined("site-line-3"));
        assert!(
            model
                .workspace
                .connections
                .iter()
                .all(|c| !model.is_running(c.id)),
            "joining never connects"
        );
        assert_eq!(model.remote.join, vt_app_core::remote::Join::Idle);
    });

    click(cx, "remote-new".into());
    model.read_with(cx, |model, cx| {
        let crate::model::Overlay::Editor(editor) = &model.overlay else {
            panic!("the editor opens");
        };
        assert_eq!(editor.host.read(cx).value(), "10.20.30.");
        assert!(editor.editing.is_none());
    });
    assert_eq!(address(cx), before, "nothing is saved until the user saves");
}

/// A lapsed subscriber sees what Remote sites do and "Renew to use", no list.
#[gpui::test]
fn lapsed_remote_sites_say_renew(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    demo(&model, "remote-lapsed", cx);
    bounds(cx, "remote-locked".into());
    model.read_with(cx, |model, _| {
        assert!(model.cloud_lapsed());
        // A device behind a joined site still says so: the tunnel is Tailscale's.
        let plc = model.workspace.connections[0].spec.address();
        assert!(model.remote_site_for(&plc).is_some());
    });
}

/// A Voltrus Commissioning link opens the new-connection editor filled in from the link, and
/// nothing is saved or connected until Save and connect; then the point is selected.
#[gpui::test]
fn a_commissioning_link_fills_in_the_editor_and_never_connects(cx: &mut TestAppContext) {
    use crate::model::Overlay;
    use vt_protocol::{Area, ModbusLink, SessionSpec};

    let (model, cx) = open(cx);
    let saved = model.read_with(cx, |model, _| model.workspace.connections.len());
    let link = "voltrus-tools://open?v=1&protocol=modbus&endpoint=127.0.0.1:1&unit=3\
        &address=holding:100&tag=LT-1101&type=AI&eu=%25&lo=0&hi=100&project=p1&point=pt1\
        &report=https%3A%2F%2Fcommissioning.example%2Fapi%2Fv1%2Flive%2Freadings";
    cx.update(|window, cx| model.update(cx, |model, cx| model.apply_link(link, window, cx)));
    cx.run_until_parked();

    model.read_with(cx, |model, cx| {
        let Overlay::Editor(editor) = &model.overlay else {
            panic!("the link opened no editor")
        };
        assert_eq!(editor.editing, None, "a new connection, not a saved one");
        let context = editor.commissioning.as_deref().expect("the point is shown");
        assert_eq!(context.label(), "LT-1101");
        assert_eq!(
            context.project_url.as_deref(),
            Some("https://commissioning.example/p/p1")
        );
        let (name, spec) = editor.build(cx).expect("the filled-in form is valid");
        assert_eq!(name, "LT-1101");
        let SessionSpec::ModbusMaster(spec) = spec else {
            panic!("{spec:?}")
        };
        assert_eq!(
            spec.link,
            ModbusLink::Tcp {
                host: "127.0.0.1".into(),
                port: 1
            }
        );
        assert_eq!(spec.unit_id, 3);
        assert_eq!(
            (spec.blocks[0].area, spec.blocks[0].start),
            (Area::Holding, 100)
        );
        // Nothing saved, nothing running.
        assert_eq!(model.workspace.connections.len(), saved);
        assert!(model.live.values().all(|live| live.session.is_none()));
    });
    bounds(cx, "editor-commissioning".to_owned());

    // Save and connect is the user's go-ahead.
    click(cx, "editor-save".to_owned());
    model.read_with(cx, |model, _| {
        assert!(matches!(model.overlay, Overlay::None));
        assert_eq!(model.workspace.connections.len(), saved + 1);
        let added = model.workspace.connections.last().expect("added");
        assert_eq!(added.name, "LT-1101");
        let live = model.live.get(&added.id).expect("connecting");
        assert!(live.session.is_some() || live.selected.is_some());
    });
}

/// Commissioning, for the live check tests: not connected until `id` is set, unreachable while
/// `down`, and it verifies the point with the third reading.
#[derive(Default)]
struct FakeCommissioning {
    id: std::sync::Mutex<Option<String>>,
    down: std::sync::atomic::AtomicBool,
    posted: std::sync::Mutex<Vec<serde_json::Value>>,
}

impl vt_store::commissioning::Service for FakeCommissioning {
    fn find_device(&self, _: &str, _: &str) -> Result<Option<String>, String> {
        Ok(self.id.lock().expect("lock").clone())
    }

    fn post(
        &self,
        origin: &str,
        project: &str,
        readings: &[serde_json::Value],
    ) -> Result<Vec<vt_store::commissioning::Outcome>, String> {
        if self.down.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("offline".into());
        }
        assert_eq!((origin, project), ("http://localhost:8977", "p1"));
        let mut posted = self.posted.lock().expect("lock");
        Ok(readings
            .iter()
            .map(|reading| {
                posted.push(reading.clone());
                vt_store::commissioning::Outcome::Recorded {
                    verified: posted.len() == 3,
                    reason: None,
                }
            })
            .collect())
    }
}

/// A Commissioning point end to end: the link, the connection, connecting this computer in the
/// browser, and the three values an analog point needs, two of them taken without internet. The
/// next point of the same device joins the connection.
#[gpui::test]
fn a_live_check_signs_what_the_point_shows(cx: &mut TestAppContext) {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use vt_app_core::live_check::Phase;
    use vt_protocol::{ModbusSlaveSpec, SessionSpec};

    let (model, cx) = open(cx);
    let service = Arc::new(FakeCommissioning::default());
    let port = loopback_port();
    model.update(cx, |model, cx| {
        model.checks.service = service.clone();
        let simulator = model.workspace.add_connection(
            "PLC".to_owned(),
            SessionSpec::ModbusSlave(ModbusSlaveSpec {
                bind: "127.0.0.1".into(),
                port,
                unit_id: 1,
                template: None,
                registers: 200,
                ..ModbusSlaveSpec::default()
            }),
        );
        model.connect(simulator, cx);
    });
    let link = |tag: &str, register: u16| {
        format!(
            "voltrus-tools://open?v=1&protocol=modbus&endpoint=127.0.0.1:{port}&unit=1\
             &address=holding:{register}&tag={tag}&type=AI&eu=%25&lo=0&hi=100&project=p1&point=x\
             &report=http%3A%2F%2Flocalhost%3A8977%2Fapi%2Fv1%2Flive%2Freadings"
        )
    };
    let apply = |cx: &mut VisualTestContext, link: String| {
        cx.update(|window, cx| model.update(cx, |model, cx| model.apply_link(&link, window, cx)));
        cx.run_until_parked();
    };
    apply(cx, link("LT-1101", 100));
    click(cx, "editor-save".to_owned());
    let connection = model.read_with(cx, |model, _| model.checks.entries[0].connection);
    wait(cx, "the point is read", |cx| {
        model.read_with(cx, |model, _| {
            let live = &model.live[&connection];
            live.state == SessionState::Connected && live.selected.is_some()
        })
    });
    let phase = |cx: &mut VisualTestContext| {
        model.read_with(cx, |model, _| {
            model.checks.entries[0]
                .check
                .as_ref()
                .expect("it can be checked")
                .phase
                .clone()
        })
    };

    // Not connected: the card shows the code the page has to show, and nothing is taken.
    click(cx, "live-check-start".to_owned());
    wait(cx, "the code is shown", |cx| {
        model.read_with(cx, |model, _| model.checks.pairing.is_some())
    });
    bounds(cx, "live-check-code".to_owned());
    assert_eq!(phase(cx), Phase::Ready);

    // The user connected it in the browser; the next look finds it and the check starts.
    *service.id.lock().expect("lock") = Some("dev_1".into());
    model.update(cx, |model, cx| {
        model.checks.pairing = None;
        model.start_live_check("p1", "LT-1101", cx);
    });
    wait(cx, "the check starts", |cx| phase(cx) == Phase::Running);

    let taken = |cx: &mut VisualTestContext| {
        model.read_with(cx, |model, _| {
            let check = model.checks.entries[0].check.as_ref().expect("a check");
            check
                .steps
                .iter()
                .filter(|step| step.taken.is_some())
                .count()
        })
    };
    // Zero is what the register holds already.
    wait(cx, "0 % is taken", |cx| taken(cx) == 1);
    wait(cx, "0 % is sent", |_| {
        service.posted.lock().expect("lock").len() == 1
    });
    // No internet: the values are taken and kept.
    service.down.store(true, Ordering::Relaxed);
    for (count, value) in [(2, "50"), (3, "100")] {
        cx.update(|window, cx| {
            model.update(cx, |model, cx| {
                model
                    .write_input
                    .update(cx, |input, cx| input.set_text(value, cx));
                model.write_selected(window, cx);
            });
        });
        wait(cx, value, |cx| taken(cx) == count);
    }
    assert_eq!(phase(cx), Phase::Running, "the server has not answered");
    service.down.store(false, Ordering::Relaxed);
    wait(cx, "Commissioning verifies the point", |cx| {
        model.update(cx, |model, cx| model.send_readings(cx));
        phase(cx) == Phase::Verified
    });
    bounds(cx, "live-check-verified".to_owned());

    let posted = service.posted.lock().expect("lock").clone();
    let values: Vec<_> = posted
        .iter()
        .map(|reading| reading["value"].clone())
        .collect();
    assert_eq!(values, [0.0, 50.0, 100.0]);
    let last = &posted[2];
    assert_eq!(last["point"], "LT-1101");
    assert_eq!(last["device"], "dev_1");
    assert_eq!(last["raw"]["area"], "holding");
    assert_eq!(last["raw"]["address"], 100);
    assert_eq!(last["raw"]["registers"], serde_json::json!([100]));
    let source = last["source"].as_str().expect("a source");
    assert!(
        source.contains(&format!("modbus 127.0.0.1:{port} unit 1")),
        "{source}"
    );

    // The next point of the device joins its connection, once the user agrees.
    let saved = model.read_with(cx, |model, _| model.workspace.connections.len());
    apply(cx, link("LT-1102", 102));
    click(cx, "editor-save".to_owned());
    wait(cx, "both points are read", |cx| {
        model.read_with(cx, |model, _| model.live[&connection].points.len() == 2)
    });
    model.read_with(cx, |model, _| {
        assert_eq!(model.workspace.connections.len(), saved);
        assert_eq!(model.checks.entries[1].connection, connection);
    });
    // Opened again, it is there already: no editor.
    apply(cx, link("LT-1101", 100));
    model.read_with(cx, |model, _| {
        assert!(matches!(model.overlay, crate::model::Overlay::None));
        assert_eq!(model.live[&connection].selected, Some(0));
    });
}

/// Signed readings go to Commissioning only: a link that names another server gets no check.
#[gpui::test]
fn a_link_to_another_server_gets_no_live_check(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    let link = "voltrus-tools://open?v=1&protocol=modbus&endpoint=127.0.0.1:1&address=holding:1\
        &tag=LT-1&type=AI&lo=0&hi=100&project=p1&point=x\
        &report=https%3A%2F%2Fevil.example%2Fapi%2Fv1%2Flive%2Freadings";
    cx.update(|window, cx| model.update(cx, |model, cx| model.apply_link(link, window, cx)));
    click(cx, "editor-save".to_owned());
    model.read_with(cx, |model, _| assert!(model.checks.entries.is_empty()));
}

/// Links of other actions or schemes, and malformed Commissioning links, change nothing.
#[gpui::test]
fn hostile_links_change_nothing(cx: &mut TestAppContext) {
    use crate::model::Overlay;

    let (model, cx) = open(cx);
    let saved = model.read_with(cx, |model, _| model.workspace.connections.len());
    for link in [
        "voltrus-tools://delete?all=1",
        "voltrus-tools://connect?code=c&state=s",
        "voltrus-tools://open?project=p&point=x&protocol=modbus&endpoint=a;rm%20-rf",
        "voltrus-tools://open?project=p&point=x&protocol=modbus&endpoint=10.0.0.1:99999",
        "voltrus-tools://open?v=9&project=p&point=x",
        "voltrus-voltrus-tools://settings?reset=1",
    ] {
        cx.update(|window, cx| model.update(cx, |model, cx| model.apply_link(link, window, cx)));
        cx.run_until_parked();
        model.read_with(cx, |model, _| {
            assert!(matches!(model.overlay, Overlay::None), "{link}");
            assert_eq!(model.workspace.connections.len(), saved, "{link}");
        });
    }
}

/// The register library: Community searches and previews a map, adding it asks for Pro; with
/// Pro, "Add as connection" fills the new Modbus connection's form from the map.
#[gpui::test]
fn the_register_library_previews_for_everyone_and_adds_with_pro(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    community(&model, cx);
    cx.update(|window, cx| {
        model.update(cx, |model, cx| model.open_register_library(window, cx));
    });
    cx.run_until_parked();
    let search = model
        .update(cx, |model, _| {
            model.library_panel_mut().map(|panel| panel.search.clone())
        })
        .expect("the library opens in the editor");
    type_into(cx, &search, "sdm630");
    click(cx, "library-result-0".to_owned());
    let selected = model.update(cx, |model, _| {
        model
            .library_panel_mut()
            .and_then(|panel| panel.selected.clone())
    });
    assert_eq!(selected.as_deref(), Some("eastron/sdm630"));

    click(cx, "library-add-connection".to_owned());
    assert_eq!(
        sheet(&model, cx),
        Some(Sheet::Upsell(Upsell::RegisterLibrary))
    );
    assert!(
        model.update(cx, |model, _| model.library_panel_mut().is_some()),
        "nothing is added"
    );
    dismiss(&model, cx);

    model.update(cx, |model, cx| {
        model.apply_licence(Licence::Unrestricted, cx)
    });
    dismiss(&model, cx);
    click(cx, "library-add-connection".to_owned());
    let (name, points, word_order, closed) = model.update(cx, |model, cx| {
        let editor = model.editor_mut().expect("the editor stays open");
        let closed = editor.library.is_none();
        let form = editor.master_form(cx);
        (form.name, form.blocks.len(), form.word_order, closed)
    });
    assert!(closed, "the form shows again");
    assert_eq!(name, "Eastron SDM630-Modbus V2");
    let map = vt_app_core::library::Library::bundled()
        .map("eastron/sdm630")
        .expect("bundled");
    assert_eq!(points, map.registers.len() - map.skipped());
    assert_eq!(word_order, vt_protocol::WordOrder::Big);
}

/// A DBC dropped on the window: the review opens, Community included (structured imports are
/// free), and Apply saves a CAN client with the file, opened in a tab and not connected.
#[gpui::test]
fn a_dropped_dbc_becomes_a_connection(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    community(&model, cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("toyota_prius_2010_pt.dbc");
    std::fs::write(
        &path,
        include_bytes!("../../vt-assist/tests/golden/toyota_prius_2010_pt.dbc"),
    )
    .expect("fixture");
    cx.update(|window, cx| {
        model.update(cx, |model, cx| model.import_paths(&[path], window, cx));
    });
    cx.run_until_parked();
    let selected = model.read_with(cx, |model, _| {
        model
            .assistant
            .reviewed()
            .map(|proposal| proposal.selected().count())
    });
    // The connection and its 78 signals.
    assert_eq!(selected, Some(79));
    cx.update(|window, cx| {
        model.update(cx, |model, cx| model.apply_review(window, cx));
    });
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        assert!(model.assistant.review.is_none());
        assert!(model.assistant.proposals.is_empty());
        let saved = &model.workspace.connections;
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].name, "toyota_prius_2010_pt");
        assert!(matches!(
            &saved[0].spec,
            vt_protocol::SessionSpec::CanClient(spec) if spec.dbc.name() == "toyota_prius_2010_pt.dbc"
        ));
        assert!(!model.is_running(saved[0].id));
        assert!(model.workspace.active_tab().is_some());
    });
}

/// A register list without an address can't be applied: the editor's own message, nothing saved.
#[gpui::test]
fn a_register_list_needs_its_address(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.import_document(
                "power-meter-registers.csv",
                include_bytes!("../../vt-assist/tests/golden/power-meter-registers.csv"),
                window,
                cx,
            );
            model.apply_review(window, cx);
        });
    });
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        let error = model
            .assistant
            .review
            .as_ref()
            .and_then(|review| review.error.clone());
        assert!(error.is_some_and(|error| error.contains("IP address")));
        assert!(model.workspace.connections.is_empty());
    });
}

/// An assistant action that writes through the inspector's own path: nothing reaches the device,
/// the write waits in the confirmation sheet, the model path can't release it, and the user's
/// click sends it once, as shown. Every step is in the session's log.
#[gpui::test]
fn assistant_writes_wait_for_the_users_click(cx: &mut TestAppContext) {
    use vt_assist::gate::{CallId, ConfirmError};

    let (model, cx) = open(cx);
    let client = model
        .update(cx, |model, cx| model.start_demo_plant(cx))
        .map(|(client, _)| client)
        .expect("the demo plant starts");
    // The client lists its points as soon as it opens, before it has reached
    // the simulator (which may not be listening yet: then it retries after a
    // back-off). A write sent meanwhile is answered "Not connected", so wait
    // for the link the write needs.
    wait(cx, "the client connects to the simulator", |cx| {
        model.read_with(cx, |model, _| {
            model.live.get(&client).is_some_and(|live| {
                live.state == SessionState::Connected
                    && live.points.iter().any(|info| info.writable)
            })
        })
    });
    let point = model.read_with(cx, |model, _| {
        model.live[&client]
            .points
            .iter()
            .find(|info| info.writable)
            .map(|info| info.id)
            .expect("a writable point")
    });
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.workspace.open(client);
            model.select_point(client, point, cx);
            model
                .write_input
                .update(cx, |input, cx| input.set_text("42", cx));
            model.act_for_assistant(
                "write_point",
                |model, window, cx| model.write_selected(window, cx),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    let id = model.read_with(cx, |model, _| {
        let pending = model.assistant.gate.pending();
        assert_eq!(pending.len(), 1);
        // A card in the assistant panel; the sheet opens from it.
        assert!(model.workspace.ui.assistant_open);
        assert!(model.assistant.transcript.iter().any(|entry| matches!(
            entry,
            crate::model::assistant::Entry::Pending { done: None, .. }
        )));
        let log = &model.live[&client].log;
        assert!(
            log.iter()
                .any(|entry| entry.message.contains("waiting for your confirmation"))
        );
        pending[0].id
    });
    // An assistant action can't release it, even with its id.
    let refused = model.read_with(cx, |model, _| {
        let _acting = model.assistant.gate.acting_for(CallId(99));
        model.assistant.gate.confirm(id, None)
    });
    assert_eq!(refused, Err(ConfirmError::AssistantActive));
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.open_confirm(id, cx);
            model.confirm_pending(
                crate::model::assistant::UserClick::from_click(&gpui::ClickEvent::default()),
                window,
                cx,
            );
        });
    });
    // The device takes the one write that was sent, from the user's click.
    wait(cx, "the device answers the write", |cx| {
        model.read_with(cx, |model, _| {
            matches!(&model.live[&client].write_result, Some((written, _)) if *written == point)
        })
    });
    model.read_with(cx, |model, _| {
        assert_eq!(
            model.live[&client].write_result,
            Some((point, Ok(()))),
            "the device takes the write"
        );
        assert!(model.assistant.gate.pending().is_empty());
        assert!(model.assistant.confirm.is_none());
        assert!(
            model.live[&client]
                .log
                .iter()
                .any(|entry| entry.message.contains("confirmed by you"))
        );
    });
}

/// The confirmation sheet shows the registers a scaled point's write sends (450 for 45.0 at
/// scale 0.1), and they follow the value typed in the sheet.
#[gpui::test]
fn the_confirmation_shows_a_scaled_points_registers(cx: &mut TestAppContext) {
    let _demo = demo_lock();
    let (model, cx) = open(cx);
    let client = model
        .update(cx, |model, cx| model.try_demo(None, cx))
        .expect("the demo starts");
    let speed = |model: &AppModel| {
        model.live.get(&client).and_then(|live| {
            live.points
                .iter()
                .find(|info| info.name == "Line 3 speed")
                .map(|info| info.id)
        })
    };
    wait(cx, "the client lists its points", |cx| {
        model.read_with(cx, |model, _| speed(model).is_some())
    });
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            let point = speed(model).expect("listed above");
            model.workspace.open(client);
            model.select_point(client, point, cx);
            model
                .write_input
                .update(cx, |input, cx| input.set_text("45.0", cx));
            model.act_for_assistant(
                "write_point",
                |model, window, cx| model.write_selected(window, cx),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        let pending = model.assistant.gate.pending();
        assert_eq!(pending.len(), 1);
        let registers = |lines: Vec<(&'static str, String)>| {
            lines
                .into_iter()
                .find(|(label, _)| *label == "Registers")
                .map(|(_, value)| value)
        };
        assert_eq!(
            registers(model.describe_pending(&pending[0])).as_deref(),
            Some("0x01C2")
        );
        assert_eq!(
            registers(model.describe_with_value(&pending[0], Some(50.0))).as_deref(),
            Some("0x01F4")
        );
        assert_eq!(
            registers(model.describe_with_value(&pending[0], None)),
            None
        );
    });
}

/// A PDF dropped without a Voltrus account opens the assistant and says what to do instead;
/// nothing is sent.
#[gpui::test]
fn a_pdf_without_an_account_says_what_to_do(cx: &mut TestAppContext) {
    use crate::model::assistant::Entry;

    let (model, cx) = open(cx);
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.import_document("manual.pdf", b"%PDF-1.7\n", window, cx);
        });
    });
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        assert!(model.workspace.ui.assistant_open);
        assert!(model.assistant.reading.is_none());
        assert!(model.assistant.transcript.iter().any(|entry| matches!(
            entry,
            Entry::Notice { text, .. } if text.contains("CSV or Excel")
        )));
    });
}

/// A chat turn service that answers with canned event streams, in order, and keeps the requests.
struct Scripted {
    answers: std::sync::Mutex<std::collections::VecDeque<String>>,
    requests: std::sync::Mutex<Vec<serde_json::Value>>,
}

impl vt_assist::chat::TurnService for Scripted {
    fn turn(&self, request: &serde_json::Value) -> Result<String, String> {
        self.requests.lock().expect("lock").push(request.clone());
        self.answers
            .lock()
            .expect("lock")
            .pop_front()
            .ok_or_else(|| "no more answers".to_owned())
    }
}

fn sse(events: &[(&str, serde_json::Value)]) -> String {
    events
        .iter()
        .map(|(name, data)| format!("event: {name}\ndata: {data}\n\n"))
        .collect()
}

/// Chat against a mocked event stream: the assistant reads points, asks for a write, and answers.
/// Tool results echo the exact call ids; the write only becomes a pending card.
#[gpui::test]
fn chat_runs_tools_through_the_gate(cx: &mut TestAppContext) {
    use serde_json::json;

    use crate::model::assistant::Entry;

    let (model, cx) = open(cx);
    let client = model
        .update(cx, |model, cx| model.start_demo_plant(cx))
        .map(|(client, _)| client)
        .expect("the demo plant starts");
    // The client lists its points as soon as it opens, before it has reached
    // the simulator (which may not be listening yet: then it retries after a
    // back-off). A write sent meanwhile is answered "Not connected", so wait
    // for the link the write needs.
    wait(cx, "the client connects to the simulator", |cx| {
        model.read_with(cx, |model, _| {
            model.live.get(&client).is_some_and(|live| {
                live.state == SessionState::Connected
                    && live.points.iter().any(|info| info.writable)
            })
        })
    });
    let point = model.read_with(cx, |model, _| {
        model.live[&client]
            .points
            .iter()
            .find(|info| info.writable)
            .map(|info| info.name.clone())
            .expect("a writable point")
    });
    let id = format!("conn-{}", client.0);
    let script = std::sync::Arc::new(Scripted {
        answers: std::sync::Mutex::new(
            [
                sse(&[
                    ("start", json!({})),
                    ("text", json!({ "delta": "Reading the inverter first." })),
                    ("tool_call", json!({ "id": "chatcmpl-tool-1", "name": "read_points", "arguments": { "id": id } })),
                    ("done", json!({ "stop_reason": "tool_use" })),
                ]),
                sse(&[
                    ("tool_call", json!({ "id": "chatcmpl-tool-2", "name": "request_write", "arguments": { "id": id, "point": point, "value": 3.5 } })),
                    ("done", json!({ "stop_reason": "tool_use" })),
                ]),
                sse(&[
                    ("text", json!({ "delta": "The write is waiting for your confirmation." })),
                    ("done", json!({ "stop_reason": "end_turn" })),
                ]),
            ]
            .into_iter()
            .collect(),
        ),
        requests: std::sync::Mutex::new(Vec::new()),
    });
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            // Agreed before: no consent card (see chat_asks_before_reading_live_values).
            model.workspace.ai_chat_consent = vt_store::ai::CHAT_CONSENT_VERSION;
            model.set_turn_service(script.clone());
            model.open_assistant(window, cx);
            let input = model.assistant.input.clone().expect("the message field");
            input.update(cx, |input, cx| {
                input.set_text("Set the power limit to 3.5", cx)
            });
            model.submit_chat(window, cx);
        });
    });
    wait(cx, "the assistant finishes", |cx| {
        model.read_with(cx, |model, _| {
            !model.assistant.thinking
                && model.assistant.transcript.iter().any(|entry| {
                    matches!(entry, Entry::Reply(text) if text.contains("waiting for your confirmation"))
                })
        })
    });
    let requests = script.requests.lock().expect("lock").clone();
    assert_eq!(requests.len(), 3);
    // No hosts in what the model sees.
    assert!(!requests[0]["app_state"].to_string().contains("127.0.0.1"));
    let second = requests[1]["messages"].as_array().expect("messages");
    assert_eq!(second[1]["tool_calls"][0]["id"], "chatcmpl-tool-1");
    assert_eq!(second[2]["tool_call_id"], "chatcmpl-tool-1");
    assert_eq!(second[2]["content"]["ok"], true);
    let third = requests[2]["messages"].as_array().expect("messages");
    assert_eq!(third[4]["tool_call_id"], "chatcmpl-tool-2");
    model.read_with(cx, |model, _| {
        // The write waits for the user; nothing was sent.
        assert_eq!(model.assistant.gate.pending().len(), 1);
        assert!(
            model
                .assistant
                .transcript
                .iter()
                .any(|entry| matches!(entry, Entry::Pending { done: None, .. }))
        );
        assert!(
            model
                .assistant
                .transcript
                .iter()
                .any(|entry| matches!(entry, Entry::Tool { ok: true, .. }))
        );
    });
}

/// The first read of live values waits for the chat consent card. "Not now" refuses the read
/// (the chat goes on and answers), "Allow" is remembered and lets the next read through, and
/// Settings › Privacy takes it back.
#[gpui::test]
fn chat_asks_before_reading_live_values(cx: &mut TestAppContext) {
    use serde_json::json;

    use crate::model::assistant::{AiWork, Entry, LIVE_DATA_REFUSED};

    let (model, cx) = open(cx);
    let client = model
        .update(cx, |model, cx| model.start_demo_plant(cx))
        .map(|(client, _)| client)
        .expect("the demo plant starts");
    let id = format!("conn-{}", client.0);
    let read = |call: &str| {
        sse(&[
            ("start", json!({})),
            (
                "tool_call",
                json!({ "id": call, "name": "read_points", "arguments": { "id": id } }),
            ),
            ("done", json!({ "stop_reason": "tool_use" })),
        ])
    };
    let answer = |text: &str| {
        sse(&[
            ("text", json!({ "delta": text })),
            ("done", json!({ "stop_reason": "end_turn" })),
        ])
    };
    let script = std::sync::Arc::new(Scripted {
        answers: std::sync::Mutex::new(
            [
                read("t1"),
                answer("No values, then."),
                read("t2"),
                answer("Read them."),
            ]
            .into_iter()
            .collect(),
        ),
        requests: std::sync::Mutex::new(Vec::new()),
    });
    let ask = |cx: &mut VisualTestContext, text: &str| {
        let text = text.to_owned();
        let script = script.clone();
        cx.update(|window, cx| {
            model.update(cx, |model, cx| {
                model.set_turn_service(script);
                model.open_assistant(window, cx);
                let input = model.assistant.input.clone().expect("the message field");
                input.update(cx, |input, cx| input.set_text(&text, cx));
                model.submit_chat(window, cx);
            });
        });
    };
    let card_shown = |cx: &mut VisualTestContext| {
        model.read_with(cx, |model, _| {
            !model.assistant.thinking
                && model.assistant.transcript.iter().any(|entry| {
                    matches!(
                        entry,
                        Entry::Consent {
                            what: AiWork::LiveData,
                            ..
                        }
                    )
                })
        })
    };

    ask(cx, "What is the inverter doing?");
    wait(cx, "the consent card", card_shown);
    // Nothing was read or sent back yet: one request so far.
    assert_eq!(script.requests.lock().expect("lock").len(), 1);
    model.read_with(cx, |model, _| {
        assert!(model.assistant.pending_chat.is_some())
    });

    cx.update(|window, cx| model.update(cx, |model, cx| model.decline_live_data(window, cx)));
    wait(cx, "the answer without values", |cx| {
        model.read_with(cx, |model, _| {
            !model.assistant.thinking
                && model
                    .assistant
                    .transcript
                    .iter()
                    .any(|entry| matches!(entry, Entry::Reply(text) if text == "No values, then."))
        })
    });
    let requests = script.requests.lock().expect("lock").clone();
    let refused = &requests[1]["messages"].as_array().expect("messages")[2];
    assert_eq!(refused["tool_call_id"], "t1");
    assert_eq!(refused["content"]["ok"], false);
    assert_eq!(refused["content"]["error"], LIVE_DATA_REFUSED);
    model.read_with(cx, |model, _| {
        assert_eq!(model.workspace.ai_chat_consent, 0, "Not now is not saved");
        assert!(!card_shown_in(model));
    });

    // Settings › Privacy turns it on: the next read goes through without a card.
    model.update(cx, |model, cx| model.set_chat_consent(true, cx));
    ask(cx, "And now?");
    wait(cx, "the answer with values", |cx| {
        model.read_with(cx, |model, _| {
            !model.assistant.thinking
                && model
                    .assistant
                    .transcript
                    .iter()
                    .any(|entry| matches!(entry, Entry::Reply(text) if text == "Read them."))
        })
    });
    let requests = script.requests.lock().expect("lock").clone();
    let messages = requests[3]["messages"].as_array().expect("messages");
    let result = messages.last().expect("the read's result");
    assert_eq!(result["tool_call_id"], "t2");
    assert_ne!(result["content"]["error"], LIVE_DATA_REFUSED);
    model.read_with(cx, |model, _| assert!(!card_shown_in(model)));

    // Taken back: asked again next time.
    model.update(cx, |model, cx| model.set_chat_consent(false, cx));
    model.read_with(cx, |model, _| {
        assert_eq!(model.workspace.ai_chat_consent, 0);
        assert!(!model.assistant.chat_declined);
    });
}

fn card_shown_in(model: &AppModel) -> bool {
    use crate::model::assistant::{AiWork, Entry};
    model.assistant.transcript.iter().any(|entry| {
        matches!(
            entry,
            Entry::Consent {
                what: AiWork::LiveData,
                ..
            }
        )
    })
}

/// Settings ▸ Sync off: asks about the copies on the account only when there are some; "Remove
/// from account" queues their delete and keeps the connections here; "Keep" changes nothing.
#[gpui::test]
fn sync_off_asks_about_the_copies_on_the_account(cx: &mut TestAppContext) {
    use vt_app_core::cloud::CloudLink;
    use vt_protocol::{ModbusMasterSpec, SessionSpec};

    let (model, cx) = open(cx);
    model.update(cx, |model, cx| {
        let plc = model.workspace.add_connection(
            "PLC",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        // Nothing on the account yet: no question.
        model.set_sync_enabled(false, cx);
        assert!(model.workspace.sync_off && !model.sync.ask_remove);
        model.set_sync_enabled(true, cx);
        assert!(!model.workspace.sync_off);

        if let Some(saved) = model.workspace.connections.iter_mut().find(|c| c.id == plc) {
            saved.cloud = Some(CloudLink {
                id: "p1".into(),
                version: 1,
                synced: 0,
                owner: true,
                can_edit: true,
                listed: true,
            });
        }
        model.set_sync_enabled(false, cx);
        assert!(model.sync.ask_remove);
        model.answer_sync_off(false, cx);
        assert!(!model.sync.ask_remove && model.workspace.cloud.deleted.is_empty());

        model.set_sync_enabled(true, cx);
        model.set_sync_enabled(false, cx);
        model.answer_sync_off(true, cx);
        assert_eq!(model.workspace.cloud.deleted, vec!["p1".to_owned()]);
        let saved = model.workspace.connection(plc).expect("still here");
        assert!(saved.cloud.is_none());
    });
}

/// "Allow" on the chat consent card runs the held read and is remembered.
#[gpui::test]
fn chat_consent_allow_runs_the_held_read(cx: &mut TestAppContext) {
    use serde_json::json;

    use crate::model::assistant::{Entry, LIVE_DATA_REFUSED};

    let (model, cx) = open(cx);
    let client = model
        .update(cx, |model, cx| model.start_demo_plant(cx))
        .map(|(client, _)| client)
        .expect("the demo plant starts");
    let id = format!("conn-{}", client.0);
    let script = std::sync::Arc::new(Scripted {
        answers: std::sync::Mutex::new(
            [
                sse(&[
                    (
                        "tool_call",
                        json!({ "id": "t1", "name": "read_points", "arguments": { "id": id } }),
                    ),
                    ("done", json!({ "stop_reason": "tool_use" })),
                ]),
                sse(&[
                    ("text", json!({ "delta": "Done." })),
                    ("done", json!({ "stop_reason": "end_turn" })),
                ]),
            ]
            .into_iter()
            .collect(),
        ),
        requests: std::sync::Mutex::new(Vec::new()),
    });
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.set_turn_service(script.clone());
            model.open_assistant(window, cx);
            let input = model.assistant.input.clone().expect("the message field");
            input.update(cx, |input, cx| input.set_text("Read the inverter", cx));
            model.submit_chat(window, cx);
        });
    });
    wait(cx, "the consent card", |cx| {
        model.read_with(cx, |model, _| {
            !model.assistant.thinking && card_shown_in(model)
        })
    });
    cx.update(|window, cx| model.update(cx, |model, cx| model.allow_live_data(window, cx)));
    wait(cx, "the answer", |cx| {
        model.read_with(cx, |model, _| {
            !model.assistant.thinking
                && model
                    .assistant
                    .transcript
                    .iter()
                    .any(|entry| matches!(entry, Entry::Reply(text) if text == "Done."))
        })
    });
    let requests = script.requests.lock().expect("lock").clone();
    let result = &requests[1]["messages"].as_array().expect("messages")[2];
    assert_eq!(result["tool_call_id"], "t1");
    assert_ne!(result["content"]["error"], LIVE_DATA_REFUSED);
    model.read_with(cx, |model, _| {
        assert_eq!(
            model.workspace.ai_chat_consent,
            vt_store::ai::CHAT_CONSENT_VERSION
        );
        assert!(!card_shown_in(model) && model.assistant.pending_chat.is_none());
    });
}

/// A chat turn service that streams its pieces one by one; it waits for the test before the rest
/// and then fails as a broken connection would.
struct Trickle {
    first: String,
    rest: String,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    fail: Option<String>,
}

impl vt_assist::chat::TurnService for Trickle {
    fn turn(&self, _request: &serde_json::Value) -> Result<String, String> {
        Err("streams only".into())
    }

    fn turn_stream(
        &self,
        _request: &serde_json::Value,
        chunk: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        if !chunk(&self.first) {
            return Ok(());
        }
        let _ = self
            .release
            .lock()
            .expect("lock")
            .recv_timeout(Duration::from_secs(10));
        if !chunk(&self.rest) {
            return Ok(());
        }
        self.fail.clone().map_or(Ok(()), Err)
    }
}

fn trickle_chat(
    cx: &mut VisualTestContext,
    model: &Entity<AppModel>,
    service: std::sync::Arc<Trickle>,
) {
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.set_turn_service(service);
            model.open_assistant(window, cx);
            let input = model.assistant.input.clone().expect("the message field");
            input.update(cx, |input, cx| input.set_text("Open the meter", cx));
            model.submit_chat(window, cx);
        });
    });
}

/// The answer shows while it streams; a stream that breaks keeps what arrived, says why, and runs
/// none of the tool calls that came before the break.
#[gpui::test]
fn a_streamed_answer_shows_as_it_arrives_and_a_broken_one_runs_nothing(cx: &mut TestAppContext) {
    use serde_json::json;

    use crate::model::assistant::Entry;

    let (model, cx) = open(cx);
    let (release, released) = std::sync::mpsc::channel();
    let service = std::sync::Arc::new(Trickle {
        first: sse(&[
            ("start", json!({})),
            ("text", json!({ "delta": "Opening the meter" })),
        ]),
        rest: sse(&[
            ("text", json!({ "delta": " now." })),
            (
                "tool_call",
                json!({ "id": "t1", "name": "list_connections", "arguments": {} }),
            ),
        ]),
        release: std::sync::Mutex::new(released),
        fail: Some("The connection broke.".into()),
    });
    trickle_chat(cx, &model, service);
    wait(cx, "the first words show while the turn runs", |cx| {
        model.read_with(cx, |model, _| {
            model.assistant.thinking
                && model.assistant.streaming.is_some()
                && model
                    .assistant
                    .transcript
                    .iter()
                    .any(|entry| matches!(entry, Entry::Reply(text) if text == "Opening the meter"))
        })
    });
    release.send(()).expect("release");
    wait(cx, "the turn ends", |cx| {
        model.read_with(cx, |model, _| !model.assistant.thinking)
    });
    model.read_with(cx, |model, _| {
        let transcript = &model.assistant.transcript;
        assert!(
            transcript
                .iter()
                .any(|entry| matches!(entry, Entry::Reply(text) if text == "Opening the meter now."))
        );
        assert!(transcript.iter().any(
            |entry| matches!(entry, Entry::Notice { text, .. } if text.contains("The connection broke."))
        ));
        // The call before the break never ran.
        assert!(!transcript.iter().any(|entry| matches!(entry, Entry::Tool { .. })));
        assert!(model.assistant.streaming.is_none());
        assert!(matches!(
            model.assistant.conversation.turns.last(),
            Some(vt_assist::conversation::Turn::Assistant { calls, .. }) if calls.is_empty()
        ));
    });
}

/// Stop ends the turn at once: what arrived stays, nothing more is read or run.
#[gpui::test]
fn stop_keeps_what_arrived(cx: &mut TestAppContext) {
    use serde_json::json;

    use crate::model::assistant::{Entry, STOPPED};

    let (model, cx) = open(cx);
    let (release, released) = std::sync::mpsc::channel();
    let service = std::sync::Arc::new(Trickle {
        first: sse(&[("text", json!({ "delta": "Half an" }))]),
        rest: sse(&[
            ("text", json!({ "delta": " answer" })),
            (
                "tool_call",
                json!({ "id": "t1", "name": "list_connections", "arguments": {} }),
            ),
            ("done", json!({ "stop_reason": "tool_use" })),
        ]),
        release: std::sync::Mutex::new(released),
        fail: None,
    });
    trickle_chat(cx, &model, service);
    wait(cx, "the first words show", |cx| {
        model.read_with(cx, |model, _| model.assistant.streaming.is_some())
    });
    model.update(cx, |model, cx| model.stop_turn(cx));
    wait(cx, "the turn stops", |cx| {
        model.read_with(cx, |model, _| !model.assistant.thinking)
    });
    let _ = release.send(());
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        let transcript = &model.assistant.transcript;
        assert!(
            transcript
                .iter()
                .any(|entry| matches!(entry, Entry::Reply(text) if text == "Half an"))
        );
        assert!(
            transcript
                .iter()
                .any(|entry| matches!(entry, Entry::Notice { text, .. } if text == STOPPED))
        );
        assert!(
            !transcript
                .iter()
                .any(|entry| matches!(entry, Entry::Tool { .. }))
        );
    });
}

/// A register list with headers Tools doesn't know: without an account nothing is sent; with a
/// mapping remembered for that header, the mapping shows for review and is used without asking
/// anyone.
#[gpui::test]
fn unknown_columns_use_a_remembered_mapping_or_say_what_to_do(cx: &mut TestAppContext) {
    use crate::model::assistant::Entry;

    const LIST: &[u8] =
        b"Nr.;Bezeichnung;Datentyp;Einheit\n30001;Spannung L1;FLOAT;V\n30003;Spannung L2;FLOAT;V\n";
    let (model, cx) = open(cx);
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.import_document("liste.csv", LIST, window, cx);
        });
    });
    model.read_with(cx, |model, _| {
        assert!(model.assistant.reading.is_none());
        assert!(model.assistant.transcript.iter().any(|entry| matches!(
            entry,
            Entry::Notice { text, .. } if text.contains("Voltrus account")
        )));
    });

    let table = vt_assist::parse::table::unmapped(vt_assist::DocKind::Csv, LIST)
        .expect("reads")
        .expect("a table");
    let answer = serde_json::json!({
        "columns": { "address": 0, "name": 1, "type": 2, "unit": 3 },
        "numbering": "one_based", "word_order": "unknown", "notes": ""
    });
    let mapping = vt_assist::parse::table::AiMapping::from_answer(&answer, table.header.len())
        .expect("a mapping");
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.remember_columns(table.signature(), Some(mapping));
            model.import_document("liste-2.csv", LIST, window, cx);
        });
    });
    let id = model.read_with(cx, |model, _| {
        model
            .assistant
            .transcript
            .iter()
            .find_map(|entry| match entry {
                Entry::ColumnMap { id, done: None, .. } => Some(*id),
                _ => None,
            })
            .expect("a mapping card")
    });
    model.read_with(cx, |model, _| {
        assert!(model.column_review(id).expect("the review").remembered);
        assert!(model.assistant.pending_ai.is_none());
    });
    cx.update(|window, cx| {
        model.update(cx, |model, cx| model.use_column_map(id, window, cx));
    });
    model.read_with(cx, |model, _| {
        let proposal = model.assistant.reviewed().expect("the review sheet");
        assert_eq!(proposal.tally().selected, 3);
        assert!(model.column_review(id).is_none());
    });
}

/// A signed-in account whose free AI imports are used, in a copy that buys
/// through the App Store (a preview, so nothing is bought), with StoreKit's
/// AI Plus prices.
fn ai_plus_buyer(model: &Entity<AppModel>, ai_plus: bool, cx: &mut VisualTestContext) {
    model.update(cx, |model, cx| {
        let user = vt_store::account::AccountState {
            email: "you@example.com".to_owned(),
            ..Default::default()
        };
        model.licensing.preview_cloud(user, true);
        model.licensing.prices.ai_plus_monthly = Some("$9.99".to_owned());
        model.licensing.prices.ai_plus_yearly = Some("$99.99".to_owned());
        model.assistant.status = Some(vt_store::ai::AiStatus {
            enabled: true,
            plan_mode: Some("addon".to_owned()),
            ai_plus,
            free_left: Some(0),
            free_limit: Some(3),
            capacity: true,
            ..Default::default()
        });
        cx.notify();
    });
    cx.run_until_parked();
}

/// The assistant offers AI Plus where it can't run: its button opens the AI
/// Plus sheet with the App Store's plans, Restore and the renewal terms;
/// buying in a preview buys nothing; with AI Plus on, the sheet says so and
/// only closes.
#[gpui::test]
fn the_assistant_offers_ai_plus_with_app_store_plans(cx: &mut TestAppContext) {
    use crate::model::assistant::AssistantPlan;

    let (model, cx) = open(cx);
    ai_plus_buyer(&model, false, cx);
    cx.update(|window, cx| {
        model.update(cx, |model, cx| model.open_assistant(window, cx));
    });
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        assert_eq!(model.assistant_plan(), AssistantPlan::Upsell);
        let offer = model
            .assistant_plan()
            .offer(model.ai_gating())
            .expect("an offer");
        assert!(offer.contains("AI Plus"), "{offer}");
        assert!(!offer.contains("coming soon"), "{offer}");
    });
    click(cx, "assistant-offer".into());
    assert_eq!(sheet(&model, cx), Some(Sheet::AiPlus));
    bounds(cx, "ai-plus-body".into());
    bounds(cx, "ai-plus-monthly".into());
    bounds(cx, "ai-plus-restore".into());
    model.read_with(cx, |model, _| {
        assert_eq!(
            crate::views::ai_plus_prices(model),
            (
                Some("$9.99/month".to_owned()),
                Some("$99.99/year".to_owned())
            )
        );
    });

    click(cx, "ai-plus-yearly".into());
    model.read_with(cx, |model, _| {
        let (notice, failed) = model.licensing.notice.clone().expect("a notice");
        assert!(notice.contains("preview"), "{notice}");
        assert!(!failed);
    });

    ai_plus_buyer(&model, true, cx);
    cx.update(|window, _| window.refresh());
    model.read_with(cx, |model, _| {
        assert!(model.ai_plus_active());
        assert_eq!(
            crate::views::ai_plus_text(model).0.as_ref(),
            "AI Plus is active"
        );
    });
    click(cx, "ai-plus-done".into());
    assert_eq!(sheet(&model, cx), None);
}

/// Settings has an AI Plus row that opens the AI Plus sheet.
#[gpui::test]
fn settings_open_ai_plus(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    ai_plus_buyer(&model, false, cx);
    model.update(cx, |model, cx| {
        model.open_licence_sheet(Sheet::Settings, cx)
    });
    click(cx, "settings-ai-plus-open".into());
    assert_eq!(sheet(&model, cx), Some(Sheet::AiPlus));
}

/// The active tab is a folder tab: it stands on the strip's bottom edge, over
/// the strip's line, so it joins the page below. The others stand on the same
/// edge, and the line runs along the whole strip under them.
#[gpui::test]
fn the_active_tab_joins_the_page(cx: &mut TestAppContext) {
    use vt_app_core::Axis;
    use vt_protocol::{ModbusMasterSpec, SessionSpec};

    let (model, cx) = open(cx);
    let (first, second) = model.update(cx, |model, cx| {
        let mut open = |name: &str| {
            let connection = model
                .workspace
                .add_connection(name, SessionSpec::ModbusMaster(ModbusMasterSpec::default()));
            model.open_connection(connection, cx);
            model.workspace.active_tab.expect("a tab")
        };
        let first = open("Line 1 PLC");
        let second = open("Boiler meter");
        // Split panes share their tab's strip.
        let third = model.workspace.add_connection(
            "Line 2 PLC",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        model
            .workspace
            .split(third, Axis::Horizontal, PaneView::Points);
        model.select_tab(first, cx);
        (first, second)
    });

    let strip = bounds(cx, "tab-strip-line".into());
    let active = bounds(cx, format!("tab-{}", first.0));
    let other = bounds(cx, format!("tab-{}", second.0));
    assert_eq!(
        active.bottom(),
        strip.bottom(),
        "the active tab reaches the strip's bottom edge"
    );
    assert!(
        active.top() < strip.top(),
        "and covers the line under it: {active:?} over {strip:?}"
    );
    assert_eq!(
        other.bottom(),
        strip.bottom(),
        "the tabs share one baseline"
    );
    assert!(
        strip.left() <= active.left() && strip.right() >= other.right(),
        "the line runs along the whole strip"
    );

    // Selecting the other tab moves the roof.
    click(cx, format!("tab-{}", second.0));
    assert_eq!(
        model.read_with(cx, |model, _| model.workspace.active_tab),
        Some(second)
    );
}

/// More tabs than the window has room for: the active tab is always scrolled into view, however it
/// became active, and two buttons reach the others. They go when every tab fits.
#[gpui::test]
fn the_tab_strip_scrolls_to_the_active_tab(cx: &mut TestAppContext) {
    use vt_app_core::{Axis, TabId};
    use vt_protocol::{ModbusMasterSpec, SessionSpec};

    fn check(cx: &mut VisualTestContext, tab: TabId, what: &str) {
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        let strip = bounds(cx, "tab-strip".into());
        let tab = bounds(cx, format!("tab-{}", tab.0));
        let slack = gpui::px(0.5);
        assert!(
            tab.left() >= strip.left() - slack && tab.right() <= strip.right() + slack,
            "{what}: the tab is at {tab:?}, the strip at {strip:?}"
        );
    }

    let (model, cx) = open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
    let mut tabs = Vec::new();
    for number in 1..=9 {
        // As the demos open: a client and its simulator side by side.
        let tab = model.update(cx, |model, cx| {
            let mut add = |name: String| {
                model.workspace.add_connection(
                    &name,
                    SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
                )
            };
            let client = add(format!("Line {number} PLC"));
            let simulator = add(format!("Line {number} simulator"));
            model.open_connection(client, cx);
            model
                .workspace
                .split(simulator, Axis::Horizontal, PaneView::Points);
            cx.notify();
            model.workspace.active_tab.expect("a tab")
        });
        tabs.push(tab);
        check(cx, tab, &format!("tab {number} just opened"));
    }
    let (first, last) = (tabs[0], tabs[8]);
    bounds(cx, "tabs-right".into());

    model.update(cx, |model, cx| model.cycle_tab(1, cx));
    check(cx, first, "round to the first tab");
    model.update(cx, |model, cx| model.cycle_tab(-1, cx));
    check(cx, last, "and back to the last");
    model.update(cx, |model, cx| model.select_tab(tabs[4], cx));
    check(cx, tabs[4], "a tab in the middle");
    cx.simulate_resize(gpui::size(gpui::px(960.0), gpui::px(600.0)));
    check(cx, tabs[4], "in a smaller window");

    // The buttons reach the other tabs, and the strip stays where they leave it.
    for _ in 0..9 {
        click(cx, "tabs-left".into());
    }
    check(cx, first, "scrolled to the start");
    model.update(cx, |_, cx| cx.notify());
    check(cx, first, "still there when something else changes");
    for _ in 0..9 {
        click(cx, "tabs-right".into());
    }
    check(cx, last, "scrolled to the end");
    click(cx, format!("tab-{}", last.0));
    assert_eq!(
        model.read_with(cx, |model, _| model.workspace.active_tab),
        Some(last)
    );

    for tab in &tabs[1..] {
        model.update(cx, |model, cx| model.close_tab(*tab, cx));
    }
    check(cx, first, "the only tab left");
    // The test window remembers elements it no longer draws: look at the room they took instead.
    let strip = bounds(cx, "tab-strip".into());
    let next = bounds(cx, "split-right".into());
    assert!(
        next.left() - strip.right() < gpui::px(20.0),
        "no scroll buttons when the tabs fit: {strip:?}, then {next:?}"
    );
}

/// Every entry of the palette, the new-tab picker and the theme picker is found by its own title,
/// typed as it reads.
#[gpui::test]
fn every_palette_title_finds_itself(cx: &mut TestAppContext) {
    use crate::model::palette::{self, Mode};
    use vt_protocol::{ModbusMasterSpec, SessionSpec};

    let (model, cx) = open(cx);
    model.update(cx, |model, cx| {
        let connection = model.workspace.add_connection(
            "SMT-4 / Oven (zone 2)",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        model.open_connection(connection, cx);
    });
    model.read_with(cx, |model, _| {
        for mode in [Mode::Commands, Mode::Open, Mode::Themes] {
            let all = palette::entries(model, mode, "");
            assert!(!all.is_empty());
            for entry in all {
                assert!(
                    palette::entries(model, mode, &entry.title)
                        .iter()
                        .any(|found| found.command == entry.command),
                    "“{}” does not find itself in {mode:?}",
                    entry.title
                );
            }
        }
        for title in [
            "Start the EtherNet/IP demo",
            "Start the SECS/GEM demo",
            "Start the IPC-CFX demo",
        ] {
            let found = palette::entries(model, Mode::Commands, title);
            assert_eq!(found.first().map(|entry| entry.title.as_ref()), Some(title));
        }
    });
}

/// In a split tab, the panes without focus are dimmed and the focused one is
/// not; no pane draws a focus line above its header. A click on a dimmed pane
/// goes through the dimming and focuses it. A lone pane is never dimmed.
#[gpui::test]
fn the_unfocused_pane_of_a_split_is_dimmed(cx: &mut TestAppContext) {
    use vt_app_core::Axis;
    use vt_protocol::{ModbusMasterSpec, SessionSpec};

    let dim = |pane: PaneId| format!("pane-dim-{}", pane.0);
    let dimmed = |cx: &mut VisualTestContext, pane: PaneId| {
        cx.run_until_parked();
        let selector: &'static str = Box::leak(dim(pane).into_boxed_str());
        cx.debug_bounds(selector).is_some()
    };
    let focused = |model: &Entity<AppModel>, cx: &VisualTestContext| {
        model.read_with(cx, |model, _| {
            model.workspace.active_tab().map(|tab| tab.focused)
        })
    };

    let (model, cx) = open(cx);
    let (lone, left) = model.update(cx, |model, cx| {
        let mut open = |name: &str| {
            let connection = model
                .workspace
                .add_connection(name, SessionSpec::ModbusMaster(ModbusMasterSpec::default()));
            model.open_connection(connection, cx);
            model.workspace.active_tab().expect("a tab").focused
        };
        (open("Boiler meter"), open("Line 1 PLC"))
    });

    // One pane: nothing dims it.
    bounds(cx, format!("pane-{}", left.0));
    assert!(!dimmed(cx, left), "a lone pane is not dimmed");

    let right = model.update(cx, |model, cx| {
        let connection = model.workspace.add_connection(
            "Line 2 PLC",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        let pane = model
            .workspace
            .split(connection, Axis::Horizontal, PaneView::Points)
            .expect("the split");
        cx.notify();
        pane
    });
    assert_eq!(focused(&model, cx), Some(right), "the new pane has focus");
    assert!(!dimmed(cx, right), "the focused pane is not dimmed");
    assert!(dimmed(cx, left), "the other pane is");
    let cover = bounds(cx, dim(left));
    assert_eq!(
        cover,
        bounds(cx, format!("pane-{}", left.0)),
        "over all of it"
    );
    assert!(!dimmed(cx, lone), "the other tab's pane is not touched");
    for pane in [left, right] {
        assert_eq!(
            bounds(cx, format!("pane-header-{}", pane.0)).top(),
            bounds(cx, format!("pane-{}", pane.0)).top(),
            "no focus line above the header"
        );
    }

    // A click near the dimmed pane's bottom corner, clear of its controls.
    let corner = point(cover.left() + gpui::px(6.0), cover.bottom() - gpui::px(6.0));
    cx.simulate_click(corner, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        focused(&model, cx),
        Some(left),
        "the click focuses the pane"
    );
    // gpui keeps a selector's last bounds after it goes, so the left pane's
    // cover is checked on the model; the right one's is new on screen.
    assert!(
        !model.read_with(cx, |model, _| crate::views::pane::dimmed(model, left)),
        "which is no longer dimmed"
    );
    assert!(dimmed(cx, right), "and the other one is");
}

/// Points pinned from two sessions (the demo plant's client and its simulator) share one live
/// list: the eye button in the points table pins one, the palette another. Each row shows its
/// value, quality, last change and range; a row that stops updating turns "stale since"; the
/// threshold and the list are saved with the workspace.
#[gpui::test]
fn the_watch_list_pins_points_from_any_session_and_flags_stale_ones(cx: &mut TestAppContext) {
    use crate::model::palette::{self, Command, Mode};
    use crate::views::watch::{Status, rows};

    let (model, cx) = open(cx);
    let (client, simulator) = model
        .update(cx, |model, cx| model.start_demo_plant(cx))
        .expect("the demo plant starts");
    let live = |connection: ConnectionId, cx: &VisualTestContext| {
        model.read_with(cx, |model, _| {
            model.live.get(&connection).is_some_and(|live| {
                live.state.is_live() && !live.points.is_empty() && live.last_frame_ms > 0
            })
        })
    };
    wait(cx, "both sessions report values", |cx| {
        live(client, cx) && live(simulator, cx)
    });
    // Only the client's pane stays, so its row buttons are the only ones drawn.
    let simulator_pane = pane_of(&model, simulator, cx);
    model.update(cx, |model, cx| {
        model.workspace.close_pane(simulator_pane);
        cx.notify();
    });
    assert!(!model.read_with(cx, |model, _| model.workspace.ui.watch_open));

    // The eye button of the client's first point pins it and opens the list.
    click(cx, "watch-0".into());
    let first = model.read_with(cx, |model, _| {
        assert!(model.workspace.ui.watch_open, "pinning shows the list");
        assert!(model.is_watched(client, 0));
        model.live[&client].points[0].name.clone()
    });
    // The palette pins the simulator's selected point.
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.workspace.open(simulator);
            model.select_point(simulator, 1, cx);
            let entries = palette::entries(model, Mode::Commands, "watch");
            let command = entries
                .iter()
                .map(|entry| entry.command.clone())
                .find(|command| matches!(command, Command::Watch(..)))
                .expect("the palette offers the selected point");
            assert_eq!(command, Command::Watch(simulator, 1));
            model.run(command, window, cx);
        });
    });
    cx.run_until_parked();
    wait(cx, "both rows have a value", |cx| {
        model.read_with(cx, |model, _| {
            let rows = rows(model, crate::model::watch::now());
            rows.len() == 2 && rows.iter().all(|row| row.status == Status::Live)
        })
    });
    model.read_with(cx, |model, _| {
        let rows = rows(model, crate::model::watch::now());
        assert_eq!(rows[0].connection, client);
        assert_eq!(rows[0].name, first);
        assert_eq!(rows[1].connection, simulator);
        for row in &rows {
            assert_ne!(row.value, "—", "{row:?}");
            assert_ne!(row.changed, "—", "{row:?}");
            assert_eq!(row.status_text(), "Good");
        }
    });
    bounds(cx, "watch-row-0".into());
    bounds(cx, "watch-row-1".into());

    // The threshold is one of the list's choices; a second here for the test.
    click(cx, "watch-stale-segment-0".into());
    assert_eq!(
        model.read_with(cx, |model, _| model.workspace.watch.stale_after_s),
        10
    );
    model.update(cx, |model, cx| model.set_stale_after(1, cx));

    // The simulator stops: its row and the client's (reads now fail) stop updating.
    model.update(cx, |model, cx| model.disconnect(simulator, cx));
    wait(cx, "the simulator stops", |cx| {
        model.read_with(cx, |model, _| !model.is_running(simulator))
    });
    std::thread::sleep(Duration::from_millis(1_200));
    model.update(cx, |model, cx| model.watch_tick(cx));
    wait(cx, "the simulator's row goes stale", |cx| {
        model.read_with(cx, |model, _| {
            rows(model, crate::model::watch::now())
                .iter()
                .find(|row| row.connection == simulator)
                .is_some_and(|row| matches!(row.status, Status::Stale(_)))
        })
    });
    model.read_with(cx, |model, _| {
        let rows = rows(model, crate::model::watch::now());
        let stale = rows
            .iter()
            .find(|row| row.connection == simulator)
            .expect("the simulator's row");
        let text = stale.status_text();
        assert!(text.starts_with("Stale since "), "{text}");
        assert_eq!(text.len(), "Stale since HH:MM".len(), "{text}");
    });

    // Saved with the workspace, and read back the same.
    let saved = model.read_with(cx, |model, _| {
        serde_json::to_string(&model.workspace).expect("the workspace serialises")
    });
    let back: Workspace = serde_json::from_str(&saved).expect("and reads back");
    assert_eq!(back.watch.len(), 2);
    assert_eq!(back.watch.stale_after_s, 1);
    assert!(back.ui.watch_open);

    // The row's ✕ takes it off; deleting a connection takes its rows.
    click(cx, "watch-remove-0".into());
    model.read_with(cx, |model, _| {
        assert_eq!(model.workspace.watch.len(), 1);
        assert!(!model.is_watched(client, 0));
    });
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.delete_connection(simulator, window, cx)
        });
    });
    model.read_with(cx, |model, _| {
        assert!(model.workspace.watch.is_empty());
        assert!(model.watch.tracks.is_empty());
    });
}

/// The watch list and a session's capture export to CSV and to a self-contained HTML report
/// with each point's device, address, values and times.
#[gpui::test]
fn the_watch_list_and_a_capture_export_to_csv_and_html(cx: &mut TestAppContext) {
    use crate::model::report::{Format, Source};

    let dir = tempfile::tempdir().expect("tempdir");
    let (model, cx) = open(cx);
    let (client, simulator) = model
        .update(cx, |model, cx| model.start_demo_plant(cx))
        .expect("the demo plant starts");
    wait(cx, "the client reports values", |cx| {
        model.read_with(cx, |model, _| {
            model
                .live
                .get(&client)
                .is_some_and(|live| live.state.is_live() && live.last_frame_ms > 0)
        })
    });
    model.update(cx, |model, cx| {
        model.watch_add(client, 0, cx);
        model.watch_add(simulator, 1, cx);
    });
    // A few changes to report.
    std::thread::sleep(Duration::from_millis(2_500));
    cx.run_until_parked();
    bounds(cx, "watch-export-html".into());
    bounds(cx, "watch-export-csv".into());

    let (name, address, device, endpoint) = model.read_with(cx, |model, _| {
        let info = &model.live[&client].points[0];
        let saved = model.workspace.connection(client).expect("saved");
        (
            info.name.clone(),
            info.address.clone(),
            saved.name.clone(),
            saved.spec.endpoint(),
        )
    });
    let export = |source, format, file: &str, cx: &mut VisualTestContext| {
        let path = dir.path().join(file);
        let written = model.update(cx, |model, cx| {
            model.export_report_to(source, format, &path, cx)
        });
        assert!(written, "{file} written");
        std::fs::read_to_string(&path).expect("read back")
    };

    let csv = export(Source::WatchList, Format::Csv, "watch.csv", cx);
    let mut lines = csv.lines();
    assert_eq!(
        lines.next(),
        Some("device,endpoint,protocol,point,address,unit,time_utc,time_local,value,text,quality")
    );
    let ours: Vec<&str> = lines
        .filter(|line| line.contains(&format!(",{address},")))
        .collect();
    assert!(!ours.is_empty(), "{csv}");
    assert!(ours[0].starts_with(&format!("{device},{endpoint},Modbus,{name},{address},")));
    assert!(ours.iter().all(|line| line.ends_with(",good")), "{ours:?}");

    let html = export(Source::WatchList, Format::Html, "watch.html", cx);
    for forbidden in ["http://", "https://", "<link", "<script", "@import", "url("] {
        assert!(!html.contains(forbidden), "{forbidden}");
    }
    for expected in [
        device.as_str(),
        address.as_str(),
        name.as_str(),
        "Watch list report",
        "Good",
    ] {
        assert!(html.contains(expected), "{expected}");
    }

    let capture = export(Source::Capture(client), Format::Csv, "capture.csv", cx);
    let points = model.read_with(cx, |model, _| model.live[&client].points.len());
    let rows = capture.lines().count() - 1;
    assert!(rows >= points, "{rows} rows for {points} points");
    let report = export(Source::Capture(client), Format::Html, "capture.html", cx);
    assert!(report.contains(&format!("{device} session capture")));
    assert!(report.contains("<svg class=\"chart\""));
}

/// "Try demo" works in Community: the demo line's simulators and clients start on this computer,
/// and the watch list fills with live points of every protocol. Other simulators stay Pro. A
/// second click starts the same connections again; a register page's point list replaces the
/// demo's PLC.
#[gpui::test]
fn try_demo_runs_in_community_and_fills_the_watch_list(cx: &mut TestAppContext) {
    use crate::views::watch::{Status, rows};
    let _demo = demo_lock();

    let (model, cx) = open(cx);
    community(&model, cx);
    click(cx, "welcome-try-demo".into());
    assert_eq!(sheet(&model, cx), None, "no upsell for the demo");
    let demo = model.read_with(cx, |model, _| model.demo_connections());
    assert_eq!(demo.len(), 8, "four simulators and their clients");
    model.read_with(cx, |model, _| {
        for connection in &demo {
            let saved = model.workspace.connection(*connection).expect("saved");
            assert!(saved.demo && saved.name.starts_with("Demo · "));
            assert!(
                vt_app_core::demo::on_loopback(&saved.spec),
                "{}",
                saved.name
            );
            assert!(model.is_running(*connection), "{} started", saved.name);
        }
        assert!(model.workspace.ui.watch_open);
        assert_eq!(model.workspace.tabs.len(), 4, "a tab per client");
    });
    wait(cx, "every picked point is watched and live", |cx| {
        model.read_with(cx, |model, _| {
            let rows = rows(model, crate::model::watch::now());
            rows.len() == 9 && rows.iter().all(|row| row.status == Status::Live)
        })
    });
    model.read_with(cx, |model, _| {
        let rows = rows(model, crate::model::watch::now());
        let devices: Vec<&str> = rows.iter().map(|row| row.device.as_str()).collect();
        for device in [
            "Demo · Line 3 PLC (Modbus)",
            "Demo · Plant (OPC UA)",
            "Demo · Gateway (MQTT)",
            "Demo · Packaging line (S7)",
        ] {
            assert!(devices.contains(&device), "{device} in {devices:?}");
        }
        assert_eq!(rows[0].name, "Line 3 count");
    });
    bounds(cx, "watch-row-8".into());

    // The demo's exception covers its own connections only.
    assert!(
        model
            .update(cx, |model, cx| model.start_demo_plant(cx))
            .is_none()
    );
    assert_eq!(sheet(&model, cx), Some(Sheet::Upsell(Upsell::Demo)));
    dismiss(&model, cx);

    // Again: the same connections, started again, nothing added.
    model.update(cx, |model, cx| model.try_demo(None, cx));
    assert_eq!(
        model.read_with(cx, |model, _| model.demo_connections()),
        demo
    );

    // A point list from the register page replaces the demo's PLC.
    let csv = "device,unit_id,name,area,offset,data_type,word_order,scale,unit\n\
               pump-skid,2,Discharge pressure,holding,10,float32,ABCD,1,bar\n\
               pump-skid,2,Flow,input,20,uint16,,0.1,m3/h\n";
    model.update(cx, |model, cx| model.try_demo(Some(csv.to_owned()), cx));
    wait(cx, "the point list's points are watched and live", |cx| {
        model.read_with(cx, |model, _| {
            rows(model, crate::model::watch::now()).iter().any(|row| {
                row.device == "Demo · Pump Skid (Modbus)"
                    && row.name == "Discharge pressure"
                    && row.status == Status::Live
            })
        })
    });
    model.read_with(cx, |model, _| {
        assert_eq!(model.demo_connections().len(), 8);
        assert!(
            !model
                .workspace
                .connections
                .iter()
                .any(|connection| connection.name.contains("Line 3 PLC")),
            "the old PLC is gone"
        );
    });
}

/// "Try demo" lists all 9 watch rows from the first frame, before any session is live: each
/// named by its device and point, and saying "Connecting…" (not "—", "Waiting" or blank) until
/// its first value. Before, a client's rows joined the list only once it listed its points.
/// Then every row turns Good, in the demo's order, under the point's own name and address.
#[gpui::test]
fn try_demo_shows_every_row_connecting_from_the_first_frame(cx: &mut TestAppContext) {
    use crate::views::watch::{Status, rows};
    let _demo = demo_lock();

    let (model, cx) = open(cx);
    community(&model, cx);
    // What "Try demo" does, checked before the app handles any session event.
    let first = model.update(cx, |model, cx| {
        model.try_demo(None, cx);
        rows(model, crate::model::watch::now())
    });
    let names: Vec<(&str, &str)> = first
        .iter()
        .map(|row| (row.device.as_str(), row.name.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("Demo · Line 3 PLC (Modbus)", "Line 3 count"),
            ("Demo · Line 3 PLC (Modbus)", "Line 3 speed"),
            ("Demo · Line 3 PLC (Modbus)", "Motor current"),
            ("Demo · Plant (OPC UA)", "Reactor › Temperature"),
            ("Demo · Plant (OPC UA)", "Reactor › Pressure"),
            ("Demo · Gateway (MQTT)", "line3/gateway/ac_power"),
            ("Demo · Gateway (MQTT)", "line3/gateway/dc_power"),
            ("Demo · Packaging line (S7)", "Good count"),
            ("Demo · Packaging line (S7)", "Line speed"),
        ],
        "{first:#?}"
    );
    for row in &first {
        assert_eq!(row.status, Status::Connecting, "{row:?}");
        assert_eq!(row.status_text(), "Connecting…");
        assert_eq!(row.value, "—", "{row:?}");
    }

    // Drawn: every row, each Connecting… or already Good.
    cx.run_until_parked();
    bounds(cx, "watch-row-8".into());
    model.read_with(cx, |model, _| {
        let rows = rows(model, crate::model::watch::now());
        assert_eq!(rows.len(), 9);
        for row in &rows {
            assert!(
                matches!(row.status, Status::Connecting | Status::Live),
                "{row:?}"
            );
        }
    });

    wait(cx, "every row is live", |cx| {
        model.read_with(cx, |model, _| {
            let rows = rows(model, crate::model::watch::now());
            assert_eq!(rows.len(), 9);
            for row in &rows {
                assert!(
                    matches!(row.status, Status::Connecting | Status::Live),
                    "only Connecting… until the first value: {row:?}"
                );
            }
            rows.iter().all(|row| row.status == Status::Live)
        })
    });
    model.read_with(cx, |model, _| {
        assert!(model.watch.pending.is_empty());
        let rows = rows(model, crate::model::watch::now());
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(
            names,
            first
                .iter()
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>()
        );
        assert!(rows.iter().all(|row| !row.address.is_empty()), "{rows:#?}");
    });
}

/// A port nothing listens on yet, for a simulator to take.
fn loopback_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .expect("a free port")
}

/// The scan sheet checks the range as it is typed: malformed and very large ranges are refused
/// before anything is sent, a range over a /24 waits for a second click, and Community gets the
/// upsell instead of a scan. Nothing here is ever scanned.
#[gpui::test]
fn the_scan_sheet_checks_the_range_before_scanning(cx: &mut TestAppContext) {
    use crate::model::Overlay;

    let (model, cx) = open(cx);
    model.update(cx, |model, cx| {
        model.apply_licence(Licence::Unrestricted, cx)
    });
    dismiss(&model, cx);
    cx.update(|window, cx| model.update(cx, |model, cx| model.open_scan(window, cx)));
    cx.run_until_parked();
    assert!(model.read_with(cx, |model, _| matches!(model.overlay, Overlay::Scan)));
    bounds(cx, "scan-sheet".into());
    let field = model.read_with(cx, |model, _| {
        model.scan.range.clone().expect("the range field")
    });
    let running = |cx: &VisualTestContext| model.read_with(cx, |model, _| model.scan.running);

    // Not an address, then a /16: refused as typed, and Scan sends nothing.
    for text in ["plc.local", "10.0.0.0/16"] {
        type_into(cx, &field, text);
        bounds(cx, "scan-range-error".into());
        click(cx, "scan-start".into());
        assert_eq!(running(cx), None, "{text} was scanned");
    }
    let error = model.read_with(cx, |model, cx| model.scan.parsed(cx).expect_err("too big"));
    assert!(error.contains("65534 addresses"), "{error}");

    // A /23 is more than a /24: the first click asks, and still sends nothing.
    type_into(cx, &field, "10.0.0.0/23");
    click(cx, "scan-start".into());
    bounds(cx, "scan-confirm".into());
    assert_eq!(running(cx), None);
    model.read_with(cx, |model, _| {
        assert_eq!(model.scan.confirm.as_deref(), Some("10.0.0.0/23"));
    });
    // Typing another range drops the question.
    type_into(cx, &field, "10.0.0.0/24");
    model.read_with(cx, |model, _| assert_eq!(model.scan.confirm, None));

    // With no protocol picked there is nothing to look for.
    for protocol in vt_protocol::ScanProtocol::ALL {
        model.update(cx, |model, cx| model.toggle_scan_protocol(protocol, cx));
    }
    model.update(cx, |model, cx| model.start_scan(cx));
    model.read_with(cx, |model, _| {
        assert_eq!(model.scan.running, None);
        assert!(
            model
                .scan
                .error
                .as_deref()
                .is_some_and(|error| error.contains("at least one"))
        );
    });
    click(cx, "scan-protocol-s7".into());
    model.read_with(cx, |model, _| {
        assert_eq!(model.scan.protocols, [vt_protocol::ScanProtocol::S7]);
    });

    // Community: the scan is Pro, so Scan opens the upsell and sends nothing.
    community(&model, cx);
    cx.update(|window, cx| model.update(cx, |model, cx| model.open_scan(window, cx)));
    type_into(cx, &field, "127.0.0.1");
    click(cx, "scan-start".into());
    assert_eq!(running(cx), None);
    assert_eq!(sheet(&model, cx), Some(Sheet::Upsell(Upsell::NetworkScan)));
}

/// A scan of this computer lists the app's own simulators with their protocol, address and
/// identity, and a row opens the new-connection editor filled in for it: nothing is saved or
/// connected until Save and connect.
#[gpui::test]
fn a_loopback_scan_lists_the_simulators_and_a_row_fills_in_the_editor(cx: &mut TestAppContext) {
    use crate::model::Overlay;
    use vt_protocol::{
        MqttBrokerSpec, S7ServerSpec, ScanDetail, ScanProtocol, SessionSpec, SessionState,
    };

    let (model, cx) = open(cx);
    model.update(cx, |model, cx| {
        model.apply_licence(Licence::Unrestricted, cx)
    });
    dismiss(&model, cx);
    let (s7, mqtt) = (loopback_port(), loopback_port());
    let simulators = model.update(cx, |model, cx| {
        let plc = model.workspace.add_connection(
            "Line 3 PLC",
            SessionSpec::S7Server(S7ServerSpec {
                port: s7,
                ..S7ServerSpec::default()
            }),
        );
        let broker = model.workspace.add_connection(
            "Gateway broker",
            SessionSpec::MqttBroker(MqttBrokerSpec {
                port: mqtt,
                ..MqttBrokerSpec::default()
            }),
        );
        model.connect(plc, cx);
        model.connect(broker, cx);
        [plc, broker]
    });
    wait(cx, "both simulators listen", |cx| {
        model.read_with(cx, |model, _| {
            simulators.iter().all(|id| {
                model
                    .live
                    .get(id)
                    .is_some_and(|live| matches!(live.state, SessionState::Listening { .. }))
            })
        })
    });
    let saved = model.read_with(cx, |model, _| model.workspace.connections.len());

    cx.update(|window, cx| model.update(cx, |model, cx| model.open_scan(window, cx)));
    let field = model.read_with(cx, |model, _| {
        model.scan.range.clone().expect("the range field")
    });
    type_into(cx, &field, "localhost");
    // The fastest pace keeps the test short; still only this computer.
    model.update(cx, |model, cx| model.set_scan_rate(100, cx));
    click(cx, "scan-start".into());
    // On a fast machine the loopback scan can finish before the next check, so wait for its
    // results rather than asserting that it is still running.
    wait(cx, "the scan finishes with results", |cx| {
        model.read_with(cx, |model, _| {
            model.scan.running.is_none() && !model.scan.hits.is_empty()
        })
    });

    let hits = model.read_with(cx, |model, _| model.scan.hits.clone());
    let plc = hits
        .iter()
        .position(|hit| hit.protocol() == ScanProtocol::S7 && hit.port == s7)
        .unwrap_or_else(|| panic!("the S7 simulator was not found: {hits:#?}"));
    assert_eq!(hits[plc].address, "127.0.0.1");
    assert!(matches!(hits[plc].detail, ScanDetail::S7 { rack: 0, .. }));
    assert!(!hits[plc].identity().is_empty());
    assert!(
        hits.iter()
            .any(|hit| hit.protocol() == ScanProtocol::Mqtt && hit.port == mqtt),
        "the broker was not found: {hits:#?}"
    );
    model.read_with(cx, |model, _| {
        let (done, total) = model.scan.progress;
        assert!(total > 0 && done == total, "{done} of {total}");
    });

    // The PLC's row: the S7 editor, filled in, not saved.
    click(cx, format!("scan-hit-{plc}"));
    model.read_with(cx, |model, cx| {
        let Overlay::Editor(editor) = &model.overlay else {
            panic!("the row opened no editor")
        };
        assert_eq!(editor.editing, None, "a new connection, not a saved one");
        let (name, spec) = editor.build(cx).expect("the filled-in form is valid");
        assert!(name.ends_with("(127.0.0.1)"), "{name}");
        let SessionSpec::S7Client(spec) = spec else {
            panic!("{spec:?}")
        };
        assert_eq!(
            (spec.host.as_str(), spec.port, spec.rack),
            ("127.0.0.1", s7, 0)
        );
        assert_eq!(model.workspace.connections.len(), saved);
    });
    // Closing the editor saves nothing; the results are still there.
    cx.update(|window, cx| model.update(cx, |model, cx| model.close_overlay(window, cx)));
    cx.update(|window, cx| model.update(cx, |model, cx| model.open_scan(window, cx)));
    bounds(cx, format!("scan-hit-{plc}"));
    model.read_with(cx, |model, _| {
        assert_eq!(model.workspace.connections.len(), saved);
    });

    // Save and connect is the user's go-ahead.
    click(cx, format!("scan-hit-{plc}"));
    click(cx, "editor-save".to_owned());
    model.read_with(cx, |model, _| {
        assert!(matches!(model.overlay, Overlay::None));
        assert_eq!(model.workspace.connections.len(), saved + 1);
        let added = model.workspace.connections.last().expect("added");
        assert!(matches!(added.spec, SessionSpec::S7Client(_)));
    });
}

/// The rows of the demo's watch list that are the scripted fault's gateway topic, and the rest.
fn fault_rows(
    model: &Entity<AppModel>,
    cx: &mut VisualTestContext,
) -> (Vec<crate::views::watch::Row>, Vec<crate::views::watch::Row>) {
    use vt_app_core::demo::{FAULT_TOPIC, picks};
    model.read_with(cx, |model, _| {
        crate::views::watch::rows(model, crate::model::watch::now())
            .into_iter()
            .partition(|row| picks(FAULT_TOPIC, &row.name))
    })
}

/// "Try demo"'s scripted fault: its banner says when the MQTT gateway stops; when it fires, the
/// gateway's topic goes quiet and only its watch list row turns "Stale since HH:MM" while every
/// other row (the gateway's other topic, Modbus, OPC UA, S7) stays Good. "Restore gateway" makes
/// it publish again.
#[gpui::test]
fn the_demo_fault_stales_only_the_gateway_row_and_says_it_is_scripted(cx: &mut TestAppContext) {
    use crate::model::tour::Fault;
    use crate::views::watch::Status;
    let _demo = demo_lock();

    let (model, cx) = open(cx);
    community(&model, cx);
    model.update(cx, |model, cx| {
        model.demo_fault.after_ms = 2_000;
        model.set_stale_after(5, cx);
    });
    click(cx, "welcome-try-demo".into());
    wait(cx, "every picked point is watched and live", |cx| {
        let (gateway, others) = fault_rows(&model, cx);
        gateway.len() == 1
            && others.len() == 8
            && gateway
                .iter()
                .chain(&others)
                .all(|row| row.status == Status::Live)
    });
    // Before it fires, the banner says when it will.
    let armed = model.read_with(cx, |model, _| model.demo_fault_label());
    let armed = armed.expect("the banner shows");
    assert!(
        armed.starts_with("Scripted fault: the MQTT gateway stops at "),
        "{armed}"
    );
    bounds(cx, "watch-demo-fault".into());

    // The watch list's ticker fires it once its time comes.
    wait(cx, "the scripted fault fires", |cx| {
        model.update(cx, |model, cx| model.watch_tick(cx));
        model.read_with(cx, |model, _| {
            matches!(model.demo_fault.state, Fault::Fired { .. })
        })
    });
    wait(cx, "the gateway's row goes stale", |cx| {
        let (gateway, others) = fault_rows(&model, cx);
        for row in &others {
            assert_eq!(
                row.status,
                Status::Live,
                "{} {} stays live",
                row.device,
                row.name
            );
        }
        matches!(gateway[0].status, Status::Stale(_))
    });
    let (gateway, others) = fault_rows(&model, cx);
    let stale = gateway[0].status_text();
    assert!(stale.starts_with("Stale since "), "{stale}");
    assert_eq!(gateway[0].device, "Demo · Gateway (MQTT)");
    assert!(
        others
            .iter()
            .any(|row| row.device == "Demo · Gateway (MQTT)" && row.status == Status::Live),
        "the gateway's other topic keeps flowing"
    );
    let fired = model
        .read_with(cx, |model, _| model.demo_fault_label())
        .expect("the banner stays");
    assert!(
        fired.starts_with("Scripted fault: the MQTT gateway stopped at "),
        "{fired}"
    );
    // The row went stale at its last message, up to a publish before the banner's time.
    let at = model.read_with(cx, |model, _| match model.demo_fault.state {
        Fault::Fired { at_ms, .. } => at_ms,
        state => panic!("{state:?}"),
    });
    let minutes = [at, at - 2_000].map(|at| crate::views::watch::local_time(at, false));
    assert!(fired.contains(&minutes[0]), "{fired}");
    assert!(
        minutes
            .iter()
            .any(|minute| stale.ends_with(minute.as_str())),
        "{fired} / {stale}"
    );
    bounds(cx, "watch-demo-fault".into());

    // "Restore gateway": the topic flows again and the banner goes.
    click(cx, "watch-demo-fault-restore".into());
    wait(cx, "the gateway's row is live again", |cx| {
        fault_rows(&model, cx).0[0].status == Status::Live
    });
    assert_eq!(
        model.read_with(cx, |model, _| model.demo_fault_label()),
        None
    );
}

/// The scripted fault's off switch: "Turn off fault" in the banner (or ⌘K ▸ Turn off the demo's
/// scripted fault) keeps every row live past the fault's time, is saved, and holds when the
/// demo starts again; ⌘K turns it back on.
#[gpui::test]
fn the_demo_without_its_fault_keeps_every_row_live(cx: &mut TestAppContext) {
    use crate::model::palette::{self, Command, Mode};
    use crate::model::tour::Fault;
    use crate::views::watch::Status;

    let _demo = demo_lock();
    let (model, cx) = open(cx);
    community(&model, cx);
    model.update(cx, |model, cx| {
        model.demo_fault.after_ms = 1_000;
        model.set_stale_after(5, cx);
    });
    click(cx, "welcome-try-demo".into());
    // Every row: a client's rows join the list once it connects, so a check of the rows there
    // are passed before the OPC UA client was in (seen on macOS CI).
    wait(cx, "the demo's points are live", |cx| {
        let (gateway, others) = fault_rows(&model, cx);
        gateway.len() == 1
            && others.len() == 8
            && gateway
                .iter()
                .chain(&others)
                .all(|row| row.status == Status::Live)
    });
    click(cx, "watch-demo-fault-off".into());
    model.read_with(cx, |model, _| {
        assert!(model.workspace.demo_no_fault);
        assert_eq!(model.demo_fault.state, Fault::Idle);
        assert_eq!(model.demo_fault_label(), None);
    });
    // Past the fault's time and the stale threshold, nothing went quiet.
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until {
        model.update(cx, |model, cx| model.watch_tick(cx));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(100));
    }
    let (gateway, others) = fault_rows(&model, cx);
    for row in gateway.iter().chain(&others) {
        assert_eq!(row.status, Status::Live, "{} {}", row.device, row.name);
    }
    // Starting the demo again keeps it off.
    model.update(cx, |model, cx| model.try_demo(None, cx));
    assert_eq!(
        model.read_with(cx, |model, _| model.demo_fault.state),
        Fault::Idle
    );

    // ⌘K turns it back on: armed again, with its banner.
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            let command = palette::entries(model, Mode::Commands, "scripted fault")
                .iter()
                .map(|entry| entry.command.clone())
                .find(|command| matches!(command, Command::DemoFault(_)))
                .expect("the palette offers the fault");
            assert_eq!(command, Command::DemoFault(true));
            model.run(command, window, cx);
        });
    });
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        assert!(!model.workspace.demo_no_fault);
        assert!(matches!(model.demo_fault.state, Fault::Armed { .. }));
        assert!(model.demo_fault_label().is_some());
    });
    bounds(cx, "watch-demo-fault".into());
}

/// Whether `selector` is on screen after the window draws again.
fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

/// The direct download's update banner: shown for a newer version only, "What's new" and
/// "Download" open the notes and the DMG in the browser (nothing is installed), ✕ hides it.
#[cfg(not(feature = "store"))]
#[gpui::test]
fn the_update_banner_links_to_the_notes_and_the_download(cx: &mut TestAppContext) {
    use vt_store::update_check::{download_url, notes_url};

    let (model, cx) = open(cx);
    cx.run_until_parked();
    assert!(!shown(cx, "update-banner"), "no offer, no banner");

    // The same or an older version is not offered.
    for version in [env!("CARGO_PKG_VERSION"), "0.9.0"] {
        model.update(cx, |model, cx| model.show_update(Some(version.into()), cx));
        cx.run_until_parked();
        assert!(!shown(cx, "update-banner"), "{version}");
    }

    model.update(cx, |model, cx| model.show_update(Some("99.0.0".into()), cx));
    let banner = bounds(cx, "update-banner".into());
    assert!(
        banner.top() >= vt_ui::theme::TITLE_BAR_HEIGHT,
        "under the tab bar"
    );
    assert!(shown(cx, "update-banner-text"));

    click(cx, "update-whats-new".into());
    assert_eq!(cx.opened_url(), Some(notes_url("99.0.0")));
    click(cx, "update-download".into());
    assert_eq!(cx.opened_url(), Some(download_url()));
    assert!(shown(cx, "update-banner"), "the links leave it up");

    click(cx, "update-dismiss".into());
    assert_eq!(
        model.read_with(cx, |model, _| model.update.offer.clone()),
        None,
        "dismissed (gpui keeps old debug bounds, so the model says it)"
    );
}

/// The App Store Pro sheet (a preview, so nothing is bought): Yearly is selected at first; the
/// Monthly card selects Monthly, and the buy button follows it ("Monthly · $11.99/month") and
/// buys monthly; the Yearly card goes back. ← and → pick the plan too, and Enter buys the
/// selected one once the trial is over.
#[gpui::test]
fn the_pro_sheet_cards_pick_the_plan_the_buy_button_buys(cx: &mut TestAppContext) {
    use crate::model::licence::Preview;
    use crate::views::{buy_button_label, selected_plan};
    use vt_store::{PRO_MONTHLY, PRO_YEARLY};

    let (model, cx) = open(cx);
    cx.update(|_, cx| cx.bind_keys(crate::model::licence::key_bindings()));
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.preview_licence(Preview::NotStarted, window, cx);
            model.licensing.prices.monthly = Some("$11.99".to_owned());
            model.licensing.prices.yearly = Some("$99.99".to_owned());
            cx.notify();
        });
    });
    cx.run_until_parked();
    let chosen = |cx: &mut VisualTestContext| {
        model.read_with(cx, |model, _| {
            (selected_plan(model), buy_button_label(model))
        })
    };
    assert_eq!(
        chosen(cx),
        (Some(PRO_YEARLY), "Yearly · $99.99/year".to_owned())
    );

    click(cx, "licence-plan-monthly".into());
    assert_eq!(
        chosen(cx),
        (Some(PRO_MONTHLY), "Monthly · $11.99/month".to_owned())
    );
    click(cx, "licence-buy".into());
    assert_eq!(
        model.read_with(cx, |model, _| model.licensing.previewed_purchase),
        Some(PRO_MONTHLY),
        "the button buys the selected plan"
    );

    click(cx, "licence-plan-yearly".into());
    assert_eq!(
        chosen(cx),
        (Some(PRO_YEARLY), "Yearly · $99.99/year".to_owned())
    );
    click(cx, "licence-buy".into());
    assert_eq!(
        model.read_with(cx, |model, _| model.licensing.previewed_purchase),
        Some(PRO_YEARLY)
    );

    // The keyboard: ← Monthly, → Yearly.
    cx.simulate_keystrokes("left");
    assert_eq!(chosen(cx).0, Some(PRO_MONTHLY));
    cx.simulate_keystrokes("right");
    assert_eq!(chosen(cx).0, Some(PRO_YEARLY));

    // After the trial, Enter buys the selected plan (before it, Enter starts the trial).
    model.update(cx, |model, cx| model.apply_licence(Licence::Expired, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("left");
    assert_eq!(
        chosen(cx),
        (Some(PRO_MONTHLY), "Monthly · $11.99/month".to_owned())
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(
        model.read_with(cx, |model, _| model.licensing.previewed_purchase),
        Some(PRO_MONTHLY)
    );
}

/// The usage ping's first-launch notice: shown once per install under the tab bar in a build
/// that pings, recorded at once so it never comes back, "Privacy" opens the policy, "Got it"
/// hides it, and the ping waits for it.
#[gpui::test]
fn the_ping_notice_shows_once_and_links_to_the_policy(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(vt_store::ping::FILE);
    let (model, cx) = open(cx);
    model.update(cx, |model, cx| {
        model.licensing.test_ping_path(path.clone());
        model.start_ping_notice(cx);
    });
    let notice = bounds(cx, "ping-notice".into());
    assert!(
        notice.top() >= vt_ui::theme::TITLE_BAR_HEIGHT,
        "under the tab bar"
    );
    assert!(shown(cx, "ping-notice-text"));
    let state = vt_store::ping::load(&path);
    assert!(state.notice_shown, "recorded as soon as it shows");
    assert!(state.install_id.is_empty(), "nothing sent yet");

    click(cx, "ping-notice-privacy".into());
    assert_eq!(
        cx.opened_url(),
        Some(crate::model::licence::PING_PRIVACY_URL.to_owned())
    );
    assert!(shown(cx, "ping-notice"), "the link leaves it up");

    click(cx, "ping-notice-ok".into());
    assert!(!model.read_with(cx, |model, _| model.licensing.ping_notice));
    assert!(
        model.read_with(cx, |model, _| model.licensing.ping_enabled),
        "still on"
    );

    // The next launch: not again.
    model.update(cx, |model, cx| model.start_ping_notice(cx));
    assert!(!model.read_with(cx, |model, _| model.licensing.ping_notice));
}

/// The notice's "Turn off" is Settings ▸ Privacy's check box: the ping is off and its id gone.
#[gpui::test]
fn the_ping_notice_turns_the_ping_off(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(vt_store::ping::FILE);
    let (model, cx) = open(cx);
    model.update(cx, |model, cx| {
        model.licensing.test_ping_path(path.clone());
        model.start_ping_notice(cx);
    });
    click(cx, "ping-notice-off".into());
    let (enabled, notice) = model.read_with(cx, |model, _| {
        (model.licensing.ping_enabled, model.licensing.ping_notice)
    });
    assert!(!enabled && !notice);
    let state = vt_store::ping::load(&path);
    assert!(!state.enabled && state.notice_shown && state.install_id.is_empty());
}

/// A source build never pings, so it never shows the notice.
#[gpui::test]
fn no_ping_notice_in_a_source_build(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    model.update(cx, |model, cx| model.start_ping_notice(cx));
    assert!(!model.read_with(cx, |model, _| model.licensing.ping_notice));
    assert!(!shown(cx, "ping-notice"));
}

/// Turned off already (Settings, or an earlier version's check box): no notice.
#[gpui::test]
fn no_ping_notice_when_the_ping_is_off(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(vt_store::ping::FILE);
    std::fs::write(
        &path,
        r#"{"install_id":"","last_day":null,"enabled":false}"#,
    )
    .unwrap();
    let (model, cx) = open(cx);
    model.update(cx, |model, cx| {
        model.licensing.test_ping_path(path.clone());
        model.start_ping_notice(cx);
    });
    assert!(!model.read_with(cx, |model, _| model.licensing.ping_notice));
    assert!(!vt_store::ping::load(&path).notice_shown);
}

/// The launch's check answers after the window is up (from another thread, as the real check
/// does): the banner appears in the running window, with no input and no explicit redraw.
#[cfg(not(feature = "store"))]
#[gpui::test]
fn the_update_check_answer_shows_the_banner_in_the_running_window(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("update-banner").is_none());
    let (tx, rx) = async_channel::bounded(1);
    cx.update(|window, cx| {
        model.update(cx, |model, cx| model.await_update_answer(rx, window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("update-banner").is_none(), "no answer yet");

    std::thread::spawn(move || tx.send_blocking(Some("99.0.0".to_owned())))
        .join()
        .unwrap()
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        model.read_with(cx, |model, _| model.update.offer.clone()),
        Some("99.0.0".to_owned())
    );
    assert!(
        cx.debug_bounds("update-banner").is_some(),
        "drawn without any input"
    );
    assert!(cx.debug_bounds("update-banner-text").is_some());
}

/// Settings' check box turns the check off, and the banner with it.
#[cfg(not(feature = "store"))]
#[gpui::test]
fn settings_turn_the_update_check_off(cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    model.update(cx, |model, cx| {
        model.update.force = true;
        model.show_update(Some("99.0.0".into()), cx);
        model.open_licence_sheet(Sheet::Settings, cx);
    });
    click(cx, "update-check-box".into());
    let (enabled, offer) = model.read_with(cx, |model, _| {
        (model.update.enabled, model.update.offer.clone())
    });
    assert!(!enabled);
    assert_eq!(offer, None);
    // Off: a late answer shows nothing.
    model.update(cx, |model, cx| model.show_update(Some("99.0.0".into()), cx));
    assert_eq!(
        model.read_with(cx, |model, _| model.update.offer.clone()),
        None
    );
    click(cx, "update-check-box".into());
    assert!(model.read_with(cx, |model, _| model.update.enabled));
}

/// An inventory file opens in the offline viewer with no server: its tree, a node's details, and
/// the copy actions put the node's addresses on the clipboard.
#[gpui::test]
fn an_inventory_file_opens_offline_and_copies_addresses(cx: &mut TestAppContext) {
    use crate::model::Overlay;
    use crate::model::opcua_inventory::CopyWhat;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plant.csv");
    std::fs::write(
        &path,
        "node_id,node_id_nsu,browse_path,browse_path_nsu,browse_name,display_name,node_class,data_type,reference_type,access_level,access,namespace_uri,parent_node_id,depth\r\n\
         ns=3;s=Plant,nsu=urn:voltrus:plant;s=Plant,/3:Plant,/{urn:voltrus:plant}Plant,3:Plant,Plant,Object,,Organizes,,,urn:voltrus:plant,i=85,1\r\n\
         ns=3;s=Plant.Temp,nsu=urn:voltrus:plant;s=Plant.Temp,/3:Plant/3:Temp,/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Temp,3:Temp,Temp,Variable,Double,HasComponent,3,CurrentRead|CurrentWrite,urn:voltrus:plant,ns=3;s=Plant,2\r\n",
    )
    .unwrap();
    let (model, cx) = open(cx);
    dismiss(&model, cx);
    let opened = model.update(cx, |model, cx| model.open_inventory_file(&path, cx));
    assert!(opened);
    cx.run_until_parked();
    assert!(model.read_with(cx, |model, _| matches!(
        model.overlay,
        Overlay::InventoryOffline
    )));
    bounds(cx, "inventory-offline".into());
    let rows = model.read_with(cx, |model, _| {
        model.inventory.offline.as_ref().unwrap().rows().len()
    });
    assert_eq!(rows, 1, "only the first level until it is opened");
    model.update(cx, |model, cx| model.toggle_offline_node(0, cx));
    let rows = model.read_with(cx, |model, _| {
        model.inventory.offline.as_ref().unwrap().rows().len()
    });
    assert_eq!(rows, 2);

    model.update(cx, |model, cx| {
        model.select_offline_node(1, cx);
        model.copy_offline(1, CopyWhat::Nsu, cx);
    });
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(
        copied.as_deref(),
        Some("nsu=urn:voltrus:plant;s=Plant.Temp")
    );
    model.update(cx, |model, cx| {
        model.copy_offline(1, CopyWhat::BrowsePath, cx)
    });
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(
        copied.as_deref(),
        Some("/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Temp")
    );

    // A file that is not an inventory says so and opens nothing.
    let other = dir.path().join("other.csv");
    std::fs::write(&other, "a,b\r\n1,2\r\n").unwrap();
    model.update(cx, |model, _| model.inventory.offline = None);
    let opened = model.update(cx, |model, cx| {
        model.overlay = Overlay::None;
        model.open_inventory_file(&other, cx)
    });
    assert!(!opened);
    assert!(model.read_with(cx, |model, _| model.inventory.offline.is_none()));
}

/// "Enter licence key…" from the command palette opens the Pro sheet with the key field showing;
/// in licence-key builds the field takes the keyboard, so the key is typed without a click.
#[gpui::test]
fn enter_licence_key_opens_the_key_field_from_the_keyboard(cx: &mut TestAppContext) {
    use crate::model::palette::Command;

    let (model, cx) = open(cx);
    dismiss(&model, cx);
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.run(Command::EnterLicenceKey, window, cx)
        });
    });
    cx.run_until_parked();
    let (sheet, shown) = model.read_with(cx, |model, _| {
        (model.licensing.sheet, model.licensing.show_key)
    });
    assert_eq!(sheet, Some(Sheet::Unlock));
    assert!(shown);
    let paid = model.read_with(cx, |model, _| model.licensing.licence.paid());
    if model.read_with(cx, |model, _| model.licensing.uses_keys()) && !paid {
        let focused = cx.update(|window, cx| {
            let input = model.read(cx).licensing.key_input.clone();
            gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window)
        });
        assert!(focused, "the key field has the keyboard");
    }
}

/// The drawing sheet: a QElectroTech drawing's points; compared with an S7 client's saved tags,
/// the drift; "Add missing" adds the drawn point the PLC lacks; Community gets the upsell for the
/// comparison but keeps the point list.
#[gpui::test]
fn the_drawing_sheet_lists_points_compares_and_adds(cx: &mut TestAppContext) {
    use crate::model::Overlay;
    use crate::model::drawings::Tab;
    use vt_app_core::drawings::DriftKind;
    use vt_protocol::{S7Address, S7ClientSpec, S7TagSpec, S7Type, SessionSpec};

    let (model, cx) = open(cx);
    let dir = tempfile::tempdir().expect("temp dir");
    let lab = dir.path().join("voltrus-lab.qet");
    std::fs::write(
        &lab,
        include_bytes!("../../../../../crates/mt-drawings/tests/fixtures/voltrus-lab.qet"),
    )
    .expect("written");
    let opened = model.update(cx, |model, cx| {
        model.open_drawing_files(vec![lab.clone()], cx)
    });
    assert!(opened);
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        assert!(matches!(model.overlay, Overlay::Drawings));
        let sheet = model.drawings.sheet.as_ref().expect("the sheet");
        assert_eq!(sheet.result.points.len(), 7);
        assert_eq!(sheet.title(), "voltrus-lab.qet");
    });

    let tag = |name: &str, address: &str| S7TagSpec {
        name: name.into(),
        address: address.parse::<S7Address>().expect("an address"),
        data_type: S7Type::Bool,
        unit: String::new(),
    };
    let plc = model.update(cx, |model, _| {
        model.workspace.add_connection(
            "Lab PLC",
            SessionSpec::S7Client(S7ClientSpec {
                tags: vec![
                    tag("S1", "I0.0"),
                    tag("S2", "I0.1"),
                    tag("AUTO_MAN", "I0.2"),
                    tag("S0", "I0.4"),
                    tag("H1", "Q0.0"),
                    tag("H2", "Q0.1"),
                ],
                ..S7ClientSpec::default()
            }),
        )
    });
    model.update(cx, |model, cx| model.compare_drawing_with(plc, cx));
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        let sheet = model.drawings.sheet.as_ref().expect("the sheet");
        assert_eq!(sheet.tab, Tab::Compare);
        let compare = sheet.compare.as_ref().expect("compared");
        assert!(compare.from_settings);
        let kinds: Vec<DriftKind> = compare.drift.rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DriftKind::Same,
                DriftKind::Same,
                DriftKind::NameDiffers,
                DriftKind::AddressDiffers,
                DriftKind::Same,
                DriftKind::Same,
                DriftKind::OnlyInDrawing,
            ]
        );
        assert_eq!(
            model.drawing_points_to_add(),
            Some(("Lab PLC".to_owned(), 1))
        );
    });

    // "Add 1 missing to Lab PLC": H3 joins the client's tags and the comparison is redone.
    click(cx, "drawing-add".into());
    model.read_with(cx, |model, _| {
        let saved = model.workspace.connection(plc).expect("saved");
        let SessionSpec::S7Client(spec) = &saved.spec else {
            panic!("an S7 client")
        };
        assert!(
            spec.tags
                .iter()
                .any(|t| t.name == "H3" && t.address.to_string() == "Q0.2")
        );
        let compare = model
            .drawings
            .sheet
            .as_ref()
            .and_then(|s| s.compare.as_ref());
        assert_eq!(
            compare.map(|c| c.drift.count(DriftKind::OnlyInDrawing)),
            Some(0)
        );
    });

    // Community: the list stays, comparing opens the upsell.
    community(&model, cx);
    model.update(cx, |model, cx| {
        if let Some(sheet) = model.drawings.sheet.as_mut() {
            sheet.compare = None;
        }
        model.open_drawings(cx);
        model.compare_drawing_with(plc, cx);
    });
    cx.run_until_parked();
    assert_eq!(sheet(&model, cx), Some(Sheet::Upsell(Upsell::DrawingDrift)));
    model.read_with(cx, |model, _| {
        let sheet = model.drawings.sheet.as_ref().expect("the sheet");
        assert!(sheet.compare.is_none());
        assert_eq!(sheet.result.points.len(), 7);
    });
}

/// The account's sign-in calls with PKCE's state check and nothing else: each sign-in gets the next
/// state (`s1`, `s2`, …); a redirect with another state is foreign and leaves the sign-in waiting.
#[derive(Default)]
struct FakeAccount {
    begun: std::sync::Mutex<u32>,
    pending: std::sync::Mutex<Option<String>>,
    abandoned: std::sync::atomic::AtomicU32,
    /// Every redirect `complete_sign_in` was given.
    tried: std::sync::Mutex<Vec<String>>,
}

impl FakeAccount {
    fn authorize_url(state: &str) -> String {
        format!(
            "https://console.example/connect/authorize?client_id=voltrus-tools&redirect_uri={}&state={state}",
            vt_store::account::REDIRECT_URI
        )
    }

    fn redirect(state: &str) -> String {
        format!(
            "{}?code=c-{state}&state={state}",
            vt_store::account::REDIRECT_URI
        )
    }

    fn pending(&self) -> Option<String> {
        self.pending.lock().expect("unpoisoned").clone()
    }

    fn abandoned(&self) -> u32 {
        self.abandoned.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl crate::model::sign_in::SignInAccount for FakeAccount {
    fn begin_sign_in(&self) -> Result<String, String> {
        let mut begun = self.begun.lock().expect("unpoisoned");
        *begun += 1;
        let state = format!("s{begun}");
        *self.pending.lock().expect("unpoisoned") = Some(state.clone());
        Ok(Self::authorize_url(&state))
    }

    fn abandon_sign_in(&self) {
        self.abandoned
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.pending.lock().expect("unpoisoned") = None;
    }

    fn owns_callback(&self, url: &str) -> bool {
        url.starts_with(vt_store::account::REDIRECT_URI)
    }

    fn complete_sign_in(
        &self,
        url: &str,
    ) -> Result<vt_store::account::Refresh, vt_store::account::SignInError> {
        self.tried.lock().expect("unpoisoned").push(url.to_owned());
        let state = url.split("state=").nth(1).map(str::to_owned);
        let mut pending = self.pending.lock().expect("unpoisoned");
        if pending.is_none() || *pending != state {
            return Err(vt_store::account::SignInError::Foreign);
        }
        *pending = None;
        Ok(vt_store::account::Refresh::Fresh(
            vt_store::account::AccountState {
                email: "ops@plant.example".into(),
                ..Default::default()
            },
        ))
    }
}

type OnDone = Box<dyn Fn(vt_store::account::WebOutcome)>;

/// `ASWebAuthenticationSession` that opens and then says nothing, as on a Mac whose Chromium-based
/// default browser hosts it and loses it; the test answers for it through `answer`.
#[derive(Default)]
struct SilentSheet {
    started: std::cell::RefCell<Vec<String>>,
    on_done: std::cell::RefCell<Vec<OnDone>>,
    cancelled: std::cell::Cell<u32>,
}

impl SilentSheet {
    /// What sheet `index` reports (whether or not it was cancelled meanwhile).
    fn answer(&self, index: usize, outcome: vt_store::account::WebOutcome) {
        (self.on_done.borrow()[index])(outcome);
    }
}

impl crate::model::sign_in::WebSession for SilentSheet {
    fn available(&self) -> bool {
        true
    }

    fn start(
        &self,
        _window: &gpui::Window,
        url: &str,
        on_done: Box<dyn Fn(vt_store::account::WebOutcome)>,
    ) -> Result<(), String> {
        self.started.borrow_mut().push(url.to_owned());
        self.on_done.borrow_mut().push(on_done);
        Ok(())
    }

    fn cancel(&self) {
        self.cancelled.set(self.cancelled.get() + 1);
    }
}

/// A sold copy on Community, signed out, signing in through `account` and `sheet`.
fn signing_in(
    cx: &mut TestAppContext,
) -> (
    Entity<AppModel>,
    &mut VisualTestContext,
    std::sync::Arc<FakeAccount>,
    Rc<SilentSheet>,
) {
    let (model, cx) = open(cx);
    let account = std::sync::Arc::new(FakeAccount::default());
    let sheet = Rc::new(SilentSheet::default());
    model.update(cx, |model, _| {
        model.licensing.test_sign_in(account.clone(), sheet.clone());
    });
    model.update(cx, |model, cx| model.apply_licence(Licence::Expired, cx));
    cx.run_until_parked();
    (model, cx, account, sheet)
}

fn busy(model: &Entity<AppModel>, cx: &VisualTestContext) -> Option<crate::model::licence::Busy> {
    model.read_with(cx, |model, _| model.licensing.busy)
}

fn signed_in_as(model: &Entity<AppModel>, cx: &VisualTestContext) -> Option<String> {
    model.read_with(cx, |model, _| {
        model.licensing.user.as_ref().map(|user| user.email.clone())
    })
}

/// The sign-in sheet that never answers: after a few seconds of "Signing in…" the account row offers
/// the browser. Choosing it closes the sheet, abandons its sign-in and opens a fresh one (new state,
/// this build's redirect) in the browser. The closed sheet's late answers are dropped and its
/// redirect, even as a deep link, signs nobody in; the browser's redirect, as a deep link, does.
#[gpui::test]
fn a_silent_sign_in_sheet_offers_the_browser(cx: &mut TestAppContext) {
    use crate::model::licence::Busy;
    use crate::model::sign_in::BROWSER_OFFER_AFTER;
    use vt_store::account::WebOutcome;

    let (model, cx, account, sheet) = signing_in(cx);
    click(cx, "licence-sign-in".into());
    assert_eq!(
        *sheet.started.borrow(),
        vec![FakeAccount::authorize_url("s1")]
    );
    assert_eq!(busy(&model, cx), Some(Busy::SignIn));
    assert!(!shown(cx, "licence-sign-in-browser"), "not straight away");

    cx.executor()
        .advance_clock(BROWSER_OFFER_AFTER - Duration::from_secs(2));
    assert!(
        !shown(cx, "licence-sign-in-browser"),
        "the sheet may still come"
    );
    cx.executor().advance_clock(Duration::from_secs(3));
    assert!(shown(cx, "licence-sign-in-browser"));
    assert!(shown(cx, "licence-sign-in-slow"));
    assert_eq!(sheet.cancelled.get(), 0, "never switched by itself");
    assert_eq!(cx.opened_url(), None);

    click(cx, "licence-sign-in-browser".into());
    assert_eq!(sheet.cancelled.get(), 1, "the sheet is closed");
    assert_eq!(account.abandoned(), 1, "and its sign-in dropped");
    assert_eq!(account.pending().as_deref(), Some("s2"), "a fresh state");
    let opened = cx.opened_url().expect("the browser opens");
    assert_eq!(opened, FakeAccount::authorize_url("s2"));
    assert!(opened.contains(&format!(
        "redirect_uri={}://connect",
        vt_store::account::CALLBACK_SCHEME
    )));
    assert_eq!(busy(&model, cx), None);
    model.read_with(cx, |model, _| {
        assert!(!model.licensing.offer_browser);
        let (notice, failed) = model.licensing.notice.clone().expect("a notice");
        assert!(
            notice.contains("Finish signing in in your browser"),
            "{notice}"
        );
        assert!(!failed);
    });

    // The closed sheet answers late: with its redirect, then as closed. Neither counts.
    sheet.answer(0, WebOutcome::Callback(FakeAccount::redirect("s1")));
    cx.run_until_parked();
    sheet.answer(0, WebOutcome::Cancelled);
    cx.run_until_parked();
    assert!(account.tried.lock().unwrap().is_empty(), "never tried");
    assert_eq!(account.abandoned(), 1, "the browser's sign-in is kept");
    assert_eq!(account.pending().as_deref(), Some("s2"));
    assert_eq!(busy(&model, cx), None);

    // Its redirect as a deep link: the wrong state, ignored.
    model.update(cx, |model, cx| {
        model.complete_sign_in(FakeAccount::redirect("s1"), false, cx);
    });
    wait(cx, "the stale redirect is tried", |_| {
        account.tried.lock().unwrap().len() == 1
    });
    wait(cx, "the stale redirect is answered", |cx| {
        busy(&model, cx).is_none()
    });
    assert_eq!(signed_in_as(&model, cx), None);
    assert_eq!(account.pending().as_deref(), Some("s2"));
    model.read_with(cx, |model, _| {
        let (_, failed) = model.licensing.notice.clone().expect("a notice");
        assert!(!failed, "a foreign redirect is no error");
    });

    // The browser's redirect as a deep link signs in.
    model.update(cx, |model, cx| {
        model.complete_sign_in(FakeAccount::redirect("s2"), false, cx);
    });
    wait(cx, "signed in", |cx| signed_in_as(&model, cx).is_some());
    assert_eq!(
        signed_in_as(&model, cx).as_deref(),
        Some("ops@plant.example")
    );
    assert_eq!(busy(&model, cx), None);
    assert_eq!(sheet.started.borrow().len(), 1, "one sheet in all");
}

/// A sheet that answers in time never offers the browser. Signing in without a licence sheet up
/// (Find register map…) offers it as a toast, whose button continues in the browser.
#[gpui::test]
fn a_slow_sign_in_without_the_pro_sheet_offers_the_browser_in_a_toast(cx: &mut TestAppContext) {
    use crate::model::ToastAction;
    use crate::model::sign_in::BROWSER_OFFER_AFTER;
    use vt_store::account::WebOutcome;

    let (model, cx, account, sheet) = signing_in(cx);
    dismiss(&model, cx);
    let start = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| model.update(cx, |model, cx| model.sign_in(window, cx)));
        cx.run_until_parked();
    };

    // In time: the sheet's redirect signs in, nothing is offered afterwards.
    start(cx);
    sheet.answer(0, WebOutcome::Callback(FakeAccount::redirect("s1")));
    wait(cx, "signed in", |cx| signed_in_as(&model, cx).is_some());
    cx.executor().advance_clock(BROWSER_OFFER_AFTER * 2);
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        assert!(!model.licensing.offer_browser);
        assert!(
            model
                .toast
                .as_ref()
                .is_none_or(|toast| toast.action.is_none())
        );
    });
    assert_eq!(cx.opened_url(), None);

    // Signed out again; this time the sheet stays silent.
    model.update(cx, |model, _| model.licensing.user = None);
    start(cx);
    assert_eq!(sheet.started.borrow().len(), 2);
    cx.executor()
        .advance_clock(BROWSER_OFFER_AFTER + Duration::from_secs(1));
    cx.run_until_parked();
    model.read_with(cx, |model, _| {
        let toast = model.toast.as_ref().expect("a toast");
        assert_eq!(toast.action, Some(ToastAction::SignInInBrowser));
        assert_eq!(toast.message.as_ref(), crate::model::sign_in::SHEET_SLOW);
    });
    click(cx, "toast-action".into());
    assert_eq!(sheet.cancelled.get(), 1);
    assert_eq!(account.abandoned(), 1);
    assert_eq!(cx.opened_url(), Some(FakeAccount::authorize_url("s3")));
    assert_eq!(busy(&model, cx), None);
}

/// "Delete account…" (App Review 5.1.1(v)): only on the account row of a signed-in copy, and it
/// opens the console's deletion page for the configured console in the browser.
#[gpui::test]
fn a_signed_in_account_row_offers_delete_account(cx: &mut TestAppContext) {
    use vt_store::account::WebOutcome;

    let (model, cx, _account, sheet) = signing_in(cx);
    assert!(shown(cx, "licence-sign-in"));
    assert!(
        !shown(cx, "licence-delete-account"),
        "nothing to delete while signed out"
    );

    click(cx, "licence-sign-in".into());
    sheet.answer(0, WebOutcome::Callback(FakeAccount::redirect("s1")));
    wait(cx, "signed in", |cx| signed_in_as(&model, cx).is_some());
    assert!(shown(cx, "licence-delete-account"));
    assert!(shown(cx, "licence-delete-account-note"));

    click(cx, "licence-delete-account".into());
    let expected = model.read_with(cx, |model, _| {
        model.licensing.pro_config.delete_account_url()
    });
    assert!(expected.ends_with("/app/settings?delete=1"), "{expected}");
    assert_eq!(cx.opened_url(), Some(expected));
    model.read_with(cx, |model, _| {
        let (notice, failed) = model.licensing.notice.clone().expect("a notice");
        assert!(notice.contains("console.voltrus.id"), "{notice}");
        assert!(!failed);
        assert!(
            model.licensing.user.is_some(),
            "still signed in until the console deletes it"
        );
    });
}

/// The account by keyboard: the palette's account commands open Settings with the account row and
/// do what its buttons do (sign in, delete account), so a person who can't use a pointer gets there.
#[gpui::test]
fn the_palette_signs_in_and_opens_account_deletion(cx: &mut TestAppContext) {
    use crate::model::licence::Sheet;
    use crate::model::palette::Command;
    use vt_store::account::WebOutcome;

    let (model, cx, _account, sheet) = signing_in(cx);
    dismiss(&model, cx);
    cx.update(|window, cx| model.update(cx, |model, cx| model.run(Command::SignIn, window, cx)));
    cx.run_until_parked();
    assert_eq!(sheet.started.borrow().len(), 1, "sign-in started");
    model.read_with(cx, |model, _| {
        assert_eq!(model.licensing.sheet, Some(Sheet::Settings));
    });
    sheet.answer(0, WebOutcome::Callback(FakeAccount::redirect("s1")));
    wait(cx, "signed in", |cx| signed_in_as(&model, cx).is_some());

    dismiss(&model, cx);
    cx.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.run(Command::DeleteAccount, window, cx)
        });
    });
    cx.run_until_parked();
    let expected = model.read_with(cx, |model, _| {
        assert_eq!(model.licensing.sheet, Some(Sheet::Settings));
        model.licensing.pro_config.delete_account_url()
    });
    assert_eq!(cx.opened_url(), Some(expected));
    assert!(shown(cx, "licence-delete-account"));
}

/// The start screen's protocol cards: a click on one opens a new connection of its protocol.
#[gpui::test]
fn a_protocol_card_opens_a_new_connection(cx: &mut TestAppContext) {
    use vt_protocol::Protocol;

    let (model, cx) = open(cx);
    for protocol in Protocol::ALL {
        bounds(cx, format!("welcome-card-{}", protocol.monogram()));
    }
    click(cx, format!("welcome-card-{}", Protocol::Modbus.monogram()));
    assert!(model.read_with(cx, |model, _| matches!(
        model.overlay,
        crate::model::Overlay::Editor(_)
    )));
}

/// A pane with the page to itself has its views as tabs and "Write value", which waits for a
/// point that can be written and then puts the cursor in the inspector's field. Split, the panes
/// go back to the short header.
#[gpui::test]
fn a_lone_pane_has_the_page_header(cx: &mut TestAppContext) {
    use vt_app_core::{Axis, PaneView};

    let (model, cx) = open(cx);
    let (client, simulator) = model
        .update(cx, |model, cx| model.start_demo_plant(cx))
        .expect("the demo plant starts");
    wait(cx, "the simulator lists its points", |cx| {
        model.read_with(cx, |model, _| {
            model
                .live
                .get(&simulator)
                .is_some_and(|live| live.points.iter().any(|point| point.writable))
        })
    });
    let client_pane = pane_of(&model, client, cx);
    let pane = pane_of(&model, simulator, cx);
    let header = format!("pane-header-{}", pane.0);
    let short = bounds(cx, header.clone()).size.height;
    model.update(cx, |model, cx| {
        model.workspace.close_pane(client_pane);
        model.workspace.ui.inspector_open = false;
        if let Some(live) = model.live.get_mut(&simulator) {
            live.selected = None;
        }
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        bounds(cx, header.clone()).size.height > short,
        "a lone pane has the tall header"
    );

    // Nothing selected: the button does nothing.
    let write = format!("pane-write-{}", pane.0);
    click(cx, write.clone());
    assert!(!model.read_with(cx, |model, _| model.workspace.ui.inspector_open));
    let point = model.read_with(cx, |model, _| {
        model.live[&simulator]
            .points
            .iter()
            .position(|point| point.writable)
            .and_then(|index| u32::try_from(index).ok())
            .expect("a writable point")
    });
    model.update(cx, |model, cx| {
        model.select_point(simulator, point, cx);
        model.workspace.ui.inspector_open = false;
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, write);
    cx.simulate_input("12.5");
    model.read_with(cx, |model, cx| {
        assert!(model.workspace.ui.inspector_open, "the inspector opens");
        assert_eq!(model.write_input.read(cx).value(), "12.5");
    });

    click(cx, format!("views-{}-segment-1", pane.0));
    assert_eq!(
        model.read_with(cx, |model, _| model.workspace.pane(pane).map(|p| p.view)),
        Some(PaneView::Trend)
    );
    model.update(cx, |model, cx| model.split(Axis::Horizontal, cx));
    cx.run_until_parked();
    assert_eq!(bounds(cx, header).size.height, short, "split: short again");
}
