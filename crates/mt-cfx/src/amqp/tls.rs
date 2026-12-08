//! TLS for `amqps://`, on rustls with the ring provider.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};

use super::Error;

/// How the server's certificate is checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TlsOptions {
    /// Extra trusted CA certificates, PEM text (a plant's own CA). The built-in web roots are trusted too.
    pub ca_pem: Option<String>,
    /// Accept any certificate: for a lab broker with a self-signed certificate only.
    pub accept_invalid_certs: bool,
    /// The name to check the certificate against, when it is not the host connected to.
    pub server_name: Option<String>,
}

// ring, as the repository's other rustls users (mt-nats, mt-historian); newer rustls deprecates its default
// provider only for lacking post-quantum key exchange.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A rustls client configuration for these options.
pub(crate) fn client_config(options: &TlsOptions) -> Result<ClientConfig, Error> {
    let provider = provider();
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|err| Error::Tls(err.to_string()))?;
    let config = if options.accept_invalid_certs {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
            .with_no_client_auth()
    } else {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        if let Some(pem) = options
            .ca_pem
            .as_deref()
            .filter(|pem| !pem.trim().is_empty())
        {
            let mut added = 0;
            for cert in rustls_pemfile::certs(&mut pem.as_bytes()) {
                let cert = cert
                    .map_err(|err| Error::Tls(format!("the CA certificate is not PEM: {err}")))?;
                roots.add(cert).map_err(|err| {
                    Error::Tls(format!("the CA certificate cannot be used: {err}"))
                })?;
                added += 1;
            }
            if added == 0 {
                return Err(Error::Tls("the CA file holds no PEM certificate".into()));
            }
        }
        builder.with_root_certificates(roots).with_no_client_auth()
    };
    Ok(config)
}

pub(crate) fn server_name(options: &TlsOptions, host: &str) -> Result<ServerName<'static>, Error> {
    let name = options
        .server_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(host);
    ServerName::try_from(name.trim().to_owned())
        .map_err(|_| Error::Tls(format!("“{name}” is not a server name")))
}

/// Explain a handshake failure in plain words.
pub(crate) fn explain(err: &std::io::Error) -> String {
    let text = err.to_string();
    if text.contains("UnknownIssuer") {
        "the server's certificate is signed by a CA this computer does not trust (add the CA certificate)".into()
    } else if text.contains("NotValidForName") || text.contains("not valid for name") {
        format!(
            "the server's certificate is for another name (set the server name, or connect by the name on the certificate): {}",
            text.trim_start_matches("invalid peer certificate: ")
        )
    } else if text.contains("Expired") || text.contains("expired") {
        "the server's certificate has expired".into()
    } else if text.contains("received corrupt message") || text.contains("InvalidContentType") {
        "the server did not answer with TLS (is this the plain AMQP port?)".into()
    } else {
        text
    }
}

#[derive(Debug)]
struct AcceptAny(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
