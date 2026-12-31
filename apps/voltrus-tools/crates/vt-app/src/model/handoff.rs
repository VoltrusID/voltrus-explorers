//! Deep links, routed by `vt_app_core::links`:
//!
//! - "Open in Voltrus Tools" from the Explorers
//!   (`voltrus-voltrus-tools://open?…`, `voltrus-tools-mas://open?…` in the
//!   Mac App Store build, read by `vt_app_core::handoff`): the
//!   connection is added to the sidebar and opened, not connected.
//! - "Open in Voltrus Tools" from Voltrus Commissioning
//!   (`voltrus-tools://open?…`, read by `vt_app_core::commissioning`): the
//!   new-connection editor opens filled in, with the point it is for; the
//!   user checks it and presses Save and connect. A link never connects.
//! - The sign-in redirect goes to the licence model; anything else is logged
//!   and dropped.
//!
//! Runs in every build, sold or not.

use std::sync::OnceLock;

use gpui::{AnyWindowHandle, Context, Window};
use vt_app_core::commissioning::{self, CommissioningLink};
use vt_app_core::handoff::{self, Handoff};
use vt_app_core::links::{self, Route};

use super::AppModel;
use super::editor::{Editor, EditorKind};
use super::{Overlay, ToastAction, licence};

type Queue = (
    async_channel::Sender<String>,
    async_channel::Receiver<String>,
);

fn queue() -> &'static Queue {
    static QUEUE: OnceLock<Queue> = OnceLock::new();
    QUEUE.get_or_init(|| async_channel::bounded(8))
}

/// Every deep link the system hands the app: "Open in Voltrus Tools" links
/// wait here for the model, the sign-in redirect goes to the licence model,
/// and anything else is logged and dropped.
pub fn deliver_urls(urls: Vec<String>) {
    let mut sign_in = Vec::new();
    for url in urls {
        match links::route(&url, crate::deep_link::BUILD) {
            Route::Explorer | Route::Commissioning => {
                let _ = queue().0.try_send(url);
            }
            Route::SignIn => sign_in.push(url),
            Route::Unknown => {
                eprintln!("voltrus-tools: ignored a link: {}", links::redacted(&url));
            }
        }
    }
    if !sign_in.is_empty() {
        licence::deliver_urls(sign_in);
    }
}

/// The Explorer's name for the toast, from its slug.
fn explorer_name(slug: &str) -> String {
    let known = match slug {
        "modbus-poll" => "Modbus Poll",
        "bacnet-explorer" => "BACnet Explorer",
        "mqtt-explorer" => "MQTT Explorer",
        "s7-explorer" => "S7 Explorer",
        "opcua-explorer" => "OPC UA Explorer",
        "dnp3-explorer" => "DNP3 Explorer",
        "enip-explorer" => "EtherNet/IP Explorer",
        "serial-monitor" => "Serial Monitor",
        "nats-explorer" => "NATS Explorer",
        "ble-inspector" => "BLE Inspector",
        "can-explorer" => "CAN Explorer",
        "cnc-explorer" => "CNC Explorer",
        "secsgem-explorer" => "SECS/GEM Explorer",
        "mc-fins-explorer" => "MC & FINS Explorer",
        "ethercat-explorer" => "EtherCAT Explorer",
        "logic-analyzer" => "Logic Analyzer",
        _ => "",
    };
    if known.is_empty() {
        slug.split('-')
            .map(|word| {
                let mut chars = word.chars();
                chars.next().map_or_else(String::new, |first| {
                    first.to_uppercase().chain(chars).collect()
                })
            })
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        known.to_owned()
    }
}

impl AppModel {
    /// Read "Open in Voltrus Tools" links for as long as the model lives.
    pub(super) fn start_handoffs(&mut self, window: &Window, cx: &mut Context<Self>) {
        let links = queue().1.clone();
        let handle: AnyWindowHandle = window.window_handle();
        cx.spawn(async move |this, cx| {
            while let Ok(url) = links.recv().await {
                let applied = handle.update(cx, |_, window, cx| {
                    this.update(cx, |model, cx| model.apply_link(&url, window, cx))
                });
                match applied {
                    Ok(Ok(())) => {}
                    // The model is gone.
                    Ok(Err(_)) => break,
                    Err(_) => eprintln!("voltrus-tools: no window to open a link in"),
                }
            }
        })
        .detach();
    }

    /// One queued link, by its route.
    pub fn apply_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        match links::route(url, crate::deep_link::BUILD) {
            Route::Explorer => self.apply_handoff(url, cx),
            Route::Commissioning => self.apply_commissioning(url, window, cx),
            Route::SignIn | Route::Unknown => {
                eprintln!("voltrus-tools: ignored a link: {}", links::redacted(url));
            }
        }
    }

    /// A point from Voltrus Commissioning: the new-connection editor, filled
    /// in from the link and not saved, with the point above its buttons.
    /// Nothing connects until the user presses Save and connect.
    pub fn apply_commissioning(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut link = match commissioning::parse(url) {
            Ok(link) => link,
            Err(error) => {
                eprintln!(
                    "voltrus-tools: refused a Commissioning link ({error}): {}",
                    links::redacted(url)
                );
                self.show_toast(format!("Could not open the link: {error}."), true, cx);
                return;
            }
        };
        let Some(prefill) = link.prefill.clone() else {
            let reason = link.notes.first().cloned().unwrap_or_default();
            self.show_toast(
                format!("From Voltrus Commissioning: {}. {reason}", link.label()),
                false,
                cx,
            );
            return;
        };
        self.restore_previewed_theme(cx);
        let kind = EditorKind::for_spec(&prefill.spec);
        // A connection Community lacks: the upsell, as for any new one.
        if let Some((protocol, role)) = kind.subject()
            && self.licensing.locked(protocol, role)
        {
            self.overlay = Overlay::None;
            self.open_licence_sheet(
                licence::Sheet::Upsell(licence::Upsell::Protocol(protocol, role)),
                cx,
            );
            return;
        }
        link.notes.truncate(4);
        // The next point of a device that already has a connection joins it.
        let joined = self
            .workspace
            .connections
            .iter()
            .filter(|saved| !saved.demo && !self.connection_locked(saved))
            .find_map(|saved| {
                commissioning::merge(&saved.spec, &prefill)
                    .map(|merged| (saved.id, saved.name.clone(), merged))
            });
        if let Some((id, name, merged)) = joined {
            if let Some(prefill) = &mut link.prefill {
                prefill.focus = Some(merged.focus.clone());
            }
            match merged.spec {
                Some(spec) => {
                    link.notes.insert(
                        0,
                        format!("This device is saved as “{name}”: the point is added to it."),
                    );
                    let mut editor = Editor::new(kind, Some((Some(id), name, spec)), window, cx);
                    editor.commissioning = Some(Box::new(link));
                    self.overlay = Overlay::Editor(Box::new(editor));
                    cx.notify();
                }
                None => self.show_commissioning_point(id, &name, &merged.focus, &link, cx),
            }
            return;
        }
        let mut editor = Editor::new(kind, Some((None, prefill.name, prefill.spec)), window, cx);
        editor.commissioning = Some(Box::new(link));
        self.overlay = Overlay::Editor(Box::new(editor));
        cx.notify();
    }

    /// A link's point that `id` already reads: select it and offer its check.
    fn show_commissioning_point(
        &mut self,
        id: vt_app_core::ConnectionId,
        name: &str,
        point: &str,
        link: &CommissioningLink,
        cx: &mut Context<Self>,
    ) {
        self.overlay = Overlay::None;
        self.open_connection(id, cx);
        let listed = self.live.get(&id).and_then(|live| {
            let mut points = live.points.iter();
            points.find(|info| info.name == point).map(|info| info.id)
        });
        match listed {
            Some(listed) => self.select_point(id, listed, cx),
            None => self.live.entry(id).or_default().focus = Some(point.to_owned()),
        }
        self.add_live_check(link, id, Some(point.to_owned()), cx);
        let action = (!self.is_running(id)).then_some(ToastAction::Connect(id));
        self.show_toast_with(
            format!("{} is in “{name}”.", link.label()),
            false,
            action,
            cx,
        );
    }

    /// The Commissioning project's page, from the editor's link.
    pub fn open_commissioning_project(&mut self, cx: &mut Context<Self>) {
        let url = match &self.overlay {
            Overlay::Editor(editor) => editor
                .commissioning
                .as_deref()
                .and_then(|link: &CommissioningLink| link.project_url.clone()),
            _ => None,
        };
        if let Some(url) = url {
            cx.open_url(&url);
        }
    }

    /// Add and open the link's connection, or open the saved one with the
    /// same settings. Nothing connects on its own.
    pub fn apply_handoff(&mut self, url: &str, cx: &mut Context<Self>) {
        let Handoff { from, name, spec } = match handoff::parse(url) {
            Ok(handoff) => handoff,
            Err(error) => {
                self.show_toast(format!("Could not open the link: {error}."), true, cx);
                return;
            }
        };
        let from = from.as_deref().map(explorer_name);
        let Some(spec) = spec else {
            if let Some(from) = from {
                self.show_toast(format!("Opened from {from}."), false, cx);
            }
            return;
        };
        let existing = self
            .workspace
            .connections
            .iter()
            .find(|connection| connection.spec == spec)
            .map(|connection| (connection.id, connection.name.clone()));
        let (message, id) = match existing {
            Some((id, saved)) => {
                self.open_connection(id, cx);
                (format!("“{saved}” was already saved; it is open."), id)
            }
            None => {
                let id = self.workspace.add_connection(name, spec);
                self.open_connection(id, cx);
                // The name is in the sidebar and the tab: the toast stays
                // short, and its button connects.
                let message = match from {
                    Some(from) => format!("Added from {from}."),
                    None => "Added.".to_owned(),
                };
                (message, id)
            }
        };
        let action = (!self.is_running(id)).then_some(ToastAction::Connect(id));
        self.show_toast_with(message, false, action, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_names() {
        assert_eq!(explorer_name("modbus-poll"), "Modbus Poll");
        assert_eq!(explorer_name("enip-explorer"), "EtherNet/IP Explorer");
        assert_eq!(explorer_name("future-thing"), "Future Thing");
    }
}
