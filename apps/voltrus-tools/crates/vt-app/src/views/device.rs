//! The Device view: a protocol's own view of the device, for the protocols
//! that have one (an S7 CPU's identity, mode, diagnostics and blocks).

use gpui::prelude::*;
use gpui::{AnyElement, Context};
use vt_app_core::ConnectionId;
use vt_protocol::SessionSpec;
use vt_ui::Icon;
use vt_ui::components::empty_state;

use super::s7;
use crate::model::AppModel;
use crate::model::live::Live;

/// Whether connections of `spec` offer the Device view.
pub fn available(spec: &SessionSpec) -> bool {
    crate::model::s7::has_device_view(spec)
        || matches!(
            spec,
            SessionSpec::HistorianClient(_)
                | SessionSpec::CfxClient(_)
                | SessionSpec::CfxSimulator(_)
        )
}

/// The view's name in the pane's switcher.
pub fn label(spec: &SessionSpec) -> &'static str {
    match spec {
        SessionSpec::S7Client(_) => "PLC",
        SessionSpec::HistorianClient(_) => "Historian",
        SessionSpec::CfxClient(_) | SessionSpec::CfxSimulator(_) => "Line",
        _ => "Device",
    }
}

pub fn render(
    model: &AppModel,
    connection: ConnectionId,
    spec: &SessionSpec,
    live: &Live,
    pane_width: f32,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    match spec {
        SessionSpec::S7Client(_) => s7::plc(connection, live, cx),
        SessionSpec::HistorianClient(_) => super::historian::device(model, connection, cx),
        SessionSpec::CfxClient(_) | SessionSpec::CfxSimulator(_) => {
            super::cfx::line(model, connection, live, pane_width, cx)
        }
        _ => empty_state(
            Icon::Cpu,
            "No device view",
            "This protocol shows its device in the points, trend, traffic and log views.",
            Vec::new(),
            cx,
        )
        .into_any_element(),
    }
}
