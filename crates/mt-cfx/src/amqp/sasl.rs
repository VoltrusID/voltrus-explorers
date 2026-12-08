//! SASL EXTERNAL on the client side (AMQP 1.0 part 5.3): the server takes the identity from the client's TLS
//! certificate.
//!
//! fe2o3-amqp has the EXTERNAL profile, but only sends it over a TLS stream of its own making (its `rustls`
//! feature, which brings a second crypto provider). The TLS stream here is made with rustls on ring, so the
//! short SASL exchange is done here and the stream then handed to fe2o3 for the AMQP open.

use fe2o3_amqp::types::primitives::{Binary, Symbol};
use fe2o3_amqp::types::sasl::{SaslCode, SaslInit, SaslMechanisms, SaslOutcome};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::Error;
use super::tls::explain_alert;

const SASL_HEADER: [u8; 8] = *b"AMQP\x03\x01\x00\x00";
const AMQP_HEADER: [u8; 8] = *b"AMQP\x00\x01\x00\x00";
/// SASL frames are small; anything bigger is not one.
const MAX_FRAME: usize = 64 * 1024;
const SASL_FRAME_TYPE: u8 = 0x01;

fn io_error(err: std::io::Error, server: &str) -> Error {
    let text = err.to_string();
    if let Some(alert) = explain_alert(&text) {
        return Error::Tls(alert);
    }
    match err.kind() {
        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset => {
            Error::Auth(format!(
                "{server} closed the connection during sign-in (it may have refused the client certificate)"
            ))
        }
        _ => Error::Connect(format!("{server}: {text}")),
    }
}

async fn read_frame<S: AsyncRead + Unpin>(stream: &mut S, server: &str) -> Result<Vec<u8>, Error> {
    let mut size = [0u8; 4];
    stream
        .read_exact(&mut size)
        .await
        .map_err(|err| io_error(err, server))?;
    let size = u32::from_be_bytes(size) as usize;
    if !(8..=MAX_FRAME).contains(&size) {
        return Err(Error::Protocol(format!(
            "{server} sent a SASL frame of {size} bytes"
        )));
    }
    let mut rest = vec![0u8; size - 4];
    stream
        .read_exact(&mut rest)
        .await
        .map_err(|err| io_error(err, server))?;
    let offset = usize::from(rest[0]) * 4;
    if rest[1] != SASL_FRAME_TYPE || offset < 8 || offset > size {
        return Err(Error::Protocol(format!(
            "{server} sent something that is not a SASL frame"
        )));
    }
    Ok(rest[offset - 4..].to_vec())
}

async fn write_frame<S: AsyncWrite + Unpin>(
    stream: &mut S,
    body: &[u8],
    server: &str,
) -> Result<(), Error> {
    let size = u32::try_from(body.len() + 8)
        .map_err(|_| Error::Protocol("SASL frame too large".into()))?;
    let mut frame = Vec::with_capacity(body.len() + 8);
    frame.extend_from_slice(&size.to_be_bytes());
    frame.extend_from_slice(&[2, SASL_FRAME_TYPE, 0, 0]);
    frame.extend_from_slice(body);
    stream
        .write_all(&frame)
        .await
        .map_err(|err| io_error(err, server))?;
    stream.flush().await.map_err(|err| io_error(err, server))
}

/// Sign in with SASL EXTERNAL. `identity` is the certificate's subject, for the messages; `hostname` is sent as
/// the SASL hostname (RabbitMQ picks the virtual host from it).
pub(crate) async fn external<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    hostname: &str,
    server: &str,
    identity: &str,
) -> Result<(), Error> {
    stream
        .write_all(&SASL_HEADER)
        .await
        .map_err(|err| io_error(err, server))?;
    stream.flush().await.map_err(|err| io_error(err, server))?;
    let mut header = [0u8; 8];
    stream
        .read_exact(&mut header)
        .await
        .map_err(|err| io_error(err, server))?;
    if header == AMQP_HEADER {
        return Err(Error::Auth(format!(
            "{server} does not use SASL, so it cannot take a client certificate as the sign-in"
        )));
    }
    if header != SASL_HEADER {
        return Err(Error::Protocol(format!(
            "{server} does not speak AMQP 1.0 (an AMQP 0-9-1 broker without its AMQP 1.0 listener?)"
        )));
    }
    let body = read_frame(stream, server).await?;
    let mechanisms: SaslMechanisms = serde_amqp::from_slice(&body).map_err(|err| {
        Error::Protocol(format!("{server}'s SASL mechanisms cannot be read: {err}"))
    })?;
    let offered: Vec<String> = mechanisms
        .sasl_server_mechanisms
        .0
        .iter()
        .map(|symbol| symbol.0.clone())
        .collect();
    if !offered.iter().any(|name| name == "EXTERNAL") {
        return Err(Error::Auth(format!(
            "{server} does not take client-certificate sign-in (SASL EXTERNAL); it offers {}. On RabbitMQ, enable the rabbitmq_auth_mechanism_ssl plugin and add EXTERNAL to auth_mechanisms",
            if offered.is_empty() {
                "nothing".to_owned()
            } else {
                offered.join(", ")
            }
        )));
    }
    let init = SaslInit {
        mechanism: Symbol::from("EXTERNAL"),
        initial_response: Some(Binary::from(Vec::new())),
        hostname: (!hostname.is_empty()).then(|| hostname.to_owned()),
    };
    let encoded =
        serde_amqp::to_vec(&init).map_err(|err| Error::Protocol(format!("SASL init: {err}")))?;
    write_frame(stream, &encoded, server).await?;
    let body = read_frame(stream, server).await?;
    let outcome: SaslOutcome = serde_amqp::from_slice(&body).map_err(|err| {
        Error::Protocol(format!(
            "{server} answered the sign-in with something other than its outcome: {err}"
        ))
    })?;
    match outcome.code {
        SaslCode::Ok => Ok(()),
        SaslCode::Auth => Err(Error::Auth(format!(
            "{server} accepted the TLS connection but refused “{identity}” as a user (on RabbitMQ the certificate's common name must be an existing user)"
        ))),
        code => Err(Error::Auth(format!(
            "{server} refused the client certificate sign-in ({code:?})"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fe2o3_amqp::types::primitives::Array;

    async fn serve(offered: Vec<&'static str>, code: SaslCode) -> Result<(), Error> {
        let (mut client, mut server) = tokio::io::duplex(4096);
        let task = tokio::spawn(async move {
            let mut header = [0u8; 8];
            server.read_exact(&mut header).await.unwrap();
            assert_eq!(header, SASL_HEADER);
            server.write_all(&SASL_HEADER).await.unwrap();
            let mechanisms = SaslMechanisms {
                sasl_server_mechanisms: Array::from(
                    offered.into_iter().map(Symbol::from).collect::<Vec<_>>(),
                ),
            };
            write_frame(
                &mut server,
                &serde_amqp::to_vec(&mechanisms).unwrap(),
                "test",
            )
            .await
            .unwrap();
            let Ok(body) = read_frame(&mut server, "test").await else {
                return;
            };
            let init: SaslInit = serde_amqp::from_slice(&body).unwrap();
            assert_eq!(init.mechanism.0, "EXTERNAL");
            assert_eq!(init.hostname.as_deref(), Some("vhost:/"));
            let outcome = SaslOutcome {
                code,
                additional_data: None,
            };
            write_frame(&mut server, &serde_amqp::to_vec(&outcome).unwrap(), "test")
                .await
                .unwrap();
        });
        let result = external(&mut client, "vhost:/", "broker:5671", "line-client").await;
        drop(client);
        let _ = task.await;
        result
    }

    #[tokio::test]
    async fn external_signs_in_and_explains_refusals() {
        serve(vec!["PLAIN", "EXTERNAL"], SaslCode::Ok)
            .await
            .expect("signed in");
        let refused = serve(vec!["EXTERNAL"], SaslCode::Auth).await.unwrap_err();
        assert!(
            refused.to_string().contains("refused “line-client”"),
            "{refused}"
        );
        let missing = serve(vec!["PLAIN", "ANONYMOUS"], SaslCode::Ok)
            .await
            .unwrap_err();
        assert!(
            missing.to_string().contains("offers PLAIN, ANONYMOUS"),
            "{missing}"
        );
    }
}
