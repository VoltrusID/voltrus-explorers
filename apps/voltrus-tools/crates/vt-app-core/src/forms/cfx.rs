//! IPC-CFX client and line simulator forms.

use vt_protocol::{
    CFX_DEFAULT_HANDLE, CfxAuthMode, CfxClientSpec, CfxIdealCycle, CfxSimulatorSpec, is_pkcs12_name,
};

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
    pub auth: CfxAuthMode,
    pub username: String,
    pub password: String,
    /// The client certificate chosen in an open panel: the file's name and its PEM text (empty for PKCS#12,
    /// whose bytes are in `client_pkcs12` as base64), the key's file name and PEM text, and the password.
    pub client_cert_file: String,
    pub client_cert_pem: String,
    pub client_key_file: String,
    pub client_key_pem: String,
    pub client_pkcs12: String,
    pub client_key_password: String,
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
            auth: spec.auth_mode(),
            username: spec.username.clone(),
            password: spec.password.clone(),
            client_cert_file: spec.client_cert_file.clone(),
            client_cert_pem: spec.client_cert_pem.clone(),
            client_key_file: spec.client_key_file.clone(),
            client_key_pem: spec.client_key_pem.clone(),
            client_pkcs12: spec.client_pkcs12.clone(),
            client_key_password: spec.client_key_password.clone(),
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
        let tls = url.starts_with("amqps://");
        let (username, password) = match self.auth {
            CfxAuthMode::None | CfxAuthMode::Certificate => (String::new(), String::new()),
            CfxAuthMode::Password => {
                let username = self.username.trim().to_owned();
                if username.is_empty() {
                    return Err(error(
                        Field::Username,
                        "Enter the user name to sign in with",
                    ));
                }
                (username, self.password.clone())
            }
        };
        let certificate = self.auth == CfxAuthMode::Certificate;
        if certificate {
            if !tls {
                return Err(error(
                    Field::Endpoint,
                    "Signing in with a client certificate needs TLS: use amqps:// (port 5671)",
                ));
            }
            if self.client_cert_file.is_empty() {
                return Err(error(
                    Field::Certificate,
                    "Choose the client certificate (PEM, or a .p12 / .pfx bundle)",
                ));
            }
            if !is_pkcs12_name(&self.client_cert_file) && self.client_key_pem.trim().is_empty() {
                return Err(error(
                    Field::PrivateKey,
                    "Choose the private key that belongs to the certificate",
                ));
            }
        }
        if !tls && (!self.ca_pem.trim().is_empty() || self.accept_invalid_certs) {
            return Err(error(
                Field::Certificate,
                "Certificate settings are for amqps:// (TLS); this address is plain amqp://",
            ));
        }
        let pkcs12 = certificate && is_pkcs12_name(&self.client_cert_file);
        let kept = |value: &str, keep: bool| {
            if keep {
                value.to_owned()
            } else {
                String::new()
            }
        };
        Ok((
            name,
            CfxClientSpec {
                url,
                username,
                password,
                client_cert_file: kept(&self.client_cert_file, certificate),
                client_cert_pem: kept(&self.client_cert_pem, certificate && !pkcs12),
                client_key_file: kept(&self.client_key_file, certificate && !pkcs12),
                client_key_pem: kept(&self.client_key_pem, certificate && !pkcs12),
                client_pkcs12: kept(&self.client_pkcs12, pkcs12),
                client_key_password: kept(&self.client_key_password, certificate),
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
    pub tls: bool,
    /// The simulator's own CA (made by the app when TLS is turned on).
    pub ca_pem: String,
    pub ca_key: String,
    /// Use the user's own server certificate rather than one from the simulator's CA.
    pub own_certificate: bool,
    pub cert_file: String,
    pub cert_pem: String,
    pub key_file: String,
    pub key_pem: String,
    pub pkcs12: String,
    pub key_password: String,
    pub require_client_cert: bool,
    pub client_ca_file: String,
    pub client_ca_pem: String,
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
            tls: spec.tls,
            ca_pem: spec.ca_pem.clone(),
            ca_key: spec.ca_key.clone(),
            own_certificate: spec.own_certificate(),
            cert_file: spec.cert_file.clone(),
            cert_pem: spec.cert_pem.clone(),
            key_file: spec.key_file.clone(),
            key_pem: spec.key_pem.clone(),
            pkcs12: spec.pkcs12.clone(),
            key_password: spec.key_password.clone(),
            require_client_cert: spec.require_client_cert,
            client_ca_file: spec.client_ca_file.clone(),
            client_ca_pem: spec.client_ca_pem.clone(),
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
        if self.tls {
            if self.ca_pem.trim().is_empty() || self.ca_key.trim().is_empty() {
                return Err(error(
                    Field::Certificate,
                    "The simulator's CA is missing: turn TLS off and on again to make a new one",
                ));
            }
            if self.own_certificate {
                if self.cert_file.is_empty() {
                    return Err(error(
                        Field::Certificate,
                        "Choose the simulator's certificate (PEM, or a .p12 / .pfx bundle), or use one from its own CA",
                    ));
                }
                if !is_pkcs12_name(&self.cert_file) && self.key_pem.trim().is_empty() {
                    return Err(error(
                        Field::PrivateKey,
                        "Choose the private key that belongs to the simulator's certificate",
                    ));
                }
            }
        } else if self.require_client_cert {
            return Err(error(
                Field::Certificate,
                "Client certificates need TLS: turn on Listen with TLS",
            ));
        }
        let own = self.tls && self.own_certificate;
        let pkcs12 = own && is_pkcs12_name(&self.cert_file);
        let kept = |value: &str, keep: bool| {
            if keep {
                value.to_owned()
            } else {
                String::new()
            }
        };
        Ok((
            name(&self.name)?,
            CfxSimulatorSpec {
                bind: bind_address(&self.bind)?,
                port: number(&self.port, Field::Port, "Port", 1, u16::MAX)?,
                prefix: prefix.to_owned(),
                takt_ms: (takt * 1000.0).round() as u64,
                username,
                password: self.password.clone(),
                tls: self.tls,
                // Kept with TLS off, so turning it back on keeps what clients already trust.
                ca_pem: self.ca_pem.clone(),
                ca_key: self.ca_key.clone(),
                cert_file: kept(&self.cert_file, own),
                cert_pem: kept(&self.cert_pem, own && !pkcs12),
                key_file: kept(&self.key_file, own && !pkcs12),
                key_pem: kept(&self.key_pem, own && !pkcs12),
                pkcs12: kept(&self.pkcs12, pkcs12),
                key_password: kept(&self.key_password, own),
                require_client_cert: self.tls && self.require_client_cert,
                client_ca_file: kept(&self.client_ca_file, self.tls),
                client_ca_pem: kept(&self.client_ca_pem, self.tls),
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
                    auth: CfxAuthMode::Password,
                    password: "pw".into(),
                    ..client()
                },
                Field::Username,
            ),
            (
                CfxClientForm {
                    auth: CfxAuthMode::Certificate,
                    client_cert_file: "c.pem".into(),
                    client_cert_pem: "PEM".into(),
                    client_key_pem: "KEY".into(),
                    ..client()
                },
                Field::Endpoint,
            ),
            (
                CfxClientForm {
                    url: "amqps://broker".into(),
                    auth: CfxAuthMode::Certificate,
                    ..client()
                },
                Field::Certificate,
            ),
            (
                CfxClientForm {
                    url: "amqps://broker".into(),
                    auth: CfxAuthMode::Certificate,
                    client_cert_file: "c.pem".into(),
                    client_cert_pem: "PEM".into(),
                    ..client()
                },
                Field::PrivateKey,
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
    fn the_sign_in_mode_keeps_only_its_own_fields() {
        let form = CfxClientForm {
            url: "amqps://broker:5671".into(),
            auth: CfxAuthMode::Certificate,
            username: "left-over".into(),
            password: "left-over".into(),
            client_cert_file: "line.pem".into(),
            client_cert_pem: "CERT".into(),
            client_key_file: "line.key".into(),
            client_key_pem: "KEY".into(),
            client_pkcs12: "stale".into(),
            client_key_password: "pw".into(),
            ..client()
        };
        let (_, spec) = form.build().expect("valid");
        assert_eq!(spec.auth_mode(), CfxAuthMode::Certificate);
        assert!(spec.username.is_empty() && spec.password.is_empty());
        assert!(spec.client_pkcs12.is_empty());
        assert_eq!(spec.client_key_pem, "KEY");
        assert_eq!(
            CfxClientForm::from_spec("x", &spec).auth,
            CfxAuthMode::Certificate
        );

        // A PKCS#12 bundle needs no key file.
        let p12 = CfxClientForm {
            client_cert_file: "line.pfx".into(),
            client_cert_pem: String::new(),
            client_key_pem: String::new(),
            client_pkcs12: "BASE64".into(),
            ..form.clone()
        };
        let (_, spec) = p12.build().expect("valid");
        assert_eq!(
            (spec.client_pkcs12.as_str(), spec.client_key_pem.as_str()),
            ("BASE64", "")
        );

        // Back to no sign-in: the certificate and the password go.
        let none = CfxClientForm {
            auth: CfxAuthMode::None,
            ..form
        };
        let (_, spec) = none.build().expect("valid");
        assert_eq!(spec.auth_mode(), CfxAuthMode::None);
        assert!(spec.client_cert_file.is_empty() && spec.client_key_pem.is_empty());
        assert!(spec.client_key_password.is_empty());
    }

    #[test]
    fn a_tls_simulator_form_needs_its_ca_and_an_own_certificate_needs_its_key() {
        let base = CfxSimulatorForm {
            tls: true,
            ca_pem: "CA".into(),
            ca_key: "CAKEY".into(),
            ..CfxSimulatorForm::from_spec("Line sim", &CfxSimulatorSpec::default())
        };
        let (_, spec) = base.build().expect("valid");
        assert!(spec.tls && !spec.own_certificate());
        assert_eq!(spec.client().url, "amqps://localhost:5673");
        assert_eq!(spec.client().ca_pem, "CA");
        let no_ca = CfxSimulatorForm {
            ca_key: String::new(),
            ..base.clone()
        };
        assert_eq!(no_ca.build().map_err(|e| e.field), Err(Field::Certificate));
        let own_without_key = CfxSimulatorForm {
            own_certificate: true,
            cert_file: "server.pem".into(),
            cert_pem: "CERT".into(),
            ..base.clone()
        };
        assert_eq!(
            own_without_key.build().map_err(|e| e.field),
            Err(Field::PrivateKey)
        );
        let own = CfxSimulatorForm {
            key_pem: "KEY".into(),
            ..own_without_key
        };
        let (_, spec) = own.build().expect("valid");
        assert!(spec.own_certificate());
        // The client of a simulator with its own certificate trusts nothing extra by itself.
        assert!(spec.client().ca_pem.is_empty());
        let required_without_tls = CfxSimulatorForm {
            tls: false,
            require_client_cert: true,
            ..base
        };
        assert_eq!(
            required_without_tls.build().map_err(|e| e.field),
            Err(Field::Certificate)
        );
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
