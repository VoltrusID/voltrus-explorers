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
//!
//! A connection marked "Don't sync" ([`Connection::local_only`]) never
//! uploads, and its server copy is deleted. Settings ▸ Sync turned off
//! ([`Workspace::sync_off`]) stops uploads altogether; the person may also
//! remove this computer's private copies from the account
//! ([`Workspace::remove_from_account`]). Both delete through the normal sync
//! delete, so other computers drop them too. Connections shared with a team
//! are the team's: neither removes them.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vt_protocol::SessionSpec;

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

pub use crate::secrets::{restore_secrets, strip_secrets};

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

    /// Its server copy is this account's to delete: created by it,
    /// editable and still listed.
    fn deletable(&self) -> bool {
        self.cloud
            .as_ref()
            .is_some_and(|link| link.owner && link.can_edit && link.listed)
    }

    /// "Don't sync" can be chosen for it: this account's own, private
    /// connection. A team connection must be made private first, so one
    /// person can't take it away from the team by accident.
    pub fn may_keep_local(&self) -> bool {
        self.mine() && self.team.is_none()
    }

    /// Changed here since the last sync (new ones included).
    pub fn changed(&self) -> bool {
        if self.local_only {
            return false;
        }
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

    /// "Don't sync (keep on this computer)" for `connection` (`true`), or
    /// sync it again. Keeping it local queues the delete of its server
    /// copy, so other computers drop it, and forgets the link: it never
    /// uploads again until synced again, then as a new copy. `false` when
    /// it can't be kept local ([`Connection::may_keep_local`]).
    pub fn keep_local(&mut self, connection: ConnectionId, local: bool) -> bool {
        let Some(saved) = self.connection(connection) else {
            return false;
        };
        if !local {
            if let Some(saved) = self.connection_mut(connection) {
                saved.local_only = false;
            }
            return true;
        }
        if !saved.may_keep_local() {
            return false;
        }
        let doomed = saved
            .deletable()
            .then(|| saved.cloud.as_ref().map(|link| link.id.clone()))
            .flatten();
        if let Some(id) = doomed
            && !self.cloud.deleted.contains(&id)
        {
            self.cloud.deleted.push(id);
        }
        if let Some(saved) = self.connection_mut(connection) {
            saved.local_only = true;
            saved.cloud = None;
        }
        true
    }

    /// The connections [`Workspace::remove_from_account`] would remove.
    pub fn removable_from_account(&self) -> usize {
        self.connections
            .iter()
            .filter(|connection| connection.team.is_none() && connection.deletable())
            .count()
    }

    /// Sync was turned off and the person chose "Remove from account":
    /// queue the delete of this computer's private synced copies (the
    /// connections stay here) and forget their links, so turning sync on
    /// again uploads them anew. Team connections stay with the team.
    /// Returns how many were queued.
    pub fn remove_from_account(&mut self) -> usize {
        let mut removed = 0;
        for connection in &mut self.connections {
            if connection.team.is_some() || !connection.deletable() {
                continue;
            }
            if let Some(link) = connection.cloud.take()
                && !self.cloud.deleted.contains(&link.id)
            {
                self.cloud.deleted.push(link.id);
            }
            removed += 1;
        }
        removed
    }

    /// What each connection sends this pass. Team copies the server no
    /// longer lists stay out: they are read-only copies. So do connections
    /// marked "Don't sync".
    pub fn outgoing(&self) -> Vec<Outgoing> {
        self.connections
            .iter()
            .filter(|connection| !connection.local_only)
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
        self.forget_secrets(connection);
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
        ModbusMasterSpec, MqttClientSpec, NatsAuth, NatsClientSpec, NatsServerSpec, OpcuaAuth,
        OpcuaClientSpec, OpcuaServerSpec,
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
            (
                SessionSpec::CfxClient(Box::new(vt_protocol::CfxClientSpec {
                    username: "cfx".into(),
                    password: "cfx-pw".into(),
                    ..vt_protocol::CfxClientSpec::default()
                })),
                "cfx.password",
                "cfx-pw",
            ),
            (
                SessionSpec::CfxSimulator(Box::new(vt_protocol::CfxSimulatorSpec {
                    username: "cfx".into(),
                    password: "line-pw".into(),
                    ..vt_protocol::CfxSimulatorSpec::default()
                })),
                "cfx_simulator.password",
                "line-pw",
            ),
            (
                SessionSpec::CfxClient(Box::new(vt_protocol::CfxClientSpec {
                    client_cert_file: "line-client.pem".into(),
                    client_cert_pem: "-----BEGIN CERTIFICATE-----\nMIIB".into(),
                    client_key_file: "line-client.key".into(),
                    client_key_pem: "-----BEGIN PRIVATE KEY-----\nMIGH".into(),
                    ..vt_protocol::CfxClientSpec::default()
                })),
                "cfx.client_key",
                "-----BEGIN PRIVATE KEY-----\nMIGH",
            ),
            (
                SessionSpec::CfxClient(Box::new(vt_protocol::CfxClientSpec {
                    client_cert_file: "line-client.p12".into(),
                    client_pkcs12: "MIIKcQIBAzCCCjcGCSqGSIb3".into(),
                    ..vt_protocol::CfxClientSpec::default()
                })),
                "cfx.client_pkcs12",
                "MIIKcQIBAzCCCjcGCSqGSIb3",
            ),
            (
                SessionSpec::CfxSimulator(Box::new(vt_protocol::CfxSimulatorSpec {
                    tls: true,
                    ca_pem: "-----BEGIN CERTIFICATE-----\nMIIB".into(),
                    ca_key: "-----BEGIN PRIVATE KEY-----\nCAKEY".into(),
                    ..vt_protocol::CfxSimulatorSpec::default()
                })),
                "cfx_simulator.ca_key",
                "-----BEGIN PRIVATE KEY-----\nCAKEY",
            ),
            #[cfg(feature = "historian")]
            (
                SessionSpec::HistorianClient({
                    let mut spec = vt_protocol::HistorianSpec::ignition(
                        "10.0.4.20",
                        "ignition",
                        "historian_ro",
                    );
                    spec.db.password = "historian-pw".into();
                    Box::new(spec)
                }),
                "historian.password",
                "historian-pw",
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

    /// "PLC" synced and private, "Line" synced and shared with team t1,
    /// "Theirs" a team member's connection this account can't edit.
    fn synced_three() -> (Workspace, ConnectionId, ConnectionId, ConnectionId) {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        workspace.apply_saved(plc, &remote("p1", "PLC", &master(500), 1), 0, ME);
        let line = workspace.add_connection("Line", master(600));
        workspace.connections[1].team = Some("t1".into());
        let mut shared = remote("p2", "Line", &master(600), 1);
        shared.team_id = Some("t1".into());
        workspace.apply_saved(line, &shared, 0, ME);
        let mut others = remote("p3", "Theirs", &master(700), 1);
        others.team_id = Some("t1".into());
        others.owner_id = Some("u2".into());
        others.can_edit = false;
        let theirs = workspace.apply_remote(None, &others, ME).unwrap();
        (workspace, plc, line, theirs)
    }

    #[test]
    fn dont_sync_deletes_the_server_copy_and_never_uploads() {
        let (mut workspace, plc, _, _) = synced_three();
        assert!(workspace.keep_local(plc, true));
        assert_eq!(workspace.cloud.deleted, vec!["p1".to_owned()]);
        let saved = workspace.connection(plc).unwrap();
        assert!(saved.local_only && saved.cloud.is_none());
        // An edit doesn't make it upload.
        workspace.update_connection(plc, "PLC".into(), master(900));
        assert!(workspace.outgoing().iter().all(|out| out.connection != plc));
        assert!(!workspace.connection(plc).unwrap().changed());
        // Twice queues one delete.
        assert!(workspace.keep_local(plc, true));
        assert_eq!(workspace.cloud.deleted.len(), 1);
        // Syncing it again uploads it as a new copy.
        assert!(workspace.keep_local(plc, false));
        let out = workspace.outgoing();
        let out = out.iter().find(|out| out.connection == plc).unwrap();
        assert!(out.dirty && out.link.is_none());
    }

    #[test]
    fn a_never_synced_connection_kept_local_deletes_nothing() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        assert!(workspace.keep_local(plc, true));
        assert!(workspace.cloud.deleted.is_empty());
        assert!(workspace.outgoing().is_empty() && !workspace.has_unsynced());
    }

    #[test]
    fn team_connections_cant_be_kept_local() {
        let (mut workspace, _, line, theirs) = synced_three();
        assert!(!workspace.keep_local(line, true), "make it private first");
        assert!(!workspace.keep_local(theirs, true), "not this account's");
        assert!(workspace.cloud.deleted.is_empty());
        assert!(!workspace.connection(line).unwrap().local_only);
        // Made private, it can.
        workspace.connections[1].team = None;
        assert!(workspace.keep_local(line, true));
        assert_eq!(workspace.cloud.deleted, vec!["p2".to_owned()]);
    }

    #[test]
    fn remove_from_account_takes_only_private_copies() {
        let (mut workspace, plc, line, theirs) = synced_three();
        let never = workspace.add_connection("New", master(100));
        assert_eq!(workspace.removable_from_account(), 1);
        assert_eq!(workspace.remove_from_account(), 1);
        assert_eq!(workspace.cloud.deleted, vec!["p1".to_owned()]);
        // Everything stays on this computer.
        assert_eq!(workspace.connections.len(), 4);
        assert!(workspace.connection(plc).unwrap().cloud.is_none());
        assert!(workspace.connection(line).unwrap().cloud.is_some());
        assert!(workspace.connection(theirs).unwrap().cloud.is_some());
        assert!(workspace.connection(never).unwrap().cloud.is_none());
        assert_eq!(workspace.removable_from_account(), 0);
    }

    #[test]
    fn local_only_and_sync_off_survive_a_save() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection("PLC", master(500));
        workspace.keep_local(plc, true);
        workspace.sync_off = true;
        workspace.ai_chat_consent = 1;
        let text = serde_json::to_string(&workspace).unwrap();
        let back: Workspace = serde_json::from_str(&text).unwrap();
        assert!(back.connection(plc).unwrap().local_only);
        assert!(back.sync_off);
        assert_eq!(back.ai_chat_consent, 1);
        // Older files have neither: sync stays on.
        let old: Workspace = serde_json::from_str("{}").unwrap();
        assert!(!old.sync_off && old.ai_chat_consent == 0);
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
