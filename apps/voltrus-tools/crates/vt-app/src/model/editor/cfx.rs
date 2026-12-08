//! The IPC-CFX client and line simulator fields of the connection editor.

use gpui::{App, AppContext as _, Context, Entity};
use vt_app_core::forms::{CfxClientForm, CfxSimulatorForm, Field, FormError};
use vt_protocol::{CfxAuthMode, CfxClientSpec, CfxSimulatorSpec, SessionSpec};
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
    pub auth: CfxAuthMode,
    pub username: Entity<TextInput>,
    pub password: Entity<TextInput>,
    /// The client certificate and key chosen in open panels (see [`vt_app_core::forms::CfxClientForm`]), and
    /// the key's or bundle's password.
    pub client_cert_file: String,
    pub client_cert_pem: String,
    pub client_key_file: String,
    pub client_key_pem: String,
    pub client_pkcs12: String,
    pub client_key_password: Entity<TextInput>,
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
    /// The simulator's TLS (see [`vt_app_core::forms::CfxSimulatorForm`]).
    pub sim_tls: bool,
    pub sim_ca_pem: String,
    pub sim_ca_key: String,
    pub sim_own_certificate: bool,
    pub sim_cert_file: String,
    pub sim_cert_pem: String,
    pub sim_key_file: String,
    pub sim_key_pem: String,
    pub sim_pkcs12: String,
    pub sim_key_password: Entity<TextInput>,
    pub sim_require_client_cert: bool,
    pub sim_client_ca_file: String,
    pub sim_client_ca_pem: String,
}

impl CfxFields {
    pub(super) fn new(editing: Option<&SessionSpec>, cx: &mut Context<AppModel>) -> Self {
        let client = match editing {
            Some(SessionSpec::CfxClient(spec)) => (**spec).clone(),
            _ => CfxClientSpec::default(),
        };
        let simulator = match editing {
            Some(SessionSpec::CfxSimulator(spec)) => (**spec).clone(),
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
            auth: client.auth,
            username: input(client.username, "cfx", text, false, cx),
            password: secret(client.password, "None", cx),
            client_cert_file: client.client_cert_file,
            client_cert_pem: client.client_cert_pem,
            client_key_file: client.client_key_file,
            client_key_pem: client.client_key_pem,
            client_pkcs12: client.client_pkcs12,
            client_key_password: secret(client.client_key_password, "None", cx),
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
            sim_tls: simulator.tls,
            sim_ca_pem: simulator.ca_pem,
            sim_ca_key: simulator.ca_key,
            sim_own_certificate: simulator.own_certificate,
            sim_cert_file: simulator.cert_file,
            sim_cert_pem: simulator.cert_pem,
            sim_key_file: simulator.key_file,
            sim_key_pem: simulator.key_pem,
            sim_pkcs12: simulator.pkcs12,
            sim_key_password: secret(simulator.key_password, "None", cx),
            sim_require_client_cert: simulator.require_client_cert,
            sim_client_ca_file: simulator.client_ca_file,
            sim_client_ca_pem: simulator.client_ca_pem,
        }
    }

    /// Every text field, for Enter to save and Escape to close.
    pub(super) fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![
            self.url.clone(),
            self.username.clone(),
            self.password.clone(),
            self.client_key_password.clone(),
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
            self.sim_key_password.clone(),
        ]
    }

    fn text(field: &Entity<TextInput>, cx: &App) -> String {
        field.read(cx).value().to_owned()
    }

    pub fn client_form(&self, name: String, cx: &App) -> CfxClientForm {
        CfxClientForm {
            name,
            url: Self::text(&self.url, cx),
            auth: self.auth,
            username: Self::text(&self.username, cx),
            password: Self::text(&self.password, cx),
            client_cert_file: self.client_cert_file.clone(),
            client_cert_pem: self.client_cert_pem.clone(),
            client_key_file: self.client_key_file.clone(),
            client_key_pem: self.client_key_pem.clone(),
            client_pkcs12: self.client_pkcs12.clone(),
            client_key_password: Self::text(&self.client_key_password, cx),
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
            tls: self.sim_tls,
            ca_pem: self.sim_ca_pem.clone(),
            ca_key: self.sim_ca_key.clone(),
            own_certificate: self.sim_own_certificate,
            cert_file: self.sim_cert_file.clone(),
            cert_pem: self.sim_cert_pem.clone(),
            key_file: self.sim_key_file.clone(),
            key_pem: self.sim_key_pem.clone(),
            pkcs12: self.sim_pkcs12.clone(),
            key_password: Self::text(&self.sim_key_password, cx),
            require_client_cert: self.sim_require_client_cert,
            client_ca_file: self.sim_client_ca_file.clone(),
            client_ca_pem: self.sim_client_ca_pem.clone(),
        }
    }
}

/// Load the client certificate as connecting will, so a wrong key or password shows in the editor. A team
/// connection whose key stays in another member's vault is not checked here.
pub(super) fn check_client(
    built: (String, CfxClientSpec),
) -> Result<(String, CfxClientSpec), FormError> {
    let (_, spec) = &built;
    let has_key = !spec.client_key_pem.is_empty() || !spec.client_pkcs12.is_empty();
    if has_key && let Err(message) = vt_engine::cfx_tls::check_client(spec) {
        return Err(FormError {
            field: if message.contains("private key") || message.contains("password") {
                Field::PrivateKey
            } else {
                Field::Certificate
            },
            message,
        });
    }
    Ok(built)
}

/// Build the simulator's TLS as starting it will.
pub(super) fn check_simulator(
    built: (String, CfxSimulatorSpec),
) -> Result<(String, CfxSimulatorSpec), FormError> {
    let (_, spec) = &built;
    let has_keys = !spec.ca_key.is_empty()
        && (!spec.own_certificate() || !spec.key_pem.is_empty() || !spec.pkcs12.is_empty());
    if spec.tls
        && has_keys
        && let Err(message) = vt_engine::cfx_tls::check_simulator(spec)
    {
        return Err(FormError {
            field: Field::Certificate,
            message,
        });
    }
    Ok(built)
}
