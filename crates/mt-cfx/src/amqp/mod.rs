//! CFX over AMQP 1.0, as the SDK's `AmqpCFXEndpoint` does it.
//!
//! - [`Client`]: one connection to a broker or an endpoint, plain or TLS (AMQPS), with SASL PLAIN (user name and
//!   password), ANONYMOUS, or EXTERNAL with a client certificate (mutual TLS); it subscribes to addresses ([`Client::subscribe`]) and publishes envelopes
//!   ([`Client::publish`]).
//! - [`request`]: an SDK-style point-to-point request: a fresh connection to the endpoint's request URI, a
//!   receiver link from the target's handle to a private reply address, a sender to the handle, one message out
//!   and its answer back.
//! - [`Endpoint`]: the other side, an AMQP listener that answers those requests and serves published messages to
//!   any receiver that attaches (`AddSource` in the SDK); the simulator runs on it.
//!
//! The AMQP message mapping follows the SDK's `AmqpUtilities`: one Data section of UTF-8 JSON (gzip when
//! `content-encoding` is `gzip`), `message-id` = UniqueID, `reply-to` = Source, `correlation-id` = RequestID,
//! `subject` = `<handle>.<MessageName>`, application properties `cfx-topic`, `cfx-message`, `cfx-handle` and
//! `cfx-target`.

pub mod certs;
mod client;
mod endpoint;
mod message;
mod sasl;
mod tls;

use std::time::Duration;

pub use certs::{CertificateInfo, CertificateSource, Identity, LocalCa};
pub use client::{Client, Incoming, RequestOutcome, Subscription, request};
pub use endpoint::{Endpoint, EndpointOptions, EndpointRequest, PeerEvent};
pub use message::{Codec, MessageInfo, to_amqp};
pub use tls::{ClientCertificates, ServerTls, TlsOptions};

/// Why an AMQP operation failed, in words for the person at the screen.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Address(String),
    #[error("cannot reach {0}")]
    Connect(String),
    #[error("TLS: {0}")]
    Tls(String),
    #[error("sign-in refused: {0}")]
    Auth(String),
    /// A certificate or key that cannot be used (a whole sentence).
    #[error("{0}")]
    Certificate(String),
    #[error("AMQP: {0}")]
    Protocol(String),
    #[error("{0}")]
    Link(String),
    #[error("no answer within {0} s")]
    Timeout(u64),
    #[error("the connection closed")]
    Closed,
}

/// Where and how to connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectOptions {
    /// `amqp://host[:port]` or `amqps://host[:port]`; user info in the URL is used when no user name is given.
    pub url: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub tls: TlsOptions,
    /// The AMQP container id this side opens with.
    pub container_id: String,
    /// The `hostname` of the AMQP open frame. RabbitMQ picks the virtual host from it (`vhost:<name>`); empty
    /// for the host of the URL.
    pub virtual_host: String,
    pub timeout: Duration,
}

impl ConnectOptions {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            username: None,
            password: None,
            tls: TlsOptions::default(),
            container_id: format!("voltrus-{}", uuid::Uuid::new_v4()),
            virtual_host: String::new(),
            timeout: Duration::from_secs(10),
        }
    }
}

/// A parsed `amqp://` / `amqps://` URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmqpUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl AmqpUrl {
    /// `host:port`, with an IPv6 address in brackets.
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// The URL without user info.
    pub fn display(&self) -> String {
        format!(
            "{}://{}",
            if self.tls { "amqps" } else { "amqp" },
            self.authority()
        )
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[index + 1..index + 3], 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse an AMQP URL. A bare `host[:port]` is taken as `amqp://`.
pub fn parse_url(url: &str) -> Result<AmqpUrl, Error> {
    let url = url.trim();
    if url.is_empty() {
        return Err(Error::Address(
            "Enter the broker's or endpoint's address".into(),
        ));
    }
    let (tls, rest) = if let Some(rest) = url.strip_prefix("amqps://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("amqp://") {
        (false, rest)
    } else if url.contains("://") {
        return Err(Error::Address(format!("“{url}”: use amqp:// or amqps://")));
    } else {
        (false, url)
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    let (username, password) = match userinfo {
        Some(info) => match info.split_once(':') {
            Some((user, pass)) => (Some(percent_decode(user)), Some(percent_decode(pass))),
            None => (Some(percent_decode(info)), None),
        },
        None => (None, None),
    };
    let default_port = if tls { 5671 } else { 5672 };
    let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
        let (host, after) = rest.split_once(']').ok_or_else(|| {
            Error::Address(format!("“{url}”: an IPv6 address needs its closing ]"))
        })?;
        let port = match after.strip_prefix(':') {
            Some(port) => port
                .parse()
                .map_err(|_| Error::Address(format!("“{port}” is not a port")))?,
            None => default_port,
        };
        (host.to_owned(), port)
    } else {
        match hostport.rsplit_once(':') {
            Some((host, port)) => (
                host.to_owned(),
                port.parse()
                    .map_err(|_| Error::Address(format!("“{port}” is not a port")))?,
            ),
            None => (hostport.to_owned(), default_port),
        }
    };
    if host.is_empty() {
        return Err(Error::Address(format!("“{url}” has no host")));
    }
    if port == 0 {
        return Err(Error::Address("Port 0 is not a port".into()));
    }
    Ok(AmqpUrl {
        tls,
        host,
        port,
        username,
        password,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_take_scheme_userinfo_host_and_port() {
        let url = parse_url("amqps://cfx:p%40ss@broker.local").expect("parses");
        assert_eq!(
            url,
            AmqpUrl {
                tls: true,
                host: "broker.local".into(),
                port: 5671,
                username: Some("cfx".into()),
                password: Some("p@ss".into()),
            }
        );
        assert_eq!(url.display(), "amqps://broker.local:5671");
        let url = parse_url("127.0.0.1:5673").expect("parses");
        assert_eq!((url.tls, url.port), (false, 5673));
        let url = parse_url("amqp://[::1]:5672/vhost").expect("parses");
        assert_eq!(
            (url.host.as_str(), url.authority()),
            ("::1", "[::1]:5672".to_owned())
        );
        assert!(parse_url("http://x").is_err());
        assert!(parse_url("amqp://:5672").is_err());
        assert!(parse_url("amqp://host:99999").is_err());
        assert!(parse_url("").is_err());
    }
}
