//! IPC-CFX client and line simulator forms.

use vt_protocol::{CFX_DEFAULT_HANDLE, CfxClientSpec, CfxIdealCycle, CfxSimulatorSpec};

use super::cnc::bind_address;
use super::{Field, FormError, error, name, number};

/// Addresses a client receives from at most.
pub const MAX_CFX_ADDRESSES: usize = 32;

/// Whether `handle` is a CFX handle: dot-separated parts of letters, digits, `-` and `_` (`LINE1.SMT.PLACER01`).
pub fn valid_handle(handle: &str) -> bool {
    !handle.is_empty()
        && handle.split('.').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

/// `amqp://` or `amqps://` with a host, an optional port and nothing after.
fn check_url(text: &str) -> Result<String, FormError> {
    let url = text.trim();
    let bad = |message: String| error(Field::Endpoint, message);
    let rest = if let Some(rest) = url.strip_prefix("amqps://") {
        rest
    } else if let Some(rest) = url.strip_prefix("amqp://") {
        rest
    } else if url.contains("://") {
        return Err(bad(format!(
            "“{url}”: CFX speaks AMQP, use amqp:// or amqps://"
        )));
    } else if url.is_empty() {
        return Err(bad(
            "Enter the broker's or endpoint's address, e.g. amqp://broker:5672".into(),
        ));
    } else {
        // A bare host[:port] is taken as amqp://.
        return check_url(&format!("amqp://{url}"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let hostport = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let (host, port) = if let Some(inner) = hostport.strip_prefix('[') {
        match inner.split_once(']') {
            Some((host, after)) => (host, after.strip_prefix(':')),
            None => return Err(bad("An IPv6 address needs its closing ]".into())),
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (hostport, None),
        }
    };
    if host.is_empty() {
        return Err(bad(format!("“{url}” has no host")));
    }
    if let Some(port) = port {
        number::<u16>(port, Field::Endpoint, "The port", 1, u16::MAX)?;
    }
    Ok(url.to_owned())
}

/// Addresses from text: one per line or separated by commas.
fn addresses(text: &str) -> Result<Vec<String>, FormError> {
    let list: Vec<String> = text
        .split(['\n', ','])
        .map(str::trim)
        .filter(|address| !address.is_empty())
        .map(str::to_owned)
        .collect();
    if list.len() > MAX_CFX_ADDRESSES {
        return Err(error(
            Field::Subscriptions,
            format!("A connection receives from at most {MAX_CFX_ADDRESSES} addresses"),
        ));
    }
    if let Some(bad) = list
        .iter()
        .find(|address| address.chars().any(char::is_whitespace))
    {
        return Err(error(
            Field::Subscriptions,
            format!("“{bad}” has a space in it"),
        ));
    }
    Ok(list)
}

/// Ideal cycles from text such as `PLACER01=3.0, LINE1.SMT.AOI01=2.5` (seconds).
fn ideal_cycles(text: &str) -> Result<Vec<CfxIdealCycle>, FormError> {
    text.split([',', '\n', ';'])
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| {
            let bad = || {
                error(
                    Field::IntervalMs,
                    format!("“{item}”: write a station's handle and its ideal cycle in seconds, e.g. LINE1.SMT.PLACER01=3.2"),
                )
            };
            let (handle, seconds) = item.split_once('=').ok_or_else(bad)?;
            let handle = handle.trim();
            let seconds: f64 = seconds.trim().parse().map_err(|_| bad())?;
            if !valid_handle(handle) || !(0.001..=86_400.0).contains(&seconds) {
                return Err(bad());
            }
            Ok(CfxIdealCycle {
                handle: handle.to_owned(),
                cycle_ms: (seconds * 1000.0).round() as u64,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfxClientForm {
    pub name: String,
    pub url: String,
    pub username: String,
    pub password: String,
    /// The CA file's name and PEM text (chosen in an open panel).
    pub ca_file: String,
    pub ca_pem: String,
    pub accept_invalid_certs: bool,
    pub virtual_host: String,
    pub handle: String,
    /// One address per line (or comma-separated).
    pub addresses: String,
    pub ideal_cycles: String,
}

impl CfxClientForm {
    pub fn from_spec(name: &str, spec: &CfxClientSpec) -> Self {
        Self {
            name: name.to_owned(),
            url: spec.url.clone(),
            username: spec.username.clone(),
            password: spec.password.clone(),
            ca_file: spec.ca_file.clone(),
            ca_pem: spec.ca_pem.clone(),
            accept_invalid_certs: spec.accept_invalid_certs,
            virtual_host: spec.virtual_host.clone(),
            handle: spec.handle.clone(),
            addresses: spec.subscriptions.join(", "),
            ideal_cycles: spec
                .ideal_cycles
                .iter()
                .map(|ideal| format!("{}={}", ideal.handle, ideal.cycle_ms as f64 / 1000.0))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    pub fn build(&self) -> Result<(String, CfxClientSpec), FormError> {
        let name = name(&self.name)?;
        let url = check_url(&self.url)?;
        let handle = match self.handle.trim() {
            "" => CFX_DEFAULT_HANDLE.to_owned(),
            handle if valid_handle(handle) => handle.to_owned(),
            handle => {
                return Err(error(
                    Field::Prefix,
                    format!(
                        "“{handle}” is not a CFX handle: dot-separated names such as VOLTRUS.TOOLS"
                    ),
                ));
            }
        };
        let username = self.username.trim().to_owned();
        if username.is_empty() && !self.password.is_empty() {
            return Err(error(
                Field::Username,
                "Enter the user name the password is for",
            ));
        }
        let tls = url.starts_with("amqps://");
        if !tls && (!self.ca_pem.trim().is_empty() || self.accept_invalid_certs) {
            return Err(error(
                Field::Certificate,
                "Certificate settings are for amqps:// (TLS); this address is plain amqp://",
            ));
        }
        Ok((
            name,
            CfxClientSpec {
                url,
                username,
                password: self.password.clone(),
                ca_pem: self.ca_pem.clone(),
                ca_file: self.ca_file.clone(),
                accept_invalid_certs: self.accept_invalid_certs,
                virtual_host: self.virtual_host.trim().to_owned(),
                handle,
                subscriptions: addresses(&self.addresses)?,
                ideal_cycles: ideal_cycles(&self.ideal_cycles)?,
            },
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfxSimulatorForm {
    pub name: String,
    pub bind: String,
    pub port: String,
    pub prefix: String,
    pub takt_s: String,
    pub username: String,
    pub password: String,
}

impl CfxSimulatorForm {
    pub fn from_spec(name: &str, spec: &CfxSimulatorSpec) -> Self {
        Self {
            name: name.to_owned(),
            bind: spec.bind.clone(),
            port: spec.port.to_string(),
            prefix: spec.prefix.clone(),
            takt_s: format!("{}", spec.takt_ms as f64 / 1000.0),
            username: spec.username.clone(),
            password: spec.password.clone(),
        }
    }

    pub fn build(&self) -> Result<(String, CfxSimulatorSpec), FormError> {
        let prefix = self.prefix.trim();
        if !valid_handle(prefix) {
            return Err(error(
                Field::Prefix,
                "The handle prefix names the line, e.g. LINE1.SMT: dot-separated letters and digits",
            ));
        }
        let takt: f64 = self
            .takt_s
            .trim()
            .parse()
            .map_err(|_| error(Field::IntervalMs, "The takt is a number of seconds, e.g. 4"))?;
        let min = CfxSimulatorSpec::MIN_TAKT_MS as f64 / 1000.0;
        if !(min..=600.0).contains(&takt) {
            return Err(error(
                Field::IntervalMs,
                format!("The takt must be from {min} to 600 s"),
            ));
        }
        let username = self.username.trim().to_owned();
        if username.is_empty() && !self.password.is_empty() {
            return Err(error(
                Field::Username,
                "Enter the user name the password is for",
            ));
        }
        if !username.is_empty() && self.password.is_empty() {
            return Err(error(
                Field::Password,
                "Enter the password clients sign in with",
            ));
        }
        Ok((
            name(&self.name)?,
            CfxSimulatorSpec {
                bind: bind_address(&self.bind)?,
                port: number(&self.port, Field::Port, "Port", 1, u16::MAX)?,
                prefix: prefix.to_owned(),
                takt_ms: (takt * 1000.0).round() as u64,
                username,
                password: self.password.clone(),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> CfxClientForm {
        CfxClientForm::from_spec("Line 1", &CfxClientSpec::default())
    }

    #[test]
    fn a_client_form_round_trips_and_checks_its_fields() {
        let spec = CfxClientSpec {
            url: "amqps://broker.plant:5671".into(),
            username: "cfx".into(),
            password: "pw".into(),
            subscriptions: vec!["/queues/cfx.line1".into(), "/queues/cfx.faults".into()],
            ideal_cycles: vec![CfxIdealCycle {
                handle: "LINE1.SMT.PLACER01".into(),
                cycle_ms: 3200,
            }],
            ..CfxClientSpec::default()
        };
        let form = CfxClientForm::from_spec("Line 1", &spec);
        assert_eq!(form.build(), Ok(("Line 1".into(), spec)));

        let bare = CfxClientForm {
            url: "broker:5672".into(),
            handle: String::new(),
            ..client()
        };
        let (_, built) = bare.build().expect("valid");
        assert_eq!(built.url, "amqp://broker:5672");
        assert_eq!(built.handle, CFX_DEFAULT_HANDLE);

        for (form, field) in [
            (
                CfxClientForm {
                    url: "http://x".into(),
                    ..client()
                },
                Field::Endpoint,
            ),
            (
                CfxClientForm {
                    url: "amqp://host:0".into(),
                    ..client()
                },
                Field::Endpoint,
            ),
            (
                CfxClientForm {
                    handle: "BAD HANDLE".into(),
                    ..client()
                },
                Field::Prefix,
            ),
            (
                CfxClientForm {
                    password: "pw".into(),
                    ..client()
                },
                Field::Username,
            ),
            (
                CfxClientForm {
                    accept_invalid_certs: true,
                    ..client()
                },
                Field::Certificate,
            ),
            (
                CfxClientForm {
                    addresses: "a b".into(),
                    ..client()
                },
                Field::Subscriptions,
            ),
            (
                CfxClientForm {
                    ideal_cycles: "PLACER01".into(),
                    ..client()
                },
                Field::IntervalMs,
            ),
        ] {
            assert_eq!(form.build().map_err(|e| e.field), Err(field), "{form:?}");
        }
    }

    #[test]
    fn a_simulator_form_round_trips_and_checks_its_fields() {
        let spec = CfxSimulatorSpec::default();
        let form = CfxSimulatorForm::from_spec("Line sim", &spec);
        assert_eq!(form.takt_s, "4");
        assert_eq!(form.build(), Ok(("Line sim".into(), spec)));
        let bad_takt = CfxSimulatorForm {
            takt_s: "0.2".into(),
            ..form.clone()
        };
        assert_eq!(
            bad_takt.build().map_err(|e| e.field),
            Err(Field::IntervalMs)
        );
        let no_password = CfxSimulatorForm {
            username: "cfx".into(),
            ..form
        };
        assert_eq!(
            no_password.build().map_err(|e| e.field),
            Err(Field::Password)
        );
        assert!(valid_handle("LINE1.SMT.AOI-01"));
        assert!(!valid_handle("LINE1..AOI"));
    }
}
