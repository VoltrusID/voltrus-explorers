//! The CAN client and simulator fields of the connection editor, with the
//! adapter picker's state.

use gpui::{App, Context, Entity, Task};
use vt_app_core::forms::{CanAdapterKind, CanClientForm, CanSimulatorForm};
use vt_protocol::{CanAdapters, CanClientSpec, CanDbc, CanSimulatorSpec, SessionId, SessionSpec};
use vt_ui::text_input::{InputKind, TextInput};

use super::{AppModel, input};

/// Names of a new client or simulator until the user names them.
pub const NEW_CAN_CLIENT_NAME: &str = "CAN bus";
pub const NEW_CAN_SIMULATOR_NAME: &str = "CAN genset simulator";

pub struct CanFields {
    pub kind: CanAdapterKind,
    pub port: Entity<TextInput>,
    pub serial_baud: Entity<TextInput>,
    pub device: Entity<TextInput>,
    pub channel: Entity<TextInput>,
    pub ifname: Entity<TextInput>,
    pub bus: Entity<TextInput>,
    pub bitrate: u32,
    pub data_bitrate: Option<u32>,
    pub listen_only: bool,
    pub dbc: CanDbc,
    /// What the chosen DBC holds (`17 messages, 112 signals`).
    pub dbc_summary: Option<String>,
    // Simulator
    pub sim_bus: Entity<TextInput>,
    pub fd: bool,
    // Adapter picker
    /// The last list of adapters, kept while a refresh runs.
    pub adapters: Option<Result<CanAdapters, String>>,
    /// The refresh the picker waits for.
    pub request: Option<SessionId>,
    /// Lists the adapters every few seconds while the editor is open.
    pub _refresh: Option<Task<()>>,
}

impl CanFields {
    /// Fields for `editing` when it is a CAN connection, defaults otherwise.
    pub(super) fn new(editing: Option<&SessionSpec>, cx: &mut Context<AppModel>) -> Self {
        let client = match editing {
            Some(SessionSpec::CanClient(spec)) => spec.clone(),
            _ => CanClientSpec::default(),
        };
        let simulator = match editing {
            Some(SessionSpec::CanSimulator(spec)) => spec.clone(),
            _ => CanSimulatorSpec::default(),
        };
        let dbc_summary = dbc_summary(&client.dbc);
        let mut client = CanClientForm::from_spec("", &client);
        let simulator = CanSimulatorForm::from_spec("", &simulator);
        // A simulator's adapter fills the same fields a client's does.
        if matches!(editing, Some(SessionSpec::CanSimulator(_))) {
            client.kind = simulator.kind;
            client.port.clone_from(&simulator.port);
            client.serial_baud.clone_from(&simulator.serial_baud);
            client.device.clone_from(&simulator.device);
            client.channel.clone_from(&simulator.channel);
            client.ifname.clone_from(&simulator.ifname);
            client.bitrate = simulator.bitrate;
            client.data_bitrate = simulator.data_bitrate;
        }
        let text = InputKind::Text;
        Self {
            kind: client.kind,
            port: input(client.port, "/dev/cu.usbmodem1", text, true, cx),
            serial_baud: input(client.serial_baud, "115200", InputKind::Unsigned, true, cx),
            device: input(client.device, "The first one", text, true, cx),
            channel: input(client.channel, "1", InputKind::Unsigned, true, cx),
            ifname: input(client.ifname, "can0", text, true, cx),
            bus: input(client.bus, vt_protocol::CAN_VIRTUAL_BUS, text, true, cx),
            bitrate: client.bitrate,
            data_bitrate: client.data_bitrate,
            listen_only: client.listen_only,
            dbc: client.dbc,
            dbc_summary,
            sim_bus: input(simulator.bus, vt_protocol::CAN_VIRTUAL_BUS, text, true, cx),
            fd: simulator.fd,
            adapters: None,
            request: None,
            _refresh: None,
        }
    }

    /// Every text field, for Enter to save and Escape to close.
    pub(super) fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![
            self.port.clone(),
            self.serial_baud.clone(),
            self.device.clone(),
            self.channel.clone(),
            self.ifname.clone(),
            self.bus.clone(),
            self.sim_bus.clone(),
        ]
    }

    fn text(field: &Entity<TextInput>, cx: &App) -> String {
        field.read(cx).value().to_owned()
    }

    pub fn client_form(&self, name: String, cx: &App) -> CanClientForm {
        CanClientForm {
            name,
            kind: self.kind,
            port: Self::text(&self.port, cx),
            serial_baud: Self::text(&self.serial_baud, cx),
            device: Self::text(&self.device, cx),
            channel: Self::text(&self.channel, cx),
            ifname: Self::text(&self.ifname, cx),
            bus: Self::text(&self.bus, cx),
            bitrate: self.bitrate,
            data_bitrate: self.data_bitrate,
            listen_only: self.listen_only,
            dbc: self.dbc.clone(),
        }
    }

    pub fn simulator_form(&self, name: String, cx: &App) -> CanSimulatorForm {
        CanSimulatorForm {
            name,
            kind: self.kind,
            bus: Self::text(&self.sim_bus, cx),
            port: Self::text(&self.port, cx),
            serial_baud: Self::text(&self.serial_baud, cx),
            device: Self::text(&self.device, cx),
            channel: Self::text(&self.channel, cx),
            ifname: Self::text(&self.ifname, cx),
            bitrate: self.bitrate,
            data_bitrate: self.data_bitrate,
            fd: self.fd,
        }
    }
}

/// What a DBC holds, for the editor; `None` without one.
pub fn dbc_summary(dbc: &CanDbc) -> Option<String> {
    let text = match dbc {
        CanDbc::None => return None,
        CanDbc::Simulator => vt_engine::can::DEMO_DBC,
        CanDbc::File { text, .. } => text.as_str(),
    };
    Some(
        vt_engine::can::dbc_summary(text)
            .unwrap_or_else(|error| format!("Does not parse: {error}")),
    )
}
