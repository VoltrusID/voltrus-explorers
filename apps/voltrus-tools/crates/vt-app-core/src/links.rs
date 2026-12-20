//! Which part of the app a deep link is for.
//!
//! The app registers two URL schemes:
//!
//! - Its own scheme, for the Voltrus sign-in redirect (`…://connect?…`) and
//!   "Open in Voltrus Tools" from the Explorers (`…://open?…`,
//!   [`crate::handoff`]): `voltrus-voltrus-tools:` in the direct download
//!   and source builds, `voltrus-tools-mas:` in the Mac App Store build
//!   ([`Build::app_scheme`]). With both copies on one Mac each claims only its
//!   own, so macOS can never hand one copy's sign-in redirect to the other.
//! - `voltrus-tools:` — "Open in Voltrus Tools" from Voltrus Commissioning
//!   (`voltrus-tools://open?…`, [`crate::commissioning`]), in every build. A
//!   Commissioning link carries all it needs, so either copy can open it.
//!
//! Anything else is [`Route::Unknown`]: the app logs it and does nothing.

/// The direct download's scheme: the sign-in redirect and the Explorers'
/// links.
pub const APP_SCHEME: &str = "voltrus-voltrus-tools";
/// The Mac App Store build's scheme, in place of [`APP_SCHEME`].
pub const STORE_SCHEME: &str = "voltrus-tools-mas";
/// The scheme of Voltrus Commissioning's links.
pub const COMMISSIONING_SCHEME: &str = "voltrus-tools";

/// Which build reads the link: the schemes differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    /// Direct download (licence keys) and source builds, on every system.
    Direct,
    /// The Mac App Store build (`store` feature).
    AppStore,
}

impl Build {
    /// The scheme of the sign-in redirect (and the Explorers' links).
    pub const fn app_scheme(self) -> &'static str {
        match self {
            Self::Direct => APP_SCHEME,
            Self::AppStore => STORE_SCHEME,
        }
    }

    /// Every scheme this build registers with the system.
    pub const fn schemes(self) -> [&'static str; 2] {
        [self.app_scheme(), COMMISSIONING_SCHEME]
    }
}

/// Where a deep link goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// `<app scheme>://connect?…`: the sign-in redirect.
    SignIn,
    /// `<app scheme>://open?…`: a connection from an Explorer.
    Explorer,
    /// `voltrus-tools://open?…`: a point from Voltrus Commissioning.
    Commissioning,
    /// Another scheme or action: ignored (and logged).
    Unknown,
}

/// The route of `url` in `build`, from its scheme and host only (both
/// case-blind).
pub fn route(url: &str, build: Build) -> Route {
    let Some((scheme, rest)) = url.trim().split_once("://") else {
        return Route::Unknown;
    };
    let host = rest
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let is = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let app = build.app_scheme();
    if is(scheme, app) && is(host, "connect") {
        Route::SignIn
    } else if is(scheme, app) && is(host, crate::handoff::ACTION) {
        Route::Explorer
    } else if is(scheme, COMMISSIONING_SCHEME) && is(host, crate::commissioning::ACTION) {
        Route::Commissioning
    } else {
        Route::Unknown
    }
}

/// `url` with its query left out, for a log line that never carries a code,
/// token or address; at most 64 characters.
pub fn redacted(url: &str) -> String {
    url.trim()
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_by_scheme_and_host() {
        for (url, expected) in [
            (
                "voltrus-voltrus-tools://connect?code=c&state=s",
                Route::SignIn,
            ),
            ("VOLTRUS-VOLTRUS-TOOLS://Connect/", Route::SignIn),
            (
                "voltrus-voltrus-tools://open?v=1&kind=mqtt&host=a",
                Route::Explorer,
            ),
            (
                "voltrus-tools://open?v=1&project=p&point=x",
                Route::Commissioning,
            ),
            ("Voltrus-Tools://OPEN/?v=1", Route::Commissioning),
            // The sign-in redirect only ever comes back on the app's own scheme.
            ("voltrus-tools://connect?code=c&state=s", Route::Unknown),
            ("voltrus-voltrus-tools://settings", Route::Unknown),
            ("voltrus-tools://delete?all=1", Route::Unknown),
            ("voltrus-toolsx://open", Route::Unknown),
            ("https://open", Route::Unknown),
            ("voltrus-tools:open", Route::Unknown),
            ("", Route::Unknown),
        ] {
            assert_eq!(route(url, Build::Direct), expected, "{url}");
        }
    }

    #[test]
    fn the_app_store_build_reads_its_own_scheme() {
        for (url, expected) in [
            ("voltrus-tools-mas://connect?code=c&state=s", Route::SignIn),
            ("VOLTRUS-TOOLS-MAS://Connect/", Route::SignIn),
            (
                "voltrus-tools-mas://open?v=1&kind=mqtt&host=a",
                Route::Explorer,
            ),
            (
                "voltrus-tools://open?v=1&project=p&point=x",
                Route::Commissioning,
            ),
            // The direct download's redirect is not this copy's sign-in.
            (
                "voltrus-voltrus-tools://connect?code=c&state=s",
                Route::Unknown,
            ),
            ("voltrus-voltrus-tools://open?v=1", Route::Unknown),
            ("voltrus-tools://connect?code=c&state=s", Route::Unknown),
        ] {
            assert_eq!(route(url, Build::AppStore), expected, "{url}");
        }
        // …and the direct download never takes the App Store copy's.
        assert_eq!(
            route("voltrus-tools-mas://connect?code=c", Build::Direct),
            Route::Unknown
        );
    }

    #[test]
    fn each_build_registers_its_own_scheme_and_commissioning() {
        assert_eq!(
            Build::Direct.schemes(),
            ["voltrus-voltrus-tools", "voltrus-tools"]
        );
        assert_eq!(
            Build::AppStore.schemes(),
            ["voltrus-tools-mas", "voltrus-tools"]
        );
    }

    #[test]
    fn redaction_drops_the_query() {
        assert_eq!(
            redacted("voltrus-tools://open?endpoint=10.0.0.1:502&project=p"),
            "voltrus-tools://open"
        );
        assert_eq!(redacted("x\u{7}y"), "xy");
        assert_eq!(redacted(&"a".repeat(500)).len(), 64);
    }
}
