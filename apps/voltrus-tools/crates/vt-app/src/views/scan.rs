//! The network scan sheet: the range, the protocols, the pace, then progress
//! and what answered. A row opens the new-connection editor filled in.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, MouseButton, div, hsla, px, relative};
use vt_protocol::{RangeSize, SCAN_MAX_HOSTS, SCAN_RATES, ScanProtocol};
use vt_ui::Icon;
use vt_ui::components::{
    Button, IconButton, Segment, checkbox, field, protocol_badge, section_label, segmented,
    truncated,
};
use vt_ui::theme::*;

use crate::actions::EDITOR;
use crate::model::{AppModel, Overlay};

pub const TITLE: &str = "Scan the network";
const SUBTITLE: &str = "Find the devices on addresses you choose. Each is only asked who it \
    is: nothing is written, started or stopped.";

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    if !matches!(model.overlay, Overlay::Scan) {
        return div().into_any_element();
    }
    let theme = theme(cx).clone();
    let scan = &model.scan;
    let running = scan.running.is_some();
    let typed = scan.range_text(cx);
    let parsed = (!typed.trim().is_empty()).then(|| scan.parsed(cx));

    // What the range holds, as the user types: a count, or why it can't be scanned.
    let range_note = match &parsed {
        None => div()
            .text_color(theme.fg_muted)
            .child(format!(
                "A subnet (192.168.1.0/24), a range (192.168.1.10-40) or one address. \
                 At most {SCAN_MAX_HOSTS} addresses."
            ))
            .into_any_element(),
        Some(Ok(range)) => {
            let count = range.len();
            let text = if count == 1 {
                format!("1 address: {range}")
            } else {
                format!("{count} addresses: {range}")
            };
            div()
                .flex()
                .items_center()
                .gap(SPACE_2)
                .text_color(if range.size() == RangeSize::Large {
                    theme.warning
                } else {
                    theme.fg_muted
                })
                .when(range.size() == RangeSize::Large, |this| {
                    this.child(vt_ui::icon(Icon::CircleAlert, ICON_SM, theme.warning))
                })
                .child(text)
                .when(range.has_loopback(), |this| {
                    this.child(
                        div()
                            .text_color(theme.fg_muted)
                            .child("· this computer, with its simulators' ports"),
                    )
                })
                .into_any_element()
        }
        Some(Err(error)) => div()
            .debug_selector(|| "scan-range-error".to_owned())
            .flex()
            .items_center()
            .gap(SPACE_2)
            .text_color(theme.danger)
            .child(vt_ui::icon(Icon::CircleAlert, ICON_SM, theme.danger))
            .child(error.clone())
            .into_any_element(),
    };

    let protocols = div()
        .flex()
        .flex_wrap()
        .gap_x(SPACE_8)
        .gap_y(SPACE_4)
        .children(ScanProtocol::ALL.iter().copied().map(|protocol| {
            let picked = scan.protocols.contains(&protocol);
            div().w(px(170.0)).child(checkbox(
                ElementId::Name(format!("scan-protocol-{}", slug(protocol)).into()),
                picked,
                format!("{}  {}", protocol.label(), protocol.default_port()),
                cx.listener(move |model, _, _, cx| model.toggle_scan_protocol(protocol, cx)),
                cx,
            ))
        }));

    let pace = segmented(
        "scan-rate",
        SCAN_RATES
            .iter()
            .copied()
            .map(|rate| {
                Segment::new(
                    format!("{rate} / s"),
                    scan.rate == rate,
                    cx.listener(move |model, _, _, cx| model.set_scan_rate(rate, cx)),
                )
            })
            .collect(),
        cx,
    );

    let confirm = match &parsed {
        Some(Ok(range)) if scan.confirm.is_some() => Some(range),
        _ => None,
    };
    let confirm = confirm.map(|range| {
        let attempts = u64::from(range.len()) * scan.protocols.len() as u64;
        let seconds = attempts.div_ceil(u64::from(scan.rate.max(1)));
        notice(
            "scan-confirm",
            Icon::CircleAlert,
            theme.warning,
            format!(
                "{} addresses is more than a /24: {attempts} connection attempts at {} a second, \
                 about {}. Make sure you may scan this network, then click Scan again.",
                range.len(),
                scan.rate,
                duration(seconds)
            ),
            &theme,
        )
    });

    let results = results(model, &theme, cx);

    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(SPACE_10)
        .bg(hsla(0.0, 0.0, 0.0, if theme.dark { 0.5 } else { 0.25 }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, _, window, cx| model.close_overlay(window, cx)),
        )
        .child(
            div()
                .id("scan")
                .debug_selector(|| "scan-sheet".to_owned())
                .key_context(EDITOR)
                .flex()
                .flex_col()
                .w(px(720.0))
                .max_w_full()
                .max_h_full()
                .rounded(RADIUS_XL)
                .bg(theme.elevated)
                .border_1()
                .border_color(theme.border_strong)
                .shadow(theme.shadow(Elevation::Modal))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_start()
                        .gap(SPACE_5)
                        .p(SPACE_8)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(protocol_badge(Icon::Network, theme.accent, px(32.0)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(SPACE_2)
                                .child(
                                    div()
                                        .text_size(FONT_TITLE)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(TITLE),
                                )
                                .child(
                                    div()
                                        .text_size(FONT_SMALL)
                                        .text_color(theme.fg_muted)
                                        .child(SUBTITLE),
                                ),
                        )
                        .child(
                            IconButton::new("scan-close", Icon::X)
                                .tooltip("Close  esc")
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.close_overlay(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .id("scan-body")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .gap(SPACE_8)
                        .p(SPACE_8)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACE_3)
                                .child(field(
                                    "Addresses",
                                    div()
                                        .debug_selector(|| "scan-range".to_owned())
                                        .children(scan.range.clone()),
                                    cx,
                                ))
                                .child(div().text_size(FONT_SMALL).child(range_note)),
                        )
                        .child(field("Look for", protocols, cx))
                        .child(
                            div()
                                .flex()
                                .items_end()
                                .gap(SPACE_6)
                                .child(field("Connection attempts", pace, cx))
                                .child(
                                    div()
                                        .flex_1()
                                        .pb(SPACE_2)
                                        .text_size(FONT_SMALL)
                                        .text_color(theme.fg_muted)
                                        .child(
                                            "Each probe gives up after 0.8 s. Slower is \
                                             gentler on old PLCs and busy networks.",
                                        ),
                                ),
                        )
                        .children(confirm)
                        .when_some(scan.error.clone(), |this, error| {
                            this.child(notice(
                                "scan-error",
                                Icon::CircleAlert,
                                theme.danger,
                                error,
                                &theme,
                            ))
                        })
                        .children(results),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(SPACE_4)
                        .px(SPACE_8)
                        .py(SPACE_6)
                        .border_t_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .child("Only scan networks you are allowed to."),
                        )
                        .when(super::licence::badge_scan(model), |this| {
                            this.child(super::licence::pro_badge(("scan-pro", 0usize), cx))
                        })
                        .when(running, |this| {
                            this.child(
                                Button::new("scan-stop", "Stop")
                                    .icon(Icon::Square)
                                    .on_click(cx.listener(|model, _, _, cx| model.stop_scan(cx))),
                            )
                        })
                        .child(
                            Button::new(
                                "scan-start",
                                if scan.confirm.is_some() {
                                    "Scan anyway"
                                } else if running {
                                    "Scan again"
                                } else {
                                    "Scan"
                                },
                            )
                            .primary()
                            .icon(Icon::Search)
                            .disabled(!matches!(parsed, Some(Ok(_))) || scan.protocols.is_empty())
                            .on_click(cx.listener(|model, _, _, cx| model.start_scan(cx))),
                        ),
                ),
        )
        .into_any_element()
}

/// Progress and the list of what answered, once a scan has started.
fn results(model: &AppModel, theme: &Theme, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let scan = &model.scan;
    let range = scan.scanned?;
    let (done, total) = scan.progress;
    let fraction = if total == 0 {
        0.0
    } else {
        f64::from(done) / f64::from(total)
    };
    let found = scan.hits.len();
    let status = match (scan.running.is_some(), scan.ended) {
        (true, _) => format!("Scanning {range} · {done} of {total} probes · {found} found"),
        (false, Some(true)) => format!("Stopped · {done} of {total} probes · {found} found"),
        (false, _) => format!("Done · {range} · {found} found"),
    };
    let rows = scan.hits.iter().enumerate().map(|(index, hit)| {
        let protocol = hit.protocol();
        div()
            .id(ElementId::NamedInteger("scan-hit".into(), index as u64))
            .debug_selector(move || format!("scan-hit-{index}"))
            .flex()
            .items_center()
            .gap(SPACE_5)
            .px(SPACE_4)
            .py(SPACE_3)
            .rounded(RADIUS_MD)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .on_click(cx.listener(move |model, _, window, cx| {
                model.open_scan_hit(index, window, cx);
            }))
            .child(protocol_badge(
                super::protocol_icon(protocol.protocol()),
                theme.accent,
                px(28.0),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(170.0))
                    .flex_none()
                    .child(
                        div()
                            .font_family(MONO)
                            .text_size(FONT_SMALL)
                            .child(hit.endpoint()),
                    )
                    .child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child(protocol.label()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(truncated(hit.identity())),
                    )
                    .child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child(truncated(hit.note())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(SPACE_2)
                    .text_size(FONT_SMALL)
                    .text_color(theme.accent)
                    .child("New connection")
                    .child(vt_ui::icon(Icon::ChevronRight, ICON_SM, theme.accent)),
            )
    });
    let empty = (found == 0 && scan.running.is_none()).then(|| {
        div()
            .debug_selector(|| "scan-nothing".to_owned())
            .py(SPACE_6)
            .text_center()
            .text_size(FONT_SMALL)
            .text_color(theme.fg_muted)
            .child(
                "Nothing answered. Check the range and that this computer is on that network, \
                 or try a slower pace.",
            )
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(section_label("Found", cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_2)
                    .child(
                        div()
                            .debug_selector(|| "scan-status".to_owned())
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child(status),
                    )
                    .child(
                        div()
                            .h(px(4.0))
                            .w_full()
                            .rounded(RADIUS_SM)
                            .bg(theme.border)
                            .child(
                                div()
                                    .h_full()
                                    .rounded(RADIUS_SM)
                                    .bg(theme.accent)
                                    .w(relative(fraction as f32)),
                            ),
                    ),
            )
            .child(div().flex().flex_col().gap(SPACE_1).children(rows))
            .children(empty)
            .into_any_element(),
    )
}

pub(crate) fn notice(
    id: &'static str,
    glyph: Icon,
    color: gpui::Hsla,
    text: impl Into<gpui::SharedString>,
    theme: &Theme,
) -> AnyElement {
    div()
        .debug_selector(move || id.to_owned())
        .flex()
        .items_center()
        .gap(SPACE_4)
        .px(SPACE_6)
        .py(SPACE_4)
        .rounded(RADIUS_MD)
        .bg(color.alpha(0.1))
        .border_1()
        .border_color(color.alpha(0.3))
        .text_size(FONT_SMALL)
        .text_color(theme.fg)
        .child(vt_ui::icon(glyph, ICON_MD, color))
        .child(div().flex_1().min_w_0().child(text.into()))
        .into_any_element()
}

fn slug(protocol: ScanProtocol) -> &'static str {
    match protocol {
        ScanProtocol::Modbus => "modbus",
        ScanProtocol::S7 => "s7",
        ScanProtocol::Opcua => "opcua",
        ScanProtocol::Mqtt => "mqtt",
        ScanProtocol::MqttTls => "mqtts",
        ScanProtocol::Enip => "enip",
        ScanProtocol::Bacnet => "bacnet",
    }
}

/// `40 s`, `3 min`.
fn duration(seconds: u64) -> String {
    if seconds < 90 {
        format!("{seconds} s")
    } else {
        format!("{} min", seconds.div_ceil(60))
    }
}
