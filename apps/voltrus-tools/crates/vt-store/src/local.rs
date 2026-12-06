//! The licence of this computer as the app last knew it, read without the
//! app running: for the `voltrus` command-line tool and its MCP server.
//!
//! It reads what `vt-app`'s `Licensing::new` reads at launch, the same way:
//! `licence.json` beside the workspace, the trial's marks (Keychain or
//! Credential Manager in sold builds), the signed-in Voltrus account saved
//! with the sign-in, and in licence-key builds the saved legacy key. It never
//! writes any of them and never asks a server: the app keeps them current.
//!
//! Do not call it from inside a tokio runtime: the account and key clients
//! run their own.

use std::path::Path;

use crate::account::{Account, ProConfig};
use crate::license::{Keys, LicenseConfig};
use crate::{Cache, Licence};

/// The licence, and whether cloud services may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalLicence {
    pub licence: Licence,
    /// An active subscription or Team seat ([`crate::Entitlements::cloud_services`]).
    pub cloud: bool,
    /// The signed-in account's e-mail is not kept here: only whether there is one.
    pub signed_in: bool,
}

/// The licence at `now` (Unix seconds) from the app's state in `data_dir`
/// (the folder of `workspace.json`). Source builds are always
/// [`Licence::Unrestricted`].
pub fn licence_at(data_dir: &Path, now: i64) -> LocalLicence {
    if !crate::sells() {
        return LocalLicence {
            licence: Licence::Unrestricted,
            cloud: false,
            signed_in: false,
        };
    }
    let mut cache = Cache::load(&data_dir.join("licence.json"));
    if !crate::store_build() {
        // Only StoreKit sets this, and the cache file is editable.
        cache.entitlements.store_pro = None;
    }
    let account = Account::open(&ProConfig::bundled(), data_dir.to_owned());
    let user = account.as_ref().and_then(Account::saved);
    let kept = account.as_ref().and_then(Account::kept_fallback);
    cache.set_account(
        user.as_ref()
            .map(|user| user.entitlement)
            .unwrap_or_default()
            .keep_fallback(kept),
    );
    if crate::license_build() {
        cache.entitlements.unlocked = Keys::open(&LicenseConfig::bundled(), data_dir.to_owned())
            .is_some_and(|keys| keys.saved());
    }
    from_cache(cache, now, user.is_some())
}

/// The licence the app would show for `cache` at `now`, in a sold build.
fn from_cache(mut cache: Cache, now: i64, signed_in: bool) -> LocalLicence {
    let licence = cache.licence(now);
    LocalLicence {
        licence,
        cloud: cache.entitlements.cloud_services(cache.high_water),
        signed_in,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Entitlements, Feature, TRIAL_SECONDS};

    const T0: i64 = 1_800_000_000;

    #[test]
    fn a_running_trial_allows_the_command_line_tool_and_an_ended_one_does_not() {
        let cache = Cache {
            entitlements: Entitlements {
                trial_started: Some(T0),
                ..Entitlements::default()
            },
            high_water: T0,
        };
        let during = from_cache(cache, T0 + 60, false);
        assert!(during.licence.allows(Feature::Cli));
        let after = from_cache(cache, T0 + TRIAL_SECONDS + 1, false);
        assert_eq!(after.licence, Licence::Expired);
        assert!(!after.licence.allows(Feature::Cli));
        assert!(!after.cloud);
    }

    #[test]
    fn turning_the_clock_back_does_not_reopen_an_ended_trial() {
        let cache = Cache {
            entitlements: Entitlements {
                trial_started: Some(T0),
                ..Entitlements::default()
            },
            high_water: T0 + TRIAL_SECONDS + 10,
        };
        assert_eq!(from_cache(cache, T0 + 5, false).licence, Licence::Expired);
    }

    #[test]
    fn source_builds_are_unrestricted() {
        if crate::sells() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let local = licence_at(dir.path(), T0);
        assert_eq!(local.licence, Licence::Unrestricted);
        assert!(local.licence.allows(Feature::Cli));
    }
}
