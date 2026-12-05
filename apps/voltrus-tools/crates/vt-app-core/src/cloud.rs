//! Synced connections, the local half: what a connection looks like as a
//! Voltrus Connect profile, with its secrets kept on this computer, and how
//! the answers of a sync pass change the saved connections.
//!
//! A profile's `data` is `{ "v": 1, "spec": <SessionSpec without secrets>,
//! "secrets": [<slot>...] }`: the slots name the secrets the connection
//! uses, so another computer knows to ask for them once. Secrets (passwords,
//! tokens, NKey seeds, `.creds`, private keys) never leave this computer;
//! they stay in the owner-only workspace file.
//!
//! Only tombstones delete a synced connection; one missing from the server's
//! list stays, marked no longer shared ([`CloudLink::listed`]). Tabs, splits
//! and the theme are per computer and never synced.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vt_protocol::{NatsAuth, OpcuaAuth, SessionSpec};

use crate::{Connection, ConnectionId, Workspace};

/// The format of a profile's `data`.
pub const DATA_VERSION: u64 = 1;

/// Suffix of the local copy kept when this computer and another changed a
/// connection at the same time.
pub const CONFLICT_SUFFIX: &str = " (this computer)";

/// The server copy a connection is synced with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudLink {
    /// The profile id.
    pub id: String,
    /// The server version last seen.
    pub version: i64,
    /// [`fingerprint`] of what was last synced: the connection is changed
    /// here when it differs.
    pub synced: u64,
    /// Created by the signed-in account.
    #[serde(default = "yes")]
    pub owner: bool,
    /// The server lets this account edit it (its creator, or the owner of
    /// the team it is shared with).
    #[serde(default = "yes")]
    pub can_edit: bool,
    /// In the server's list at the last full sync. A team connection drops
    /// out when its user leaves the team or the team owner's subscription
    /// lapses; it stays here as a read-only copy.
    #[serde(default = "yes")]
    pub listed: bool,
}

fn yes() -> bool {
    true
}

/// Sync bookkeeping kept with the workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudState {
    /// The account the links belong to (its user id); empty before the
    /// first sync.
    pub account: String,
    /// The cursor of the last pass.
    pub cursor: Option<i64>,
    /// Profiles deleted here, still to delete on the server.
    pub deleted: Vec<String>,
}

/// A profile from the server, as [`Workspace::apply_remote`] takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub id: String,
    pub name: String,
    pub team_id: Option<String>,
    pub owner_id: Option<String>,
    pub data: Value,
    pub version: i64,
    pub can_edit: bool,
}

/// What a connection uploads.
#[derive(Clone, Debug, PartialEq)]
pub struct Outgoing {
    pub connection: ConnectionId,
    pub name: String,
    pub data: Value,
    pub team_id: Option<String>,
    pub link: Option<(String, i64)>,
    pub dirty: bool,
    /// The fingerprint of this upload, for [`Workspace::apply_saved`].
    pub fingerprint: u64,
}

// ── Secrets ──────────────────────────────────────────────────────────────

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
fn for_each_secret(spec: &mut SessionSpec, mut visit: impl FnMut(&'static str, &mut String)) {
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
        _ => {}
    }
}

// ── Profile data ─────────────────────────────────────────────────────────

/// A connection's profile `data`, without its secrets.
pub fn profile_data(spec: &SessionSpec) -> Value {
    let (spec, secrets) = strip_secrets(spec);
    json!({ "v": DATA_VERSION, "spec": spec, "secrets": secrets })
}

/// The spec in a profile's `data` and the secret slots it uses. `None` for
/// data this version can't read (a protocol from a newer release).
pub fn spec_from_data(data: &Value) -> Option<(SessionSpec, Vec<String>)> {
    let spec = serde_json::from_value(data.get("spec")?.clone()).ok()?;
    let secrets = data
        .get("secrets")
        .and_then(Value::as_array)
        .map(|slots| {
            slots
                .iter()
                .filter_map(|slot| slot.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Some((spec, secrets))
}

/// A stable hash (FNV-1a) of what a connection syncs: its name, data and
/// team. Secrets are not in `data`, so entering one changes nothing.
pub fn fingerprint(name: &str, data: &Value, team: Option<&str>) -> u64 {
    let text = json!([name, data, team]).to_string();
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

impl Connection {
    fn fingerprint(&self) -> u64 {
        fingerprint(&self.name, &profile_data(&self.spec), self.team.as_deref())
    }

    /// Shared by a team and not editable by this account: it opens and
    /// connects, nothing else.
    pub fn read_only(&self) -> bool {
        self.cloud
            .as_ref()
            .is_some_and(|link| !link.can_edit || !link.listed)
    }

    /// Created by this account (or never synced).
    pub fn mine(&self) -> bool {
        self.cloud.as_ref().is_none_or(|link| link.owner)
    }

    /// Changed here since the last sync (new ones included).
    pub fn changed(&self) -> bool {
        match &self.cloud {
            None => true,
            Some(link) => link.can_edit && link.listed && link.synced != self.fingerprint(),
        }
    }
}

// ── Workspace ────────────────────────────────────────────────────────────

impl Workspace {
    /// Whether a sync pass has anything to send.
    pub fn has_unsynced(&self) -> bool {
        !self.cloud.deleted.is_empty() || self.connections.iter().any(Connection::changed)
    }

    /// Get ready to sync as `account`: links made under another account
    /// are dropped (its connections become this computer's own, its team
    /// copies stay as read-only copies no longer shared), and the next pass
    /// reads the full list.
    pub fn sync_as(&mut self, account: &str) {
        if self.cloud.account == account {
            return;
        }
        let first = self.cloud.account.is_empty();
        self.cloud = CloudState {
            account: account.to_owned(),
            ..CloudState::default()
        };
        if first {
            return;
        }
        for connection in &mut self.connections {
            if let Some(link) = &mut connection.cloud {
                if link.owner {
                    connection.cloud = None;
                    connection.team = None;
                } else {
                    link.listed = false;
                }
            }
        }
    }

    /// What each connection sends this pass. Team copies the server no
    /// longer lists stay out: they are read-only copies.
    pub fn outgoing(&self) -> Vec<Outgoing> {
        self.connections
            .iter()
            .filter(|connection| connection.cloud.as_ref().is_none_or(|link| link.listed))
            .map(|connection| {
                let data = profile_data(&connection.spec);
                Outgoing {
                    connection: connection.id,
                    name: connection.name.clone(),
                    fingerprint: fingerprint(&connection.name, &data, connection.team.as_deref()),
                    data,
                    team_id: connection.team.clone(),
                    link: connection
                        .cloud
                        .as_ref()
                        .map(|link| (link.id.clone(), link.version)),
                    dirty: connection.changed(),
                }
            })
            .collect()
    }

    fn connection_mut(&mut self, id: ConnectionId) -> Option<&mut Connection> {
        self.connections
            .iter_mut()
            .find(|connection| connection.id == id)
    }

    /// The connection linked to profile `id`.
    pub fn linked(&self, id: &str) -> Option<ConnectionId> {
        self.connections
            .iter()
            .find(|connection| connection.cloud.as_ref().is_some_and(|link| link.id == id))
            .map(|connection| connection.id)
    }

    /// An upload was taken. `sent` is the fingerprint of what was sent: a
    /// connection edited meanwhile stays changed.
    pub fn apply_saved(&mut self, connection: ConnectionId, remote: &Remote, sent: u64, me: &str) {
        if let Some(saved) = self.connection_mut(connection) {
            saved.cloud = Some(CloudLink {
                id: remote.id.clone(),
                version: remote.version,
                synced: sent,
                owner: remote.owner_id.as_deref().is_none_or(|owner| owner == me),
                can_edit: remote.can_edit,
                listed: true,
            });
        }
    }

    /// Take the server's copy: into `connection` (a newer version of it),
    /// or as a new connection. Its secrets come from the local copy; a
    /// secret this computer doesn't have yet is asked for once
    /// ([`Connection::needs_secret`]). `None` when the data can't be read
    /// by this version.
    pub fn apply_remote(
        &mut self,
        connection: Option<ConnectionId>,
        remote: &Remote,
        me: &str,
    ) -> Option<ConnectionId> {
        let (mut spec, slots) = spec_from_data(&remote.data)?;
        let local = connection.and_then(|id| self.connection(id)).cloned();
        let complete = match &local {
            Some(local) => restore_secrets(&mut spec, &local.spec, &slots),
            None => slots.is_empty(),
        };
        let link = CloudLink {
            id: remote.id.clone(),
            version: remote.version,
            synced: fingerprint(&remote.name, &remote.data, remote.team_id.as_deref()),
            owner: remote.owner_id.as_deref().is_none_or(|owner| owner == me),
            can_edit: remote.can_edit,
            listed: true,
        };
        let id = match local {
            Some(local) => local.id,
            None => self.add_connection(remote.name.clone(), spec.clone()),
        };
        let saved = self.connection_mut(id)?;
        saved.name = remote.name.clone();
        saved.spec = spec;
        saved.team = remote.team_id.clone();
        saved.needs_secret = !complete;
        saved.cloud = Some(link);
        Some(id)
    }

    /// A tombstone: the connection was deleted on another computer.
    pub fn apply_removed(&mut self, connection: ConnectionId) {
        self.connections
            .retain(|existing| existing.id != connection);
        self.repair();
    }

    /// This computer and another changed `connection` at the same time:
    /// keep both. The connection takes the server's copy and this
    /// computer's version stays beside it, private and renamed
    /// "<name> (this computer)", to upload on the next pass. With no server
    /// copy (deleted there), the edit uploads again as a new connection.
    pub fn apply_conflict(
        &mut self,
        connection: ConnectionId,
        server: Option<&Remote>,
        me: &str,
    ) -> Option<ConnectionId> {
        let local = self.connection(connection)?.clone();
        let Some(server) = server else {
            let saved = self.connection_mut(connection)?;
            saved.cloud = None;
            return Some(connection);
        };
        // The server's copy may be unreadable here (a newer release); then
        // only the link moves on, so the edit doesn't conflict forever.
        if self.apply_remote(Some(connection), server, me).is_none() {
            let saved = self.connection_mut(connection)?;
            saved.cloud = None;
            return Some(connection);
        }
        let copy = self.add_connection(format!("{}{CONFLICT_SUFFIX}", local.name), local.spec);
        Some(copy)
    }

    /// Mark connections the server no longer lists (after a full list):
    /// they stay as read-only copies until they are listed again.
    pub fn apply_listed(&mut self, listed: &[String]) {
        for connection in &mut self.connections {
            if let Some(link) = &mut connection.cloud {
                link.listed = listed.contains(&link.id);
            }
        }
    }

    /// The local secret slots of `connection` were entered: keep the rest
    /// of `entered` out when the connection is read-only.
    pub fn enter_secrets(&mut self, connection: ConnectionId, entered: &SessionSpec) -> bool {
        let Some(saved) = self.connection_mut(connection) else {
            return false;
        };
        let (_, slots) = strip_secrets(entered);
        let slots: Vec<String> = slots.into_iter().map(str::to_owned).collect();
        let mut spec = saved.spec.clone();
        let complete = restore_secrets(&mut spec, entered, &slots);
        saved.spec = spec;
        saved.needs_secret = false;
        complete
    }
}

#[cfg(test)]
mod tests {
    use vt_protocol::{
        ModbusMasterSpec, MqttClientSpec, NatsClientSpec, NatsServerSpec, OpcuaClientSpec,
        OpcuaServerSpec,
    };

    use super::*;

    /// Every spec variant that can hold a secret, with one set.
    fn secret_specs() -> Vec<(SessionSpec, &'static str, &'static str)> {
        vec![
            (
                SessionSpec::MqttClient(MqttClientSpec {
                    username: "ops".into(),
                    password: "mqtt-pw".into(),
                    ..MqttClientSpec::default()
                }),
                "mqtt.password",
                "mqtt-pw",
            ),
            (
                SessionSpec::OpcuaClient(OpcuaClientSpec {
                    auth: OpcuaAuth::UserName {
                        username: "operator".into(),
                        password: "ua-pw".into(),
                    },
                    ..OpcuaClientSpec::default()
                }),
                "opcua.password",
                "ua-pw",
            ),
            (
                SessionSpec::OpcuaClient(OpcuaClientSpec {
                    auth: OpcuaAuth::Certificate {
                        certificate: "/Users/me/user.der".into(),
                        private_key: "/Users/me/user-key.pem".into(),
                    },
                    ..OpcuaClientSpec::default()
                }),
                "opcua.private_key",
                "/Users/me/user-key.pem",
            ),
            (
                SessionSpec::OpcuaServer(OpcuaServerSpec {
                    password: "server-pw".into(),
                    ..OpcuaServerSpec::default()
                }),
                "opcua_server.password",
                "server-pw",
            ),
            (
                SessionSpec::NatsClient(NatsClientSpec {
                    auth: NatsAuth::Token {
                        token: "s3cr3t-token".into(),
                    },
                    ..NatsClientSpec::default()
                }),
                "nats.token",
                "s3cr3t-token",
            ),
            (
                SessionSpec::NatsClient(NatsClientSpec {
                    auth: NatsAuth::UserPassword {
                        username: "ops".into(),
                        password: "nats-pw".into(),
                    },
                    ..NatsClientSpec::default()
                }),
                "nats.password",
                "nats-pw",
            ),
            (
                SessionSpec::NatsClient(NatsClientSpec {
                    auth: NatsAuth::Nkey {
                        seed: "SUAKSEEDSEEDSEED".into(),
                    },
                    ..NatsClientSpec::default()
                }),
                "nats.seed",
                "SUAKSEEDSEEDSEED",
            ),
            (
                SessionSpec::NatsClient(NatsClientSpec {
                    auth: NatsAuth::Credentials {
                        file: "ops.creds".into(),
                        creds: "-----BEGIN NATS USER JWT-----\neyJ0".into(),
                    },
                    ..NatsClientSpec::default()
                }),
                "nats.creds",
                "-----BEGIN NATS USER JWT-----\neyJ0",
            ),
            (
                SessionSpec::NatsServer(NatsServerSpec {
                    username: "ops".into(),
                    password: "broker-pw".into(),
                    ..NatsServerSpec::default()
                }),
                "nats_server.password",
                "broker-pw",
            ),
        ]
    }

    #[test]
    fn no_secret_reaches_the_profile_data() {
        for (spec, slot, secret) in secret_specs() {
            let data = profile_data(&spec);
            let text = data.to_string();
            assert!(!text.contains(secret), "{slot} leaked: {text}");
            assert_eq!(data["secrets"], json!([slot]), "{slot}");
            // Everything else survives.
            let (back, slots) = spec_from_data(&data).unwrap();
            assert_eq!(slots, vec![slot.to_owned()]);
            assert_eq!(back, strip_secrets(&spec).0);
        }
    }

    #[test]
    fn user_names_and_file_names_are_not_secrets() {
        let (spec, _, _) = secret_specs().remove(7);
        let text = profile_data(&spec).to_string();
        assert!(text.contains("ops.creds"), "{text}");
        let (spec, _, _) = secret_specs().remove(0);
        assert!(profile_data(&spec).to_string().contains("\"ops\""));
    }

    #[test]
    fn a_spec_without_secrets_lists_none() {
        let data = profile_data(&SessionSpec::ModbusMaster(ModbusMasterSpec::default()));
        assert_eq!(data["secrets"], json!([]));
        let data = profile_data(&SessionSpec::MqttClient(MqttClientSpec::default()));
        assert_eq!(data["secrets"], json!([]));
    }

    #[test]
    fn secrets_come_back_from_the_local_copy() {
        for (spec, slot, secret) in secret_specs() {
            let (mut stripped, _) = strip_secrets(&spec);
            assert!(
                restore_secrets(&mut stripped, &spec, &[slot.to_owned()]),
                "{slot}"
            );
            assert_eq!(stripped, spec, "{slot}");
            assert!(
                serde_json::to_string(&stripped)
                    .unwrap()
                    .contains(&secret.replace('\n', "\\n"))
            );
        }
    }

    const ME: &str = "u1";

    fn remote(id: &str, name: &str, spec: &SessionSpec, version: i64) -> Remote {
        Remote {
            id: id.into(),
            name: name.into(),
            team_id: None,
            owner_id: Some(ME.into()),
            data: profile_data(spec),
            version,
            can_edit: true,
        }
    }

    fn master(poll_ms: u64) -> SessionSpec {
        SessionSpec::ModbusMaster(ModbusMasterSpec {
            poll_ms,
            ..ModbusMasterSpec::default()
        })
    }

    #[test]
    fn a_new_connection_is_changed_until_saved() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        let out = workspace.outgoing();
        assert!(out[0].dirty && out[0].link.is_none());
        workspace.apply_saved(
            plc,
            &remote("p1", "PLC", &master(500), 1),
            out[0].fingerprint,
            ME,
        );
        assert!(!workspace.has_unsynced());
        // An edit makes it changed again; entering a password doesn't.
        workspace.update_connection(plc, "PLC".into(), master(600));
        assert!(workspace.has_unsynced());
        assert_eq!(workspace.outgoing()[0].link, Some(("p1".into(), 1)));
    }

    #[test]
    fn a_password_change_is_not_a_sync_change() {
        let mut workspace = Workspace::default();
        let (spec, _, _) = secret_specs().remove(0);
        let broker = workspace.add_connection("Broker", spec.clone());
        let out = workspace.outgoing();
        workspace.apply_saved(
            broker,
            &remote("p1", "Broker", &spec, 1),
            out[0].fingerprint,
            ME,
        );
        let SessionSpec::MqttClient(mut client) = spec else {
            unreachable!()
        };
        client.password = "rotated".into();
        workspace.update_connection(broker, "Broker".into(), SessionSpec::MqttClient(client));
        assert!(!workspace.has_unsynced());
    }

    #[test]
    fn an_edit_during_the_upload_stays_changed() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        let sent = workspace.outgoing()[0].fingerprint;
        workspace.update_connection(plc, "PLC".into(), master(900));
        workspace.apply_saved(plc, &remote("p1", "PLC", &master(500), 1), sent, ME);
        assert!(workspace.has_unsynced());
    }

    #[test]
    fn a_pulled_copy_keeps_the_local_secret() {
        let mut workspace = Workspace::default();
        let (spec, _, _) = secret_specs().remove(1);
        let ua = workspace.add_connection("UA", spec.clone());
        workspace.apply_saved(
            ua,
            &remote("p1", "UA", &spec, 1),
            workspace.outgoing()[0].fingerprint,
            ME,
        );
        // Another computer renamed it and changed the endpoint.
        let SessionSpec::OpcuaClient(mut theirs) = spec.clone() else {
            unreachable!()
        };
        theirs.endpoint = "opc.tcp://10.0.0.7:4840".into();
        let theirs = SessionSpec::OpcuaClient(theirs);
        workspace.apply_remote(Some(ua), &remote("p1", "Reactor UA", &theirs, 2), ME);
        let saved = workspace.connection(ua).unwrap();
        assert_eq!(saved.name, "Reactor UA");
        assert_eq!(
            saved.spec, theirs,
            "endpoint from the server, password from here"
        );
        assert!(!saved.needs_secret);
        assert!(!workspace.has_unsynced());
    }

    #[test]
    fn a_connection_from_another_computer_asks_for_its_secret_once() {
        let mut workspace = Workspace::default();
        let (spec, _, _) = secret_specs().remove(5);
        let id = workspace
            .apply_remote(None, &remote("p9", "Broker", &spec, 3), ME)
            .unwrap();
        let saved = workspace.connection(id).unwrap();
        assert!(saved.needs_secret);
        assert_eq!(saved.spec, strip_secrets(&spec).0);
        workspace.enter_secrets(id, &spec);
        let saved = workspace.connection(id).unwrap();
        assert!(!saved.needs_secret);
        assert_eq!(saved.spec, spec);
        assert!(!workspace.has_unsynced(), "the secret stays here");
    }

    #[test]
    fn a_read_only_connection_takes_only_the_secret_from_the_editor() {
        let mut workspace = Workspace::default();
        let (spec, _, _) = secret_specs().remove(0);
        let mut shared = remote("p2", "Plant broker", &spec, 1);
        shared.team_id = Some("t1".into());
        shared.owner_id = Some("u2".into());
        shared.can_edit = false;
        let id = workspace.apply_remote(None, &shared, ME).unwrap();
        let saved = workspace.connection(id).unwrap();
        assert!(saved.read_only() && !saved.mine());
        let SessionSpec::MqttClient(mut edited) = spec.clone() else {
            unreachable!()
        };
        edited.host = "attacker.example".into();
        workspace.enter_secrets(id, &SessionSpec::MqttClient(edited));
        let saved = workspace.connection(id).unwrap();
        assert_eq!(saved.spec, spec, "only the password was taken");
        assert!(!workspace.has_unsynced(), "read-only copies never upload");
    }

    #[test]
    fn a_tombstone_removes_the_connection_and_its_panes() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        workspace.open(plc);
        workspace.apply_removed(plc);
        assert!(workspace.connections.is_empty() && workspace.tabs.is_empty());
    }

    #[test]
    fn deleting_a_synced_connection_queues_the_server_delete() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        let local = workspace.add_connection("Local", master(600));
        workspace.apply_saved(plc, &remote("p1", "PLC", &master(500), 1), 0, ME);
        workspace.remove_connection(plc);
        workspace.remove_connection(local);
        assert_eq!(workspace.cloud.deleted, vec!["p1".to_owned()]);
    }

    #[test]
    fn deleting_a_team_copy_never_deletes_it_on_the_server() {
        let mut workspace = Workspace::default();
        let mut shared = remote("p2", "Shared", &master(500), 1);
        shared.can_edit = false;
        shared.owner_id = Some("u2".into());
        let id = workspace.apply_remote(None, &shared, ME).unwrap();
        workspace.remove_connection(id);
        assert!(workspace.cloud.deleted.is_empty());
    }

    #[test]
    fn a_conflict_keeps_both_copies() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        workspace.apply_saved(plc, &remote("p1", "PLC", &master(500), 1), 0, ME);
        workspace.update_connection(plc, "PLC".into(), master(600));
        let theirs = remote("p1", "PLC", &master(700), 2);
        let copy = workspace.apply_conflict(plc, Some(&theirs), ME).unwrap();
        let server = workspace.connection(plc).unwrap();
        assert_eq!(server.spec, master(700));
        assert_eq!(server.cloud.as_ref().unwrap().version, 2);
        let mine = workspace.connection(copy).unwrap();
        assert_eq!(mine.name, "PLC (this computer)");
        assert_eq!(mine.spec, master(600));
        assert!(mine.cloud.is_none() && mine.team.is_none());
        // The copy uploads next; the server's copy is in step.
        let out = workspace.outgoing();
        assert!(out.iter().any(|o| o.connection == copy && o.dirty));
        assert!(out.iter().any(|o| o.connection == plc && !o.dirty));
    }

    #[test]
    fn a_conflict_with_a_deleted_server_copy_uploads_anew() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        workspace.apply_saved(plc, &remote("p1", "PLC", &master(500), 1), 0, ME);
        workspace.apply_conflict(plc, None, ME);
        assert_eq!(workspace.connections.len(), 1);
        assert!(workspace.outgoing()[0].link.is_none());
    }

    #[test]
    fn a_team_connection_no_longer_listed_stays_read_only() {
        let mut workspace = Workspace::default();
        let mut shared = remote("p2", "Line 3", &master(500), 1);
        shared.team_id = Some("t1".into());
        shared.owner_id = Some("u2".into());
        let id = workspace.apply_remote(None, &shared, ME).unwrap();
        let mine = workspace.add_connection("Mine", master(600));
        workspace.apply_saved(mine, &remote("p3", "Mine", &master(600), 1), 0, ME);
        // The team owner's subscription lapsed: only "Mine" is listed.
        workspace.apply_listed(&["p3".to_owned()]);
        let saved = workspace.connection(id).unwrap();
        assert!(!saved.cloud.as_ref().unwrap().listed && saved.read_only());
        assert!(workspace.outgoing().iter().all(|o| o.connection != id));
        // Listed again: back in sync.
        workspace.apply_listed(&["p2".to_owned(), "p3".to_owned()]);
        let saved = workspace.connection(id).unwrap();
        assert!(saved.cloud.as_ref().unwrap().listed && !saved.read_only());
    }

    #[test]
    fn sharing_with_a_team_is_a_change_and_private_again_too() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        let sent = workspace.outgoing()[0].fingerprint;
        workspace.apply_saved(plc, &remote("p1", "PLC", &master(500), 1), sent, ME);
        workspace.connections[0].team = Some("t1".into());
        let out = workspace.outgoing();
        assert!(out[0].dirty);
        assert_eq!(out[0].team_id.as_deref(), Some("t1"));
        let mut shared = remote("p1", "PLC", &master(500), 2);
        shared.team_id = Some("t1".into());
        workspace.apply_saved(plc, &shared, out[0].fingerprint, ME);
        assert!(!workspace.has_unsynced());
        workspace.connections[0].team = None;
        assert!(workspace.has_unsynced());
    }

    #[test]
    fn another_account_drops_the_old_links() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        workspace.sync_as(ME);
        workspace.apply_saved(plc, &remote("p1", "PLC", &master(500), 1), 0, ME);
        let mut shared = remote("p2", "Shared", &master(600), 1);
        shared.owner_id = Some("u2".into());
        shared.can_edit = false;
        let team_copy = workspace.apply_remote(None, &shared, ME).unwrap();
        workspace.cloud.cursor = Some(40);
        workspace.sync_as("u3");
        assert_eq!(workspace.cloud.cursor, None);
        assert!(
            workspace.connection(plc).unwrap().cloud.is_none(),
            "uploads under u3"
        );
        let copy = workspace.connection(team_copy).unwrap();
        assert!(copy.read_only() && !copy.cloud.as_ref().unwrap().listed);
    }

    #[test]
    fn unreadable_data_is_skipped() {
        let mut workspace = Workspace::default();
        let future = Remote {
            data: json!({ "v": 2, "spec": { "kind": "profinet_client" } }),
            ..remote("p5", "Future", &master(100), 1)
        };
        assert_eq!(workspace.apply_remote(None, &future, ME), None);
        assert!(workspace.connections.is_empty());
    }
}
