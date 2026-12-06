//! Voltrus Remote sites in the sidebar (a Pro cloud service).
//!
//! The list is read with every full sync pass (launch, sign-in, renewal,
//! "Sync now") and only while [`vt_store::Entitlements::cloud_services`]
//! holds. Joining shows the console's steps: the user runs the Tailscale
//! command with a key from the site's admin and says when it is done. The
//! app runs nothing, keeps no key and connects to no device by itself;
//! "New connection here" only opens the editor with the site's network.

use gpui::{ClipboardItem, Context, Pixels, Point, Window};
use vt_app_core::remote::{self, JoinSteps, JoinedSite, Site};
use vt_store::remote::{RemoteError, RemoteJoin, RemoteSite};

use super::editor::EditorKind;
use super::licence::off_thread;
use super::{AppModel, Overlay};

/// Where Remote sites are registered.
pub const SITES_URL: &str = "https://console.voltrus.id/app/connect";

fn site(listed: RemoteSite) -> Site {
    Site {
        id: listed.id,
        name: listed.name,
        team_id: listed.team_id,
        login_server: listed.login_server,
        dashboard_url: listed.dashboard_url,
        subnets: listed.subnets,
        notes: listed.notes,
    }
}

fn steps(join: RemoteJoin) -> JoinSteps {
    JoinSteps {
        command: join.tailscale_command,
        steps: join.steps,
        limits: join.limits,
        needs_key: join.needs_enrolment_key,
    }
}

impl AppModel {
    /// Read the Remote sites again. Sends nothing without cloud services.
    pub fn refresh_remote_sites(&mut self, cx: &mut Context<Self>) {
        let Some((account, entitlements, now, _)) = self.licensing.cloud_account() else {
            self.remote.lock();
            return;
        };
        if self.remote.loading {
            return;
        }
        self.remote.loading = true;
        cx.notify();
        off_thread(
            cx,
            move || account.remote_sites(&entitlements, now),
            |model, result, cx| {
                match result {
                    Ok(listed) => {
                        let sites: Vec<Site> = listed.into_iter().map(site).collect();
                        remote::refresh_joined(&mut model.workspace.remote_joined, &sites);
                        model.remote.listed(sites);
                        model.save_without_sync(cx);
                    }
                    Err(RemoteError::NotEntitled | RemoteError::SignedOut) => model.remote.lock(),
                    Err(error) => {
                        eprintln!("remote: {error}");
                        model
                            .remote
                            .list_failed("Voltrus could not be reached.".into());
                    }
                }
                cx.notify();
            },
        );
    }

    /// Click on a site: its card, with the join steps.
    pub fn open_remote_site(&mut self, id: String, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.overlay = Overlay::RemoteSite { site: id, at };
        cx.notify();
    }

    /// Ask the console how to join `id` from this computer.
    pub fn join_remote_site(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((account, entitlements, now, _)) = self.licensing.cloud_account() else {
            self.see_plans(cx);
            return;
        };
        if !self.remote.begin_join(id) {
            return;
        }
        cx.notify();
        let site_id = id.to_owned();
        off_thread(
            cx,
            {
                let site_id = site_id.clone();
                move || account.remote_join(&entitlements, now, &site_id)
            },
            move |model, result, cx| {
                model
                    .remote
                    .fetched(&site_id, result.map(steps).map_err(|e| e.to_string()));
                cx.notify();
            },
        );
    }

    /// The user ran the join command: connections in the site's networks
    /// show they go through Voltrus Remote.
    pub fn confirm_remote_joined(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .remote
            .confirm_joined(id, &mut self.workspace.remote_joined)
        {
            self.save_without_sync(cx);
            cx.notify();
        }
    }

    /// Forget that this computer joined `id` (Tailscale itself is left as
    /// it is: `tailscale down` or `logout` ends the tunnel).
    pub fn leave_remote_site(&mut self, id: &str, cx: &mut Context<Self>) {
        self.workspace
            .remote_joined
            .retain(|joined| joined.id != id);
        self.save_without_sync(cx);
        cx.notify();
    }

    pub fn cancel_remote_join(&mut self, cx: &mut Context<Self>) {
        self.remote.cancel();
        cx.notify();
    }

    pub fn copy_join_command(&mut self, command: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(command));
        self.show_toast(
            "Join command copied. Put the enrolment key in place of <ENROLMENT_KEY>.",
            false,
            cx,
        );
    }

    /// A new Modbus TCP connection with the site's network in the host
    /// field. Nothing connects until the user saves and connects it.
    pub fn new_connection_on_site(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prefix = self
            .workspace
            .remote_joined
            .iter()
            .find(|joined| joined.id == id)
            .and_then(|joined| joined.subnets.iter().find_map(|s| remote::Subnet::parse(s)))
            .map(remote::Subnet::host_prefix)
            .unwrap_or_default();
        self.close_overlay(window, cx);
        self.open_editor(EditorKind::Master, None, window, cx);
        if let Some(editor) = self.editor_mut() {
            editor
                .host
                .update(cx, |input, cx| input.set_text(prefix, cx));
        }
    }

    /// The joined Remote site `address` is behind, if any.
    pub fn remote_site_for(&self, address: &str) -> Option<&JoinedSite> {
        remote::site_for(&self.workspace.remote_joined, address)
    }

    pub fn remote_joined(&self, id: &str) -> bool {
        self.workspace
            .remote_joined
            .iter()
            .any(|joined| joined.id == id)
    }
}
