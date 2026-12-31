//! Small stateless building blocks. Every colour comes from the active theme,
//! except the Voltrus logo, which keeps its brand colours in every theme.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClickEvent, Div, Element, ElementId, EmptyView,
    FontWeight, GlobalElementId, Hsla, InspectorElementId, LayoutId, Pixels, ShapedLine,
    SharedString, Stateful, Style, TextAlign, TextStyle, Window, div, img, point, px, size,
    transparent_black,
};

use crate::icon::{Icon, icon};
use crate::theme::*;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// A text button, optionally with a leading icon.
#[derive(IntoElement)]
#[must_use]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    kind: ButtonKind,
    compact: bool,
    disabled: bool,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            kind: ButtonKind::Secondary,
            compact: false,
            disabled: false,
            tooltip: None,
            on_click: None,
        }
    }

    pub fn kind(mut self, kind: ButtonKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn primary(self) -> Self {
        self.kind(ButtonKind::Primary)
    }

    pub fn ghost(self) -> Self {
        self.kind(ButtonKind::Ghost)
    }

    pub fn danger(self) -> Self {
        self.kind(ButtonKind::Danger)
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Shortcuts in it (`⌘B`) are spelled for the platform (`Ctrl+B`).
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(crate::shortcut(&text.into()).into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let (background, foreground, border, hover) = match self.kind {
            ButtonKind::Primary => (
                theme.accent,
                theme.accent_fg,
                theme.accent,
                theme.accent.opacity(0.88),
            ),
            ButtonKind::Secondary => (
                transparent_black(),
                theme.fg,
                theme.border_strong,
                theme.hover,
            ),
            ButtonKind::Ghost => (
                transparent_black(),
                theme.fg_muted,
                transparent_black(),
                theme.hover,
            ),
            ButtonKind::Danger => (
                theme.danger.alpha(0.1),
                theme.danger,
                theme.danger.alpha(0.35),
                theme.danger.alpha(0.18),
            ),
        };
        let height = if self.compact { CONTROL_SM } else { CONTROL_MD };
        // The keyboard focus ring: Tab reaches every enabled button, and
        // Enter or Space clicks the focused one.
        let ring = if self.kind == ButtonKind::Primary {
            theme.fg
        } else {
            theme.accent
        };
        div()
            // Interaction tests find the control by its id (a no-op outside them).
            .debug_selector(|| self.id.to_string())
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(SPACE_3)
            .h(height)
            .px(if self.compact { SPACE_6 } else { SPACE_7 })
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(background)
            .text_color(foreground)
            .text_size(if self.compact { FONT_SMALL } else { FONT_BODY })
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .when_some(self.icon, |this, glyph| {
                this.child(icon(glyph, ICON_MD, foreground))
            })
            .child(self.label)
            .when(self.disabled, |this| this.opacity(0.45))
            .when(!self.disabled, |this| {
                this.cursor_pointer()
                    .tab_index(0)
                    .focus(move |style| style.border_color(ring))
                    .hover(move |style| style.bg(hover))
                    .when_some(self.on_click, |this, handler| {
                        this.on_click(move |event, window, cx| handler(event, window, cx))
                    })
            })
            .when_some(self.tooltip, |this, text| {
                this.tooltip(move |_, cx| Tooltip::view(text.clone(), cx))
            })
    }
}

/// A square icon-only button.
#[derive(IntoElement)]
#[must_use]
pub struct IconButton {
    id: ElementId,
    icon: Icon,
    size: Pixels,
    color: Option<Hsla>,
    active: bool,
    disabled: bool,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon: Icon) -> Self {
        Self {
            id: id.into(),
            icon,
            size: CONTROL_SM,
            color: None,
            active: false,
            disabled: false,
            tooltip: None,
            on_click: None,
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Shortcuts in it (`⌘B`) are spelled for the platform (`Ctrl+B`).
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(crate::shortcut(&text.into()).into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let color = self.color.unwrap_or(if self.active {
            theme.fg
        } else {
            theme.fg_muted
        });
        let hover = theme.hover;
        let ring = theme.accent;
        let glyph = if self.size > CONTROL_SM {
            ICON_LG
        } else {
            ICON_MD
        };
        div()
            // Interaction tests find the control by its id (a no-op outside them).
            .debug_selector(|| self.id.to_string())
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(self.size)
            .rounded_full()
            // Transparent until focused, so the ring does not move the icon.
            .border_1()
            .border_color(transparent_black())
            .when(self.active, |this| this.bg(theme.selected))
            .child(icon(self.icon, glyph, color))
            .when(self.disabled, |this| this.opacity(0.4))
            .when(!self.disabled, |this| {
                this.cursor_pointer()
                    .tab_index(0)
                    .focus(move |style| style.border_color(ring))
                    .hover(move |style| style.bg(hover))
                    .when_some(self.on_click, |this, handler| {
                        this.on_click(move |event, window, cx| handler(event, window, cx))
                    })
            })
            .when_some(self.tooltip, |this, text| {
                this.tooltip(move |_, cx| Tooltip::view(text.clone(), cx))
            })
    }
}

/// The floating label of a hovered control.
#[derive(Debug)]
pub struct Tooltip {
    text: SharedString,
}

impl Tooltip {
    pub fn view(text: SharedString, cx: &mut App) -> gpui::AnyView {
        cx.new(|_| Self { text }).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        div()
            .max_w(px(320.0))
            .px(SPACE_4)
            .py(SPACE_2)
            .rounded(RADIUS_MD)
            .bg(theme.elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow(theme.shadow(Elevation::Popover))
            .text_size(FONT_SMALL)
            .text_color(theme.fg)
            .child(self.text.clone())
    }
}

/// One line of text that ends in "…" when its box is narrower than the text.
///
/// GPUI's `truncate()` decides where to cut while the layout measures the
/// text, and keeps the first measurement of a frame. Taffy often asks for the
/// min- or max-content size first, so the whole text is laid out and then
/// clipped by the box without an ellipsis. This element reports the whole
/// line as its size but lets the layout shrink it to any width (its minimum
/// is zero), and cuts the text to its final bounds just before painting.
///
/// It inherits font, size, weight, colour and alignment from its parent, like
/// a plain string child. Give the parent (or this element, as a flex item) a
/// constrained width: `flex_1().min_w_0()`, `w(..)` or `max_w(..)`.
#[must_use]
pub struct Truncated {
    text: SharedString,
    /// Set at prepaint: whether the text was cut.
    clipped: Option<Rc<Cell<bool>>>,
}

/// One line of `text`, cut with an ellipsis to the width it is given. See
/// [`Truncated`]; [`truncated_with_tooltip`] also shows the whole text on
/// hover.
pub fn truncated(text: impl Into<SharedString>) -> Truncated {
    let text: SharedString = text.into();
    // A shaped line cannot hold line breaks.
    let text = if text.contains(['\n', '\r']) {
        text.replace(['\n', '\r'], " ").into()
    } else {
        text
    };
    Truncated {
        text,
        clipped: None,
    }
}

/// [`truncated`] text in a hoverable box that shows the whole text in a
/// tooltip when it was cut. `id` must be unique among its siblings.
pub fn truncated_with_tooltip(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
) -> Stateful<Div> {
    let mut line = truncated(text);
    let full = line.text.clone();
    let clipped = Rc::new(Cell::new(false));
    line.clipped = Some(clipped.clone());
    div()
        .id(id)
        .min_w_0()
        .overflow_hidden()
        .child(line)
        .tooltip(move |_, cx| {
            if clipped.get() {
                Tooltip::view(full.clone(), cx)
            } else {
                cx.new(|_| EmptyView).into()
            }
        })
}

/// What [`Truncated`] measured: its inherited text style and the width of
/// the whole line.
pub struct TruncatedLayout {
    style: TextStyle,
    font_size: Pixels,
    line_height: Pixels,
    full_width: Pixels,
}

/// `width` rounded up to whole pixels of the screen. Layout rounds both edges
/// of a box to screen pixels: a box with a fraction in its width can come out
/// a pixel narrower than its text, which was then cut (at 125 % scaling,
/// "MQTT" read "MQ…").
fn whole_pixels(width: Pixels, scale: f32) -> Pixels {
    px((f32::from(width) * scale).ceil() / scale)
}

impl IntoElement for Truncated {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Truncated {
    type RequestLayoutState = TruncatedLayout;
    type PrepaintState = Option<ShapedLine>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style
            .line_height
            .to_pixels(font_size.into(), window.rem_size());
        let full_width = window
            .text_system()
            .shape_line(
                self.text.clone(),
                font_size,
                &[style.to_run(self.text.len())],
                None,
            )
            .width;
        let whole_width = whole_pixels(full_width, window.scale_factor());
        let mut layout = Style::default();
        // Shrinks to nothing as a flex item; the text is cut to fit.
        layout.min_size.width = px(0.0).into();
        let layout_id = window.request_measured_layout(layout, move |known, available, _, _| {
            // Content-sized boxes get the whole line: a min-content of zero
            // would collapse them to the ellipsis. Shrinking comes from the
            // zero minimum width above, or a `min_w_0` or `overflow_hidden`
            // parent.
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(room) => whole_width.min(room),
                AvailableSpace::MinContent | AvailableSpace::MaxContent => whole_width,
            });
            size(width, known.height.unwrap_or(line_height))
        });
        (
            layout_id,
            TruncatedLayout {
                style,
                font_size,
                line_height,
                full_width,
            },
        )
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let mut runs = vec![layout.style.to_run(self.text.len())];
        // The shaped width includes kerning the per-character cut does not,
        // so a line that fits as shaped is never cut.
        let fits = layout.full_width <= bounds.size.width + px(0.5);
        let text = if fits {
            self.text.clone()
        } else {
            cx.text_system()
                .line_wrapper(layout.style.font(), layout.font_size)
                .truncate_line(self.text.clone(), bounds.size.width, "…", &mut runs)
        };
        if let Some(clipped) = &self.clipped {
            clipped.set(text.len() != self.text.len());
        }
        Some(
            window
                .text_system()
                .shape_line(text, layout.font_size, &runs, None),
        )
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        line: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(line) = line.take() else {
            return;
        };
        let room = (bounds.size.width - line.width).max(px(0.0));
        let offset = match layout.style.text_align {
            TextAlign::Left => px(0.0),
            TextAlign::Center => room * 0.5,
            TextAlign::Right => room,
        };
        let origin = point(bounds.origin.x + offset, bounds.origin.y);
        // Painting only fails when a glyph cannot be rasterised; the line is
        // then left out, as GPUI's own text does.
        let _ = line.paint(origin, layout.line_height, window, cx);
    }
}

/// A small filled circle, e.g. a session state.
pub fn status_dot(color: Hsla) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(8.0))
        .rounded_full()
        .bg(color)
        .border_2()
        .border_color(color.opacity(0.25))
}

/// A rounded tinted label.
pub fn pill(text: impl Into<SharedString>, color: Hsla) -> impl IntoElement {
    div()
        .flex_none()
        .px(SPACE_4)
        .py(px(1.0))
        .rounded_full()
        .bg(color.opacity(0.14))
        .text_color(color)
        .text_size(FONT_CAPTION)
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .child(text.into())
}

/// A tinted square with a protocol's icon, identifying a protocol or connection.
pub fn protocol_badge(glyph: Icon, color: Hsla, size: Pixels) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(RADIUS_MD)
        .bg(color.opacity(0.16))
        .border_1()
        .border_color(color.opacity(0.3))
        .child(icon(glyph, size * 0.58, color))
}

/// Voltrus brand green (the logo's stroke).
pub const BRAND_GREEN: u32 = 0x00e676;

/// The Voltrus Tools mark: the app icon's plate tile (the Voltrus icon
/// family, direction A), `size` square. Below 32 pt it takes the small
/// variant (bigger plate, no V-cut detail), as the icon's small slots do.
/// Brand colours are fixed so the mark reads the same in light and dark
/// themes.
pub fn brand_mark(size: Pixels) -> impl IntoElement {
    img(brand_mark_asset(size)).flex_none().size(size)
}

/// The bundled image `brand_mark` draws at `size`.
pub fn brand_mark_asset(size: Pixels) -> &'static str {
    if size < px(32.0) {
        "brand/voltrus-tools-small.png"
    } else {
        "brand/voltrus-tools.png"
    }
}

/// A small heading over a group of controls.
pub fn section_label(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let theme = theme(cx);
    div()
        .text_size(FONT_SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.fg_dim)
        .child(text.into())
}

/// A keyboard shortcut hint, e.g. `⌘K` (`Ctrl+K` off macOS).
pub fn kbd(keys: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let keys: SharedString = crate::shortcut(&keys.into()).into();
    let theme = theme(cx);
    div()
        .flex_none()
        .px(SPACE_2)
        .rounded(RADIUS_SM)
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_size(FONT_CAPTION)
        .text_color(theme.fg_muted)
        .font_family(MONO)
        .child(keys)
}

/// A labelled form row: the label above, the control below.
pub fn field(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    let theme = theme(cx);
    div()
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .min_w_0()
        .child(
            div()
                .text_size(FONT_SMALL)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .child(label.into()),
        )
        .child(control)
}

/// One option of a [`segmented`] control.
pub struct Segment {
    pub label: SharedString,
    pub icon: Option<Icon>,
    pub selected: bool,
    /// Show only the icon, with the label as a tooltip (narrow spaces).
    pub icon_only: bool,
    pub on_click: ClickHandler,
}

impl Segment {
    pub fn new(
        label: impl Into<SharedString>,
        selected: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            icon: None,
            selected,
            icon_only: false,
            on_click: Box::new(on_click),
        }
    }

    #[must_use]
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Drop the label when `icon_only` holds and the segment has an icon.
    #[must_use]
    pub fn icon_only(mut self, icon_only: bool) -> Self {
        self.icon_only = icon_only;
        self
    }
}

/// A row of mutually exclusive options.
pub fn segmented(id: impl Into<ElementId>, segments: Vec<Segment>, cx: &App) -> AnyElement {
    let theme = theme(cx);
    let id: ElementId = id.into();
    // The selected segment is a raised thumb on the sunken track: white with
    // a shadow in light themes, a clearly lighter fill in dark ones (where
    // `elevated` is too close to `surface` to read as selected). Its icon
    // takes the accent, as the palette's selected row does.
    let selected_bg = if theme.dark {
        theme.fg.alpha(0.14)
    } else {
        theme.elevated
    };
    let (selected_fg, fg, hover) = (theme.fg, theme.fg_muted, theme.hover);
    let (selected_icon, icon_color) = (theme.accent, theme.fg_dim);
    let selected_border = theme.border_strong;
    let shadow = theme.shadow(Elevation::Raised);
    let border = theme.border;
    let ring = theme.accent;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded_full()
        .bg(theme.surface)
        .border_1()
        .border_color(border)
        .children(
            segments
                .into_iter()
                .enumerate()
                .map(move |(index, segment)| {
                    let color = if segment.selected { selected_fg } else { fg };
                    let glyph_color = if segment.selected {
                        selected_icon
                    } else {
                        icon_color
                    };
                    let shadow = shadow.clone();
                    let handler = segment.on_click;
                    let icon_only = segment.icon_only && segment.icon.is_some();
                    let label = segment.label;
                    let segment_id = ElementId::NamedInteger(
                        SharedString::from(format!("{id}-segment")),
                        u64::try_from(index).unwrap_or(0),
                    );
                    div()
                        .debug_selector(|| segment_id.to_string())
                        .id(segment_id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(SPACE_2)
                        .h(px(26.0))
                        .when(icon_only, |this| this.w(px(34.0)))
                        .when(!icon_only, |this| this.px(SPACE_6))
                        .rounded_full()
                        .text_size(FONT_SMALL)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color)
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .tab_index(0)
                        // Every segment carries a border, transparent unless
                        // selected, so the focus ring does not shift the row.
                        .border_1()
                        .border_color(transparent_black())
                        .focus(move |style| style.border_color(ring))
                        .when(segment.selected, |this| {
                            this.bg(selected_bg)
                                .border_color(selected_border)
                                .shadow(shadow)
                        })
                        .when(!segment.selected, |this| {
                            this.hover(move |style| style.bg(hover))
                        })
                        .when_some(segment.icon, |this, glyph| {
                            this.child(icon(glyph, ICON_SM, glyph_color))
                        })
                        .map(|this| {
                            if icon_only {
                                this.tooltip(move |_, cx| Tooltip::view(label.clone(), cx))
                            } else {
                                this.child(label)
                            }
                        })
                        .on_click(move |event, window, cx| handler(event, window, cx))
                }),
        )
        .into_any_element()
}

/// A check box with its label; the whole row toggles.
pub fn checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let id: ElementId = id.into();
    let theme = theme(cx);
    div()
        .debug_selector(|| id.to_string())
        .id(id)
        .flex()
        .items_center()
        .gap(SPACE_4)
        .cursor_pointer()
        .on_click(on_click)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .rounded(RADIUS_SM)
                .border_1()
                .border_color(if checked {
                    theme.accent
                } else {
                    theme.border_strong
                })
                .bg(if checked { theme.accent } else { theme.bg })
                .when(checked, |this| {
                    this.child(icon(Icon::Check, ICON_SM, theme.accent_fg))
                }),
        )
        .child(div().text_size(FONT_BODY).child(label.into()))
}

/// A centred message for an empty area, with optional actions below.
pub fn empty_state(
    glyph: Icon,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> impl IntoElement {
    let theme = theme(cx);
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(SPACE_4)
        .p(SPACE_10)
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(44.0))
                .rounded(RADIUS_XL)
                .bg(theme.accent_soft)
                .child(icon(glyph, px(22.0), theme.accent)),
        )
        .child(
            div()
                .text_size(FONT_TITLE)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(420.0))
                .text_center()
                .text_size(FONT_BODY)
                .text_color(theme.fg_muted)
                .child(body.into()),
        )
        .when(!actions.is_empty(), |this| {
            this.child(div().flex().gap(SPACE_4).pt(SPACE_4).children(actions))
        })
}

/// A 1px rule.
pub fn divider(cx: &App) -> impl IntoElement {
    div().flex_none().h(px(1.0)).w_full().bg(theme(cx).border)
}

#[cfg(test)]
mod tests {
    use gpui::{AssetSource, px};

    use super::{brand_mark_asset, whole_pixels};
    use crate::Assets;

    #[test]
    fn a_line_keeps_its_width_wherever_it_starts() {
        // Layout rounds both edges of a box to screen pixels.
        let laid_out = |x: f32, width: f32, scale: f32| {
            (((x + width) * scale).round() - (x * scale).round()) / scale
        };
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for step in 0..200 {
                let x = 100.0 + step as f32 * 0.13;
                let text = 40.0 + step as f32 * 0.37;
                let width = f32::from(whole_pixels(px(text), scale));
                let got = laid_out(x, width, scale);
                assert!(got > text - 0.01, "{text} at {x}, scale {scale}: {got}");
            }
        }
        assert!(
            laid_out(0.4, 42.3, 1.25) < 42.3 - 0.5,
            "what it guards against"
        );
    }

    #[test]
    fn the_brand_mark_is_the_bundled_plate_icon() {
        let small = brand_mark_asset(px(28.0));
        let large = brand_mark_asset(px(48.0));
        assert_eq!(small, "brand/voltrus-tools-small.png");
        assert_eq!(large, "brand/voltrus-tools.png");
        for path in [small, large] {
            let bytes = Assets.load(path).ok().flatten().expect("bundled");
            assert!(bytes.starts_with(b"\x89PNG"), "{path} is a PNG");
        }
    }
}
