//! The OPC UA live-values screen in Rune: connect bar, browse tree, and a virtualised table of
//! monitored values. Session, table and tree come from `spike-core`.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use rune::{
    App, AppSpec, Color, ColorScheme, Cx, El, GrowthSpec, ScrollSpec, TextEdit, TextStyle, Tx,
    col, el, row, text, text_input,
};
use spike_core::palette as p;
use spike_core::{Command, Core, Link, Options, ROOT, TreeLine, metrics};

const BODY: TextStyle = TextStyle::new(12.5, 450.0);
const SMALL: TextStyle = TextStyle::new(11.5, 450.0);
const LABEL: TextStyle = TextStyle::new(10.5, 600.0);
const MONO: TextStyle = TextStyle::new(12.0, 400.0).mono();

struct State {
    core: Option<Core>,
    url: TextEdit,
    expanded: HashSet<String>,
    selected: Option<String>,
    /// Copied from the core in `poll`; the tree is small, the table is read in place.
    tree: Vec<TreeLine>,
    link: Link,
    notice: Option<String>,
    row_count: usize,
    received: u64,
    drawn: u64,
}

fn c(rgb: u32) -> Color {
    Color::srgb(rgb)
}

fn init() -> State {
    let options = Options::from_args();
    State {
        core: None,
        url: TextEdit::new(
            options.connect.clone().unwrap_or_else(|| "opc.tcp://127.0.0.1:4840".into()),
        ),
        expanded: options.expand.iter().cloned().collect(),
        selected: options.monitor.clone(),
        tree: Vec::new(),
        link: Link::Idle,
        notice: None,
        row_count: 0,
        received: 0,
        drawn: 0,
    }
}

/// Start the session with the window's waker. `--demo` fills the table without a server.
fn setup(s: &mut State, wake: rune::Waker) {
    let core = if rune::extra_args().iter().any(|a| a == "--demo") || std::env::args().any(|a| a == "--demo") {
        Core::demo(10_000)
    } else {
        let core = Core::start(Arc::new(move || wake()));
        Options::from_args().apply(&core);
        core
    };
    s.core = Some(core);
}

fn poll(s: &mut State, _t: f64, tx: &mut Tx) -> bool {
    let Some(core) = &s.core else { return false };
    let shared = core.lock();
    if shared.generation == s.drawn {
        return false;
    }
    s.drawn = shared.generation;
    s.tree = shared.tree_lines(&s.expanded);
    s.link = shared.link();
    s.notice = shared.notice.clone();
    s.row_count = shared.rows.len();
    s.received = shared.received;
    drop(shared);
    tx.instant();
    true
}

fn send(s: &State, command: Command) {
    if let Some(core) = &s.core {
        core.send(command);
    }
}

fn toggle(s: &mut State, node: &str) {
    s.selected = Some(node.to_owned());
    if !s.expanded.remove(node) {
        s.expanded.insert(node.to_owned());
        let browsed = s.core.as_ref().is_some_and(|c| c.lock().children.contains_key(node));
        if !browsed {
            send(s, Command::Browse(node.to_owned()));
        }
    }
    s.drawn = u64::MAX; // re-read the tree on the next poll
}

fn button(label: &'static str, primary: bool) -> El {
    let (fill, fg) = if primary { (p::ACCENT, p::ACCENT_FG) } else { (p::RAISED, p::FG) };
    row()
        .key(label)
        .h(28.0)
        .px(12.0)
        .items_center()
        .radius(6.0)
        .fill(c(fill))
        .hover_brightness(1.12)
        .focusable(true)
        .child(text(label).font(TextStyle::new(12.5, 600.0)).color(c(fg)))
}

fn toolbar(s: &State) -> El {
    let (dot, status) = match &s.link {
        Link::Idle => (p::FG_DIM, Cow::Borrowed("Not connected")),
        Link::Connecting => (p::WARNING, Cow::Borrowed("Connecting…")),
        Link::Connected => (p::ACCENT, Cow::Borrowed("Connected")),
        Link::Failed(e) => (p::DANGER, Cow::Owned(e.clone())),
    };
    let connected = s.link == Link::Connected;
    row()
        .w_full()
        .h(48.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .fill(c(p::SURFACE))
        .border_sides([0.0, 0.0, 1.0, 0.0], c(p::BORDER))
        .child(text("OPC UA").font(TextStyle::new(13.0, 650.0)).color(c(p::FG)))
        .child(
            text_input(&s.url, MONO)
                .key("endpoint")
                .single_line()
                .align_y(rune::Align::Center)
                .w(360.0)
                .h(28.0)
                .px(8.0)
                .radius(6.0)
                .fill(c(p::BG))
                .border(1.0, c(p::BORDER))
                .color(c(p::FG))
                .on_edit(|s: &mut State| &mut s.url)
                .on_submit(|s: &mut State, _: &mut Tx| send(s, Command::Connect(s.url.text.clone()))),
        )
        .child(if connected {
            button("Disconnect", false).on_press(|s: &mut State| send(s, Command::Disconnect))
        } else {
            button("Connect", true)
                .on_press(|s: &mut State| send(s, Command::Connect(s.url.text.clone())))
        })
        .child(button("Monitor children", false).on_press(|s: &mut State| {
            if let Some(node) = s.selected.clone() {
                send(s, Command::MonitorChildren(node));
            }
        }))
        .child(el().grow(1.0))
        .child(el().size(8.0, 8.0).radius(4.0).fill(c(dot)))
        .child(text(status).font(SMALL).color(c(p::FG_MUTED)).max_w(320.0).truncate())
}

fn tree_line(s: &State, i: usize) -> El {
    let Some(line) = s.tree.get(i) else { return el().h(p::ROW_HEIGHT) };
    let selected = s.selected.as_deref() == Some(line.node_id.as_str());
    let chevron = if line.is_variable {
        " "
    } else if line.expanded {
        "▾"
    } else {
        "▸"
    };
    let node = line.node_id.clone();
    row()
        .w_full()
        .h(p::ROW_HEIGHT)
        .pl(8.0 + 14.0 * line.depth as f32)
        .pr(8.0)
        .gap(6.0)
        .items_center()
        .radius(4.0)
        .fill(if selected { c(p::ACCENT).alpha(0.16) } else { Color::TRANSPARENT })
        .hover_fill(if selected { c(p::ACCENT).alpha(0.2) } else { c(p::FG).alpha(0.06) })
        .on_press(move |s: &mut State| toggle(s, &node))
        .child(text(chevron).font(SMALL).color(c(p::FG_DIM)).w(10.0))
        .child(
            text(line.name.as_str())
                .font(BODY)
                .color(c(if line.is_variable { p::FG_MUTED } else { p::FG }))
                .shrink()
                .truncate(),
        )
}

fn tree(s: &State) -> El {
    let body = if s.tree.is_empty() {
        col().padding(12.0).child(
            text(if s.link == Link::Connected {
                "Reading the address space…"
            } else {
                "Connect to browse the server's address space."
            })
            .font(SMALL)
            .color(c(p::FG_DIM))
            .wrap(),
        )
    } else {
        col().key("tree-rows").w_full().px(4.0).growth(GrowthSpec::default()).virtual_rows(
            s.tree.len(),
            p::ROW_HEIGHT,
            |s: &State, i| s.tree.get(i).map_or(Cow::Borrowed(""), |l| Cow::Borrowed(l.node_id.as_str())),
            tree_line,
        )
    };
    col()
        .w(p::TREE_WIDTH)
        .h_full()
        .min_h(0.0)
        .fill(c(p::SURFACE))
        .border_sides([0.0, 1.0, 0.0, 0.0], c(p::BORDER))
        .child(section_label("ADDRESS SPACE"))
        .child(col().key("tree-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(body))
}

fn section_label(label: &'static str) -> El {
    row().h(32.0).px(12.0).items_center().child(text(label).font(LABEL).color(c(p::FG_DIM)))
}

const COLS: [(&str, f32); 6] = [
    ("Name", 160.0),
    ("Node id", 220.0),
    ("Value", 130.0),
    ("Status", 90.0),
    ("Source time", 110.0),
    ("Updates", 70.0),
];

fn value_row(s: &State, i: usize) -> El {
    let Some(core) = &s.core else { return el().h(p::ROW_HEIGHT) };
    let shared = core.lock();
    let Some(r) = shared.rows.get(i) else { return el().h(p::ROW_HEIGHT) };
    let mut time = String::with_capacity(12);
    spike_core::format_time(r.source_ts, &mut time);
    let cell = |w: f32, content: El| el().w(w).shrink().child(content.shrink().truncate());
    row()
        .w_full()
        .h(p::ROW_HEIGHT)
        .px(12.0)
        .gap(12.0)
        .items_center()
        .fill(if i % 2 == 1 { c(p::FG).alpha(0.025) } else { Color::TRANSPARENT })
        .child(cell(COLS[0].1, text(r.name.as_str()).font(BODY).color(c(p::FG))))
        .child(cell(COLS[1].1, text(r.node_id.as_str()).font(MONO).color(c(p::FG_MUTED))))
        .child(cell(COLS[2].1, text(r.value.as_str()).font(MONO).color(c(p::FG))))
        .child(cell(
            COLS[3].1,
            text(r.status.as_str()).font(SMALL).color(c(if r.good { p::ACCENT } else { p::DANGER })),
        ))
        .child(cell(COLS[4].1, text(time).font(MONO).color(c(p::FG_MUTED))))
        .child(cell(COLS[5].1, text(r.updates.to_string()).font(MONO).color(c(p::FG_DIM))))
}

fn table(s: &State) -> El {
    let header = COLS.iter().fold(
        row().w_full().h(30.0).px(12.0).gap(12.0).items_center().fill(c(p::SURFACE))
            .border_sides([0.0, 0.0, 1.0, 0.0], c(p::BORDER)),
        |r, (name, w)| r.child(el().w(*w).child(text(*name).font(LABEL).color(c(p::FG_DIM)))),
    );
    let body = if s.row_count == 0 {
        col().padding(16.0).child(
            text("Select a folder in the address space and press Monitor children.")
                .font(SMALL)
                .color(c(p::FG_DIM)),
        )
    } else {
        col().key("value-rows").w_full().growth(GrowthSpec::default()).virtual_rows(
            s.row_count,
            p::ROW_HEIGHT,
            |_: &State, i| Cow::Owned(format!("v{i}")),
            value_row,
        )
    };
    let footer = row()
        .w_full()
        .h(28.0)
        .px(12.0)
        .gap(16.0)
        .items_center()
        .fill(c(p::SURFACE))
        .border_sides([1.0, 0.0, 0.0, 0.0], c(p::BORDER))
        .child(text(format!("{} values", s.row_count)).font(SMALL).color(c(p::FG_MUTED)))
        .child(text(format!("{} updates received", s.received)).font(SMALL).color(c(p::FG_DIM)))
        .child(el().grow(1.0))
        .child(text(s.notice.clone().unwrap_or_default()).font(SMALL).color(c(p::FG_DIM)).max_w(420.0).truncate());
    col()
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .child(header)
        .child(col().key("value-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(body))
        .child(footer)
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let started = Instant::now();
    let root = col()
        .w_full()
        .h_full()
        .fill(c(p::BG))
        .child(toolbar(s))
        .child(row().w_full().grow(1.0).min_h(0.0).child(tree(s)).child(table(s)));
    metrics::view_built(started.elapsed());
    root
}

fn main() {
    let spec = AppSpec::<State> {
        setup: Some(setup),
        poll: Some(poll),
        scenes: &[("tree", |s| {
            s.expanded.insert(ROOT.into());
        })],
        ..AppSpec::new("Voltrus Tools spike (Rune)", (1280.0, 800.0), init, view)
    };
    App::new(spec)
        .color_scheme(ColorScheme::Dark)
        .on_ready(|_| metrics::first_frame("rune on_ready"))
        .run();
}
