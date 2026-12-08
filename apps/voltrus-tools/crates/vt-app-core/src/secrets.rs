//! Every secret a saved connection can hold, under a stable slot name:
//! passwords, tokens, NKey seeds, `.creds` contents and private keys.
//!
//! One list drives both what stays out of a synced profile
//! ([`crate::cloud`]) and what is kept in the system's vault instead of
//! `workspace.json` ([`crate::store`]). A new secret field in a
//! `SessionSpec` must be added to [`for_each_secret`].

use vt_protocol::{NatsAuth, OpcuaAuth, SessionSpec};

/// Take every secret out of `spec`: the spec to upload and the slots that
/// held one.
pub fn strip_secrets(spec: &SessionSpec) -> (SessionSpec, Vec<&'static str>) {
    let mut spec = spec.clone();
    let mut slots = Vec::new();
    for_each_secret(&mut spec, |slot, value| {
        if !value.is_empty() {
            slots.push(slot);
            value.clear();
        }
    });
    (spec, slots)
}

/// Copy the secrets in `slots` from `from` (a local copy of the connection)
/// into `into` (the server's copy), where both use the same kind of sign-in.
/// `true` when every slot got a value.
pub fn restore_secrets(into: &mut SessionSpec, from: &SessionSpec, slots: &[String]) -> bool {
    let mut kept: Vec<(&'static str, String)> = Vec::new();
    let mut from = from.clone();
    for_each_secret(&mut from, |slot, value| {
        if !value.is_empty() {
            kept.push((slot, std::mem::take(value)));
        }
    });
    let mut complete = true;
    for_each_secret(into, |slot, value| {
        if !slots.iter().any(|wanted| wanted == slot) {
            return;
        }
        match kept.iter().find(|(name, _)| *name == slot) {
            Some((_, secret)) => *value = secret.clone(),
            None => complete = false,
        }
    });
    complete
}

/// Every secret field of a spec, under a stable slot name. New secret
/// fields must be added here: the tests check each variant that has one.
pub(crate) fn for_each_secret(
    spec: &mut SessionSpec,
    mut visit: impl FnMut(&'static str, &mut String),
) {
    match spec {
        SessionSpec::MqttClient(client) => visit("mqtt.password", &mut client.password),
        SessionSpec::OpcuaClient(client) => match &mut client.auth {
            OpcuaAuth::Anonymous => {}
            OpcuaAuth::UserName { password, .. } => visit("opcua.password", password),
            // A path on this computer, but it names key material: kept here.
            OpcuaAuth::Certificate { private_key, .. } => {
                visit("opcua.private_key", private_key);
            }
        },
        SessionSpec::OpcuaServer(server) => visit("opcua_server.password", &mut server.password),
        SessionSpec::NatsClient(client) => match &mut client.auth {
            NatsAuth::None => {}
            NatsAuth::Token { token } => visit("nats.token", token),
            NatsAuth::UserPassword { password, .. } => visit("nats.password", password),
            NatsAuth::Nkey { seed } => visit("nats.seed", seed),
            NatsAuth::Credentials { creds, .. } => visit("nats.creds", creds),
        },
        SessionSpec::NatsServer(server) => visit("nats_server.password", &mut server.password),
        SessionSpec::CfxClient(client) => {
            visit("cfx.password", &mut client.password);
            visit("cfx.client_key", &mut client.client_key_pem);
            visit("cfx.client_pkcs12", &mut client.client_pkcs12);
            visit("cfx.client_key_password", &mut client.client_key_password);
        }
        SessionSpec::CfxSimulator(simulator) => {
            visit("cfx_simulator.password", &mut simulator.password);
            visit("cfx_simulator.ca_key", &mut simulator.ca_key);
            visit("cfx_simulator.key", &mut simulator.key_pem);
            visit("cfx_simulator.pkcs12", &mut simulator.pkcs12);
            visit("cfx_simulator.key_password", &mut simulator.key_password);
        }
        #[cfg(feature = "historian")]
        SessionSpec::HistorianClient(client) => {
            visit("historian.password", &mut client.db.password)
        }
        _ => {}
    }
}

/// Take the secrets out of `spec`, by slot.
pub fn take_secrets(spec: &mut SessionSpec) -> Vec<(String, String)> {
    let mut taken = Vec::new();
    for_each_secret(spec, |slot, value| {
        if !value.is_empty() {
            taken.push((slot.to_owned(), std::mem::take(value)));
        }
    });
    taken
}

/// Put secrets taken by [`take_secrets`] back where their slots are.
pub fn put_secrets(spec: &mut SessionSpec, secrets: &[(String, String)]) {
    for_each_secret(spec, |slot, value| {
        if let Some((_, secret)) = secrets.iter().find(|(name, _)| name == slot) {
            value.clone_from(secret);
        }
    });
}

/// Whether `spec` holds any secret.
pub fn has_secrets(spec: &SessionSpec) -> bool {
    let mut any = false;
    let mut spec = spec.clone();
    for_each_secret(&mut spec, |_, value| any |= !value.is_empty());
    any
}
