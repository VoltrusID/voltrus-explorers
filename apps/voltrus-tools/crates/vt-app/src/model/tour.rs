//! "Try demo": the demo line (`vt_app_core::demo`) on this computer with a
//! watch list of its points, in one click and in every licence.

use gpui::{Context, PathPromptOptions};
use vt_app_core::ConnectionId;
use vt_app_core::demo::{self, Ports};
use vt_engine::templates;
use vt_protocol::{Command as EngineCommand, Role, S7ServerSpec, SessionId, SessionSpec};

use super::{AppModel, watch};
use crate::views::watch::local_time;

#[cfg(test)]
thread_local! {
    /// Ports "Try demo" leaves alone in tests: the demo tests keep off the
    /// low ports the other tests' simulators take at the same time.
    pub static TEST_PORTS_TAKEN: std::cell::RefCell<Vec<u16>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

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
        #[cfg(test)]
        let taken = [taken, TEST_PORTS_TAKEN.with(|ports| ports.borrow().clone())].concat();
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
        self.arm_demo_fault();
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

/// Where "Try demo"'s scripted fault stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fault {
    /// Off, or no demo started.
    #[default]
    Idle,
    /// Fires at this time (ms since the Unix epoch).
    Armed { at_ms: u64 },
    /// Fired at `at_ms`: the gateway broker's session no longer publishes
    /// `point`.
    Fired {
        at_ms: u64,
        connection: ConnectionId,
        session: SessionId,
        point: u32,
    },
}

/// The scripted fault and how long after the demo starts it fires.
#[derive(Debug, Clone, Copy)]
pub struct FaultModel {
    pub state: Fault,
    /// Milliseconds after the demo starts ([`demo::FAULT_AFTER_S`]; tests
    /// shorten it).
    pub after_ms: u64,
}

impl Default for FaultModel {
    fn default() -> Self {
        Self {
            state: Fault::Idle,
            after_ms: demo::FAULT_AFTER_S * 1000,
        }
    }
}

impl AppModel {
    /// The demo's gateway broker connection, if "Try demo" saved one.
    fn demo_gateway(&self) -> Option<ConnectionId> {
        self.workspace
            .connections
            .iter()
            .find(|connection| connection.demo && demo::is_gateway(&connection.spec))
            .map(|connection| connection.id)
    }

    /// Arm the scripted fault for a demo (re)started now, unless it is off
    /// or the gateway is already quiet.
    fn arm_demo_fault(&mut self) {
        if self.workspace.demo_no_fault || self.demo_gateway().is_none() {
            self.demo_fault.state = Fault::Idle;
            return;
        }
        match self.demo_fault.state {
            Fault::Fired {
                connection,
                session,
                ..
            } if self
                .live
                .get(&connection)
                .is_some_and(|live| live.session == Some(session)) => {}
            Fault::Armed { .. } => {}
            _ => {
                self.demo_fault.state = Fault::Armed {
                    at_ms: watch::now() + self.demo_fault.after_ms,
                };
            }
        }
    }

    /// Fire the scripted fault once its time came: the gateway broker stops
    /// publishing [`demo::FAULT_TOPIC`]. Called by the watch list's ticker.
    pub(super) fn demo_fault_tick(&mut self, now_ms: u64, cx: &mut Context<Self>) {
        let Fault::Armed { at_ms } = self.demo_fault.state else {
            return;
        };
        if now_ms < at_ms {
            return;
        }
        // The broker must be running and list its topics; until then the
        // fault waits.
        let Some(connection) = self.demo_gateway() else {
            self.demo_fault.state = Fault::Idle;
            return;
        };
        let Some((session, point)) = self.live.get(&connection).and_then(|live| {
            let session = live.session?;
            let point = live
                .points
                .iter()
                .find(|point| demo::picks(demo::FAULT_TOPIC, &point.name))?;
            Some((session, point.id))
        }) else {
            return;
        };
        self.engine.send(EngineCommand::Mute {
            session,
            point,
            muted: true,
        });
        self.demo_fault.state = Fault::Fired {
            at_ms: now_ms,
            connection,
            session,
            point,
        };
        cx.notify();
    }

    /// The label the demo shows for its scripted fault while the gateway
    /// runs: when it stops, or that it stopped. `None` when there is none.
    pub fn demo_fault_label(&self) -> Option<String> {
        let running = self
            .demo_gateway()
            .is_some_and(|gateway| self.is_running(gateway));
        match self.demo_fault.state {
            Fault::Idle => None,
            _ if !running => None,
            Fault::Armed { at_ms } => Some(demo::fault_label(&local_time(at_ms, false))),
            Fault::Fired { at_ms, .. } => Some(demo::fault_fired_label(&local_time(at_ms, false))),
        }
    }

    /// "Restore gateway": the broker publishes the quiet topic again. The
    /// fault stays off until the demo starts again.
    pub fn restore_demo_gateway(&mut self, cx: &mut Context<Self>) {
        if let Fault::Fired {
            connection,
            session,
            point,
            ..
        } = self.demo_fault.state
            && self
                .live
                .get(&connection)
                .is_some_and(|live| live.session == Some(session))
        {
            self.engine.send(EngineCommand::Mute {
                session,
                point,
                muted: false,
            });
        }
        self.demo_fault.state = Fault::Idle;
        cx.notify();
    }

    /// Turn the demo's scripted fault on (it fires [`demo::FAULT_AFTER_S`]
    /// from now while the demo runs) or off (the gateway publishes again).
    /// Saved with the workspace.
    pub fn set_demo_fault(&mut self, on: bool, cx: &mut Context<Self>) {
        self.workspace.demo_no_fault = !on;
        if on {
            let running = self
                .demo_gateway()
                .is_some_and(|gateway| self.is_running(gateway));
            if running {
                self.arm_demo_fault();
                self.start_watch_ticker(cx);
            }
        } else {
            self.restore_demo_gateway(cx);
        }
        self.save(cx);
        cx.notify();
    }
}

/// The palette's scripted fault commands while the demo runs.
pub fn palette_entries(model: &AppModel) -> Vec<super::palette::Entry> {
    use super::palette::{Command, Entry};
    use vt_ui::Icon;
    let running = model
        .demo_gateway()
        .is_some_and(|gateway| model.is_running(gateway));
    if !running {
        return Vec::new();
    }
    let mut entries = Vec::new();
    if matches!(model.demo_fault.state, Fault::Fired { .. }) {
        entries.push(Entry {
            title: "Restore the demo's MQTT gateway".into(),
            detail: format!(
                "Publish {}{} again: ends the scripted fault",
                demo::MQTT_PREFIX,
                demo::FAULT_TOPIC
            )
            .into(),
            icon: Icon::Play,
            command: Command::RestoreGateway,
        });
    }
    let on = !model.workspace.demo_no_fault;
    entries.push(Entry {
        title: if on {
            "Turn off the demo's scripted fault"
        } else {
            "Turn on the demo's scripted fault"
        }
        .into(),
        detail: if on {
            "Every demo point keeps updating; the MQTT gateway never stops".into()
        } else {
            format!(
                "The MQTT gateway stops publishing {}{} {} s after the demo starts",
                demo::MQTT_PREFIX,
                demo::FAULT_TOPIC,
                demo::FAULT_AFTER_S
            )
            .into()
        },
        icon: Icon::Zap,
        command: Command::DemoFault(!on),
    });
    entries
}
