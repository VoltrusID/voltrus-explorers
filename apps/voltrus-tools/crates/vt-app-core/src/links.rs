//! Which part of the app a deep link is for.
//!
//! The app registers two URL schemes:
//!
//! - `voltrus-voltrus-tools:` — the Voltrus sign-in redirect
//!   (`voltrus-voltrus-tools://connect?…`) and "Open in Voltrus Tools" from
//!   the Explorers (`voltrus-voltrus-tools://open?…`, [`crate::handoff`]).
//! - `voltrus-tools:` — "Open in Voltrus Tools" from Voltrus Commissioning
//!   (`voltrus-tools://open?…`, [`crate::commissioning`]).
//!
//! Anything else is [`Route::Unknown`]: the app logs it and does nothing.

/// The scheme of the sign-in redirect and the Explorers' links.
pub const APP_SCHEME: &str = "voltrus-voltrus-tools";
/// The scheme of Voltrus Commissioning's links.
pub const COMMISSIONING_SCHEME: &str = "voltrus-tools";
/// Every scheme the app registers with the system.
pub const SCHEMES: [&str; 2] = [APP_SCHEME, COMMISSIONING_SCHEME];

/// Where a deep link goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// `voltrus-voltrus-tools://connect?…`: the sign-in redirect.
    SignIn,
    /// `voltrus-voltrus-tools://open?…`: a connection from an Explorer.
    Explorer,
    /// `voltrus-tools://open?…`: a point from Voltrus Commissioning.
    Commissioning,
    /// Another scheme or action: ignored (and logged).
    Unknown,
}

/// The route of `url`, from its scheme and host only (both case-blind).
pub fn route(url: &str) -> Route {
    let Some((scheme, rest)) = url.trim().split_once("://") else {
        return Route::Unknown;
    };
    let host = rest
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let is = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if is(scheme, APP_SCHEME) && is(host, "connect") {
        Route::SignIn
    } else if is(scheme, APP_SCHEME) && is(host, crate::handoff::ACTION) {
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
            assert_eq!(route(url), expected, "{url}");
        }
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
