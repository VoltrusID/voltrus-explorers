//! Certificates: a client's certificate and private key (PEM or PKCS#12), the simulator's own CA and the
//! certificates it issues, fingerprints and the names shown for a certificate.

use std::fmt;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use x509_parser::prelude::{FromDer, X509Certificate};

use super::Error;

/// A certificate with its private key, as the files hold them: a client's identity for mutual TLS, or a
/// listener's own certificate.
#[derive(Clone, PartialEq, Eq)]
pub enum CertificateSource {
    /// A PEM certificate (with its chain after it) and a PEM private key: PKCS#8, PKCS#1 (RSA) or SEC1 (EC). An
    /// encrypted PKCS#8 key (`ENCRYPTED PRIVATE KEY`) is opened with the password.
    Pem {
        cert_pem: String,
        key_pem: String,
        password: String,
    },
    /// A PKCS#12 bundle (`.p12`, `.pfx`) with the certificate, its chain and the key.
    Pkcs12 { der: Vec<u8>, password: String },
}

impl fmt::Debug for CertificateSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pem { cert_pem, .. } => f
                .debug_struct("Pem")
                .field("cert_pem", &format_args!("{} bytes", cert_pem.len()))
                .finish_non_exhaustive(),
            Self::Pkcs12 { der, .. } => f
                .debug_struct("Pkcs12")
                .field("der", &format_args!("{} bytes", der.len()))
                .finish_non_exhaustive(),
        }
    }
}

/// A loaded certificate chain and the private key that belongs to its first certificate.
#[derive(Debug)]
pub struct Identity {
    pub chain: Vec<CertificateDer<'static>>,
    pub key: PrivateKeyDer<'static>,
}

impl Clone for Identity {
    fn clone(&self) -> Self {
        Self {
            chain: self.chain.clone(),
            key: self.key.clone_key(),
        }
    }
}

impl Identity {
    /// Load and check a certificate and its key: the key must open, belong to the certificate, and the
    /// certificate must be within its dates.
    pub fn load(source: &CertificateSource) -> Result<Self, Error> {
        let identity = match source {
            CertificateSource::Pem {
                cert_pem,
                key_pem,
                password,
            } => Self {
                chain: pem_certificates(cert_pem, "certificate")?,
                key: pem_private_key(key_pem, password)?,
            },
            CertificateSource::Pkcs12 { der, password } => pkcs12(der, password)?,
        };
        identity.check()?;
        Ok(identity)
    }

    /// The first certificate's subject, as a person reads it (its common name, or the whole name).
    pub fn subject(&self) -> String {
        self.chain
            .first()
            .and_then(|der| describe(der).ok())
            .map(|info| info.subject)
            .unwrap_or_default()
    }

    fn check(&self) -> Result<(), Error> {
        let Some(first) = self.chain.first() else {
            return Err(Error::Certificate(
                "the certificate file holds no certificate".into(),
            ));
        };
        let info = describe(first)?;
        let now = chrono::Utc::now();
        if info.not_after < now {
            return Err(Error::Certificate(format!(
                "the certificate “{}” expired on {}",
                info.subject,
                info.not_after.format("%Y-%m-%d")
            )));
        }
        if info.not_before > now {
            return Err(Error::Certificate(format!(
                "the certificate “{}” is not valid before {} (check this computer's clock)",
                info.subject,
                info.not_before.format("%Y-%m-%d")
            )));
        }
        let provider = super::tls::provider();
        match rustls::sign::CertifiedKey::from_der(
            self.chain.clone(),
            self.key.clone_key(),
            &provider,
        ) {
            Ok(_) => Ok(()),
            Err(rustls::Error::InconsistentKeys(rustls::InconsistentKeys::KeyMismatch)) => {
                Err(Error::Certificate(format!(
                    "the private key does not belong to the certificate “{}” (choose the key file made with it)",
                    info.subject
                )))
            }
            Err(err) => Err(Error::Certificate(format!(
                "the private key cannot be used: {err}"
            ))),
        }
    }
}

/// What a certificate says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificateInfo {
    /// The common name, or the whole subject when it has none.
    pub subject: String,
    pub issuer: String,
    pub not_before: chrono::DateTime<chrono::Utc>,
    pub not_after: chrono::DateTime<chrono::Utc>,
    /// SHA-256 of the DER, as `AB:CD:…`.
    pub fingerprint: String,
}

fn name_of(name: &x509_parser::x509::X509Name<'_>) -> String {
    name.iter_common_name()
        .next()
        .and_then(|cn| cn.as_str().ok())
        .map(str::to_owned)
        .unwrap_or_else(|| name.to_string())
}

/// Read a DER certificate's names, dates and fingerprint.
pub fn describe(der: &[u8]) -> Result<CertificateInfo, Error> {
    let (_, cert) = X509Certificate::from_der(der)
        .map_err(|err| Error::Certificate(format!("the certificate cannot be read: {err}")))?;
    let time = |t: x509_parser::time::ASN1Time| {
        chrono::DateTime::from_timestamp(t.timestamp(), 0).unwrap_or_default()
    };
    Ok(CertificateInfo {
        subject: name_of(cert.subject()),
        issuer: name_of(cert.issuer()),
        not_before: time(cert.validity().not_before),
        not_after: time(cert.validity().not_after),
        fingerprint: fingerprint(der),
    })
}

/// The first certificate of PEM text, described.
pub fn describe_pem(pem: &str) -> Result<CertificateInfo, Error> {
    let chain = pem_certificates(pem, "certificate")?;
    describe(&chain[0])
}

/// SHA-256 of DER bytes as colon-separated upper-case hex, as certificate dialogs show it.
pub fn fingerprint(der: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, der);
    digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Every certificate in PEM text; `what` names the file in the message when there is none.
pub fn pem_certificates(pem: &str, what: &str) -> Result<Vec<CertificateDer<'static>>, Error> {
    let mut chain = Vec::new();
    for item in rustls_pemfile::certs(&mut pem.as_bytes()) {
        chain.push(
            item.map_err(|err| Error::Certificate(format!("the {what} file is not PEM: {err}")))?,
        );
    }
    if chain.is_empty() {
        return Err(Error::Certificate(if pem.contains("PRIVATE KEY-----") {
            format!(
                "the {what} file holds a private key, not a certificate (choose the certificate, .crt or .pem)"
            )
        } else {
            format!("the {what} file holds no PEM certificate (-----BEGIN CERTIFICATE-----)")
        }));
    }
    Ok(chain)
}

/// The private key in PEM text, decrypted with `password` when it is an encrypted PKCS#8 key.
pub fn pem_private_key(pem: &str, password: &str) -> Result<PrivateKeyDer<'static>, Error> {
    if pem.trim().is_empty() {
        return Err(Error::Certificate(
            "no private key: choose the key file that belongs to the certificate".into(),
        ));
    }
    if pem.contains("Proc-Type: 4,ENCRYPTED") {
        return Err(Error::Certificate(
            "the private key uses the old OpenSSL encryption, which is not supported: convert it with `openssl pkcs8 -topk8 -in key.pem -out key-pkcs8.pem`".into(),
        ));
    }
    if pem.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----") {
        if password.is_empty() {
            return Err(Error::Certificate(
                "the private key is encrypted: enter its password".into(),
            ));
        }
        let start = pem
            .find("-----BEGIN ENCRYPTED PRIVATE KEY-----")
            .unwrap_or_default();
        let end = pem
            .find("-----END ENCRYPTED PRIVATE KEY-----")
            .map(|end| end + "-----END ENCRYPTED PRIVATE KEY-----".len())
            .unwrap_or(pem.len());
        let unreadable = |err: String| {
            Error::Certificate(format!("the encrypted private key cannot be read: {err}"))
        };
        let (_, der) = pkcs8::der::pem::decode_vec(&pem.as_bytes()[start..end])
            .map_err(|err| unreadable(err.to_string()))?;
        let info = pkcs8::EncryptedPrivateKeyInfoRef::try_from(der.as_slice())
            .map_err(|err| unreadable(err.to_string()))?;
        let document = info.decrypt(password.as_bytes()).map_err(|_| {
            Error::Certificate(
                "the private key's password is wrong (or the key uses a cipher that is not supported)"
                    .into(),
            )
        })?;
        return Ok(PrivatePkcs8KeyDer::from(document.as_bytes().to_vec()).into());
    }
    for item in rustls_pemfile::read_all(&mut pem.as_bytes()) {
        let item = item
            .map_err(|err| Error::Certificate(format!("the private key file is not PEM: {err}")))?;
        match item {
            rustls_pemfile::Item::Pkcs8Key(key) => return Ok(key.into()),
            rustls_pemfile::Item::Pkcs1Key(key) => return Ok(key.into()),
            rustls_pemfile::Item::Sec1Key(key) => return Ok(key.into()),
            _ => {}
        }
    }
    Err(Error::Certificate(
        if pem.contains("-----BEGIN CERTIFICATE-----") {
            "the key file holds a certificate, not a private key (choose the .key file)".into()
        } else {
            "the key file holds no PEM private key (-----BEGIN PRIVATE KEY-----)".into()
        },
    ))
}

fn pkcs12(der: &[u8], password: &str) -> Result<Identity, Error> {
    let store = p12_keystore::KeyStore::from_pkcs12(
        der,
        password,
        p12_keystore::Pkcs12ImportPolicy::Relaxed,
    )
    .map_err(|err| {
        Error::Certificate(match err {
            p12_keystore::error::Error::MacError(_) => {
                if password.is_empty() {
                    "the PKCS#12 file is protected: enter its password".into()
                } else {
                    "the PKCS#12 file's password is wrong".into()
                }
            }
            p12_keystore::error::Error::DerError(_)
            | p12_keystore::error::Error::InvalidVersion => {
                "the file is not a PKCS#12 bundle (.p12 or .pfx)".into()
            }
            other => format!("the PKCS#12 file cannot be read: {other}"),
        })
    })?;
    let Some((_, chain)) = store.private_key_chain() else {
        return Err(Error::Certificate(
            "the PKCS#12 file holds no private key with its certificate".into(),
        ));
    };
    let certs: Vec<CertificateDer<'static>> = chain
        .certs()
        .iter()
        .map(|cert| CertificateDer::from(cert.as_der().to_vec()))
        .collect();
    if certs.is_empty() {
        return Err(Error::Certificate(
            "the PKCS#12 file holds a private key but not its certificate".into(),
        ));
    }
    Ok(Identity {
        chain: certs,
        key: PrivatePkcs8KeyDer::from(chain.key().as_der().to_vec()).into(),
    })
}

/// A small CA of its own, made on this computer: the simulator's. It signs the simulator's server certificate
/// (for the names it is reached by) and any client certificates handed out for mutual TLS. A client trusts the
/// simulator by trusting this CA's certificate, which [`LocalCa::fingerprint`] identifies.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalCa {
    pub cert_pem: String,
    pub key_pem: String,
}

impl fmt::Debug for LocalCa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalCa")
            .field("fingerprint", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

fn rcgen_error(err: rcgen::Error) -> Error {
    Error::Certificate(format!("the certificate could not be made: {err}"))
}

/// Valid from yesterday (clocks differ) for `days`.
fn set_validity(params: &mut rcgen::CertificateParams, days: i64) {
    use chrono::Datelike as _;
    let ymd = |offset: i64| {
        let date = (chrono::Utc::now() + chrono::Duration::days(offset)).date_naive();
        rcgen::date_time_ymd(
            date.year(),
            u8::try_from(date.month()).unwrap_or(1),
            u8::try_from(date.day()).unwrap_or(1),
        )
    };
    params.not_before = ymd(-1);
    params.not_after = ymd(days);
}

impl LocalCa {
    /// A new CA (ECDSA P-256, ten years) named after `name`.
    pub fn generate(name: &str) -> Result<Self, Error> {
        let key = rcgen::KeyPair::generate().map_err(rcgen_error)?;
        let mut params =
            rcgen::CertificateParams::new(Vec::<String>::new()).map_err(rcgen_error)?;
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, format!("{} CA", name.trim()));
        params
            .distinguished_name
            .push(rcgen::DnType::OrganizationName, "Voltrus Tools");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
        params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
            rcgen::KeyUsagePurpose::DigitalSignature,
        ];
        set_validity(&mut params, 3650);
        let cert = params.self_signed(&key).map_err(rcgen_error)?;
        Ok(Self {
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
        })
    }

    /// The CA certificate's SHA-256 fingerprint.
    pub fn fingerprint(&self) -> String {
        pem_certificates(&self.cert_pem, "CA certificate")
            .map(|chain| fingerprint(&chain[0]))
            .unwrap_or_default()
    }

    fn issuer(&self) -> Result<rcgen::Issuer<'static, rcgen::KeyPair>, Error> {
        let key = rcgen::KeyPair::from_pem(&self.key_pem).map_err(|err| {
            Error::Certificate(format!("the simulator's CA key cannot be read: {err}"))
        })?;
        rcgen::Issuer::from_ca_cert_pem(&self.cert_pem, key).map_err(|err| {
            Error::Certificate(format!(
                "the simulator's CA certificate cannot be read: {err}"
            ))
        })
    }

    fn leaf(
        &self,
        common_name: &str,
        names: &[String],
        usage: rcgen::ExtendedKeyUsagePurpose,
        days: i64,
    ) -> Result<(rcgen::Certificate, rcgen::KeyPair), Error> {
        let issuer = self.issuer()?;
        let key = rcgen::KeyPair::generate().map_err(rcgen_error)?;
        let mut params = rcgen::CertificateParams::new(names.to_vec()).map_err(rcgen_error)?;
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, common_name);
        params.extended_key_usages = vec![usage];
        params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
        params.use_authority_key_identifier_extension = true;
        set_validity(&mut params, days);
        let cert = params.signed_by(&key, &issuer).map_err(rcgen_error)?;
        Ok((cert, key))
    }

    /// A server certificate for `names` (DNS names and IP addresses), valid for a year, with this CA after it.
    pub fn server_identity(&self, names: &[String]) -> Result<Identity, Error> {
        let common_name = names.first().cloned().unwrap_or_else(|| "localhost".into());
        let (cert, key) = self.leaf(
            &common_name,
            names,
            rcgen::ExtendedKeyUsagePurpose::ServerAuth,
            365,
        )?;
        let mut chain = vec![cert.der().clone()];
        chain.extend(pem_certificates(&self.cert_pem, "CA certificate")?);
        Ok(Identity {
            chain,
            key: PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        })
    }

    /// A client certificate for `common_name` (the identity SASL EXTERNAL signs in as), valid for five years:
    /// its PEM and its private key's PEM.
    pub fn issue_client(&self, common_name: &str) -> Result<(String, String), Error> {
        let (cert, key) = self.leaf(
            common_name,
            &[],
            rcgen::ExtendedKeyUsagePurpose::ClientAuth,
            5 * 365,
        )?;
        Ok((cert.pem(), key.serialize_pem()))
    }
}

/// The names a listener on `bind` is reached by: localhost and the loopback addresses, this computer's host
/// name, and the bind address itself when it is a specific one.
pub fn listener_names(bind: &str) -> Vec<String> {
    let mut names = vec!["localhost".to_owned(), "127.0.0.1".into(), "::1".into()];
    let bind = bind.trim().trim_start_matches('[').trim_end_matches(']');
    if !bind.is_empty() && bind != "0.0.0.0" && bind != "::" && !names.iter().any(|n| n == bind) {
        names.push(bind.to_owned());
    }
    if let Some(host) = hostname() {
        if !names.contains(&host) {
            names.push(host.clone());
        }
        let local = format!("{host}.local");
        if !host.contains('.') && !names.contains(&local) {
            names.push(local);
        }
    }
    names
}

fn hostname() -> Option<String> {
    let from_env = std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok());
    let from_file = || {
        std::fs::read_to_string("/etc/hostname")
            .ok()
            .map(|text| text.trim().to_owned())
    };
    from_env
        .or_else(from_file)
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ca() -> LocalCa {
        LocalCa::generate("Test line").expect("CA")
    }

    #[test]
    fn a_local_ca_issues_server_and_client_certificates_that_load() {
        let ca = ca();
        assert_eq!(ca.fingerprint().len(), 32 * 3 - 1);
        let info = describe_pem(&ca.cert_pem).expect("reads");
        assert_eq!(info.subject, "Test line CA");
        let server = ca
            .server_identity(&["localhost".into(), "127.0.0.1".into()])
            .expect("server");
        assert_eq!(server.chain.len(), 2);
        assert_eq!(server.subject(), "localhost");
        let (cert_pem, key_pem) = ca.issue_client("line-client").expect("client");
        let identity = Identity::load(&CertificateSource::Pem {
            cert_pem,
            key_pem,
            password: String::new(),
        })
        .expect("loads");
        assert_eq!(identity.subject(), "line-client");
        assert_eq!(describe(&identity.chain[0]).unwrap().issuer, "Test line CA");
    }

    #[test]
    fn a_key_of_another_certificate_is_refused_by_name() {
        let ca = ca();
        let (cert_pem, _) = ca.issue_client("one").expect("client");
        let (_, other_key) = ca.issue_client("two").expect("client");
        let err = Identity::load(&CertificateSource::Pem {
            cert_pem,
            key_pem: other_key,
            password: String::new(),
        })
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("does not belong to the certificate “one”"),
            "{err}"
        );
    }

    #[test]
    fn missing_or_swapped_files_say_what_is_wrong() {
        let ca = ca();
        let (cert_pem, key_pem) = ca.issue_client("one").expect("client");
        let load = |cert: &str, key: &str| {
            Identity::load(&CertificateSource::Pem {
                cert_pem: cert.into(),
                key_pem: key.into(),
                password: String::new(),
            })
            .unwrap_err()
            .to_string()
        };
        assert!(load(&cert_pem, "").contains("no private key"));
        assert!(load(&key_pem, &key_pem).contains("holds a private key, not a certificate"));
        assert!(load(&cert_pem, &cert_pem).contains("holds a certificate, not a private key"));
        assert!(load("hello", &key_pem).contains("no PEM certificate"));
        assert!(
            load(
                &cert_pem,
                "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\n\n-----END RSA PRIVATE KEY-----"
            )
            .contains("old OpenSSL encryption")
        );
    }

    #[test]
    fn an_encrypted_pkcs8_key_needs_its_password() {
        use pkcs8::der::EncodePem as _;
        let ca = ca();
        let (cert_pem, key_pem) = ca.issue_client("enc").expect("client");
        let PrivateKeyDer::Pkcs8(plain) = pem_private_key(&key_pem, "").expect("key") else {
            panic!("rcgen writes PKCS#8");
        };
        let info = pkcs8::PrivateKeyInfoRef::try_from(plain.secret_pkcs8_der()).expect("parses");
        let params = pkcs8::pkcs5::pbes2::Parameters::generate_pbkdf2_sha256_aes256cbc(
            2048, &[7; 16], [9; 16],
        )
        .expect("params");
        let encrypted = info
            .encrypt_with_params(params, b"s3cret")
            .expect("encrypts");
        let encrypted: pkcs8::EncryptedPrivateKeyInfoOwned =
            pkcs8::der::Decode::from_der(encrypted.as_bytes()).expect("der");
        let pem = encrypted.to_pem(pkcs8::LineEnding::LF).expect("pem");
        let load = |password: &str| {
            Identity::load(&CertificateSource::Pem {
                cert_pem: cert_pem.clone(),
                key_pem: pem.clone(),
                password: password.into(),
            })
        };
        assert!(
            load("")
                .unwrap_err()
                .to_string()
                .contains("enter its password")
        );
        let wrong = load("wrong").unwrap_err().to_string();
        assert!(wrong.contains("password is wrong"), "{wrong}");
        assert_eq!(load("s3cret").expect("opens").subject(), "enc");
    }

    #[test]
    fn a_pkcs12_bundle_loads_and_checks_its_password() {
        let ca = ca();
        let (cert_pem, key_pem) = ca.issue_client("p12-client").expect("client");
        let chain = pem_certificates(&cert_pem, "certificate").unwrap();
        let PrivateKeyDer::Pkcs8(key) = pem_private_key(&key_pem, "").unwrap() else {
            panic!("PKCS#8");
        };
        let cert = p12_keystore::Certificate::from_der(&chain[0]).expect("cert");
        let key = p12_keystore::PrivateKey::from_der(key.secret_pkcs8_der()).expect("key");
        let entry = p12_keystore::PrivateKeyChain::new(b"1".to_vec(), key, vec![cert]);
        let mut store = p12_keystore::KeyStore::new();
        store.add_entry(
            "client",
            p12_keystore::KeyStoreEntry::PrivateKeyChain(entry),
        );
        let der = store.writer("pw").write().expect("p12");
        let load = |password: &str| {
            Identity::load(&CertificateSource::Pkcs12 {
                der: der.clone(),
                password: password.into(),
            })
        };
        assert_eq!(load("pw").expect("loads").subject(), "p12-client");
        assert!(
            load("nope")
                .unwrap_err()
                .to_string()
                .contains("password is wrong")
        );
        assert!(
            load("")
                .unwrap_err()
                .to_string()
                .contains("enter its password")
        );
        let not_p12 = Identity::load(&CertificateSource::Pkcs12 {
            der: b"not a bundle".to_vec(),
            password: String::new(),
        })
        .unwrap_err();
        assert!(not_p12.to_string().contains("not a PKCS#12"), "{not_p12}");
    }

    #[test]
    fn listener_names_cover_loopback_and_a_specific_bind() {
        let names = listener_names("192.168.1.20");
        assert!(names.contains(&"localhost".to_owned()));
        assert!(names.contains(&"192.168.1.20".to_owned()));
        assert!(!listener_names("0.0.0.0").contains(&"0.0.0.0".to_owned()));
    }
}
