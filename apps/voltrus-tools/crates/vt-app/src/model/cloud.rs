//! Synced connections and team sharing (Voltrus Tools Pro cloud services).
//!
//! A pass runs at launch and after a sign-in (once `/me` answers, with the
//! full list), when cloud services come back, and two seconds after a
//! connection is saved or deleted. It runs only in a live sold build, signed
//! in, while [`vt_store::Entitlements::cloud_services`] holds: otherwise
//! nothing is sent, local connections keep working and nothing is deleted.
//! When the subscription lapses, team connections stay as read-only local
//! copies marked "not syncing" until it is renewed.
//!
//! Settings ▸ Sync turns uploads off (on by default, so subscribers keep
//! syncing). While it is off a pass sends only the deletes the person asked
//! for ("Remove from account", "Don't sync"), and team connections behave
//! as after a lapse: kept here read-only, marked "not syncing".

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{Context, Pixels, Point, SharedString, Window};
use vt_app_core::cloud::{Outgoing, Remote};
use vt_app_core::{Connection, ConnectionId};
use vt_store::cloud::{Link, LocalProfile, Op, Profile, SyncError, SyncRequest, SyncResult};

use super::licence::off_thread;
use super::{AppModel, Overlay};

/// Where teams are made and people invited (no in-app invites yet).
pub const TEAMS_URL: &str = "https://console.voltrus.id/app/connect";
/// How long after a save a pass starts, so a burst of edits is one pass.
const DEBOUNCE: Duration = Duration::from_secs(2);
/// When to try again after the server could not be reached.
const RETRY: Duration = Duration::from_secs(300);

/// The sync engine's state, for the sidebar.
#[derive(Default)]
pub struct CloudSync {
    /// A pass is running.
    pub running: bool,
    /// Another pass was asked for while one ran (`true`: with the full list).
    queued: Option<bool>,
    /// The next pass reads the full list.
    full: bool,
    /// Debounce ticket: only the latest timer starts a pass.
    ticket: u64,
    /// When the last pass finished without error (Unix seconds).
    pub synced_at: Option<i64>,
    /// Why the last pass failed, or the first upload the server refused.
    pub error: Option<SharedString>,
    /// Sync was just turned off with private copies on the account:
    /// Settings asks "Keep on account" or "Remove from account".
    pub ask_remove: bool,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            elapsed.as_secs().try_into().unwrap_or(i64::MAX)
        })
}

fn remote(profile: &Profile) -> Remote {
    Remote {
        id: profile.id.clone(),
        name: profile.name.clone(),
        team_id: profile.team_id.clone(),
        owner_id: profile.owner_id.clone(),
        data: profile.data.clone(),
        version: profile.version,
        can_edit: profile.can_edit,
    }
}

fn key(connection: ConnectionId) -> String {
    connection.0.to_string()
}

fn connection_of(key: &str) -> Option<ConnectionId> {
    key.parse().ok().map(ConnectionId)
}

fn local(out: &Outgoing) -> LocalProfile {
    LocalProfile {
        key: key(out.connection),
        name: out.name.clone(),
        data: out.data.clone(),
        team_id: out.team_id.clone(),
        link: out.link.clone().map(|(id, version)| Link { id, version }),
        dirty: out.dirty,
    }
}

/// The pass sent while sync is off: the queued deletes and nothing else.
/// The cursor goes along so the server reads only what changed since; the
/// answer's cursor is not kept.
fn deletes_only(workspace: &vt_app_core::Workspace) -> SyncRequest {
    SyncRequest {
        locals: Vec::new(),
        deleted: workspace.cloud.deleted.clone(),
        cursor: workspace.cloud.cursor,
        full: false,
    }
}

impl AppModel {
    /// Whether cloud services are off for a signed-in account (lapsed, or
    /// never subscribed): the sidebar says "Renew to use".
    pub fn cloud_lapsed(&self) -> bool {
        self.licensing.has_account() && self.licensing.user.is_some() && !self.licensing.cloud
    }

    /// Whether `connection` may be edited, deleted or shared here: not a
    /// team connection this account can't edit, and no team connection
    /// while cloud services are off (its edits could not sync).
    pub fn connection_locked(&self, connection: &Connection) -> bool {
        connection.read_only()
            || (connection.team.is_some() && connection.cloud.is_some() && !self.syncing())
    }

    /// A team connection this computer keeps without syncing it: the
    /// subscription lapsed, sync is off, or the team no longer shares it.
    pub fn not_syncing(&self, connection: &Connection) -> bool {
        connection.team.is_some()
            && connection
                .cloud
                .as_ref()
                .is_some_and(|link| !link.listed || !self.syncing())
    }

    /// Cloud services are on and Settings ▸ Sync is too.
    pub fn syncing(&self) -> bool {
        self.licensing.cloud && !self.workspace.sync_off
    }

    /// Settings ▸ Sync's "Sync saved connections to my Voltrus account".
    /// Off stops uploads at once; if this computer's private connections
    /// are on the account, Settings then asks whether to remove them.
    pub fn set_sync_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        self.workspace.sync_off = !on;
        self.sync.ask_remove = !on && self.workspace.removable_from_account() > 0;
        // A pass already queued must not upload now.
        self.sync.ticket += 1;
        self.sync.queued = None;
        self.save_without_sync(cx);
        if on {
            self.request_sync(true, cx);
        }
        cx.notify();
    }

    /// The question after sync was turned off: `true` removes this
    /// computer's private copies from the account (other computers drop
    /// them; they stay here), `false` keeps them there.
    pub fn answer_sync_off(&mut self, remove: bool, cx: &mut Context<Self>) {
        self.sync.ask_remove = false;
        if remove {
            let removed = self.workspace.remove_from_account();
            self.save_without_sync(cx);
            self.request_sync(false, cx);
            let message = match removed {
                1 => "1 connection will be removed from your Voltrus account. It stays on this \
                      computer."
                    .to_owned(),
                n => format!(
                    "{n} connections will be removed from your Voltrus account. They stay on \
                     this computer."
                ),
            };
            self.show_toast(message, false, cx);
        }
        cx.notify();
    }

    /// The connection menu's "Don't sync (keep on this computer)", or
    /// "Sync to my account" to undo it.
    pub fn keep_connection_local(
        &mut self,
        connection: ConnectionId,
        local: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlay(window, cx);
        let had_copy = self
            .workspace
            .connection(connection)
            .is_some_and(|saved| saved.cloud.is_some());
        if !self.workspace.keep_local(connection, local) {
            return;
        }
        let Some(name) = self
            .workspace
            .connection(connection)
            .map(|saved| saved.name.clone())
        else {
            return;
        };
        self.save_without_sync(cx);
        self.request_sync(false, cx);
        let message = match (local, had_copy) {
            (true, true) => format!(
                "“{name}” stays on this computer only: its copy on your Voltrus account is \
                 being removed."
            ),
            (true, false) => format!("“{name}” stays on this computer only."),
            (false, _) if self.workspace.sync_off => {
                format!("“{name}” will sync when sync is on (Settings ▸ Sync).")
            }
            (false, _) => format!("“{name}” syncs to your Voltrus account again."),
        };
        self.show_toast(message, false, cx);
    }

    /// The name of team `id`, when the account is in it.
    pub fn team_name(&self, id: &str) -> Option<String> {
        self.licensing
            .user
            .as_ref()?
            .teams
            .iter()
            .find(|team| team.id == id)
            .map(|team| team.name.clone())
    }

    /// Ask for a sync pass (after [`DEBOUNCE`]). Does nothing, and sends
    /// nothing, without cloud services.
    pub fn request_sync(&mut self, full: bool, cx: &mut Context<Self>) {
        if self.licensing.cloud_account().is_none() {
            return;
        }
        // Sync off: a pass only carries deletes the person asked for.
        if self.workspace.sync_off && self.workspace.cloud.deleted.is_empty() {
            return;
        }
        if self.sync.running {
            self.sync.queued = Some(self.sync.queued.unwrap_or(false) || full);
            return;
        }
        self.sync.full |= full;
        self.sync.ticket += 1;
        let ticket = self.sync.ticket;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |model, cx| {
                if model.sync.ticket == ticket {
                    model.run_sync(cx);
                }
            });
        })
        .detach();
    }

    /// Sync now, from the sidebar's button.
    pub fn sync_now(&mut self, cx: &mut Context<Self>) {
        if !self.sync.running && !self.workspace.sync_off {
            self.sync.full = true;
            self.run_sync(cx);
        }
    }

    fn run_sync(&mut self, cx: &mut Context<Self>) {
        let Some((account, entitlements, now, me)) = self.licensing.cloud_account() else {
            return;
        };
        if me.is_empty() {
            // A saved state from before 1.1.2 has no user id: `/me` answers
            // first and asks again.
            return;
        }
        self.workspace.sync_as(&me);
        if self.workspace.sync_off {
            self.run_deletes(account, entitlements, now, cx);
            return;
        }
        let outgoing = self.workspace.outgoing();
        let sent: HashMap<ConnectionId, u64> = outgoing
            .iter()
            .map(|out| (out.connection, out.fingerprint))
            .collect();
        let request = SyncRequest {
            locals: outgoing.iter().map(local).collect(),
            deleted: self.workspace.cloud.deleted.clone(),
            cursor: self.workspace.cloud.cursor,
            full: std::mem::take(&mut self.sync.full) || self.workspace.cloud.cursor.is_none(),
        };
        if request.full {
            // Remote sites follow the same passes: launch, sign-in, renewal.
            self.refresh_remote_sites(cx);
        }
        self.sync.running = true;
        cx.notify();
        off_thread(
            cx,
            move || account.sync_profiles(&entitlements, now, request),
            move |model, result, cx| {
                model.sync.running = false;
                model.take_sync(result, &sent, &me, cx);
                if let Some(full) = model.sync.queued.take() {
                    model.request_sync(full, cx);
                }
                cx.notify();
            },
        );
    }

    /// Sync is off: send only the queued deletes. Nothing is uploaded, and
    /// what the server answers about other connections is not taken.
    fn run_deletes(
        &mut self,
        account: std::sync::Arc<vt_store::account::Account>,
        entitlements: vt_store::Entitlements,
        now: i64,
        cx: &mut Context<Self>,
    ) {
        let request = deletes_only(&self.workspace);
        if request.deleted.is_empty() {
            return;
        }
        self.sync.running = true;
        cx.notify();
        off_thread(
            cx,
            move || account.sync_profiles(&entitlements, now, request),
            move |model, result, cx| {
                model.sync.running = false;
                model.take_deletes(result, cx);
                if let Some(full) = model.sync.queued.take() {
                    model.request_sync(full, cx);
                }
                cx.notify();
            },
        );
    }

    fn take_deletes(&mut self, result: Result<SyncResult, SyncError>, cx: &mut Context<Self>) {
        match result {
            Ok(result) => {
                self.sync.error = None;
                for op in result.ops {
                    match op {
                        Op::Deleted { id } => {
                            self.workspace.cloud.deleted.retain(|gone| *gone != id);
                        }
                        Op::Failed { key, message } => {
                            eprintln!("sync: {key}: {message}");
                            self.sync.error.get_or_insert_with(|| message.into());
                        }
                        _ => {}
                    }
                }
                self.save_without_sync(cx);
            }
            Err(SyncError::NotEntitled | SyncError::SignedOut) => {}
            Err(SyncError::Unreachable(message)) => {
                eprintln!("sync: {message}");
                self.sync.error =
                    Some("Voltrus could not be reached; the removal is sent later.".into());
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(RETRY).await;
                    let _ = this.update(cx, |model, cx| model.request_sync(false, cx));
                })
                .detach();
            }
        }
    }

    fn take_sync(
        &mut self,
        result: Result<SyncResult, SyncError>,
        sent: &HashMap<ConnectionId, u64>,
        me: &str,
        cx: &mut Context<Self>,
    ) {
        let result = match result {
            Ok(result) => result,
            Err(SyncError::NotEntitled | SyncError::SignedOut) => return,
            Err(SyncError::Unreachable(message)) => {
                eprintln!("sync: {message}");
                self.sync.full = true;
                self.sync.error = Some("Voltrus could not be reached; sync resumes later.".into());
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(RETRY).await;
                    let _ = this.update(cx, |model, cx| model.request_sync(false, cx));
                })
                .detach();
                return;
            }
        };
        self.sync.error = None;
        let mut again = false;
        let mut kept_both: Vec<String> = Vec::new();
        for op in result.ops {
            match op {
                Op::Saved { key, profile } => {
                    if let Some(connection) = connection_of(&key) {
                        let fingerprint = sent.get(&connection).copied().unwrap_or(0);
                        self.workspace
                            .apply_saved(connection, &remote(&profile), fingerprint, me);
                    }
                }
                Op::Pulled { key, profile } => {
                    if let Some(connection) = connection_of(&key) {
                        self.workspace
                            .apply_remote(Some(connection), &remote(&profile), me);
                        if self.is_running(connection) {
                            self.connect(connection, cx);
                        }
                    }
                }
                // A delete that didn't go through this pass: not pulled back.
                Op::Added { profile } if self.workspace.cloud.deleted.contains(&profile.id) => {}
                Op::Added { profile } => {
                    let linked = self.workspace.linked(&profile.id);
                    self.workspace.apply_remote(linked, &remote(&profile), me);
                }
                Op::Removed { key } => {
                    if let Some(connection) = connection_of(&key) {
                        self.stop(connection);
                        self.live.remove(&connection);
                        self.workspace.apply_removed(connection);
                    }
                }
                Op::Conflict { key, server } => {
                    if let Some(connection) = connection_of(&key) {
                        if let Some(name) = self
                            .workspace
                            .connection(connection)
                            .map(|connection| connection.name.clone())
                        {
                            kept_both.push(name);
                        }
                        self.workspace.apply_conflict(
                            connection,
                            server.as_ref().map(remote).as_ref(),
                            me,
                        );
                        again = true;
                    }
                }
                Op::Deleted { id } => self.workspace.cloud.deleted.retain(|gone| *gone != id),
                Op::Failed { key, message } => {
                    eprintln!("sync: {key}: {message}");
                    if self.sync.error.is_none() {
                        self.sync.error = Some(message.into());
                    }
                }
            }
        }
        if let Some(listed) = result.listed {
            self.workspace.apply_listed(&listed);
        }
        if result.cursor.is_some() {
            self.workspace.cloud.cursor = result.cursor;
        }
        if self.sync.error.is_none() {
            self.sync.synced_at = Some(unix_now());
        }
        self.save_without_sync(cx);
        if let Some(first) = kept_both.first() {
            let message = if kept_both.len() == 1 {
                format!("“{first}” changed here and on another computer: both versions were kept.")
            } else {
                format!(
                    "{} connections changed here and on another computer: both versions were kept.",
                    kept_both.len()
                )
            };
            self.show_toast(message, false, cx);
        }
        if again {
            // The copies kept by a conflict upload now.
            self.request_sync(false, cx);
        }
    }

    // ── The connection menu ──────────────────────────────────────────────

    /// Right-click on a saved connection.
    pub fn open_connection_menu(
        &mut self,
        connection: ConnectionId,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.overlay = Overlay::ConnectionMenu { connection, at };
        cx.notify();
    }

    /// Share `connection` with `team`, or make it private again (`None`).
    pub fn share_connection(
        &mut self,
        connection: ConnectionId,
        team: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlay(window, cx);
        if !self.licensing.cloud {
            self.see_plans(cx);
            return;
        }
        let Some(saved) = self.workspace.connection(connection) else {
            return;
        };
        if !saved.mine() || self.connection_locked(saved) {
            return;
        }
        let message = match &team {
            Some(team) => format!(
                "“{}” is shared with {}.",
                saved.name,
                self.team_name(team).unwrap_or_else(|| "the team".into())
            ),
            None => format!("“{}” is private again.", saved.name),
        };
        if let Some(saved) = self
            .workspace
            .connections
            .iter_mut()
            .find(|saved| saved.id == connection)
        {
            saved.team = team;
        }
        self.save(cx);
        self.show_toast(message, false, cx);
    }

    /// Teams and invites are managed in the console.
    pub fn manage_teams(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(window, cx);
        cx.open_url(TEAMS_URL);
    }

    /// Open a connection from another computer that still needs its
    /// secret: the editor, asking for it.
    pub fn ask_for_secret(
        &mut self,
        connection: ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_editor(
            super::editor::EditorKind::Master,
            Some(connection),
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use vt_app_core::Workspace;
    use vt_protocol::{ModbusMasterSpec, SessionSpec};

    use super::*;

    #[test]
    fn a_pass_with_sync_off_sends_only_the_deletes() {
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection(
            "PLC",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        workspace.add_connection(
            "Never synced",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        workspace.connections[0].cloud = Some(vt_app_core::cloud::CloudLink {
            id: "p1".into(),
            version: 1,
            synced: 0,
            owner: true,
            can_edit: true,
            listed: true,
        });
        workspace.cloud.cursor = Some(7);
        workspace.sync_off = true;
        assert_eq!(workspace.remove_from_account(), 1);
        let request = deletes_only(&workspace);
        assert!(request.locals.is_empty(), "nothing is uploaded");
        assert_eq!(request.deleted, vec!["p1".to_owned()]);
        assert_eq!(request.cursor, Some(7));
        assert!(!request.full);
        assert!(workspace.connection(plc).is_some(), "it stays here");
    }
}
