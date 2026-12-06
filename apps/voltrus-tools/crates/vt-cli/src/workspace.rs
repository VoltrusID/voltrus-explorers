//! The saved workspace, read only: the app owns `workspace.json` and the
//! vault, so nothing here writes, moves or repairs either on disk.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use vt_app_core::secrets::put_secrets;
use vt_app_core::{Connection, Workspace, store};
use vt_protocol::{Protocol, Role};

/// `<data dir>/Voltrus Tools`, where the app keeps everything.
pub fn data_dir() -> Option<PathBuf> {
    store::default_path()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
}

/// The workspace at `path` (a missing file is an empty workspace). With
/// `secrets`, each connection's saved passwords and keys come from the
/// system's vault (the Keychain may ask once to let `voltrus` read them).
pub fn load(path: &Path, secrets: bool) -> Result<Workspace, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Workspace::default()),
        Err(error) => return Err(format!("Could not read {}: {error}", path.display())),
    };
    let mut workspace: Workspace = serde_json::from_str(&text).map_err(|error| {
        format!(
            "{} could not be read ({error}); open Voltrus Tools to repair it",
            path.display()
        )
    })?;
    workspace.repair();
    if secrets && let Some(dir) = path.parent() {
        let vault = vt_store::connection_vault::ConnectionVault::open(dir);
        for connection in &mut workspace.connections {
            let Some(key) = &connection.vault_key else {
                continue;
            };
            if let Ok(Some(text)) = vault.get(key)
                && let Ok(kept) = serde_json::from_str::<Vec<(String, String)>>(&text)
            {
                // A secret still inline in the file is the newer one.
                let mut inline = connection.spec.clone();
                let newer = vt_app_core::secrets::take_secrets(&mut inline);
                put_secrets(&mut connection.spec, &kept);
                put_secrets(&mut connection.spec, &newer);
                connection.needs_secret = false;
            }
        }
    }
    Ok(workspace)
}

/// A saved connection by its id or its name (any case).
pub fn find<'a>(workspace: &'a Workspace, key: &str) -> Result<&'a Connection, String> {
    let key = key.trim();
    if let Ok(id) = key.parse::<u64>()
        && let Some(found) = workspace.connections.iter().find(|c| c.id.0 == id)
    {
        return Ok(found);
    }
    let matching: Vec<&Connection> = workspace
        .connections
        .iter()
        .filter(|c| c.name.eq_ignore_ascii_case(key))
        .collect();
    match matching.as_slice() {
        [one] => Ok(one),
        [] => Err(format!(
            "No saved connection is called “{key}”. `voltrus connections list` shows them."
        )),
        _ => Err(format!(
            "{} saved connections are called “{key}”; use its id instead.",
            matching.len()
        )),
    }
}

/// A saved connection as listed. `address` is left out for AI agents.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    pub id: u64,
    pub name: String,
    pub protocol: Protocol,
    pub protocol_name: &'static str,
    pub role: Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub needs_secret: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
}

pub fn summary(connection: &Connection, with_address: bool) -> Summary {
    let protocol = connection.spec.protocol();
    Summary {
        id: connection.id.0,
        name: connection.name.clone(),
        protocol,
        protocol_name: protocol.name(),
        role: connection.spec.role(),
        address: with_address.then(|| connection.spec.endpoint()),
        needs_secret: connection.needs_secret,
        team: connection.team.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vt_protocol::{ModbusMasterSpec, ModbusSlaveSpec, SessionSpec};

    #[test]
    fn finds_by_id_or_name_and_never_writes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let mut workspace = Workspace::default();
        let boiler = workspace.add_connection(
            "Boiler PLC",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        workspace.add_connection(
            "Meter sim",
            SessionSpec::ModbusSlave(ModbusSlaveSpec::default()),
        );
        let text = serde_json::to_string(&workspace).unwrap();
        fs::write(&path, &text).unwrap();
        let loaded = load(&path, false).unwrap();
        assert_eq!(find(&loaded, "boiler plc").unwrap().id, boiler);
        assert_eq!(
            find(&loaded, &boiler.0.to_string()).unwrap().name,
            "Boiler PLC"
        );
        assert!(find(&loaded, "Chiller").is_err());
        let listed = summary(find(&loaded, "Boiler PLC").unwrap(), false);
        assert!(listed.address.is_none());
        assert_eq!(listed.role, Role::Client);
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn a_corrupt_workspace_is_reported_and_left_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        fs::write(&path, "{ not json").unwrap();
        assert!(load(&path, false).unwrap_err().contains("repair"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
        assert!(
            load(&dir.path().join("missing.json"), false)
                .unwrap()
                .connections
                .is_empty()
        );
    }
}
