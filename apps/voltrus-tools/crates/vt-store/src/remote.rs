//! Voltrus Remote sites, as Connect lists them.
//!
//! Voltrus Remote is self-hosted: each install runs its own Headscale, and
//! the console only keeps the sites a user or team registered (where each
//! install's Headscale is, and which networks it routes). So the app can
//! list them and build the join steps (`GET /api/connect/remote/sites` and
//! `/remote/sites/:id/join`), never issue the enrolment key: an admin of the
//! install gives that out, and the laptop joins with the Tailscale client.
//! After that, devices behind the site answer at their own addresses.
//!
//! Listing sites is a cloud service: [`crate::account::Account::remote_sites`]
//! asks nothing of the server unless [`crate::Entitlements::cloud_services`]
//! holds (an active subscription or Team seat; never the trial, the fallback
//! licence, the old unlock or Community).

use serde::{Deserialize, Serialize};

/// A registered Remote site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSite {
    pub id: String,
    pub name: String,
    /// The team it is shared with; `None`: the user's own.
    #[serde(default)]
    pub team_id: Option<String>,
    /// The install's Headscale, an `http(s)` origin.
    pub login_server: String,
    #[serde(default)]
    pub dashboard_url: Option<String>,
    /// IPv4 networks the site's gateway routes.
    #[serde(default)]
    pub subnets: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// When it was last changed (Unix milliseconds).
    #[serde(default)]
    pub updated_at: i64,
}

/// How to join a site from this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteJoin {
    pub site_id: String,
    pub name: String,
    pub login_server: String,
    #[serde(default)]
    pub dashboard_url: Option<String>,
    #[serde(default)]
    pub subnets: Vec<String>,
    /// An admin of the install has to issue an enrolment key first.
    #[serde(default = "yes")]
    pub needs_enrolment_key: bool,
    /// The command to run, with `<ENROLMENT_KEY>` in place of the key.
    pub tailscale_command: String,
    /// The same command as arguments.
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub limits: Vec<String>,
}

fn yes() -> bool {
    true
}

/// Why sites could not be listed or joined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteError {
    /// No active subscription or Team seat (here, or the server says so):
    /// nothing was sent, or nothing listed.
    NotEntitled,
    /// No account in this build, or nobody signed in.
    SignedOut,
    /// The site is gone or no longer shared with this account.
    NotFound,
    /// The server could not be reached or answered with an error.
    Unreachable(String),
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotEntitled => f.write_str(
                "Voltrus Remote sites need an active Voltrus Tools Pro subscription or Team seat.",
            ),
            Self::SignedOut => f.write_str("Sign in with Voltrus to see your Remote sites."),
            Self::NotFound => f.write_str("This site is no longer shared with you."),
            Self::Unreachable(message) => f.write_str(message),
        }
    }
}

/// Whether `id` can go in a URL path as it is (the console's ids are UUIDs).
pub(crate) fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A server refusal as a [`RemoteError`]: `402` is the console's
/// "entitlement required", `401` a session it ended.
#[cfg_attr(not(feature = "connect"), allow(dead_code))]
pub(crate) fn from_status(status: u16, message: String) -> RemoteError {
    match status {
        401 => RemoteError::SignedOut,
        402 | 403 => RemoteError::NotEntitled,
        404 => RemoteError::NotFound,
        _ => RemoteError::Unreachable(message),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn sites_and_join_read_the_console_answer() {
        let site: RemoteSite = serde_json::from_value(json!({
            "id": "a1b2", "name": "Plant A gateway", "team_id": null, "owner_id": "u1",
            "login_server": "https://hs.plant-a.example.com", "dashboard_url": null,
            "subnets": ["192.168.10.0/24"], "notes": "ask Budi", "version": 1,
            "can_edit": true, "created_at": 1, "updated_at": 2
        }))
        .unwrap();
        assert_eq!(site.subnets, vec!["192.168.10.0/24".to_owned()]);
        assert_eq!(site.updated_at, 2);
        let join: RemoteJoin = serde_json::from_value(json!({
            "site_id": "a1b2", "name": "Plant A gateway",
            "login_server": "https://hs.plant-a.example.com",
            "tailscale_command": "tailscale up --login-server=https://hs.plant-a.example.com --authkey=<ENROLMENT_KEY> --accept-routes",
            "steps": ["Install the Tailscale client on this computer."]
        }))
        .unwrap();
        assert!(
            join.needs_enrolment_key,
            "assumed when the server leaves it out"
        );
        assert!(join.args.is_empty() && join.limits.is_empty());
    }

    #[test]
    fn ids_and_refusals() {
        assert!(safe_id("8d6f0c1e-1111-4111-8111-111111111111"));
        assert!(!safe_id("../me") && !safe_id("") && !safe_id("a b"));
        assert_eq!(from_status(402, String::new()), RemoteError::NotEntitled);
        assert_eq!(from_status(404, String::new()), RemoteError::NotFound);
        assert_eq!(from_status(401, String::new()), RemoteError::SignedOut);
        assert!(matches!(from_status(500, "x".into()), RemoteError::Unreachable(m) if m == "x"));
    }
}
