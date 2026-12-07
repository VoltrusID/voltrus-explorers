//! StoreKit 2 through the Swift bridge (`swift/StoreKitBridge.swift`), in
//! store builds for macOS. Other builds sell nothing: every call fails.
//!
//! Every call blocks until the App Store answers (a purchase waits for the
//! user), so call them from a background thread, never the UI thread.

use crate::{Outcome, PRODUCTS, Snapshot, StoreError};

/// The verified entitlements and the prices. Works offline: StoreKit answers
/// entitlements from its on-device cache, prices are then unknown.
pub fn snapshot() -> Result<Snapshot, StoreError> {
    Snapshot::from_bridge(&bridge::snapshot(&products_json()))
}

/// Buy `product` (one of [`PRODUCTS`]). A Pro or AI Plus subscription passes the Voltrus
/// account's `app_account_token`, which StoreKit records as the
/// transaction's `appAccountToken` so the console links it to that account.
pub fn purchase(product: &str, account_token: Option<&str>) -> Result<Outcome, StoreError> {
    Outcome::from_bridge(&bridge::purchase(&purchase_json(product, account_token)))
}

fn purchase_json(product: &str, account_token: Option<&str>) -> String {
    serde_json::json!({ "product": product, "account_token": account_token }).to_string()
}

/// Restore purchases: sync with the App Store (it may ask the user to sign
/// in), then answer like [`snapshot`].
pub fn restore() -> Result<Snapshot, StoreError> {
    Snapshot::from_bridge(&bridge::restore(&products_json()))
}

/// Call `on_update` (from a StoreKit thread) whenever a transaction arrives
/// outside [`purchase`]: an Ask to Buy approval, a purchase on another Mac, a
/// refund. Call once per process.
pub fn listen(on_update: extern "C" fn()) {
    bridge::listen(on_update);
}

/// Ask StoreKit to show the system rating prompt. Apple decides whether it
/// appears. Returns at once: the bridge runs it on the main thread. Does
/// nothing outside Mac App Store builds.
pub fn request_review() {
    bridge::request_review();
}

fn products_json() -> String {
    serde_json::to_string(&PRODUCTS).unwrap_or_else(|_| "[]".to_owned())
}

#[cfg(all(feature = "store", target_os = "macos"))]
#[allow(unsafe_code)]
mod bridge {
    use std::ffi::{CStr, CString, c_char};

    unsafe extern "C" {
        fn vt_sk_request_review();
        fn vt_sk_snapshot(ids_json: *const c_char) -> *mut c_char;
        fn vt_sk_purchase(request_json: *const c_char) -> *mut c_char;
        fn vt_sk_restore(ids_json: *const c_char) -> *mut c_char;
        fn vt_sk_listen(callback: extern "C" fn());
        fn vt_sk_free(pointer: *mut c_char);
    }

    /// Call one bridge function with a string argument and take its JSON
    /// answer.
    fn call(function: unsafe extern "C" fn(*const c_char) -> *mut c_char, arg: &str) -> String {
        let Ok(arg) = CString::new(arg) else {
            return r#"{"error":"bad argument"}"#.to_owned();
        };
        // SAFETY: `arg` is a valid NUL-terminated string that outlives the
        // call; the bridge returns a strdup'd NUL-terminated string, which is
        // copied and handed back to vt_sk_free exactly once.
        unsafe {
            let answer = function(arg.as_ptr());
            if answer.is_null() {
                return r#"{"error":"no answer from the App Store"}"#.to_owned();
            }
            let text = CStr::from_ptr(answer).to_string_lossy().into_owned();
            vt_sk_free(answer);
            text
        }
    }

    pub fn snapshot(ids_json: &str) -> String {
        call(vt_sk_snapshot, ids_json)
    }

    pub fn purchase(request_json: &str) -> String {
        call(vt_sk_purchase, request_json)
    }

    pub fn restore(ids_json: &str) -> String {
        call(vt_sk_restore, ids_json)
    }

    pub fn listen(callback: extern "C" fn()) {
        // SAFETY: `callback` is a plain function pointer, valid for the life
        // of the process.
        unsafe { vt_sk_listen(callback) }
    }

    pub fn request_review() {
        // SAFETY: the bridge function takes no arguments and only schedules
        // work on the main actor.
        unsafe { vt_sk_request_review() }
    }
}

/// Source builds, and other systems: nothing is sold.
#[cfg(not(all(feature = "store", target_os = "macos")))]
mod bridge {
    const UNAVAILABLE: &str = "This build of Voltrus Tools sells nothing.";

    pub fn snapshot(_: &str) -> String {
        format!(r#"{{"error":"{UNAVAILABLE}"}}"#)
    }

    pub fn purchase(_: &str) -> String {
        format!(r#"{{"result":"error","message":"{UNAVAILABLE}"}}"#)
    }

    pub fn restore(_: &str) -> String {
        snapshot("")
    }

    pub fn listen(_: extern "C" fn()) {}

    pub fn request_review() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(feature = "store"))]
    fn source_builds_sell_nothing() {
        assert!(matches!(snapshot(), Err(StoreError::Failed(_))));
        assert!(matches!(restore(), Err(StoreError::Failed(_))));
        assert!(matches!(
            purchase(crate::UNLOCK_PRODUCT, None),
            Err(StoreError::Failed(_))
        ));
    }

    #[test]
    fn product_ids_go_to_the_bridge_as_json() {
        assert_eq!(
            products_json(),
            r#"["com.joyodigitama.voltrustools.trial14","com.joyodigitama.voltrustools.unlock","com.joyodigitama.voltrustools.connect.monthly","com.joyodigitama.voltrustools.connect.yearly","com.joyodigitama.voltrustools.aiplus.monthly","com.joyodigitama.voltrustools.aiplus.yearly"]"#
        );
    }

    #[test]
    fn a_purchase_carries_the_account_token() {
        let request: serde_json::Value = serde_json::from_str(&purchase_json(
            crate::PRO_YEARLY,
            Some("6f1c2b9e-0000-4000-8000-000000000001"),
        ))
        .unwrap();
        assert_eq!(request["product"], crate::PRO_YEARLY);
        assert_eq!(
            request["account_token"],
            "6f1c2b9e-0000-4000-8000-000000000001"
        );
        let request: serde_json::Value =
            serde_json::from_str(&purchase_json(crate::TRIAL_PRODUCT, None)).unwrap();
        assert!(request["account_token"].is_null());
    }
}
