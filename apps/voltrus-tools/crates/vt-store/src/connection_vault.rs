//! Where saved connections keep their secrets (passwords, tokens, NKey
//! seeds, `.creds`, private keys), in every build: the Keychain on macOS,
//! Credential Manager on Windows (split past its 2560-byte limit, see
//! [`crate::credentials`]), and elsewhere an owner-only folder beside the
//! workspace (no Secret Service client is built in).
//!
//! One text item per connection, named by the connection's vault key; the
//! workspace file keeps only that name.

use std::path::Path;

/// The Keychain service, and the Credential Manager prefix.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
const SERVICE: &str = "com.joyodigitama.voltrus-tools.connections";

/// The system's vault for connection secrets.
pub struct ConnectionVault {
    #[cfg(windows)]
    store: crate::credentials::CredentialStore<crate::credentials::WindowsCredentials>,
    #[cfg(not(any(target_os = "macos", windows)))]
    dir: std::path::PathBuf,
}

impl ConnectionVault {
    /// The vault of this system; `data_dir` is the workspace's folder (used
    /// where there is no system vault).
    pub fn open(data_dir: &Path) -> Self {
        #[cfg(target_os = "macos")]
        {
            let _ = data_dir;
            Self {}
        }
        #[cfg(windows)]
        {
            let _ = data_dir;
            Self {
                store: crate::credentials::CredentialStore::new(
                    SERVICE,
                    crate::credentials::WindowsCredentials,
                ),
            }
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Self {
                dir: data_dir.join("connection-secrets"),
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        use security_framework::passwords::get_generic_password;
        // errSecItemNotFound
        const NOT_FOUND: i32 = -25300;
        match get_generic_password(SERVICE, key) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|e| format!("Keychain: {e}")),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(format!("Keychain: {error}")),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        security_framework::passwords::set_generic_password(SERVICE, key, value.as_bytes())
            .map_err(|error| format!("Keychain: {error}"))
    }

    #[cfg(target_os = "macos")]
    pub fn delete(&self, key: &str) -> Result<(), String> {
        const NOT_FOUND: i32 = -25300;
        match security_framework::passwords::delete_generic_password(SERVICE, key) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == NOT_FOUND => Ok(()),
            Err(error) => Err(format!("Keychain: {error}")),
        }
    }

    #[cfg(windows)]
    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        self.store.get(key)
    }

    #[cfg(windows)]
    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.store.set(key, value)
    }

    #[cfg(windows)]
    pub fn delete(&self, key: &str) -> Result<(), String> {
        self.store.delete(key)
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn path(&self, key: &str) -> Result<std::path::PathBuf, String> {
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!("bad vault key {key:?}"));
        }
        Ok(self.dir.join(key))
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        match std::fs::read_to_string(self.path(key)?) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        use std::io::Write as _;
        let path = self.path(key)?;
        let write = || -> std::io::Result<()> {
            let mut dir = std::fs::DirBuilder::new();
            dir.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
            dir.create(&self.dir)?;
            let staging = path.with_extension("saving");
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&staging)?;
            file.write_all(value.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&staging, &path)
        };
        write().map_err(|error| error.to_string())
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    pub fn delete(&self, key: &str) -> Result<(), String> {
        match std::fs::remove_file(self.path(key)?) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

#[cfg(all(test, not(any(target_os = "macos", windows))))]
mod tests {
    use super::*;

    #[test]
    fn items_round_trip_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let vault = ConnectionVault::open(dir.path());
        assert_eq!(vault.get("connection-1-ab").unwrap(), None);
        vault
            .set("connection-1-ab", "[[\"mqtt.password\",\"pw\"]]")
            .unwrap();
        assert_eq!(
            vault.get("connection-1-ab").unwrap().as_deref(),
            Some("[[\"mqtt.password\",\"pw\"]]")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.path().join("connection-secrets/connection-1-ab"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        vault.delete("connection-1-ab").unwrap();
        vault.delete("connection-1-ab").unwrap();
        assert_eq!(vault.get("connection-1-ab").unwrap(), None);
        assert!(vault.get("../escape").is_err());
    }
}
