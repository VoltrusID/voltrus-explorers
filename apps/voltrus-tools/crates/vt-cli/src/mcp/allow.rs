//! Which addresses an AI agent may reach: those of the connections the
//! person saved in Voltrus Tools, those they passed with `--allow`, and the
//! simulators the agent started on this computer. Anything else is refused,
//! the way the assistant's `AssistGate` refuses an unapproved target.

use std::collections::BTreeSet;

/// `host:port` in lower case, without a scheme or path; `None` when it
/// isn't an address at all.
pub fn normalize(text: &str) -> Option<(String, Option<u16>)> {
    let mut rest = text.trim();
    if let Some((_, after)) = rest.split_once("://") {
        rest = after;
    }
    let rest = rest.split('/').next().unwrap_or(rest);
    if rest.is_empty() {
        return None;
    }
    if let Some(inner) = rest.strip_prefix('[') {
        let (host, after) = inner.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(port) => Some(port.parse().ok()?),
            None => None,
        };
        return Some((host.to_ascii_lowercase(), port));
    }
    match rest.rsplit_once(':') {
        Some((host, _)) if host.contains(':') => Some((rest.to_ascii_lowercase(), None)),
        Some((host, port)) => Some((host.to_ascii_lowercase(), Some(port.parse().ok()?))),
        None => Some((rest.to_ascii_lowercase(), None)),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Allowlist {
    /// Exact `host:port` targets.
    exact: BTreeSet<(String, u16)>,
    /// Hosts allowed on any port (`--allow host`).
    hosts: BTreeSet<String>,
}

impl Allowlist {
    /// Allow `text` (`host`, `host:port`, or a URL).
    pub fn add(&mut self, text: &str) -> Result<(), String> {
        match normalize(text) {
            Some((host, Some(port))) => {
                self.exact.insert((host, port));
            }
            Some((host, None)) => {
                self.hosts.insert(host);
            }
            None => return Err(format!("“{text}” is not an address")),
        }
        Ok(())
    }

    /// Whether `text` (with `default_port` when it names none) is allowed.
    pub fn allows(&self, text: &str, default_port: u16) -> bool {
        let Some((host, port)) = normalize(text) else {
            return false;
        };
        let port = port.unwrap_or(default_port);
        self.hosts.contains(&host) || self.exact.contains(&(host, port))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_targets_and_whole_hosts() {
        let mut allow = Allowlist::default();
        allow.add("10.0.0.5:502").unwrap();
        allow.add("PLC.local").unwrap();
        allow.add("opc.tcp://[fe80::1]:4840/ua").unwrap();
        assert!(allow.allows("tcp://10.0.0.5:502", 502));
        assert!(allow.allows("10.0.0.5", 502));
        assert!(!allow.allows("10.0.0.5:503", 502));
        assert!(!allow.allows("10.0.0.6:502", 502));
        assert!(allow.allows("plc.local:102", 102));
        assert!(allow.allows("opc.tcp://[FE80::1]:4840", 4840));
        assert!(!allow.allows("", 502));
        assert!(allow.add("://").is_err());
    }
}
