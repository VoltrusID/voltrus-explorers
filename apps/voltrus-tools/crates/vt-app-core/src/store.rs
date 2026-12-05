//! Where the workspace lives on disk.
//!
//! Saves are atomic (write a sibling, then rename). A file that no longer
//! parses is moved aside, never overwritten, so a bug can't eat someone's
//! connection list.
//!
//! Connection secrets ([`crate::secrets`]) are kept in a [`SecretVault`]
//! (the Keychain, Credential Manager), one item per connection, named by
//! its `vault_key`; `workspace.json` holds only that name. A file from an
//! earlier release has them inline: the first save moves them into the
//! vault. A secret whose vault write fails stays in the file (still owner
//! only) and moves at a later save, so none is ever lost.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::Workspace;
use crate::secrets::{has_secrets, put_secrets, take_secrets};

const FILE: &str = "workspace.json";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("no folder for app data on this system")]
    NoDataDir,
    #[error("could not read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    /// The file exists but doesn't parse. It was moved to `kept`.
    #[error("{path} could not be read ({reason}); it was kept as {kept}")]
    Corrupt {
        path: PathBuf,
        kept: PathBuf,
        reason: String,
    },
    #[error("could not save {path}: {source}")]
    Write { path: PathBuf, source: io::Error },
}

/// `<data dir>/Voltrus Tools/workspace.json`, e.g. under
/// `~/Library/Application Support` on macOS.
///
/// `dirs` builds it from `$HOME`, which the App Sandbox points at the app's
/// container: the Mac App Store build saves under
/// `~/Library/Containers/com.joyodigitama.voltrus-tools/Data/Library/Application Support/`.
/// Everything the app keeps (the licence cache, protocol certificates) goes
/// beside this file.
pub fn default_path() -> Result<PathBuf, StoreError> {
    dirs::data_dir()
        .map(|dir| dir.join("Voltrus Tools").join(FILE))
        .ok_or(StoreError::NoDataDir)
}

/// Where connection secrets are kept: one text item per key.
pub trait SecretVault {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    /// Deleting what isn't there succeeds.
    fn delete(&self, key: &str) -> Result<(), String>;
}

/// A [`SecretVault`] that remembers what it last wrote, so saving the
/// workspace (every layout change does) writes the vault only when a
/// secret changed.
pub struct Secrets {
    vault: Box<dyn SecretVault>,
    written: RefCell<HashMap<String, String>>,
}

impl Secrets {
    pub fn new(vault: Box<dyn SecretVault>) -> Self {
        Self {
            vault,
            written: RefCell::default(),
        }
    }

    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let value = self.vault.get(key)?;
        if let Some(value) = &value {
            self.written
                .borrow_mut()
                .insert(key.to_owned(), value.clone());
        }
        Ok(value)
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if self
            .written
            .borrow()
            .get(key)
            .is_some_and(|known| known == value)
        {
            return Ok(());
        }
        self.vault.set(key, value)?;
        self.written
            .borrow_mut()
            .insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.written.borrow_mut().remove(key);
        self.vault.delete(key)
    }
}

/// What [`load_with`] found besides the workspace.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    /// Secrets still inline in the file (an earlier release, or a vault
    /// write that failed): save soon to move them.
    pub inline_secrets: bool,
    /// Connections whose vault item could not be read.
    pub unreadable: Vec<String>,
}

/// [`load`], then each connection's secrets from `secrets`. A missing item
/// asks for its secrets again ([`crate::Connection::needs_secret`]); an
/// unreadable vault (locked) does too, and leaves the item alone.
pub fn load_with(path: &Path, secrets: &Secrets) -> Result<(Workspace, Loaded), StoreError> {
    let mut workspace = load(path)?;
    let mut loaded = Loaded::default();
    for connection in &mut workspace.connections {
        if has_secrets(&connection.spec) {
            loaded.inline_secrets = true;
        }
        let Some(key) = connection.vault_key.clone() else {
            continue;
        };
        match secrets.get(&key) {
            Ok(Some(text)) => match serde_json::from_str::<Vec<(String, String)>>(&text) {
                Ok(kept) => {
                    // A secret left inline by a failed write is the newer one.
                    let mut inline = connection.spec.clone();
                    let newer = take_secrets(&mut inline);
                    put_secrets(&mut connection.spec, &kept);
                    put_secrets(&mut connection.spec, &newer);
                    connection.needs_secret = false;
                }
                Err(_) => {
                    connection.vault_key = None;
                    connection.needs_secret = true;
                }
            },
            Ok(None) => {
                connection.vault_key = None;
                connection.needs_secret = !has_secrets(&connection.spec);
            }
            Err(error) => {
                connection.vault_unread = true;
                connection.needs_secret = !has_secrets(&connection.spec);
                loaded
                    .unreadable
                    .push(format!("{}: {error}", connection.name));
            }
        }
    }
    Ok((workspace, loaded))
}

/// [`save`], with the secrets in `secrets`: each connection's go to its
/// vault item (named now if new) and stay out of the file; one whose write
/// fails keeps them in the file. Deleted connections' items are removed.
pub fn save_with(
    path: &Path,
    workspace: &mut Workspace,
    secrets: &Secrets,
) -> Result<(), StoreError> {
    for key in std::mem::take(&mut workspace.forgotten_secrets) {
        if let Err(error) = secrets.delete(&key) {
            eprintln!("vault: {error}");
        }
    }
    let mut file = workspace.clone();
    for (saved, connection) in workspace.connections.iter_mut().zip(&mut file.connections) {
        let mut stripped = connection.spec.clone();
        let taken = take_secrets(&mut stripped);
        if taken.is_empty() {
            // An unread item may still hold them: leave it.
            if !saved.vault_unread
                && let Some(key) = saved.vault_key.take()
                && let Err(error) = secrets.delete(&key)
            {
                eprintln!("vault: {error}");
            }
            connection.vault_key = saved.vault_key.clone();
            continue;
        }
        let key = saved
            .vault_key
            .clone()
            .unwrap_or_else(|| new_vault_key(saved.id.0));
        let text = serde_json::to_string(&taken).unwrap_or_default();
        match secrets.set(&key, &text) {
            Ok(()) => {
                saved.vault_key = Some(key.clone());
                saved.vault_unread = false;
                connection.vault_key = Some(key);
                connection.spec = stripped;
            }
            // Kept in the file until a later save gets them into the vault.
            Err(error) => eprintln!("vault: {}: {error}", saved.name),
        }
    }
    save(path, &file)
}

/// A vault item name unique to this connection, so an item left behind by
/// a lost workspace file never fills in another connection.
fn new_vault_key(id: u64) -> String {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("connection-{id}-{stamp:x}")
}

/// Load the workspace. A missing file is a fresh start; a corrupt one is
/// moved aside and reported, and the caller starts fresh.
pub fn load(path: &Path) -> Result<Workspace, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Workspace::default()),
        Err(source) => {
            return Err(StoreError::Read {
                path: path.into(),
                source,
            });
        }
    };
    match serde_json::from_str::<Workspace>(&text) {
        Ok(mut workspace) => {
            workspace.repair();
            Ok(workspace)
        }
        Err(error) => {
            let kept = kept_path(path);
            fs::rename(path, &kept).map_err(|source| StoreError::Write {
                path: kept.clone(),
                source,
            })?;
            Err(StoreError::Corrupt {
                path: path.into(),
                kept,
                reason: error.to_string(),
            })
        }
    }
}

pub fn save(path: &Path, workspace: &Workspace) -> Result<(), StoreError> {
    let write = || -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_vec_pretty(workspace).map_err(io::Error::other)?;
        let staging = path.with_extension("json.saving");
        let mut file = create_private(&staging)?;
        file.write_all(&text)?;
        file.sync_all()?;
        fs::rename(&staging, path)
    };
    write().map_err(|source| StoreError::Write {
        path: path.into(),
        source,
    })
}

/// Create (or truncate) `path` readable by its owner only: the workspace may
/// still hold secrets the vault could not take.
fn create_private(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        options.mode(0o600);
        let file = options.open(path)?;
        // `mode` only applies to a new file; a staging file left by a crash
        // keeps its own.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        options.open(path)
    }
}

fn kept_path(path: &Path) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    path.with_extension(format!("broken-{stamp}.json"))
}

#[cfg(test)]
mod tests {
    use vt_protocol::{ModbusMasterSpec, SessionSpec};

    use super::*;

    #[test]
    fn a_saved_workspace_loads_back_identical() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(FILE);
        let mut workspace = Workspace::default();
        let plc = workspace.add_connection(
            "PLC",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        workspace.open(plc);
        save(&path, &workspace).unwrap();
        assert_eq!(load(&path).unwrap(), workspace);
    }

    #[cfg(unix)]
    #[test]
    fn the_workspace_file_is_private_to_its_owner() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        // A staging file left behind by a crash, readable by everyone.
        fs::write(path.with_extension("json.saving"), "").unwrap();
        fs::set_permissions(
            path.with_extension("json.saving"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        save(&path, &Workspace::default()).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// A vault in memory that can be made to fail.
    #[derive(Default, Clone)]
    struct Memory {
        items: std::rc::Rc<RefCell<HashMap<String, String>>>,
        fail_reads: std::rc::Rc<std::cell::Cell<bool>>,
        fail_writes: std::rc::Rc<std::cell::Cell<bool>>,
        writes: std::rc::Rc<std::cell::Cell<u32>>,
    }

    impl SecretVault for Memory {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            if self.fail_reads.get() {
                return Err("locked".into());
            }
            Ok(self.items.borrow().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            if self.fail_writes.get() {
                return Err("denied".into());
            }
            self.writes.set(self.writes.get() + 1);
            self.items.borrow_mut().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.items.borrow_mut().remove(key);
            Ok(())
        }
    }

    fn broker(password: &str) -> SessionSpec {
        SessionSpec::MqttClient(vt_protocol::MqttClientSpec {
            username: "ops".into(),
            password: password.into(),
            ..vt_protocol::MqttClientSpec::default()
        })
    }

    /// A workspace file as 1.1.1 wrote it: the password inline.
    fn old_file(path: &Path) {
        let mut workspace = Workspace::default();
        workspace.add_connection("Broker", broker("hunter2"));
        workspace.add_connection(
            "PLC",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        save(path, &workspace).unwrap();
    }

    #[test]
    fn inline_secrets_move_into_the_vault() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        old_file(&path);
        let vault = Memory::default();
        let secrets = Secrets::new(Box::new(vault.clone()));
        let (mut workspace, loaded) = load_with(&path, &secrets).unwrap();
        assert!(loaded.inline_secrets);
        assert_eq!(workspace.connections[0].spec, broker("hunter2"));
        save_with(&path, &mut workspace, &secrets).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("vault_key"));
        assert_eq!(
            vault.items.borrow().len(),
            1,
            "only the broker has a secret"
        );
        // The next launch reads it back from the vault.
        let secrets = Secrets::new(Box::new(vault.clone()));
        let (again, loaded) = load_with(&path, &secrets).unwrap();
        assert_eq!(loaded, Loaded::default());
        assert_eq!(again.connections[0].spec, broker("hunter2"));
        assert!(!again.connections[0].needs_secret);
    }

    /// A historian connection's password goes to the vault like any other secret; the file keeps the
    /// rest of the spec and the vault key.
    #[cfg(feature = "historian")]
    #[test]
    fn a_historian_password_lives_in_the_vault() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let mut spec =
            vt_protocol::HistorianSpec::ignition("10.0.4.20", "ignition", "historian_ro");
        spec.db.password = "domain pass 1".into();
        let mut workspace = Workspace::default();
        workspace.add_connection(
            "Historian",
            SessionSpec::HistorianClient(Box::new(spec.clone())),
        );
        let vault = Memory::default();
        let secrets = Secrets::new(Box::new(vault.clone()));
        save_with(&path, &mut workspace, &secrets).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("domain pass 1"), "{text}");
        assert!(
            text.contains("historian_ro") && text.contains("vault_key"),
            "{text}"
        );
        let items = vault.items.borrow().clone();
        assert_eq!(items.len(), 1);
        assert!(
            items
                .values()
                .next()
                .unwrap()
                .contains("historian.password")
        );
        let (again, loaded) = load_with(&path, &secrets).unwrap();
        assert_eq!(loaded, Loaded::default());
        assert_eq!(
            again.connections[0].spec,
            SessionSpec::HistorianClient(Box::new(spec))
        );
        // Gone from the vault: asked for again.
        vault.items.borrow_mut().clear();
        let (again, _) = load_with(&path, &secrets).unwrap();
        assert!(again.connections[0].needs_secret);
    }

    #[test]
    fn a_failed_vault_write_keeps_the_secret_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        old_file(&path);
        let vault = Memory::default();
        vault.fail_writes.set(true);
        let secrets = Secrets::new(Box::new(vault.clone()));
        let (mut workspace, _) = load_with(&path, &secrets).unwrap();
        save_with(&path, &mut workspace, &secrets).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("hunter2"));
        assert!(vault.items.borrow().is_empty());
        // Next launch, the vault works again: it moves then.
        vault.fail_writes.set(false);
        let (mut workspace, loaded) = load_with(&path, &secrets).unwrap();
        assert!(loaded.inline_secrets);
        save_with(&path, &mut workspace, &secrets).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("hunter2"));
        assert_eq!(vault.items.borrow().len(), 1);
    }

    #[test]
    fn a_locked_vault_never_loses_the_item() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        old_file(&path);
        let vault = Memory::default();
        let secrets = Secrets::new(Box::new(vault.clone()));
        let (mut workspace, _) = load_with(&path, &secrets).unwrap();
        save_with(&path, &mut workspace, &secrets).unwrap();
        // Locked at the next launch: asked for, and the item left alone.
        vault.fail_reads.set(true);
        let secrets = Secrets::new(Box::new(vault.clone()));
        let (mut workspace, loaded) = load_with(&path, &secrets).unwrap();
        assert_eq!(loaded.unreadable.len(), 1);
        assert!(workspace.connections[0].needs_secret);
        save_with(&path, &mut workspace, &secrets).unwrap();
        assert_eq!(vault.items.borrow().len(), 1, "still there");
        vault.fail_reads.set(false);
        let (workspace, _) = load_with(&path, &secrets).unwrap();
        assert_eq!(workspace.connections[0].spec, broker("hunter2"));
    }

    #[test]
    fn a_missing_item_asks_for_the_secret_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        old_file(&path);
        let vault = Memory::default();
        let secrets = Secrets::new(Box::new(vault.clone()));
        let (mut workspace, _) = load_with(&path, &secrets).unwrap();
        save_with(&path, &mut workspace, &secrets).unwrap();
        vault.items.borrow_mut().clear();
        let (workspace, _) = load_with(&path, &Secrets::new(Box::new(vault))).unwrap();
        assert!(workspace.connections[0].needs_secret);
        assert_eq!(workspace.connections[0].vault_key, None);
    }

    #[test]
    fn saves_write_the_vault_only_when_a_secret_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let vault = Memory::default();
        let secrets = Secrets::new(Box::new(vault.clone()));
        let mut workspace = Workspace::default();
        let id = workspace.add_connection("Broker", broker("a"));
        save_with(&path, &mut workspace, &secrets).unwrap();
        save_with(&path, &mut workspace, &secrets).unwrap();
        assert_eq!(vault.writes.get(), 1);
        workspace.update_connection(id, "Broker".into(), broker("b"));
        save_with(&path, &mut workspace, &secrets).unwrap();
        assert_eq!(vault.writes.get(), 2);
        // Cleared in the editor: the item goes.
        workspace.update_connection(id, "Broker".into(), broker(""));
        save_with(&path, &mut workspace, &secrets).unwrap();
        assert!(vault.items.borrow().is_empty());
        assert_eq!(workspace.connections[0].vault_key, None);
    }

    #[test]
    fn deleting_a_connection_removes_its_item() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let vault = Memory::default();
        let secrets = Secrets::new(Box::new(vault.clone()));
        let mut workspace = Workspace::default();
        let id = workspace.add_connection("Broker", broker("a"));
        save_with(&path, &mut workspace, &secrets).unwrap();
        workspace.remove_connection(id);
        save_with(&path, &mut workspace, &secrets).unwrap();
        assert!(vault.items.borrow().is_empty());
    }

    #[test]
    fn a_corrupt_file_is_kept_aside_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        fs::write(&path, "{ not json").unwrap();
        let Err(StoreError::Corrupt { kept, .. }) = load(&path) else {
            panic!("corrupt file must be reported");
        };
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(kept).unwrap(), "{ not json");
        // The next start is a fresh one.
        assert_eq!(load(&path).unwrap(), Workspace::default());
    }
}
