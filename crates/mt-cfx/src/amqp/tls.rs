//! TLS for `amqps://`, on rustls with the ring provider.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, ServerConfig, SignatureScheme};

use super::Error;
use super::certs::{CertificateSource, Identity, pem_certificates};

/// How the server's certificate is checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TlsOptions {
    /// Extra trusted CA certificates, PEM text (a plant's own CA). The built-in web roots are trusted too.
    pub ca_pem: Option<String>,
    /// Accept any certificate: for a lab broker with a self-signed certificate only.
    pub accept_invalid_certs: bool,
    /// The name to check the certificate against, when it is not the host connected to.
    pub server_name: Option<String>,
    /// This side's certificate and key, for a server that asks for one (mutual TLS). Without a user name the
    /// client then signs in with SASL EXTERNAL: the server takes the identity from the certificate.
    pub client_certificate: Option<CertificateSource>,
}

// ring, as the repository's other rustls users (mt-nats, mt-historian); newer rustls deprecates its default
// provider only for lacking post-quantum key exchange.
#[allow(deprecated)]
pub(crate) fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A rustls client configuration for these options.
pub(crate) fn client_config(options: &TlsOptions) -> Result<ClientConfig, Error> {
    let provider = provider();
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|err| Error::Tls(err.to_string()))?;
    let identity = options
        .client_certificate
        .as_ref()
        .map(Identity::load)
        .transpose()?;
    let with_identity = |builder: rustls::ConfigBuilder<
        ClientConfig,
        rustls::client::WantsClientCert,
    >| match &identity {
        Some(identity) => builder
            .with_client_auth_cert(identity.chain.clone(), identity.key.clone_key())
            .map_err(|err| {
                Error::Certificate(format!("the client certificate cannot be used: {err}"))
            }),
        None => Ok(builder.with_no_client_auth()),
    };
    let config = if options.accept_invalid_certs {
        with_identity(
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAny(provider))),
        )?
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
        with_identity(builder.with_root_certificates(roots))?
    };
    Ok(config)
}

/// TLS for a listener (the simulator's endpoint): its certificate, and whether and how clients' certificates
/// are asked for.
#[derive(Clone)]
pub struct ServerTls {
    pub(crate) config: Arc<ServerConfig>,
    /// The listener's certificate's subject and fingerprint, for its log.
    pub subject: String,
    pub fingerprint: String,
    pub client_certificates: ClientCertificates,
}

/// Whether a listener asks clients for a certificate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientCertificates {
    /// Never asked for: server-side TLS only.
    NotAsked,
    /// Asked for and checked when one is sent (it then signs in with SASL EXTERNAL); a client without one still
    /// gets in.
    Optional,
    /// Required: a client without a certificate the trusted CAs signed is refused during the handshake.
    Required,
}

impl std::fmt::Debug for ServerTls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerTls")
            .field("subject", &self.subject)
            .field("fingerprint", &self.fingerprint)
            .field("client_certificates", &self.client_certificates)
            .finish_non_exhaustive()
    }
}

impl PartialEq for ServerTls {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.config, &other.config)
    }
}

impl Eq for ServerTls {}

impl ServerTls {
    /// A listener presenting `identity`. Client certificates are checked against `client_cas` (PEM texts); with
    /// none, clients are not asked for one.
    pub fn new(identity: &Identity, client_cas: &[String], require: bool) -> Result<Self, Error> {
        let provider = provider();
        let mut roots = RootCertStore::empty();
        for pem in client_cas.iter().filter(|pem| !pem.trim().is_empty()) {
            for cert in pem_certificates(pem, "client CA certificate")? {
                roots.add(cert).map_err(|err| {
                    Error::Certificate(format!("the client CA certificate cannot be used: {err}"))
                })?;
            }
        }
        if require && roots.is_empty() {
            return Err(Error::Certificate(
                "client certificates are required, but no CA to check them against was given"
                    .into(),
            ));
        }
        let builder = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|err| Error::Tls(err.to_string()))?;
        let (builder, client_certificates) = if roots.is_empty() {
            (builder.with_no_client_auth(), ClientCertificates::NotAsked)
        } else {
            let verifier =
                WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone());
            let (verifier, mode) = if require {
                (verifier, ClientCertificates::Required)
            } else {
                (
                    verifier.allow_unauthenticated(),
                    ClientCertificates::Optional,
                )
            };
            let verifier = verifier.build().map_err(|err| {
                Error::Certificate(format!("the client CA cannot be used: {err}"))
            })?;
            (builder.with_client_cert_verifier(verifier), mode)
        };
        let config = builder
            .with_single_cert(identity.chain.clone(), identity.key.clone_key())
            .map_err(|err| Error::Certificate(format!("the certificate cannot be used: {err}")))?;
        Ok(Self {
            config: Arc::new(config),
            subject: identity.subject(),
            fingerprint: identity
                .chain
                .first()
                .map(|der| super::certs::fingerprint(der))
                .unwrap_or_default(),
            client_certificates,
        })
    }

    pub fn acceptor(&self) -> tokio_rustls::TlsAcceptor {
        tokio_rustls::TlsAcceptor::from(self.config.clone())
    }
}

/// Explain why a listener's handshake with a client failed.
pub(crate) fn explain_server(err: &std::io::Error) -> String {
    let text = err.to_string();
    if text.contains("NoCertificatesPresented") || text.contains("peer sent no certificates") {
        "the client sent no certificate, and one is required".into()
    } else if text.contains("UnknownIssuer") {
        "the client's certificate is signed by a CA this endpoint does not trust".into()
    } else if text.contains("Expired") {
        "the client's certificate has expired".into()
    } else if text.contains("InvalidContentType") || text.contains("corrupt message") {
        "the client did not speak TLS (plain amqp:// to the AMQPS port?)".into()
    } else if text.contains("UnknownCA") || text.contains("BadCertificate") {
        "the client does not trust this endpoint's certificate".into()
    } else {
        text
    }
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
    } else if let Some(alert) = explain_alert(&text) {
        alert
    } else {
        text
    }
}

/// A TLS alert from the server, in words. With TLS 1.3 the server checks the client's certificate after the
/// client's side of the handshake is done, so its verdict arrives as an alert on the first read.
pub(crate) fn explain_alert(text: &str) -> Option<String> {
    if !text.contains("alert") {
        return None;
    }
    Some(if text.contains("CertificateRequired") {
        "the server requires a client certificate (choose one under Sign-in)".into()
    } else if text.contains("UnknownCA") {
        "the server refused the client certificate: it is signed by a CA the server does not trust"
            .into()
    } else if text.contains("CertificateExpired") {
        "the server refused the client certificate: it has expired".into()
    } else if text.contains("BadCertificate")
        || text.contains("UnsupportedCertificate")
        || text.contains("CertificateUnknown")
        || text.contains("AccessDenied")
        || text.contains("DecryptError")
    {
        format!(
            "the server refused the client certificate ({})",
            text.trim_start_matches("received fatal alert: ")
        )
    } else if text.contains("HandshakeFailure") {
        "the server ended the TLS handshake (no common cipher, or it wants a client certificate)"
            .into()
    } else {
        format!("the server ended TLS: {text}")
    })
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
