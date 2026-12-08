//! The AMQP client: one connection to a broker or an endpoint, subscriptions and publishing, and SDK-style
//! point-to-point requests.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fe2o3_amqp::connection::{ConnectionHandle, OpenError};
use fe2o3_amqp::sasl_profile::SaslProfile;
use fe2o3_amqp::session::SessionHandle;
use fe2o3_amqp::types::messaging::{Body as AmqpBody, Outcome};
use fe2o3_amqp::types::primitives::Value as AmqpValue;
use fe2o3_amqp::{Connection, Receiver, Sender, Session};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::certs::Identity;
use super::message::{Codec, MessageInfo, decode_message, to_amqp};
use super::sasl;
use super::tls::{client_config, explain, explain_alert, server_name};
use super::{AmqpUrl, ConnectOptions, Error, parse_url};
use crate::envelope::{Decoded, Envelope};

/// A message received on a subscription.
#[derive(Clone, Debug)]
pub struct Incoming {
    /// The address it was received from.
    pub address: String,
    pub info: MessageInfo,
    /// The envelopes it held (one, or a batch).
    pub decoded: Vec<Decoded>,
}

/// One subscription's message or its end.
#[derive(Clone, Debug)]
pub enum Subscription {
    Message(Incoming),
    /// The link closed: the broker refused or detached it, or the connection dropped.
    Ended {
        address: String,
        error: Error,
    },
}

/// An open connection with one session.
pub struct Client {
    connection: ConnectionHandle<()>,
    session: SessionHandle<()>,
    senders: HashMap<String, Sender>,
    url: AmqpUrl,
    receivers: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("url", &self.url.display())
            .finish_non_exhaustive()
    }
}

/// `no_certificate`: TLS without a client certificate. Windows' TLS stack can drop the server's
/// "certificate required" alert and report only the closed connection, so then a closed connection
/// during sign-in also names the missing certificate.
fn open_error(err: OpenError, url: &AmqpUrl, no_certificate: bool) -> Error {
    match err {
        OpenError::SaslError { code, .. } => Error::Auth(format!(
            "{} refused the user name and password ({code:?})",
            url.authority()
        )),
        OpenError::Io(io) if explain_alert(&io.to_string()).is_some() => {
            Error::Tls(explain_alert(&io.to_string()).unwrap_or_default())
        }
        OpenError::Io(io) => match io.kind() {
            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                if no_certificate =>
            {
                Error::Tls(format!(
                    "{} closed the connection while signing in: the server may require a client certificate (choose one under Sign-in), or the user name or password is wrong",
                    url.authority()
                ))
            }
            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset => {
                Error::Auth(format!(
                    "{} closed the connection while signing in (wrong user name or password, or the broker needs TLS)",
                    url.authority()
                ))
            }
            _ => Error::Connect(format!("{}: {io}", url.authority())),
        },
        // fe2o3 says this when the server offers no SASL mechanism the profile can use (ANONYMOUS to a server
        // that wants PLAIN).
        OpenError::NotImplemented(_) => Error::Auth(format!(
            "{} needs a user name and password",
            url.authority()
        )),
        OpenError::ProtocolHeaderMismatch(_) => Error::Protocol(format!(
            "{} does not speak AMQP 1.0 (an AMQP 0-9-1 broker without its AMQP 1.0 listener?)",
            url.authority()
        )),
        other => Error::Protocol(other.to_string()),
    }
}

/// Open a connection (TCP, then TLS for `amqps://`, then SASL and the AMQP open).
async fn open(options: &ConnectOptions) -> Result<(ConnectionHandle<()>, AmqpUrl), Error> {
    let url = parse_url(&options.url)?;
    let username = options
        .username
        .clone()
        .filter(|name| !name.is_empty())
        .or_else(|| url.username.clone());
    let password = options
        .password
        .clone()
        .filter(|_| {
            options
                .username
                .as_deref()
                .is_some_and(|name| !name.is_empty())
        })
        .or_else(|| url.password.clone())
        .unwrap_or_default();
    if options.tls.client_certificate.is_some() && !url.tls {
        return Err(Error::Address(format!(
            "A client certificate needs TLS: use amqps://{}",
            url.authority()
        )));
    }
    // Load the certificate before connecting, so a bad file is reported as that.
    let subject = options
        .tls
        .client_certificate
        .as_ref()
        .map(Identity::load)
        .transpose()?
        .map(|identity| identity.subject())
        .unwrap_or_default();
    let timeout = options.timeout;
    let tcp = tokio::time::timeout(timeout, TcpStream::connect((url.host.as_str(), url.port)))
        .await
        .map_err(|_| {
            Error::Connect(format!(
                "{}: no answer within {} s",
                url.authority(),
                timeout.as_secs()
            ))
        })?
        .map_err(|err| Error::Connect(format!("{}: {err}", url.authority())))?;
    let _ = tcp.set_nodelay(true);
    let hostname = if options.virtual_host.trim().is_empty() {
        url.host.clone()
    } else {
        options.virtual_host.trim().to_owned()
    };
    let external = options.tls.client_certificate.is_some() && username.is_none();
    let profile = match username {
        Some(username) => Some(SaslProfile::Plain { username, password }),
        // EXTERNAL is signed in here, before fe2o3 takes the stream (see `sasl`).
        None if external => None,
        None => Some(SaslProfile::Anonymous),
    };
    let builder = Connection::builder()
        .container_id(options.container_id.clone())
        .hostname(hostname.as_str())
        .idle_time_out(60_000u32);
    let opened = if url.tls {
        let config = client_config(&options.tls)?;
        let name = server_name(&options.tls, &url.host)?;
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let mut stream = tokio::time::timeout(timeout, connector.connect(name, tcp))
            .await
            .map_err(|_| {
                Error::Tls(format!(
                    "{}: no TLS answer within {} s",
                    url.authority(),
                    timeout.as_secs()
                ))
            })?
            .map_err(|err| Error::Tls(explain(&err)))?;
        if external {
            tokio::time::timeout(
                timeout,
                sasl::external(&mut stream, &hostname, &url.authority(), &subject),
            )
            .await
            .map_err(|_| {
                Error::Auth(format!(
                    "{}: the sign-in did not finish within {} s",
                    url.authority(),
                    timeout.as_secs()
                ))
            })??;
        }
        match profile {
            Some(profile) => {
                tokio::time::timeout(
                    timeout,
                    builder.sasl_profile(profile).open_with_stream(stream),
                )
                .await
            }
            None => tokio::time::timeout(timeout, builder.open_with_stream(stream)).await,
        }
    } else {
        let builder = match profile {
            Some(profile) => builder.sasl_profile(profile),
            None => builder,
        };
        tokio::time::timeout(timeout, builder.open_with_stream(tcp)).await
    };
    let connection = opened
        .map_err(|_| {
            Error::Protocol(format!(
                "{}: the AMQP open did not finish within {} s",
                url.authority(),
                timeout.as_secs()
            ))
        })?
        .map_err(|err| {
            open_error(
                err,
                &url,
                url.tls && options.tls.client_certificate.is_none(),
            )
        })?;
    Ok((connection, url))
}

impl Client {
    /// Connect and begin a session.
    pub async fn connect(options: &ConnectOptions) -> Result<Self, Error> {
        let (mut connection, url) = open(options).await?;
        let session = Session::begin(&mut connection)
            .await
            .map_err(|err| Error::Protocol(format!("the session was refused: {err}")))?;
        Ok(Self {
            connection,
            session,
            senders: HashMap::new(),
            url,
            receivers: Vec::new(),
        })
    }

    pub fn url(&self) -> &AmqpUrl {
        &self.url
    }

    /// Attach a receiver to `address` and send what arrives (and the link's end) to `out`. Returns once the
    /// broker has accepted the link.
    pub async fn subscribe(
        &mut self,
        address: &str,
        out: mpsc::UnboundedSender<Subscription>,
    ) -> Result<(), Error> {
        let name = format!("voltrus-sub-{}", uuid::Uuid::new_v4());
        let mut receiver = Receiver::attach(&mut self.session, name, address.to_owned())
            .await
            .map_err(|err| {
                Error::Link(format!(
                    "“{address}” was refused: {}",
                    link_text(&err.to_string())
                ))
            })?;
        let address = address.to_owned();
        let task = tokio::spawn(async move {
            loop {
                match receiver.recv::<AmqpBody<AmqpValue>>().await {
                    Ok(delivery) => {
                        let _ = receiver.accept(&delivery).await;
                        let (info, decoded) = decode_message(delivery.message());
                        let message = Incoming {
                            address: address.clone(),
                            info,
                            decoded,
                        };
                        if out.send(Subscription::Message(message)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = out.send(Subscription::Ended {
                            address: address.clone(),
                            error: Error::Link(link_text(&err.to_string())),
                        });
                        break;
                    }
                }
            }
            let _ = receiver.close().await;
        });
        self.receivers.push(task);
        Ok(())
    }

    /// Publish an envelope to an address (a broker exchange or queue, or an endpoint's listener). Waits for the
    /// broker's outcome: a rejected or released message is an error.
    ///
    /// On RabbitMQ 4, `/exchanges/<name>` alone would publish with an empty routing key; CFX routes by subject
    /// (`<handle>.<MessageName>`, the SDK's default, which RabbitMQ 3's `/exchange/<name>` used as the key), so such
    /// an address is sent through the anonymous terminus with `to` = `/exchanges/<name>/<subject>` and topic
    /// bindings such as `#.CFX.ResourcePerformance.#` match.
    pub async fn publish(
        &mut self,
        address: &str,
        envelope: &Envelope,
        codec: Codec,
    ) -> Result<(), Error> {
        let mut message = to_amqp(envelope, codec, None, None);
        let route = exchange_route(address).map(|exchange| {
            let subject = message
                .properties
                .as_ref()
                .and_then(|p| p.subject.clone())
                .unwrap_or_default();
            format!("/exchanges/{exchange}/{}", path_encode(&subject))
        });
        let link_key = if route.is_some() { "" } else { address };
        if !self.senders.contains_key(link_key) {
            let name = format!("voltrus-pub-{}", uuid::Uuid::new_v4());
            let attached = if route.is_some() {
                Sender::builder()
                    .name(name)
                    .target(fe2o3_amqp::types::messaging::Target::builder().build())
                    .attach(&mut self.session)
                    .await
            } else {
                Sender::attach(&mut self.session, name, address.to_owned()).await
            };
            let sender = attached.map_err(|err| {
                Error::Link(format!(
                    "“{address}” was refused: {}",
                    link_text(&err.to_string())
                ))
            })?;
            self.senders.insert(link_key.to_owned(), sender);
        }
        let Some(sender) = self.senders.get_mut(link_key) else {
            return Err(Error::Closed);
        };
        if let (Some(route), Some(properties)) = (route, message.properties.as_mut()) {
            properties.to = Some(route);
        }
        match sender.send(message).await {
            Ok(Outcome::Accepted(_)) => Ok(()),
            Ok(Outcome::Rejected(rejected)) => {
                self.senders.remove(link_key);
                Err(Error::Link(format!(
                    "the broker rejected the message: {}",
                    rejected.error.map_or_else(
                        || "no reason given".into(),
                        |e| e.description.unwrap_or_default()
                    )
                )))
            }
            Ok(other) => Err(Error::Link(format!(
                "the broker did not take the message ({other:?})"
            ))),
            Err(err) => {
                self.senders.remove(link_key);
                Err(Error::Link(link_text(&err.to_string())))
            }
        }
    }

    /// Whether every subscription is still receiving.
    pub fn subscriptions_alive(&self) -> bool {
        self.receivers.iter().all(|task| !task.is_finished())
    }

    /// Close links, session and connection.
    pub async fn close(mut self) {
        for (_, sender) in self.senders.drain() {
            let _ = tokio::time::timeout(Duration::from_secs(1), sender.close()).await;
        }
        for task in self.receivers.drain(..) {
            task.abort();
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), self.session.end()).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), self.connection.close()).await;
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        for task in &self.receivers {
            task.abort();
        }
    }
}

/// `/exchanges/<name>` without a routing key: the exchange's name.
fn exchange_route(address: &str) -> Option<&str> {
    let name = address.strip_prefix("/exchanges/")?;
    (!name.is_empty() && !name.contains('/')).then_some(name)
}

/// Percent-encode a routing key for a RabbitMQ 4 address.
fn path_encode(segment: &str) -> String {
    let mut out = String::new();
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Shorten fe2o3's link errors to what a person can act on.
fn link_text(text: &str) -> String {
    if let Some(start) = text.find("description: Some(\"") {
        let rest = &text[start + 19..];
        if let Some(end) = rest.find("\")") {
            return rest[..end].replace("\\\"", "\"");
        }
    }
    text.to_owned()
}

/// What a point-to-point request came back with.
#[derive(Clone, Debug)]
pub struct RequestOutcome {
    pub info: MessageInfo,
    /// The response's envelopes (one, normally).
    pub decoded: Vec<Decoded>,
    pub round_trip: Duration,
}

/// Send `request` to the endpoint at `options.url` the way the SDK's `ExecuteRequest` does, and wait for the
/// answer. `request.target` is the endpoint's handle (its request address); `request.source` is ours.
pub async fn request(
    options: &ConnectOptions,
    request: &Envelope,
    timeout: Duration,
    codec: Codec,
) -> Result<RequestOutcome, Error> {
    let started = Instant::now();
    let target = request
        .target
        .clone()
        .filter(|target| !target.trim().is_empty())
        .ok_or_else(|| Error::Address("A request needs the target endpoint's CFX handle".into()))?;
    let (mut connection, _url) = open(options).await?;
    let mut session = Session::begin(&mut connection)
        .await
        .map_err(|err| Error::Protocol(format!("the session was refused: {err}")))?;
    let source = request.source.clone().unwrap_or_else(|| "VOLTRUS".into());
    let reply_to = format!("{source}-{}", uuid::Uuid::new_v4());
    let outcome = async {
        // The receiver first, from the target's handle to our reply address: the endpoint answers on it.
        let mut receiver = Receiver::builder()
            .name("request-receiver")
            .source(target.clone())
            .target(reply_to.clone())
            .attach(&mut session)
            .await
            .map_err(|err| {
                Error::Link(format!(
                    "the endpoint refused the reply link: {}",
                    link_text(&err.to_string())
                ))
            })?;
        let mut sender = Sender::attach(&mut session, reply_to.clone(), target.clone())
            .await
            .map_err(|err| {
                Error::Link(format!(
                    "the endpoint has no request address “{target}”: {}",
                    link_text(&err.to_string())
                ))
            })?;
        let message = to_amqp(request, codec, None, Some(&reply_to));
        sender.send(message).await.map_err(|err| {
            Error::Link(format!(
                "the request was not taken: {}",
                link_text(&err.to_string())
            ))
        })?;
        let secs = timeout.as_secs();
        let delivery = tokio::time::timeout(timeout, receiver.recv::<AmqpBody<AmqpValue>>())
            .await
            .map_err(|_| Error::Timeout(secs))?
            .map_err(|err| Error::Link(link_text(&err.to_string())))?;
        let _ = receiver.accept(&delivery).await;
        let (info, decoded) = decode_message(delivery.message());
        let _ = tokio::time::timeout(Duration::from_secs(1), sender.close()).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), receiver.close()).await;
        Ok(RequestOutcome {
            info,
            decoded,
            round_trip: started.elapsed(),
        })
    }
    .await;
    let _ = tokio::time::timeout(Duration::from_secs(1), session.end()).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), connection.close()).await;
    outcome
}
