//! The OPC UA live-values screen in GPUI, the way Voltrus Tools builds screens: gpui 0.2.2 with
//! vt-ui (theme, fonts, TextInput). Session, table and tree come from `spike-core`.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use a_vt_ui as vt_ui;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Application, Bounds, Context, ElementId, Entity, FontWeight, Hsla,
    SharedString, Subscription, UniformListScrollHandle, Window, WindowBounds, WindowOptions,
    div, px, rgb, size, uniform_list,
};
use spike_core::palette as p;
use spike_core::{Command, Core, Link, Options, TreeLine, metrics};
use vt_ui::text_input::{InputEvent, TextInput};
use vt_ui::theme::{MONO, ThemeCatalog};

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn ca(hex: u32, alpha: f32) -> Hsla {
    let mut color = c(hex);
    color.a = alpha;
    color
}

const COLS: [(&str, f32); 6] = [
    ("Name", 160.0),
    ("Node id", 220.0),
    ("Value", 130.0),
    ("Status", 90.0),
    ("Source time", 110.0),
    ("Updates", 70.0),
];

struct Spike {
    core: Core,
    url: Entity<TextInput>,
    expanded: HashSet<String>,
    selected: Option<String>,
    tree: Vec<TreeLine>,
    link: Link,
    notice: Option<String>,
    row_count: usize,
    received: u64,
    drawn: u64,
    tree_scroll: UniformListScrollHandle,
    table_scroll: UniformListScrollHandle,
    first: bool,
    _subscriptions: Vec<Subscription>,
}

impl Spike {
    fn new(options: Options, demo: bool, cx: &mut Context<Self>) -> Self {
        // The session thread wakes the UI through a one-slot channel: many wakes, one repaint.
        let (wake_tx, wake_rx) = async_channel::bounded::<()>(1);
        let core = if demo {
            Core::demo(10_000)
        } else {
            let core = Core::start(Arc::new(move || {
                let _ = wake_tx.try_send(());
            }));
            options.apply(&core);
            core
        };
        cx.spawn(async move |this, cx| {
            while wake_rx.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let url = cx.new(|cx| {
            TextInput::new(cx)
                .mono()
                .text(options.connect.clone().unwrap_or_else(|| "opc.tcp://127.0.0.1:4840".into()))
        });
        let subscription = cx.subscribe(&url, |this: &mut Self, _, event: &InputEvent, cx| {
            if *event == InputEvent::Submitted {
                this.connect(cx);
            }
        });
        let mut this = Self {
            core,
            url,
            expanded: options.expand.iter().cloned().collect(),
            selected: options.monitor.clone(),
            tree: Vec::new(),
            link: Link::Idle,
            notice: None,
            row_count: 0,
            received: 0,
            drawn: 0,
            tree_scroll: UniformListScrollHandle::new(),
            table_scroll: UniformListScrollHandle::new(),
            first: true,
            _subscriptions: vec![subscription],
        };
        this.refresh(cx);
        this
    }

    /// Copy what changed in the core; repaint only when something did.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let shared = self.core.lock();
        if shared.generation == self.drawn {
            return;
        }
        self.drawn = shared.generation;
        self.tree = shared.tree_lines(&self.expanded);
        self.link = shared.link();
        self.notice = shared.notice.clone();
        self.row_count = shared.rows.len();
        self.received = shared.received;
        drop(shared);
        cx.notify();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let url = self.url.read(cx).value().to_owned();
        self.core.send(Command::Connect(url));
    }

    fn toggle(&mut self, node: &str, cx: &mut Context<Self>) {
        self.selected = Some(node.to_owned());
        if !self.expanded.remove(node) {
            self.expanded.insert(node.to_owned());
            if !self.core.lock().children.contains_key(node) {
                self.core.send(Command::Browse(node.to_owned()));
            }
        }
        self.drawn = u64::MAX;
        self.refresh(cx);
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (dot, status): (u32, SharedString) = match &self.link {
            Link::Idle => (p::FG_DIM, "Not connected".into()),
            Link::Connecting => (p::WARNING, "Connecting…".into()),
            Link::Connected => (p::ACCENT, "Connected".into()),
            Link::Failed(e) => (p::DANGER, e.clone().into()),
        };
        let connected = self.link == Link::Connected;
        let connect = if connected {
            button("disconnect", "Disconnect", false)
                .on_click(cx.listener(|this, _, _, _| this.core.send(Command::Disconnect)))
        } else {
            button("connect", "Connect", true).on_click(cx.listener(|this, _, _, cx| this.connect(cx)))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(48.0))
            .px(px(12.0))
            .bg(c(p::SURFACE))
            .border_b_1()
            .border_color(c(p::BORDER))
            .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(c(p::FG)).child("OPC UA"))
            .child(div().w(px(360.0)).child(self.url.clone()))
            .child(connect)
            .child(button("monitor", "Monitor children", false).on_click(cx.listener(|this, _, _, _| {
                if let Some(node) = this.selected.clone() {
                    this.core.send(Command::MonitorChildren(node));
                }
            })))
            .child(div().flex_1())
            .child(div().size(px(8.0)).rounded_full().bg(c(dot)))
            .child(
                div()
                    .max_w(px(320.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.5))
                    .text_color(c(p::FG_MUTED))
                    .child(status),
            )
    }

    fn tree_line(&self, i: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = self.tree.get(i)?;
        let selected = self.selected.as_deref() == Some(line.node_id.as_str());
        let chevron = if line.is_variable {
            " "
        } else if line.expanded {
            "▾"
        } else {
            "▸"
        };
        let node = line.node_id.clone();
        Some(
            div()
                .id(ElementId::NamedInteger("tree".into(), i as u64))
                .flex()
                .w_full()
                .items_center()
                .gap(px(6.0))
                .h(px(p::ROW_HEIGHT))
                .pl(px(8.0 + 14.0 * line.depth as f32))
                .pr(px(8.0))
                .rounded(px(4.0))
                .when(selected, |d| d.bg(ca(p::ACCENT, 0.16)))
                .hover(move |s| s.bg(if selected { ca(p::ACCENT, 0.2) } else { ca(p::FG, 0.06) }))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&node, cx)))
                .child(div().w(px(10.0)).text_size(px(11.5)).text_color(c(p::FG_DIM)).child(chevron))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.5))
                        .text_color(c(if line.is_variable { p::FG_MUTED } else { p::FG }))
                        .child(line.name.clone()),
                )
                .into_any_element(),
        )
    }

    fn tree(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let body: AnyElement = if self.tree.is_empty() {
            div()
                .p(px(12.0))
                .text_size(px(11.5))
                .text_color(c(p::FG_DIM))
                .child(if self.link == Link::Connected {
                    "Reading the address space…"
                } else {
                    "Connect to browse the server's address space."
                })
                .into_any_element()
        } else {
            uniform_list(
                "tree-rows",
                self.tree.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.filter_map(|i| this.tree_line(i, cx)).collect::<Vec<_>>()
                }),
            )
            .px(px(4.0))
            .flex_1()
            .track_scroll(self.tree_scroll.clone())
            .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(p::TREE_WIDTH))
            .h_full()
            .bg(c(p::SURFACE))
            .border_r_1()
            .border_color(c(p::BORDER))
            .child(section_label("ADDRESS SPACE"))
            .child(body)
    }

    fn table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let header = COLS.iter().fold(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(12.0))
                .h(px(30.0))
                .px(px(12.0))
                .bg(c(p::SURFACE))
                .border_b_1()
                .border_color(c(p::BORDER)),
            |row, (name, w)| {
                row.child(
                    div()
                        .w(px(*w))
                        .flex_none()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(p::FG_DIM))
                        .child(*name),
                )
            },
        );
        let body: AnyElement = if self.row_count == 0 {
            div()
                .p(px(16.0))
                .text_size(px(11.5))
                .text_color(c(p::FG_DIM))
                .child("Select a folder in the address space and press Monitor children.")
                .into_any_element()
        } else {
            uniform_list(
                "value-rows",
                self.row_count,
                cx.processor(|this, range: Range<usize>, _, _| {
                    let shared = this.core.lock();
                    range
                        .filter_map(|i| Some(value_row(i, shared.rows.get(i)?)))
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .track_scroll(self.table_scroll.clone())
            .into_any_element()
        };
        let notice: SharedString = self.notice.clone().unwrap_or_default().into();
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.0))
            .h(px(28.0))
            .px(px(12.0))
            .bg(c(p::SURFACE))
            .border_t_1()
            .border_color(c(p::BORDER))
            .text_size(px(11.5))
            .child(div().text_color(c(p::FG_MUTED)).child(format!("{} values", self.row_count)))
            .child(div().text_color(c(p::FG_DIM)).child(format!("{} updates received", self.received)))
            .child(div().flex_1())
            .child(
                div()
                    .max_w(px(420.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(c(p::FG_DIM))
                    .child(notice),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(header)
            .child(body)
            .child(footer)
    }
}

fn value_row(i: usize, r: &spike_core::Row) -> AnyElement {
    let mut time = String::with_capacity(12);
    spike_core::format_time(r.source_ts, &mut time);
    let cell = |w: f32, size: f32, mono: bool, color: u32, text: SharedString| {
        div()
            .w(px(w))
            .flex_none()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(px(size))
            .when(mono, |d| d.font_family(MONO))
            .text_color(c(color))
            .child(text)
    };
    div()
        .flex()
        .w_full()
        .items_center()
        .gap(px(12.0))
        .h(px(p::ROW_HEIGHT))
        .px(px(12.0))
        .when(i % 2 == 1, |d| d.bg(ca(p::FG, 0.025)))
        .child(cell(COLS[0].1, 12.5, false, p::FG, r.name.clone().into()))
        .child(cell(COLS[1].1, 12.0, true, p::FG_MUTED, r.node_id.clone().into()))
        .child(cell(COLS[2].1, 12.0, true, p::FG, r.value.clone().into()))
        .child(cell(COLS[3].1, 11.5, false, if r.good { p::ACCENT } else { p::DANGER }, r.status.clone().into()))
        .child(cell(COLS[4].1, 12.0, true, p::FG_MUTED, time.into()))
        .child(cell(COLS[5].1, 12.0, true, p::FG_DIM, r.updates.to_string().into()))
        .into_any_element()
}

fn button(id: &'static str, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    let (fill, fg) = if primary { (p::ACCENT, p::ACCENT_FG) } else { (p::RAISED, p::FG) };
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(28.0))
        .px(px(12.0))
        .rounded(px(6.0))
        .bg(c(fill))
        .hover(|s| s.opacity(0.88))
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(fg))
        .child(label)
}

fn section_label(label: &'static str) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(32.0))
        .px(px(12.0))
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(p::FG_DIM))
        .child(label)
}

impl Render for Spike {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let started = Instant::now();
        if self.first {
            self.first = false;
            cx.on_next_frame(window, |_, _, _| metrics::first_frame("gpui next frame"));
        }
        let root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(c(p::BG))
            .text_color(c(p::FG))
            .child(self.toolbar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.tree(cx))
                    .child(self.table(cx)),
            );
        metrics::view_built(started.elapsed());
        root
    }
}

fn main() {
    let options = Options::from_args();
    let demo = std::env::args().any(|a| a == "--demo");
    Application::new().with_assets(vt_ui::Assets).run(move |cx: &mut App| {
        let theme = ThemeCatalog::bundled().resolve("Voltrus", true);
        vt_ui::init(theme, cx);
        let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some("spike-gpui".into()),
            ..WindowOptions::default()
        };
        let opened = cx.open_window(window_options, move |_, cx| {
            cx.new(|cx| Spike::new(options, demo, cx))
        });
        if let Err(error) = opened {
            eprintln!("spike-gpui: could not open the window: {error}");
            std::process::exit(1);
        }
        cx.activate(true);
    });
}
