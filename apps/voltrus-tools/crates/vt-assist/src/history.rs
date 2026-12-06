//! The assistant's history on this computer: one JSON line per action,
//! refusal, confirmation and import, in
//! `<data dir>/Voltrus Tools/assistant/YYYY-MM-DD.jsonl` (UTC days). It is
//! never sent anywhere; "Clear history" deletes the folder.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vt_protocol::{Command, SessionId};

/// One line of the history.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix time, milliseconds.
    pub at_ms: u64,
    /// The assistant action (tool call) it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<u64>,
    /// The tool or action: `write`, `import`, `apply`.
    pub action: String,
    /// The connection's name, when the action had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// What the command does: `read`, `device write`, … (see the gate).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    /// What happened: `passed`, `pending`, `refused: …`, `confirmed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// Who released it: `you` for a confirmation in the sheet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmer: Option<String>,
    /// The engine command, as checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Command>,
    /// Free text: the file imported, what was applied.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

impl Entry {
    /// A line for something without an engine command (an import, an Apply).
    pub fn note(at_ms: u64, action: &str, detail: impl Into<String>) -> Self {
        Self {
            at_ms,
            call: None,
            action: action.to_owned(),
            connection: None,
            session: None,
            effect: None,
            outcome: None,
            confirmer: None,
            command: None,
            detail: detail.into(),
        }
    }
}

/// The command as JSON, as the engine protocol carries it.
pub fn command_json(command: &Command) -> String {
    serde_json::to_string(command).unwrap_or_default()
}

/// The command's name as the engine protocol spells it (`write`, `open`).
pub fn command_name(command: &Command) -> String {
    serde_json::to_value(command)
        .ok()
        .and_then(|value| value.get("command")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| "command".to_owned())
}

/// The history folder inside the app's data folder.
pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("assistant")
}

/// `YYYY-MM-DD` of a Unix time in milliseconds, in UTC.
pub fn day(at_ms: u64) -> String {
    // Howard Hinnant's days-to-civil.
    let days = i64::try_from(at_ms / 86_400_000).unwrap_or(0);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Append `entry` to its day's file under `data_dir`.
pub fn append(data_dir: &Path, entry: &Entry) -> io::Result<()> {
    let folder = folder(data_dir);
    fs::create_dir_all(&folder)?;
    let mut line = serde_json::to_string(entry).map_err(io::Error::other)?;
    line.push('\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(format!("{}.jsonl", day(entry.at_ms))))?
        .write_all(line.as_bytes())
}

/// Delete the whole history.
pub fn clear(data_dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder(data_dir)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days() {
        assert_eq!(day(0), "1970-01-01");
        // 2026-12-06T10:00:00Z
        assert_eq!(day(1_796_551_200_000), "2026-12-06");
        assert_eq!(day(951_782_400_000), "2000-02-29");
    }

    #[test]
    fn appends_lines_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = Entry::note(1_796_551_200_000, "write", "");
        entry.call = Some(4);
        entry.command = Some(Command::Write {
            session: SessionId(2),
            point: 3,
            value: 55.0,
        });
        entry.confirmer = Some("you".into());
        append(dir.path(), &entry).unwrap();
        append(
            dir.path(),
            &Entry::note(1_796_551_200_001, "import", "PM5560.csv"),
        )
        .unwrap();
        let text = fs::read_to_string(dir.path().join("assistant/2026-12-06.jsonl")).unwrap();
        let lines: Vec<Entry> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], entry);
        assert_eq!(command_name(entry.command.as_ref().unwrap()), "write");
        clear(dir.path()).unwrap();
        assert!(!folder(dir.path()).exists());
        clear(dir.path()).unwrap();
    }
}
