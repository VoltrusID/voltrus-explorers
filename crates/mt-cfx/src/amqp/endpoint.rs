//! A CFX endpoint's own AMQP listener: what the SDK opens with `AmqpCFXEndpoint.Open(handle, requestUri)`.
//!
//! - A peer that attaches a receiver with one of the endpoint's handles as its source and a private target
//!   address gets that link as its reply link; a request it then sends to the handle is handed to the owner as a
//!   [`PeerEvent::Request`] and the answer goes back on the reply link (the SDK's request processor).
//! - A peer that attaches a receiver to any other address is a subscriber: it gets every envelope the owner
//!   [`Endpoint::publish`]es from then on (the SDK's `AddSource`).
//! - Anything else sent to the endpoint arrives as a [`PeerEvent::Message`] (the SDK's `AddListener`).
//!
//! SASL ANONYMOUS is offered when no credentials are set; with credentials only PLAIN with them is. With TLS
//! ([`EndpointOptions::tls`]) the listener speaks AMQPS; a client that presents a certificate the trusted CAs
//! signed may also sign in with EXTERNAL, as the certificate's subject.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fe2o3_amqp::acceptor::sasl_acceptor::{SaslAcceptor, SaslServerFrame};
use fe2o3_amqp::acceptor::{
    ConnectionAcceptor, LinkAcceptor, LinkEndpoint, ListenerSessionHandle, SessionAcceptor,
};
use fe2o3_amqp::types::messaging::{Body as AmqpBody, Data, Message};
use fe2o3_amqp::types::primitives::{Array, Symbol, Value as AmqpValue};
use fe2o3_amqp::types::sasl::{SaslCode, SaslInit, SaslOutcome, SaslResponse};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::AbortHandle;

use super::message::{Codec, MessageInfo, decode_message, to_amqp};
use crate::envelope::{Decoded, Envelope};
use crate::messages::MessageKind;

/// How an endpoint listens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointOptions {
    pub bind: SocketAddr,
    /// The handles requests may be addressed to.
    pub handles: Vec<String>,
    /// Required user name and password; `None` lets anyone in anonymously.
    pub credentials: Option<(String, String)>,
    pub container_id: String,
    /// Listen with TLS (AMQPS) instead of plain AMQP.
    pub tls: Option<super::ServerTls>,
}

/// A request a peer sent; answer it through `reply`.
#[derive(Debug)]
pub struct EndpointRequest {
    pub peer: SocketAddr,
    pub info: MessageInfo,
    pub decoded: Decoded,
    pub reply: oneshot::Sender<Envelope>,
}

/// What happens on the endpoint.
// A handful of events per request: their size does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum PeerEvent {
    Connected {
        peer: SocketAddr,
        /// The subject of the client certificate it presented (TLS with client certificates).
        certificate: Option<String>,
    },
    /// A peer's sign-in was refused.
    Refused {
        peer: SocketAddr,
        reason: String,
    },
    /// A peer attached a receiver: to a handle (a reply link) or to the published messages.
    Attached {
        peer: SocketAddr,
        source: String,
        reply_link: bool,
    },
    Request(EndpointRequest),
    /// A peer sent something that is not a request for one of the handles.
    Message {
        peer: SocketAddr,
        address: String,
        info: MessageInfo,
        decoded: Vec<Decoded>,
    },
    Disconnected {
        peer: SocketAddr,
    },
}

type Replies = Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Message<Data>>>>>;

#[derive(Clone)]
struct Shared {
    handles: Arc<Vec<String>>,
    replies: Replies,
    published: broadcast::Sender<Arc<Message<Data>>>,
    events: mpsc::UnboundedSender<PeerEvent>,
    tasks: Arc<Mutex<Vec<AbortHandle>>>,
}

impl Shared {
    fn is_handle(&self, address: &str) -> bool {
        self.handles
            .iter()
            .any(|handle| handle.eq_ignore_ascii_case(address.trim()))
    }

    fn track(&self, handle: AbortHandle) {
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.retain(|task| !task.is_finished());
            tasks.push(handle);
        }
    }
}

/// A listening endpoint. Dropping it stops the listener and every connection.
pub struct Endpoint {
    local: SocketAddr,
    shared: Shared,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
struct Sasl {
    credentials: Option<(String, String)>,
    /// The verified client certificate's subject: EXTERNAL is offered then.
    certificate: Option<String>,
}

impl SaslAcceptor for Sasl {
    fn mechanisms(&self) -> Array<Symbol> {
        let mut mechanisms = Vec::new();
        if self.certificate.is_some() {
            mechanisms.push(Symbol::from("EXTERNAL"));
        }
        if self.credentials.is_none() {
            mechanisms.push(Symbol::from("ANONYMOUS"));
        }
        mechanisms.push(Symbol::from("PLAIN"));
        Array::from(mechanisms)
    }

    fn on_init(&mut self, init: SaslInit) -> SaslServerFrame {
        let code = match (&self.credentials, init.mechanism.0.as_str()) {
            (_, "EXTERNAL") if self.certificate.is_some() => SaslCode::Ok,
            (_, "EXTERNAL") => SaslCode::Auth,
            (None, _) => SaslCode::Ok,
            (Some((user, pass)), "PLAIN") => {
                let response = init
                    .initial_response
                    .map(|b| b.into_vec())
                    .unwrap_or_default();
                let mut parts = response.split(|byte| *byte == 0);
                let _authzid = parts.next();
                let given_user = parts.next().unwrap_or_default();
                let given_pass = parts.next().unwrap_or_default();
                if given_user == user.as_bytes() && given_pass == pass.as_bytes() {
                    SaslCode::Ok
                } else {
                    SaslCode::Auth
                }
            }
            (Some(_), _) => SaslCode::Auth,
        };
        SaslServerFrame::Outcome(SaslOutcome {
            code,
            additional_data: None,
        })
    }

    fn on_response(&mut self, _response: SaslResponse) -> SaslServerFrame {
        SaslServerFrame::Outcome(SaslOutcome {
            code: SaslCode::Auth,
            additional_data: None,
        })
    }
}

impl Endpoint {
    /// Listen. Events (connections, requests, messages) arrive on the returned receiver.
    pub async fn bind(
        options: EndpointOptions,
    ) -> std::io::Result<(Self, mpsc::UnboundedReceiver<PeerEvent>)> {
        let listener = TcpListener::bind(options.bind).await?;
        let local = listener.local_addr()?;
        let (events, events_rx) = mpsc::unbounded_channel();
        let (published, _) = broadcast::channel(1024);
        let shared = Shared {
            handles: Arc::new(options.handles.clone()),
            replies: Arc::default(),
            published,
            events,
            tasks: Arc::default(),
        };
        let accept_shared = shared.clone();
        let credentials = options.credentials.clone();
        let container_id = options.container_id.clone();
        let tls = options.tls.as_ref().map(super::ServerTls::acceptor);
        let accept = tokio::spawn(async move {
            loop {
                let Ok((stream, peer)) = listener.accept().await else {
                    continue;
                };
                let _ = stream.set_nodelay(true);
                let shared = accept_shared.clone();
                let credentials = credentials.clone();
                let container_id = container_id.clone();
                let tls = tls.clone();
                let task = tokio::spawn(async move {
                    let Some(tls) = tls else {
                        let sasl = Sasl {
                            credentials,
                            certificate: None,
                        };
                        serve_connection(stream, sasl, container_id, peer, shared).await;
                        return;
                    };
                    let handshake =
                        tokio::time::timeout(Duration::from_secs(10), tls.accept(stream)).await;
                    let stream = match handshake {
                        Ok(Ok(stream)) => stream,
                        Ok(Err(err)) => {
                            let _ = shared.events.send(PeerEvent::Refused {
                                peer,
                                reason: format!("TLS: {}", super::tls::explain_server(&err)),
                            });
                            return;
                        }
                        Err(_) => {
                            let _ = shared.events.send(PeerEvent::Refused {
                                peer,
                                reason: "TLS: no handshake within 10 s".into(),
                            });
                            return;
                        }
                    };
                    // Only a certificate the verifier accepted is here.
                    let certificate = stream
                        .get_ref()
                        .1
                        .peer_certificates()
                        .and_then(|chain| chain.first())
                        .map(|der| {
                            super::certs::describe(der)
                                .map(|info| info.subject)
                                .unwrap_or_else(|_| "(unreadable certificate)".into())
                        });
                    let sasl = Sasl {
                        credentials,
                        certificate,
                    };
                    serve_connection(stream, sasl, container_id, peer, shared).await;
                });
                accept_shared.track(task.abort_handle());
            }
        });
        shared.track(accept.abort_handle());
        Ok((Self { local, shared }, events_rx))
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Send an envelope to every subscriber attached now.
    pub fn publish(&self, envelope: &Envelope) {
        let _ = self
            .shared
            .published
            .send(Arc::new(to_amqp(envelope, Codec::Raw, None, None)));
    }

    /// Send any text as a CFX message, valid or not (the simulator's broken messages), with the subject and
    /// application properties a sender would give it.
    pub fn publish_text(&self, json: &str, source: &str, message_name: &str) {
        let _ = self
            .shared
            .published
            .send(Arc::new(super::message::text_message(
                json,
                source,
                message_name,
            )));
    }

    /// How many subscriber links are attached.
    pub fn subscribers(&self) -> usize {
        self.shared.published.receiver_count()
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Ok(tasks) = self.shared.tasks.lock() {
            for task in tasks.iter() {
                task.abort();
            }
        }
    }
}

async fn serve_connection<Io>(
    stream: Io,
    sasl: Sasl,
    container_id: String,
    peer: SocketAddr,
    shared: Shared,
) where
    Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + std::fmt::Debug + Send + Unpin + 'static,
{
    let certificate = sasl.certificate.clone();
    let acceptor = ConnectionAcceptor::builder()
        .container_id(container_id)
        .sasl_acceptor(sasl)
        .build();
    let mut connection = match acceptor.accept(stream).await {
        Ok(connection) => connection,
        Err(err) => {
            let _ = shared.events.send(PeerEvent::Refused {
                peer,
                reason: err.to_string(),
            });
            return;
        }
    };
    let _ = shared
        .events
        .send(PeerEvent::Connected { peer, certificate });
    let session_acceptor = SessionAcceptor::new();
    while let Ok(session) = session_acceptor.accept(&mut connection).await {
        let shared_session = shared.clone();
        let task = tokio::spawn(serve_session(session, peer, shared_session));
        shared.track(task.abort_handle());
    }
    let _ = shared.events.send(PeerEvent::Disconnected { peer });
    let _ = connection.close().await;
}

fn address_of(address: Option<&String>) -> String {
    address.cloned().unwrap_or_default()
}

async fn serve_session(mut session: ListenerSessionHandle, peer: SocketAddr, shared: Shared) {
    let acceptor = LinkAcceptor::new();
    while let Ok(link) = acceptor.accept(&mut session).await {
        match link {
            LinkEndpoint::Sender(mut sender) => {
                let source = address_of(sender.source().as_ref().and_then(|s| s.address.as_ref()));
                let target = address_of(sender.target().as_ref().and_then(|t| t.address.as_ref()));
                let reply_link = shared.is_handle(&source) && !target.is_empty();
                let _ = shared.events.send(PeerEvent::Attached {
                    peer,
                    source: source.clone(),
                    reply_link,
                });
                if reply_link {
                    let (tx, mut rx) = mpsc::unbounded_channel::<Message<Data>>();
                    if let Ok(mut replies) = shared.replies.lock() {
                        replies.insert(target.clone(), tx);
                    }
                    let replies = shared.replies.clone();
                    let task = tokio::spawn(async move {
                        while let Some(message) = rx.recv().await {
                            if sender.send(message).await.is_err() {
                                break;
                            }
                        }
                        if let Ok(mut replies) = replies.lock() {
                            replies.remove(&target);
                        }
                        let _ = sender.close().await;
                    });
                    shared.track(task.abort_handle());
                } else {
                    let mut published = shared.published.subscribe();
                    let task = tokio::spawn(async move {
                        loop {
                            match published.recv().await {
                                Ok(message) => {
                                    if sender.send(Message::clone(&message)).await.is_err() {
                                        break;
                                    }
                                }
                                Err(broadcast::error::RecvError::Lagged(_)) => {}
                                Err(broadcast::error::RecvError::Closed) => break,
                            }
                        }
                        let _ = sender.close().await;
                    });
                    shared.track(task.abort_handle());
                }
            }
            LinkEndpoint::Receiver(mut receiver) => {
                let address =
                    address_of(receiver.target().as_ref().and_then(|t| t.address.as_ref()));
                let outer = shared.clone();
                let shared = shared.clone();
                let task = tokio::spawn(async move {
                    while let Ok(delivery) = receiver.recv::<AmqpBody<AmqpValue>>().await {
                        let _ = receiver.accept(&delivery).await;
                        let (info, decoded) = decode_message(delivery.message());
                        let is_request = shared.is_handle(&address)
                            && decoded.len() == 1
                            && decoded[0]
                                .message_name
                                .as_deref()
                                .and_then(crate::spec_for)
                                .is_none_or(|spec| spec.kind == MessageKind::Request);
                        if !is_request {
                            let _ = shared.events.send(PeerEvent::Message {
                                peer,
                                address: address.clone(),
                                info,
                                decoded,
                            });
                            continue;
                        }
                        let reply_to = info.reply_to.clone().unwrap_or_default();
                        let (reply, answer) = oneshot::channel();
                        let request = EndpointRequest {
                            peer,
                            info,
                            decoded: decoded
                                .into_iter()
                                .next()
                                .unwrap_or_else(|| crate::decode("").remove(0)),
                            reply,
                        };
                        if shared.events.send(PeerEvent::Request(request)).is_err() {
                            break;
                        }
                        let Ok(Ok(response)) =
                            tokio::time::timeout(Duration::from_secs(30), answer).await
                        else {
                            continue;
                        };
                        let message = to_amqp(&response, Codec::Raw, None, None);
                        // The reply link is attached before the request is sent; allow a moment for one that is
                        // not there yet.
                        for _ in 0..40 {
                            let link = shared
                                .replies
                                .lock()
                                .ok()
                                .and_then(|r| r.get(&reply_to).cloned());
                            if let Some(link) = link {
                                let _ = link.send(message);
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                    let _ = receiver.close().await;
                });
                outer.track(task.abort_handle());
            }
        }
    }
    let _ = session.end().await;
}
