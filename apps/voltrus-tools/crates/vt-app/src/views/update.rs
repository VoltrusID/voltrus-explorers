//! The update banner under the tab bar: "Voltrus Tools X.Y.Z is available ·
//! What's new · Download", and ✕ to hide it for that version. Quiet on
//! purpose: one line, the window's surface colour, no motion. Not compiled
//! into the Mac App Store build.

use gpui::prelude::*;
use gpui::{AnyElement, Context, div};
use vt_ui::Icon;
use vt_ui::components::{Button, IconButton};
use vt_ui::theme::*;

use crate::model::AppModel;

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let version = model.update.offer.clone()?;
    let theme = theme(cx).clone();
    let dot = || div().text_color(theme.fg_dim).child("·");
    Some(
        div()
            .debug_selector(|| "update-banner".to_owned())
            .id("update-banner")
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .gap(SPACE_3)
            .px(SPACE_6)
            .py(SPACE_2)
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.border)
            .text_size(FONT_SMALL)
            .child(vt_ui::icon(Icon::Download, ICON_SM, theme.fg_muted))
            .child(
                div()
                    .debug_selector(|| "update-banner-text".to_owned())
                    .text_color(theme.fg_muted)
                    .child(format!("Voltrus Tools {version} is available")),
            )
            .child(dot())
            .child(
                Button::new("update-whats-new", "What's new")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|model, _, _, cx| model.open_update_notes(cx))),
            )
            .child(dot())
            .child(
                Button::new("update-download", "Download")
                    .ghost()
                    .compact()
                    .tooltip("Opens the download in your browser")
                    .on_click(cx.listener(|model, _, _, cx| model.open_update_download(cx))),
            )
            .child(div().flex_1())
            .child(
                IconButton::new("update-dismiss", Icon::X)
                    .tooltip("Hide until the next version")
                    .on_click(cx.listener(|model, _, _, cx| model.dismiss_update(cx))),
            )
            .into_any_element(),
    )
}
