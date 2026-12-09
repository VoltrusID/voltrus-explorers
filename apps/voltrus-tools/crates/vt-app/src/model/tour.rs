//! "Try demo": the demo line (`vt_app_core::demo`) on this computer with a
//! watch list of its points, in one click and in every licence.

use gpui::{Context, PathPromptOptions};
use vt_app_core::ConnectionId;
use vt_app_core::demo::{self, Ports};
use vt_engine::templates;
use vt_protocol::{Role, S7ServerSpec, SessionSpec};

use super::AppModel;

impl AppModel {
    /// Connections "Try demo" saved, simulators first.
    pub fn demo_connections(&self) -> Vec<ConnectionId> {
        let mut saved: Vec<(bool, ConnectionId)> = self
            .workspace
            .connections
            .iter()
            .filter(|connection| connection.demo)
            .map(|connection| (connection.spec.role() == Role::Client, connection.id))
            .collect();
        saved.sort_by_key(|(client, _)| *client);
        saved.into_iter().map(|(_, id)| id).collect()
    }

    /// Start the demo: its simulators and their clients, a tab per client,
    /// and the watch list with a few points of each. A second run starts
    /// the saved demo again; `point_list` (a register page's CSV) replaces
    /// it with a Modbus PLC serving that list. Returns the first client.
    pub fn try_demo(
        &mut self,
        point_list: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<ConnectionId> {
        let existing = self.demo_connections();
        if point_list.is_none() && !existing.is_empty() {
            return self.restart_demo(&existing, cx);
        }
        // A new point list replaces the saved demo.
        for connection in existing {
            self.stop(connection);
            self.live.remove(&connection);
            self.workspace.remove_connection(connection);
        }
        self.prune_watch();
        let taken: Vec<u16> = self
            .workspace
            .connections
            .iter()
            .filter_map(|connection| match &connection.spec {
                SessionSpec::ModbusSlave(spec) => spec.tcp_port(),
                SessionSpec::MqttBroker(spec) => Some(spec.port),
                SessionSpec::OpcuaServer(spec) => Some(spec.port),
                SessionSpec::S7Server(spec) => Some(spec.port),
                _ => None,
            })
            .collect();
        let ports = match Ports::free(&taken) {
            Ok(ports) => ports,
            Err(error) => {
                self.show_toast(error, true, cx);
                return None;
            }
        };
        let s7 = templates::find_s7(demo::S7_TEMPLATE).map(|template| {
            (
                S7ServerSpec {
                    template: template.id.clone(),
                    ..S7ServerSpec::default()
                },
                templates::s7_client_for(template, demo::HOST, ports.s7),
            )
        });
        let tour = match demo::tour(ports, point_list.as_deref(), s7) {
            Ok(tour) => tour,
            Err(error) => {
                self.show_toast(
                    format!("The demo can't use that point list: {error}"),
                    true,
                    cx,
                );
                return None;
            }
        };
        let mut ids = Vec::new();
        for device in tour.devices {
            let id = self.workspace.add_connection(device.name, device.spec);
            if let Some(saved) = self
                .workspace
                .connections
                .iter_mut()
                .find(|connection| connection.id == id)
            {
                saved.demo = true;
            }
            self.watch
                .pending
                .extend(device.watch.into_iter().map(|pick| (id, pick)));
            ids.push(id);
        }
        self.watch.demo_order = self.watch.pending.clone();
        let first = self.restart_demo(&ids, cx);
        if let Some(warning) = tour.warnings.first() {
            let more = tour.warnings.len() - 1;
            self.show_toast(
                if more > 0 {
                    format!("{warning} (and {more} more notes)")
                } else {
                    warning.clone()
                },
                false,
                cx,
            );
        }
        first
    }

    /// Start `connections` (simulators first), give each client a tab and
    /// show the watch list. Returns the first client.
    fn restart_demo(
        &mut self,
        connections: &[ConnectionId],
        cx: &mut Context<Self>,
    ) -> Option<ConnectionId> {
        let clients: Vec<ConnectionId> = connections
            .iter()
            .copied()
            .filter(|id| {
                self.workspace
                    .connection(*id)
                    .is_some_and(|saved| saved.spec.role() == Role::Client)
            })
            .collect();
        for connection in connections {
            if !self.is_running(*connection) {
                self.connect(*connection, cx);
            }
        }
        for client in &clients {
            self.workspace.open(*client);
        }
        let first = clients.first().copied();
        if let Some(first) = first {
            self.workspace.open(first);
        }
        self.workspace.ui.watch_open = true;
        self.start_watch_ticker(cx);
        self.save(cx);
        cx.notify();
        first
    }

    /// "Try the demo with your point list…": a register page's CSV in the
    /// demo's Modbus PLC.
    pub fn try_demo_with_points(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use point list".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = std::fs::read_to_string(&path);
            let _ = this.update(cx, |model, cx| match read {
                Ok(text) => {
                    model.try_demo(Some(text), cx);
                }
                Err(error) => model.show_toast(
                    format!("Could not read {}: {error}", path.display()),
                    true,
                    cx,
                ),
            });
        })
        .detach();
    }
}
