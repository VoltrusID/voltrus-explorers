//! The record of what the command-line tool and the MCP server did to
//! devices: `<data dir>/Voltrus Tools/cli/YYYY-MM-DD.jsonl`, local only, one
//! JSON object per line (time, origin, action, target, details, outcome).
//! Every write, every refused write and every MCP tool call is recorded.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::time::{day, now_ms, rfc3339};

/// Who asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A person at the terminal.
    Cli,
    /// An AI agent through the MCP server.
    Mcp,
}

impl Origin {
    fn name(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Mcp => "mcp",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Audit {
    dir: Option<PathBuf>,
}

impl Audit {
    /// Under `data_dir` (the workspace's folder); `None` records nothing.
    pub fn new(data_dir: Option<&Path>) -> Self {
        Self {
            dir: data_dir.map(|dir| dir.join("cli")),
        }
    }

    /// Append one entry. A log that can't be written never stops the
    /// command; the error comes back for the caller to mention.
    pub fn record(
        &self,
        origin: Origin,
        action: &str,
        target: &str,
        details: Value,
        outcome: &str,
    ) -> Result<(), String> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        let now = now_ms();
        let entry = json!({
            "time": rfc3339(now),
            "origin": origin.name(),
            "action": action,
            "target": target,
            "details": details,
            "outcome": outcome,
        });
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(dir)?;
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(format!("{}.jsonl", day(now))))?;
            writeln!(file, "{entry}")
        };
        write().map_err(|error| format!("Could not write the log in {}: {error}", dir.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_append_one_line_each() {
        let dir = tempfile::tempdir().unwrap();
        let audit = Audit::new(Some(dir.path()));
        audit
            .record(
                Origin::Cli,
                "write",
                "127.0.0.1:502",
                json!({"value": 1}),
                "written",
            )
            .unwrap();
        audit
            .record(Origin::Mcp, "read_points", "Boiler", json!({}), "ok")
            .unwrap();
        let file = fs::read_dir(dir.path().join("cli"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let text = fs::read_to_string(file).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["origin"], "cli");
        assert_eq!(lines[1]["action"], "read_points");
    }
}
