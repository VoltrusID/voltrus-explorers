//! Secret storage. On macOS and iOS tokens live in the Keychain; [`FileVault`] is for apps that keep them in a
//! private folder on systems without a secret-store backend yet.

use std::collections::HashMap;

use parking_lot::Mutex;

use crate::error::ConnectError;

pub trait Vault: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>, ConnectError>;
    fn set(&self, key: &str, value: &str) -> Result<(), ConnectError>;
    fn delete(&self, key: &str) -> Result<(), ConnectError>;
}

/// Process memory only. Used for tests and on platforms without a Keychain (the apps ship on macOS and
/// iOS; elsewhere a sign-in lasts until the app quits).
#[derive(Default)]
pub struct MemoryVault(Mutex<HashMap<String, String>>);

impl Vault for MemoryVault {
    fn get(&self, key: &str) -> Result<Option<String>, ConnectError> {
        Ok(self.0.lock().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), ConnectError> {
        self.0.lock().insert(key.to_string(), value.to_string());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), ConnectError> {
        self.0.lock().remove(key);
        Ok(())
    }
}

/// One file per key in a private folder (mode 0600 on Unix), for desktop systems without a Keychain backend
/// yet. Keys must be plain names (letters, digits, `-`, `_`, `.`).
pub struct FileVault {
    dir: std::path::PathBuf,
}

impl FileVault {
    pub fn new(dir: impl Into<std::path::PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self, key: &str) -> Result<std::path::PathBuf, ConnectError> {
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) || key.starts_with('.') {
            return Err(ConnectError::Internal(format!("bad vault key {key:?}")));
        }
        Ok(self.dir.join(key))
    }
}

impl Vault for FileVault {
    fn get(&self, key: &str) -> Result<Option<String>, ConnectError> {
        match std::fs::read_to_string(self.path(key)?) {
            Ok(value) => Ok(Some(value)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ConnectError::Store(format!("Could not read the saved sign-in: {e}"))),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), ConnectError> {
        let fail = |e: std::io::Error| ConnectError::Store(format!("Could not save the sign-in: {e}"));
        let path = self.path(key)?;
        std::fs::create_dir_all(&self.dir).map_err(fail)?;
        let staging = path.with_extension("saving");
        std::fs::write(&staging, value).map_err(fail)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o600)).map_err(fail)?;
        }
        std::fs::rename(&staging, &path).map_err(fail)
    }

    fn delete(&self, key: &str) -> Result<(), ConnectError> {
        match std::fs::remove_file(self.path(key)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(ConnectError::Store(format!("Could not remove the saved sign-in: {e}"))),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use keychain::KeychainVault;

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod keychain {
    use super::{ConnectError, Vault};
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    /// `errSecItemNotFound`
    const NOT_FOUND: i32 = -25300;

    /// Generic-password items in the app's own Keychain (sandbox-safe: no access group needed).
    pub struct KeychainVault {
        service: String,
    }

    impl KeychainVault {
        pub fn new(service: impl Into<String>) -> Self {
            Self { service: service.into() }
        }
    }

    fn fail(e: security_framework::base::Error) -> ConnectError {
        ConnectError::Store(format!("Keychain: {e}"))
    }

    impl Vault for KeychainVault {
        fn get(&self, key: &str) -> Result<Option<String>, ConnectError> {
            match get_generic_password(&self.service, key) {
                Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
                Err(e) if e.code() == NOT_FOUND => Ok(None),
                Err(e) => Err(fail(e)),
            }
        }
        fn set(&self, key: &str, value: &str) -> Result<(), ConnectError> {
            set_generic_password(&self.service, key, value.as_bytes()).map_err(fail)
        }
        fn delete(&self, key: &str) -> Result<(), ConnectError> {
            match delete_generic_password(&self.service, key) {
                Ok(()) => Ok(()),
                Err(e) if e.code() == NOT_FOUND => Ok(()),
                Err(e) => Err(fail(e)),
            }
        }
    }
}

/// The platform's secret store for `service`.
pub fn platform_vault(service: &str) -> Box<dyn Vault> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        Box::new(KeychainVault::new(service))
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = service;
        Box::new(MemoryVault::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_vault_round_trips_and_refuses_paths() {
        let dir = std::env::temp_dir().join(format!("mt-connect-core-vault-{}", std::process::id()));
        let vault = FileVault::new(&dir);
        assert_eq!(vault.get("tokens").unwrap(), None);
        vault.set("tokens", "{\"a\":1}").unwrap();
        assert_eq!(vault.get("tokens").unwrap().as_deref(), Some("{\"a\":1}"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("tokens")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        vault.delete("tokens").unwrap();
        vault.delete("tokens").unwrap();
        assert_eq!(vault.get("tokens").unwrap(), None);
        assert!(vault.set("../escape", "x").is_err());
        assert!(vault.get(".hidden").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
