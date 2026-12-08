//! Certificates for CFX sessions: a client's certificate for mutual TLS, the simulator's own CA, the
//! certificates it issues, and the checks the connection editor runs before saving.

use base64::Engine as _;
use mt_cfx::amqp::certs::{describe_pem, listener_names};
use mt_cfx::amqp::{CertificateSource, Identity, LocalCa, ServerTls};
use vt_protocol::{CfxClientSpec, CfxSimulatorSpec, is_pkcs12_name};

/// A PKCS#12 file's bytes as the spec keeps them.
pub fn encode_bundle(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn decode_bundle(text: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .unwrap_or_default()
}

/// A certificate and key as kept in a spec: a PKCS#12 bundle when the file is one, PEM otherwise.
fn source(
    file: &str,
    cert_pem: &str,
    key_pem: &str,
    pkcs12: &str,
    password: &str,
) -> CertificateSource {
    if is_pkcs12_name(file) {
        CertificateSource::Pkcs12 {
            der: decode_bundle(pkcs12),
            password: password.to_owned(),
        }
    } else {
        CertificateSource::Pem {
            cert_pem: cert_pem.to_owned(),
            key_pem: key_pem.to_owned(),
            password: password.to_owned(),
        }
    }
}

/// The client's certificate, when it signs in with one.
pub(crate) fn client_certificate(spec: &CfxClientSpec) -> Option<CertificateSource> {
    (!spec.client_cert_file.is_empty()).then(|| {
        source(
            &spec.client_cert_file,
            &spec.client_cert_pem,
            &spec.client_key_pem,
            &spec.client_pkcs12,
            &spec.client_key_password,
        )
    })
}

/// Load the client certificate as the connection will: the subject it signs in as, or why it cannot be used.
pub fn check_client(spec: &CfxClientSpec) -> Result<Option<String>, String> {
    client_certificate(spec)
        .map(|source| {
            Identity::load(&source)
                .map(|identity| identity.subject())
                .map_err(|err| capitalised(&err.to_string()))
        })
        .transpose()
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A new CA for a simulator: its certificate and key, PEM.
pub fn new_ca(name: &str) -> Result<(String, String), String> {
    let name = if name.trim().is_empty() {
        "CFX simulator"
    } else {
        name.trim()
    };
    LocalCa::generate(name)
        .map(|ca| (ca.cert_pem, ca.key_pem))
        .map_err(|err| capitalised(&err.to_string()))
}

/// SHA-256 fingerprint of the first certificate in PEM text (`AB:CD:…`); empty when there is none.
pub fn fingerprint(pem: &str) -> String {
    describe_pem(pem)
        .map(|info| info.fingerprint)
        .unwrap_or_default()
}

/// A certificate's subject and expiry date, for the editor (`line-client, until 2031-12-07`).
pub fn summary(pem: &str) -> Option<String> {
    describe_pem(pem).ok().map(|info| {
        format!(
            "{}, until {}",
            info.subject,
            info.not_after.format("%Y-%m-%d")
        )
    })
}

fn ca(spec: &CfxSimulatorSpec) -> LocalCa {
    LocalCa {
        cert_pem: spec.ca_pem.clone(),
        key_pem: spec.ca_key.clone(),
    }
}

/// A client certificate from the simulator's CA, for a client that signs in to it with one: the spec's
/// certificate fields, ready to put into a [`CfxClientSpec`].
pub fn issue_client(
    simulator: &CfxSimulatorSpec,
    client: &mut CfxClientSpec,
    common_name: &str,
) -> Result<(), String> {
    let (cert_pem, key_pem) = ca(simulator)
        .issue_client(common_name)
        .map_err(|err| capitalised(&err.to_string()))?;
    client.client_cert_file = format!("{common_name}.pem");
    client.client_cert_pem = cert_pem;
    client.client_key_file = format!("{common_name}.key");
    client.client_key_pem = key_pem;
    client.client_pkcs12.clear();
    client.client_key_password.clear();
    client.username.clear();
    client.password.clear();
    Ok(())
}

/// The listener's TLS for a simulator: its own certificate or one from its CA for the names it is reached by,
/// and client certificates from its CA (and the extra client CA) asked for, or required.
pub(crate) fn server_tls(spec: &CfxSimulatorSpec) -> Result<ServerTls, String> {
    let ca = ca(spec);
    let identity = if spec.own_certificate() {
        Identity::load(&source(
            &spec.cert_file,
            &spec.cert_pem,
            &spec.key_pem,
            &spec.pkcs12,
            &spec.key_password,
        ))
        .map_err(|err| format!("The simulator's certificate: {err}"))?
    } else {
        ca.server_identity(&listener_names(&spec.bind))
            .map_err(|err| capitalised(&err.to_string()))?
    };
    let mut client_cas = Vec::new();
    if !spec.ca_pem.trim().is_empty() {
        client_cas.push(spec.ca_pem.clone());
    }
    if !spec.client_ca_pem.trim().is_empty() {
        client_cas.push(spec.client_ca_pem.clone());
    }
    ServerTls::new(&identity, &client_cas, spec.require_client_cert)
        .map_err(|err| capitalised(&err.to_string()))
}

/// Check a simulator's TLS settings as starting it will.
pub fn check_simulator(spec: &CfxSimulatorSpec) -> Result<(), String> {
    if spec.tls {
        server_tls(spec).map(|_| ())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simulator() -> CfxSimulatorSpec {
        let (ca_pem, ca_key) = new_ca("Line 1").expect("CA");
        CfxSimulatorSpec {
            tls: true,
            ca_pem,
            ca_key,
            require_client_cert: true,
            ..CfxSimulatorSpec::default()
        }
    }

    #[test]
    fn a_tls_simulators_client_trusts_its_ca_and_gets_a_certificate_that_checks() {
        let simulator = simulator();
        check_simulator(&simulator).expect("the simulator's TLS builds");
        let mut client = simulator.client();
        assert!(client.url.starts_with("amqps://localhost:"));
        assert_eq!(client.ca_pem, simulator.ca_pem);
        issue_client(&simulator, &mut client, "line-1-client").expect("issued");
        assert_eq!(
            check_client(&client).expect("loads").as_deref(),
            Some("line-1-client")
        );
        assert_eq!(fingerprint(&simulator.ca_pem).len(), 95);
        assert!(
            summary(&client.client_cert_pem)
                .unwrap()
                .starts_with("line-1-client, until ")
        );
    }

    #[test]
    fn a_broken_certificate_is_explained_before_connecting() {
        let simulator = simulator();
        let mut client = simulator.client();
        issue_client(&simulator, &mut client, "a").expect("issued");
        let mut other = simulator.client();
        issue_client(&simulator, &mut other, "b").expect("issued");
        client.client_key_pem = other.client_key_pem;
        let err = check_client(&client).unwrap_err();
        assert!(err.starts_with("The private key does not belong"), "{err}");
        let own = CfxSimulatorSpec {
            cert_file: "server.p12".into(),
            pkcs12: encode_bundle(b"nope"),
            ..simulator
        };
        let err = check_simulator(&own).unwrap_err();
        assert!(err.contains("not a PKCS#12"), "{err}");
    }
}
