//! Account-level answers from the server.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entitlement {
    pub active: bool,
    /// "app_store" | "console" | "none"
    #[serde(default = "none_source")]
    pub source: String,
    /// Unix milliseconds; `None` for none or non-expiring.
    #[serde(default)]
    pub expires_at: Option<i64>,
}

fn none_source() -> String {
    "none".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Team {
    pub id: String,
    pub name: String,
    /// "owner" | "member"
    #[serde(default)]
    pub role: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub email_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Me {
    pub user: User,
    pub entitlement: Entitlement,
    #[serde(default)]
    pub teams: Vec<Team>,
    /// Pass to StoreKit as `appAccountToken` so a purchase is bound to this account.
    #[serde(default)]
    pub app_account_token: Option<String>,
    /// Voltrus Tools' perpetual fallback licence. A server without the field means none.
    #[serde(default)]
    pub fallback: Option<Fallback>,
    /// `entitlement` and `fallback`, signed by the console for offline use (Voltrus Tools). `None` from a server
    /// without a signing key.
    #[serde(default)]
    pub signed_entitlement: Option<String>,
}

/// After at least 12 paid months, every Voltrus Tools build released on or before `cutoff` may be used
/// for good, also once the subscription ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fallback {
    /// Unix milliseconds; `None` while the account hasn't earned one.
    #[serde(default)]
    pub cutoff: Option<i64>,
}

impl Me {
    /// The fallback cutoff in Unix milliseconds, if the account has one.
    pub fn fallback_cutoff(&self) -> Option<i64> {
        self.fallback.and_then(|fallback| fallback.cutoff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = r#"{
        "user": { "id": "u1", "email": "a@b.co", "email_verified": true },
        "client_id": "voltrus-tools",
        "entitlement": { "active": true, "source": "console", "expires_at": 1798761600000 },
        "teams": [],
        "app_account_token": "6f1c2b9e-0000-4000-8000-000000000001"
    }"#;

    #[test]
    fn me_without_a_fallback_field_parses_as_none() {
        let me: Me = serde_json::from_str(TODAY).unwrap();
        assert!(me.entitlement.active);
        assert_eq!(me.entitlement.expires_at, Some(1_798_761_600_000));
        assert_eq!(me.fallback, None);
        assert_eq!(me.fallback_cutoff(), None);
    }

    #[test]
    fn me_with_a_fallback_parses_the_cutoff() {
        let with = TODAY.replace(r#""teams": [],"#, r#""teams": [], "fallback": { "cutoff": 1767225600000 },"#);
        let me: Me = serde_json::from_str(&with).unwrap();
        assert_eq!(me.fallback_cutoff(), Some(1_767_225_600_000));
        let null = TODAY.replace(r#""teams": [],"#, r#""teams": [], "fallback": { "cutoff": null },"#);
        assert_eq!(serde_json::from_str::<Me>(&null).unwrap().fallback_cutoff(), None);
        let bare = TODAY.replace(r#""teams": [],"#, r#""teams": [], "fallback": null,"#);
        assert_eq!(serde_json::from_str::<Me>(&bare).unwrap().fallback_cutoff(), None);
    }
}
