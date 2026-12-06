//! "Open in Voltrus Tools" links from the Explorers
//! (`voltrus-voltrus-tools://open?…`, read by `vt_app_core::handoff`): the
//! connection is added to the sidebar and opened, not connected. Runs in
//! every build, sold or not.

use std::sync::OnceLock;

use gpui::Context;
use vt_app_core::handoff::{self, Handoff};

use super::AppModel;

type Queue = (
    async_channel::Sender<String>,
    async_channel::Receiver<String>,
);

fn queue() -> &'static Queue {
    static QUEUE: OnceLock<Queue> = OnceLock::new();
    QUEUE.get_or_init(|| async_channel::bounded(8))
}

/// Every deep link the system hands the app: "Open in Voltrus Tools" links
/// wait here for the model, the rest (the sign-in redirect) go to the
/// licence model.
pub fn deliver_urls(urls: Vec<String>) {
    let (handoffs, rest): (Vec<_>, Vec<_>) =
        urls.into_iter().partition(|url| handoff::is_handoff(url));
    for url in handoffs {
        let _ = queue().0.try_send(url);
    }
    if !rest.is_empty() {
        super::licence::deliver_urls(rest);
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
    pub(super) fn start_handoffs(&mut self, cx: &mut Context<Self>) {
        let links = queue().1.clone();
        cx.spawn(async move |this, cx| {
            while let Ok(url) = links.recv().await {
                if this
                    .update(cx, |model, cx| model.apply_handoff(&url, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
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
        let message = match existing {
            Some((id, saved)) => {
                self.open_connection(id, cx);
                format!("“{saved}” was already saved; it is open.")
            }
            None => {
                let id = self.workspace.add_connection(name, spec);
                self.open_connection(id, cx);
                // The name is in the sidebar and the tab: the toast stays short.
                match from {
                    Some(from) => format!("Added from {from}. Press Connect when ready."),
                    None => "Added. Press Connect when ready.".to_owned(),
                }
            }
        };
        self.show_toast(message, false, cx);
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
