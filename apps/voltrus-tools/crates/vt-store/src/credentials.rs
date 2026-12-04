//! Secrets in Windows Credential Manager: the trial's marks, a licence key
//! and its device id, and the Voltrus sign-in (tokens, the last `/me`, the
//! signed fallback). What the Keychain holds on macOS.
//!
//! Each item is a generic credential named `<service>/<item>`, readable by
//! this Windows user only (Credential Manager encrypts it with DPAPI). A
//! credential holds at most 2560 bytes ([`BLOB_LIMIT`]) and sign-in tokens
//! can be longer, so a longer value is split: the item's credential then
//! records how many parts follow, in `<service>/<item>#1`, `#2`, …
//!
//! Releases before this kept these items as plain files (`licence-key/` and
//! `account/` beside `licence.json`); [`migrate_dir`] moves them in on the
//! first run and deletes the files.
//!
//! [`CredentialApi`] is the operating system's part, so the rest is tested
//! everywhere against [`MemoryCredentials`].

use std::path::Path;

/// The most bytes one Windows credential holds (`CRED_MAX_CREDENTIAL_BLOB_SIZE`).
pub(crate) const BLOB_LIMIT: usize = 5 * 512;

/// The first byte of an item's credential: the value follows.
const WHOLE: u8 = 0;
/// The first byte of an item's credential: the number of parts follows, in
/// ASCII digits; the value is in the parts.
const SPLIT: u8 = 1;

/// The system's credential store, by target name.
pub(crate) trait CredentialApi: Send + Sync {
    fn read(&self, target: &str) -> Result<Option<Vec<u8>>, String>;
    fn write(&self, target: &str, blob: &[u8]) -> Result<(), String>;
    /// Deleting what isn't there succeeds.
    fn delete(&self, target: &str) -> Result<(), String>;
}

/// The items of one service.
pub(crate) struct CredentialStore<A> {
    service: String,
    api: A,
}

impl<A: CredentialApi> CredentialStore<A> {
    pub(crate) fn new(service: impl Into<String>, api: A) -> Self {
        Self {
            service: service.into(),
            api,
        }
    }

    fn target(&self, item: &str) -> String {
        format!("{}/{item}", self.service)
    }

    fn part(&self, item: &str, index: usize) -> String {
        format!("{}/{item}#{index}", self.service)
    }

    /// How many parts `item` is split into now (0 when whole or missing).
    fn parts(&self, item: &str) -> Result<usize, String> {
        Ok(match self.api.read(&self.target(item))? {
            Some(blob) if blob.first() == Some(&SPLIT) => count(&blob[1..])?,
            _ => 0,
        })
    }

    pub(crate) fn get(&self, item: &str) -> Result<Option<String>, String> {
        let Some(blob) = self.api.read(&self.target(item))? else {
            return Ok(None);
        };
        let bytes = match blob.split_first() {
            Some((&WHOLE, value)) => value.to_vec(),
            Some((&SPLIT, digits)) => {
                let mut value = Vec::new();
                for index in 1..=count(digits)? {
                    let part = self.api.read(&self.part(item, index))?.ok_or_else(|| {
                        format!("Credential Manager: part {index} of {item} is missing")
                    })?;
                    value.extend_from_slice(&part);
                }
                value
            }
            _ => return Err(format!("Credential Manager: {item} is unreadable")),
        };
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| format!("Credential Manager: {item} is not text"))
    }

    pub(crate) fn set(&self, item: &str, value: &str) -> Result<(), String> {
        let before = self.parts(item)?;
        let bytes = value.as_bytes();
        let after = if bytes.len() < BLOB_LIMIT {
            let mut blob = Vec::with_capacity(bytes.len() + 1);
            blob.push(WHOLE);
            blob.extend_from_slice(bytes);
            self.api.write(&self.target(item), &blob)?;
            0
        } else {
            // The parts first: until the item's credential says how many
            // there are, a reader still sees the old value whole.
            let chunks: Vec<&[u8]> = bytes.chunks(BLOB_LIMIT).collect();
            for (index, chunk) in chunks.iter().enumerate() {
                self.api.write(&self.part(item, index + 1), chunk)?;
            }
            let mut blob = vec![SPLIT];
            blob.extend_from_slice(chunks.len().to_string().as_bytes());
            self.api.write(&self.target(item), &blob)?;
            chunks.len()
        };
        for index in after + 1..=before {
            self.api.delete(&self.part(item, index))?;
        }
        Ok(())
    }

    pub(crate) fn delete(&self, item: &str) -> Result<(), String> {
        let parts = self.parts(item)?;
        self.api.delete(&self.target(item))?;
        for index in 1..=parts {
            self.api.delete(&self.part(item, index))?;
        }
        Ok(())
    }
}

fn count(digits: &[u8]) -> Result<usize, String> {
    std::str::from_utf8(digits)
        .ok()
        .and_then(|text| text.parse::<usize>().ok())
        .filter(|parts| (1..=64).contains(parts))
        .ok_or_else(|| "Credential Manager: an item's part count is unreadable".to_owned())
}

/// Move the plain files an earlier release kept in `dir` (one per item)
/// into `store`, deleting each file once it is stored, and the folder once
/// empty. A file that can't be stored stays for the next run. Returns how
/// many items moved.
pub(crate) fn migrate_dir<A: CredentialApi>(dir: &Path, store: &CredentialStore<A>) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut moved = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(item) = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
        else {
            continue;
        };
        // A write the earlier release never finished.
        if item.ends_with(".saving") {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let Ok(value) = std::fs::read_to_string(&path) else {
            continue;
        };
        if store.set(&item, &value).is_ok() && std::fs::remove_file(&path).is_ok() {
            moved += 1;
        }
    }
    let _ = std::fs::remove_dir(dir);
    moved
}

/// Process memory, standing in for Credential Manager in tests.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemoryCredentials(std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>);

#[cfg(test)]
impl MemoryCredentials {
    fn targets(&self) -> Vec<String> {
        self.0.lock().expect("lock").keys().cloned().collect()
    }
}

#[cfg(test)]
impl CredentialApi for MemoryCredentials {
    fn read(&self, target: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().expect("lock").get(target).cloned())
    }
    fn write(&self, target: &str, blob: &[u8]) -> Result<(), String> {
        assert!(blob.len() <= BLOB_LIMIT, "{target}: {} bytes", blob.len());
        self.0
            .lock()
            .expect("lock")
            .insert(target.to_owned(), blob.to_vec());
        Ok(())
    }
    fn delete(&self, target: &str) -> Result<(), String> {
        self.0.lock().expect("lock").remove(target);
        Ok(())
    }
}

/// Windows Credential Manager, through the `keyring` crate's Windows store.
#[cfg(all(windows, any(feature = "license", feature = "connect")))]
pub(crate) struct WindowsCredentials;

#[cfg(all(windows, any(feature = "license", feature = "connect")))]
impl WindowsCredentials {
    fn entry(target: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new_with_target(target, target, "Voltrus Tools")
            .map_err(|error| format!("Credential Manager: {error}"))
    }
}

#[cfg(all(windows, any(feature = "license", feature = "connect")))]
impl CredentialApi for WindowsCredentials {
    fn read(&self, target: &str) -> Result<Option<Vec<u8>>, String> {
        match Self::entry(target)?.get_secret() {
            Ok(blob) => Ok(Some(blob)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(format!("Credential Manager: {error}")),
        }
    }

    fn write(&self, target: &str, blob: &[u8]) -> Result<(), String> {
        Self::entry(target)?
            .set_secret(blob)
            .map_err(|error| format!("Credential Manager: {error}"))
    }

    fn delete(&self, target: &str) -> Result<(), String> {
        match Self::entry(target)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(format!("Credential Manager: {error}")),
        }
    }
}

/// The licence key and device id.
#[cfg(feature = "license")]
impl<A: CredentialApi> crate::license::client::Secrets for CredentialStore<A> {
    fn get(&self, item: &str) -> Result<Option<String>, String> {
        CredentialStore::get(self, item)
    }
    fn set(&self, item: &str, value: &str) -> Result<(), String> {
        CredentialStore::set(self, item, value)
    }
    fn delete(&self, item: &str) -> Result<(), String> {
        CredentialStore::delete(self, item)
    }
}

/// The sign-in's tokens and saved state.
#[cfg(feature = "connect")]
impl<A: CredentialApi> mt_connect_core::vault::Vault for CredentialStore<A> {
    fn get(&self, key: &str) -> Result<Option<String>, mt_connect_core::ConnectError> {
        CredentialStore::get(self, key).map_err(mt_connect_core::ConnectError::Store)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), mt_connect_core::ConnectError> {
        CredentialStore::set(self, key, value).map_err(mt_connect_core::ConnectError::Store)
    }
    fn delete(&self, key: &str) -> Result<(), mt_connect_core::ConnectError> {
        CredentialStore::delete(self, key).map_err(mt_connect_core::ConnectError::Store)
    }
}

/// The trial's marks: one item, `marks`, as JSON.
impl<A: CredentialApi> crate::MarkStore for CredentialStore<A> {
    fn read(&self) -> Option<crate::Marks> {
        self.get(MARKS_ITEM)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
    }

    fn write(&self, marks: crate::Marks) -> std::io::Result<()> {
        let text = serde_json::to_string(&marks).map_err(std::io::Error::other)?;
        self.set(MARKS_ITEM, &text).map_err(std::io::Error::other)
    }
}

/// The marks' item, under [`MARKS_SERVICE`].
pub(crate) const MARKS_ITEM: &str = "marks";
/// The service of the marks: the same names as the macOS Keychain item.
pub(crate) const MARKS_SERVICE: &str = "com.joyodigitama.voltrus-tools.licence";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MarkStore as _, Marks};

    fn store() -> CredentialStore<MemoryCredentials> {
        CredentialStore::new("com.example.test", MemoryCredentials::default())
    }

    #[test]
    fn items_round_trip_and_delete() {
        let store = store();
        assert_eq!(store.get("licence").unwrap(), None);
        store.set("licence", "{\"key\":\"VT-1\"}").unwrap();
        assert_eq!(
            store.get("licence").unwrap().as_deref(),
            Some("{\"key\":\"VT-1\"}")
        );
        assert_eq!(store.api.targets(), ["com.example.test/licence"]);
        store.set("licence", "").unwrap();
        assert_eq!(store.get("licence").unwrap().as_deref(), Some(""));
        store.delete("licence").unwrap();
        store.delete("licence").unwrap();
        assert_eq!(store.get("licence").unwrap(), None);
        assert!(store.api.targets().is_empty());
    }

    #[test]
    fn long_values_are_split_and_shrink_back() {
        let store = store();
        let long: String = "é0123456789".repeat(700);
        assert!(long.len() > 2 * BLOB_LIMIT);
        store.set("tokens", &long).unwrap();
        assert_eq!(store.get("tokens").unwrap().as_deref(), Some(long.as_str()));
        assert_eq!(
            store.api.targets(),
            [
                "com.example.test/tokens",
                "com.example.test/tokens#1",
                "com.example.test/tokens#2",
                "com.example.test/tokens#3",
                "com.example.test/tokens#4",
            ]
        );
        // Shorter again: the parts no longer needed are deleted.
        let medium = "x".repeat(BLOB_LIMIT + 1);
        store.set("tokens", &medium).unwrap();
        assert_eq!(
            store.get("tokens").unwrap().as_deref(),
            Some(medium.as_str())
        );
        assert_eq!(store.api.targets().len(), 3);
        store.set("tokens", "short").unwrap();
        assert_eq!(store.api.targets(), ["com.example.test/tokens"]);
        store.set("tokens", &long).unwrap();
        store.delete("tokens").unwrap();
        assert!(store.api.targets().is_empty(), "every part deleted");
    }

    #[test]
    fn a_value_one_byte_under_the_limit_stays_whole() {
        let store = store();
        let fits = "a".repeat(BLOB_LIMIT - 1);
        store.set("item", &fits).unwrap();
        assert_eq!(store.api.targets().len(), 1);
        assert_eq!(store.get("item").unwrap().as_deref(), Some(fits.as_str()));
    }

    #[test]
    fn a_missing_part_is_an_error_not_a_wrong_value() {
        let store = store();
        store.set("tokens", &"y".repeat(BLOB_LIMIT * 2)).unwrap();
        store.api.delete("com.example.test/tokens#2").unwrap();
        assert!(store.get("tokens").unwrap_err().contains("part 2"));
    }

    #[test]
    fn plain_files_move_in_once_and_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("licence-key");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("licence"), "{\"key\":\"VT-2\"}").unwrap();
        std::fs::write(old.join("device-id"), "6f1c").unwrap();
        std::fs::write(old.join("tokens.saving"), "half").unwrap();
        let store = store();
        assert_eq!(migrate_dir(&old, &store), 2);
        assert_eq!(
            store.get("licence").unwrap().as_deref(),
            Some("{\"key\":\"VT-2\"}")
        );
        assert_eq!(store.get("device-id").unwrap().as_deref(), Some("6f1c"));
        assert_eq!(store.get("tokens.saving").unwrap(), None);
        assert!(!old.exists(), "the folder is gone");
        // The next run finds nothing to move and keeps what is stored.
        assert_eq!(migrate_dir(&old, &store), 0);
        assert_eq!(store.get("device-id").unwrap().as_deref(), Some("6f1c"));
    }

    #[test]
    fn marks_live_in_one_item() {
        let store = CredentialStore::new(MARKS_SERVICE, MemoryCredentials::default());
        assert_eq!(store.read(), None);
        let marks = Marks {
            high_water: 1_800_000_000,
            trial_started: Some(1_799_000_000),
        };
        store.write(marks).unwrap();
        assert_eq!(store.read(), Some(marks));
        assert_eq!(
            store.api.targets(),
            ["com.joyodigitama.voltrus-tools.licence/marks"]
        );
    }

    /// The real Credential Manager, on Windows only.
    #[cfg(all(windows, any(feature = "license", feature = "connect")))]
    #[test]
    fn windows_credential_manager_round_trips() {
        let store = CredentialStore::new(
            format!("com.joyodigitama.voltrus-tools.test-{}", std::process::id()),
            WindowsCredentials,
        );
        let long = "z".repeat(BLOB_LIMIT * 2 + 10);
        store.set("item", &long).unwrap();
        assert_eq!(store.get("item").unwrap().as_deref(), Some(long.as_str()));
        store.set("item", "short").unwrap();
        assert_eq!(store.get("item").unwrap().as_deref(), Some("short"));
        store.delete("item").unwrap();
        assert_eq!(store.get("item").unwrap(), None);
    }
}
