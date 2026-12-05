//! Synced connections: the saved-profile sync of Voltrus Connect, as plain
//! data the app fills in and applies.
//!
//! Each saved connection is a Connect profile of app `voltrus-tools`. The
//! reconcile pass is `mt-connect-core`'s (`sync.rs`, shared with the
//! explorer apps): only tombstones delete, absence from a list never does,
//! and a stale edit comes back as a conflict instead of overwriting. These
//! types mirror its request and answer field for field, so the app needs no
//! Connect types and builds without the `connect` feature still compile.
//!
//! Sync and team sharing are cloud services: [`crate::account::Account::sync_profiles`]
//! asks nothing of the server unless
//! [`crate::Entitlements::cloud_services`] holds (an active subscription or
//! Team seat; never the trial, the fallback licence, the old unlock or
//! Community).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The server copy a local connection was last synced with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub id: String,
    pub version: i64,
}

/// One local connection, as the sync pass sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalProfile {
    /// The app's own stable key for it.
    pub key: String,
    pub name: String,
    /// Secrets already taken out.
    pub data: Value,
    pub team_id: Option<String>,
    pub link: Option<Link>,
    /// Changed since the last successful sync.
    pub dirty: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncRequest {
    pub locals: Vec<LocalProfile>,
    /// Server ids of connections deleted here.
    pub deleted: Vec<String>,
    /// The cursor the last pass returned.
    pub cursor: Option<i64>,
    /// Also read the full visible list: at sign-in, at launch, and when the
    /// teams or the entitlement changed.
    pub full: bool,
}

/// A profile as the server keeps it. Tombstones carry no name or data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub owner_id: Option<String>,
    #[serde(default)]
    pub data: Value,
    pub version: i64,
    #[serde(default)]
    pub seq: i64,
    #[serde(default)]
    pub deleted: bool,
    /// False for a team member looking at someone else's connection.
    #[serde(default = "yes")]
    pub can_edit: bool,
}

fn yes() -> bool {
    true
}

/// What to do with the local connections after a pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// The upload was taken: link `key` to `profile`.
    Saved {
        key: String,
        profile: Profile,
    },
    /// A newer server copy of an untouched local one.
    Pulled {
        key: String,
        profile: Profile,
    },
    /// A connection this computer doesn't have yet.
    Added {
        profile: Profile,
    },
    /// Deleted elsewhere, untouched here.
    Removed {
        key: String,
    },
    /// Changed here and on the server since the last sync.
    Conflict {
        key: String,
        server: Option<Profile>,
    },
    /// A deletion made here reached the server.
    Deleted {
        id: String,
    },
    Failed {
        key: String,
        message: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncResult {
    pub ops: Vec<Op>,
    pub cursor: Option<i64>,
    /// The ids of the full list, when the pass read it.
    #[serde(default)]
    pub listed: Option<Vec<String>>,
}

/// Why a pass did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncError {
    /// No active subscription or Team seat: nothing was sent.
    NotEntitled,
    /// No account in this build, or nobody signed in.
    SignedOut,
    /// The server could not be reached or answered with an error; try
    /// again later.
    Unreachable(String),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotEntitled => {
                f.write_str("Sync needs an active Voltrus Tools Pro subscription.")
            }
            Self::SignedOut => f.write_str("Sign in with Voltrus to sync connections."),
            Self::Unreachable(message) => f.write_str(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn ops_read_the_connect_engine_answer() {
        let answer = json!({
            "ops": [
                { "op": "saved", "key": "7", "profile": { "id": "p1", "version": 2, "name": "PLC", "data": {} } },
                { "op": "conflict", "key": "8", "server": null },
                { "op": "removed", "key": "9" },
            ],
            "cursor": 12,
        });
        let result: SyncResult = serde_json::from_value(answer).unwrap();
        assert_eq!(result.cursor, Some(12));
        assert_eq!(result.listed, None);
        assert!(
            matches!(&result.ops[0], Op::Saved { key, profile } if key == "7" && profile.can_edit)
        );
        assert_eq!(
            result.ops[1],
            Op::Conflict {
                key: "8".into(),
                server: None
            }
        );
    }
}
