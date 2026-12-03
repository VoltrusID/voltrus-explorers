//! Delivery of events: OEE Line's HTTP ingest (`POST <url>/line/api/ingest`, up to 200 events per call,
//! header `X-API-Key`) or an MQTT broker (`<prefix>/<machine>/event`, QoS 1, one event per message).

use crate::config::Output;
use crate::machine::Event;
use rumqttc::{AsyncClient, MqttOptions, QoS};
use std::time::Duration;

/// Events per HTTP request (the ingest's own maximum).
pub const HTTP_BATCH: usize = 200;

/// Why a delivery failed, which decides how long to wait before the next attempt.
#[derive(Debug)]
pub enum SendError {
    /// Network trouble, a server error or a rate limit: try again soon.
    Retry(String),
    /// The server refused the key or the account (401, 402, 403): keep the events, try again much later.
    Refused(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SendError::Retry(m) | SendError::Refused(m) => f.write_str(m),
        }
    }
}

pub enum Sink {
    Http {
        client: reqwest::Client,
        endpoint: String,
        api_key: String,
    },
    Mqtt {
        client: AsyncClient,
        prefix: String,
    },
}

impl Sink {
    pub fn new(output: &Output) -> anyhow::Result<Self> {
        match output {
            Output::Http {
                url,
                api_key,
                timeout_ms,
            } => Ok(Sink::Http {
                client: reqwest::Client::builder()
                    .timeout(Duration::from_millis(*timeout_ms))
                    .user_agent(concat!("voltrus-oee-edge/", env!("CARGO_PKG_VERSION")))
                    .build()?,
                endpoint: format!("{}/line/api/ingest", url.trim_end_matches('/')),
                api_key: api_key.clone(),
            }),
            Output::Mqtt {
                url,
                username,
                password,
                topic_prefix,
            } => {
                let (tls, rest) = if let Some(r) = url.strip_prefix("mqtts://") {
                    (true, r)
                } else if let Some(r) = url.strip_prefix("mqtt://") {
                    (false, r)
                } else {
                    anyhow::bail!("mqtt url {url:?}: use mqtt://host:port or mqtts://host:port");
                };
                let (host, port) = match rest.trim_end_matches('/').rsplit_once(':') {
                    Some((h, p)) => (h.to_string(), p.parse::<u16>()?),
                    None => (
                        rest.trim_end_matches('/').to_string(),
                        if tls { 8883 } else { 1883 },
                    ),
                };
                let mut opts =
                    MqttOptions::new(format!("oee-edge-{}", std::process::id()), host, port);
                opts.set_keep_alive(Duration::from_secs(30));
                if tls {
                    // The platform's root certificates.
                    opts.set_transport(rumqttc::Transport::tls_with_default_config());
                }
                if let Some(u) = username {
                    opts.set_credentials(u, password.clone().unwrap_or_default());
                }
                let (client, mut eventloop) = AsyncClient::new(opts, 1000);
                // The event loop does the network work and reconnects by itself.
                tokio::spawn(async move {
                    loop {
                        if let Err(e) = eventloop.poll().await {
                            tracing::warn!("mqtt: {e}");
                            tokio::time::sleep(Duration::from_secs(3)).await;
                        }
                    }
                });
                Ok(Sink::Mqtt {
                    client,
                    prefix: topic_prefix.trim_end_matches('/').to_string(),
                })
            }
        }
    }

    /// How many events one [`Sink::send`] takes.
    pub fn batch(&self) -> usize {
        match self {
            Sink::Http { .. } => HTTP_BATCH,
            Sink::Mqtt { .. } => 100,
        }
    }

    /// Delivers `events` in order; on Ok all of them were accepted (or knowingly ignored by the server).
    pub async fn send(&self, events: &[Event]) -> Result<(), SendError> {
        match self {
            Sink::Http {
                client,
                endpoint,
                api_key,
            } => {
                let res = client
                    .post(endpoint)
                    .header("X-API-Key", api_key)
                    .json(&serde_json::json!({ "events": events }))
                    .send()
                    .await
                    .map_err(|e| SendError::Retry(format!("http: {e}")))?;
                let status = res.status();
                let body = res.text().await.unwrap_or_default();
                if status.is_success() {
                    // Events the server ignored (unknown machine, stale, duplicate) are not retried.
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body)
                        && let Some(list) = v["ignored"].as_array()
                        && !list.is_empty()
                    {
                        tracing::warn!("ingest ignored {} event(s): {}", list.len(), v["ignored"]);
                    }
                    return Ok(());
                }
                let msg = format!(
                    "ingest answered {status}: {}",
                    body.chars().take(200).collect::<String>()
                );
                match status.as_u16() {
                    401..=403 => Err(SendError::Refused(msg)),
                    // A malformed batch would fail forever: drop it rather than block every later event.
                    400 | 413 => {
                        tracing::error!("{msg} (events dropped)");
                        Ok(())
                    }
                    _ => Err(SendError::Retry(msg)),
                }
            }
            Sink::Mqtt { client, prefix } => {
                for e in events {
                    let payload = serde_json::to_vec(e).expect("event serializes");
                    client
                        .publish(
                            format!("{prefix}/{}/event", e.machine),
                            QoS::AtLeastOnce,
                            false,
                            payload,
                        )
                        .await
                        .map_err(|err| SendError::Retry(format!("mqtt: {err}")))?;
                }
                Ok(())
            }
        }
    }
}
