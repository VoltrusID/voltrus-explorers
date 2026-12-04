//! The signed copy of `/me`'s entitlement (`signed_entitlement`, console
//! `src/lib/connect/signed-entitlement.ts`).
//!
//! The app saves the last `/me` answer so Pro works offline. A saved JSON
//! file can be edited, so the saved state is trusted only through this
//! token: `<payload>.<signature>`, base64url, Ed25519 over the payload's
//! base64url text. The token is good offline until its `until` lease (45
//! days after it was issued); each online launch gets a new one.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;

/// Public half of the console's `ENTITLEMENT_SIGNING_KEY`.
pub const PUBLIC_KEY: [u8; 32] = [
    0x28, 0x99, 0xf3, 0x4f, 0x0b, 0x7a, 0x1b, 0xf0, 0xc0, 0xce, 0xec, 0x43, 0x25, 0xf5, 0x13, 0x18,
    0x4c, 0xdf, 0x53, 0xfc, 0xf3, 0x6f, 0x8c, 0xc7, 0xbf, 0xaf, 0x87, 0x67, 0xe9, 0x38, 0xfe, 0x06,
];

/// What the console signed. Times are Unix milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Payload {
    pub v: u8,
    pub sub: String,
    pub active: bool,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub fallback_cutoff: Option<i64>,
    pub iat: i64,
    pub until: i64,
}

/// The payload of a token signed with [`PUBLIC_KEY`], or `None`.
pub fn verify(token: &str) -> Option<Payload> {
    verify_with(&PUBLIC_KEY, token)
}

pub fn verify_with(key: &[u8; 32], token: &str) -> Option<Payload> {
    let (body, sig) = token.split_once('.')?;
    let key = VerifyingKey::from_bytes(key).ok()?;
    let sig: [u8; 64] = URL_SAFE_NO_PAD.decode(sig).ok()?.try_into().ok()?;
    key.verify_strict(body.as_bytes(), &Signature::from_bytes(&sig))
        .ok()?;
    let payload: Payload = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()?;
    (payload.v == 1).then_some(payload)
}

#[cfg(test)]
pub(crate) mod testkey {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use ed25519_dalek::{Signer as _, SigningKey};

    /// A fixed test key, not the console's.
    pub fn key() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    pub fn public() -> [u8; 32] {
        key().verifying_key().to_bytes()
    }

    pub fn sign(payload: &serde_json::Value) -> String {
        let body = URL_SAFE_NO_PAD.encode(payload.to_string());
        let sig = key().sign(body.as_bytes());
        format!("{body}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::testkey::{public, sign};
    use super::*;
    use serde_json::json;

    fn payload() -> serde_json::Value {
        json!({ "v": 1, "sub": "u1", "active": true, "expires_at": 1_798_761_600_000_i64,
                "fallback_cutoff": null, "iat": 1_764_806_400_000_i64, "until": 1_768_694_400_000_i64 })
    }

    #[test]
    fn a_signed_payload_verifies() {
        let p = verify_with(&public(), &sign(&payload())).unwrap();
        assert!(p.active);
        assert_eq!(p.expires_at, Some(1_798_761_600_000));
        assert_eq!(p.until, 1_768_694_400_000);
    }

    #[test]
    fn edits_wrong_keys_and_garbage_fail() {
        let token = sign(&payload());
        let (_, sig) = token.split_once('.').unwrap();
        let mut edited = payload();
        edited["expires_at"] = json!(4_102_444_800_000_i64);
        let forged = format!("{}.{sig}", URL_SAFE_NO_PAD.encode(edited.to_string()));
        assert_eq!(verify_with(&public(), &forged), None);
        assert_eq!(verify(&token), None, "the test key is not the console's");
        for bad in ["", ".", "abc", "abc.def", "e30.AAAA"] {
            assert_eq!(verify_with(&public(), bad), None);
        }
        let mut v2 = payload();
        v2["v"] = json!(2);
        assert_eq!(verify_with(&public(), &sign(&v2)), None);
    }

    #[test]
    fn the_built_in_key_is_a_valid_point() {
        assert!(VerifyingKey::from_bytes(&PUBLIC_KEY).is_ok());
    }
}
