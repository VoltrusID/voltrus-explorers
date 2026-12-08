//! The IPC-CFX client and line simulator fields of the connection editor.

use gpui::{App, AppContext as _, Context, Entity};
use vt_app_core::forms::{CfxClientForm, CfxSimulatorForm};
use vt_protocol::{CfxClientSpec, CfxSimulatorSpec, SessionSpec};
use vt_ui::text_input::{InputKind, TextInput};

use super::{AppModel, input};

/// Names of a new client or simulator until the user names it.
pub const NEW_CFX_CLIENT_NAME: &str = "CFX line";
pub const NEW_CFX_SIMULATOR_NAME: &str = "CFX SMT line simulator";

fn secret(
    text: String,
    placeholder: &'static str,
    cx: &mut Context<AppModel>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        TextInput::new(cx)
            .text(text)
            .placeholder(placeholder)
            .secure()
    })
}

pub struct CfxFields {
    pub url: Entity<TextInput>,
    pub username: Entity<TextInput>,
    pub password: Entity<TextInput>,
    pub virtual_host: Entity<TextInput>,
    pub handle: Entity<TextInput>,
    pub addresses: Entity<TextInput>,
    pub ideal_cycles: Entity<TextInput>,
    /// The CA certificate chosen in an open panel: its file name and PEM text.
    pub ca_file: String,
    pub ca_pem: String,
    pub accept_invalid_certs: bool,
    pub sim_bind: Entity<TextInput>,
    pub sim_port: Entity<TextInput>,
    pub sim_prefix: Entity<TextInput>,
    pub sim_takt: Entity<TextInput>,
    pub sim_username: Entity<TextInput>,
    pub sim_password: Entity<TextInput>,
}

impl CfxFields {
    pub(super) fn new(editing: Option<&SessionSpec>, cx: &mut Context<AppModel>) -> Self {
        let client = match editing {
            Some(SessionSpec::CfxClient(spec)) => spec.clone(),
            _ => CfxClientSpec::default(),
        };
        let simulator = match editing {
            Some(SessionSpec::CfxSimulator(spec)) => spec.clone(),
            _ => CfxSimulatorSpec::default(),
        };
        let client = CfxClientForm::from_spec("", &client);
        let simulator = CfxSimulatorForm::from_spec("", &simulator);
        let text = InputKind::Text;
        let unsigned = InputKind::Unsigned;
        Self {
            url: input(
                client.url,
                "amqp://broker:5672 or amqps://broker:5671",
                text,
                true,
                cx,
            ),
            username: input(client.username, "None", text, false, cx),
            password: secret(client.password, "None", cx),
            virtual_host: input(client.virtual_host, "Default", text, true, cx),
            handle: input(client.handle, "VOLTRUS.TOOLS", text, true, cx),
            addresses: input(client.addresses, "/queues/cfx", text, true, cx),
            ideal_cycles: input(
                client.ideal_cycles,
                "LINE1.SMT.PLACER01=3.2, …",
                text,
                true,
                cx,
            ),
            ca_file: client.ca_file,
            ca_pem: client.ca_pem,
            accept_invalid_certs: client.accept_invalid_certs,
            sim_bind: input(simulator.bind, "127.0.0.1", text, true, cx),
            sim_port: input(simulator.port, "5673", unsigned, true, cx),
            sim_prefix: input(simulator.prefix, "LINE1.SMT", text, true, cx),
            sim_takt: input(simulator.takt_s, "4", InputKind::Number, true, cx),
            sim_username: input(simulator.username, "Anyone", text, false, cx),
            sim_password: secret(simulator.password, "None", cx),
        }
    }

    /// Every text field, for Enter to save and Escape to close.
    pub(super) fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![
            self.url.clone(),
            self.username.clone(),
            self.password.clone(),
            self.virtual_host.clone(),
            self.handle.clone(),
            self.addresses.clone(),
            self.ideal_cycles.clone(),
            self.sim_bind.clone(),
            self.sim_port.clone(),
            self.sim_prefix.clone(),
            self.sim_takt.clone(),
            self.sim_username.clone(),
            self.sim_password.clone(),
        ]
    }

    fn text(field: &Entity<TextInput>, cx: &App) -> String {
        field.read(cx).value().to_owned()
    }

    pub fn client_form(&self, name: String, cx: &App) -> CfxClientForm {
        CfxClientForm {
            name,
            url: Self::text(&self.url, cx),
            username: Self::text(&self.username, cx),
            password: Self::text(&self.password, cx),
            ca_file: self.ca_file.clone(),
            ca_pem: self.ca_pem.clone(),
            accept_invalid_certs: self.accept_invalid_certs,
            virtual_host: Self::text(&self.virtual_host, cx),
            handle: Self::text(&self.handle, cx),
            addresses: Self::text(&self.addresses, cx),
            ideal_cycles: Self::text(&self.ideal_cycles, cx),
        }
    }

    pub fn simulator_form(&self, name: String, cx: &App) -> CfxSimulatorForm {
        CfxSimulatorForm {
            name,
            bind: Self::text(&self.sim_bind, cx),
            port: Self::text(&self.sim_port, cx),
            prefix: Self::text(&self.sim_prefix, cx),
            takt_s: Self::text(&self.sim_takt, cx),
            username: Self::text(&self.sim_username, cx),
            password: Self::text(&self.sim_password, cx),
        }
    }
}
