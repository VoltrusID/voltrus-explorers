//! The steps before a session: reaching the host, picking the server's endpoint, and saying in
//! plain words why a connection failed and what to do next.
//!
//! Real servers (Prosys OPC UA Simulation Server, KEPServerEX, PLC-embedded servers) advertise
//! their endpoints under the computer name they know themselves by. A client on another machine
//! (a Mac next to a Windows VM, a laptop on the plant network) often cannot resolve that name, so
//! the endpoint always keeps the host and port the user typed and takes only the path, security
//! and user-token policies from the server.

use std::net::SocketAddr;
use std::time::Duration;

use opcua::types::{ApplicationDescription, EndpointDescription, MessageSecurityMode, StatusCode, UserTokenType};

/// The port an `opc.tcp://` URL without one means.
const DEFAULT_PORT: u16 = 4840;

/// How long one TCP connect may take before the next address (or a clear error) is tried.
/// Without it a host that drops packets keeps the connect waiting for the OS limit (75 s on macOS).
pub(crate) const REACH_WAIT: Duration = Duration::from_secs(5);

/// An `opc.tcp://host:port/path` URL, split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpcUrl {
    /// Host name or address, IPv6 without brackets.
    pub host: String,
    pub port: u16,
    /// The path with its leading `/`, or empty.
    pub path: String,
}

impl OpcUrl {
    pub fn parse(url: &str) -> Result<Self, String> {
        let trimmed = url.trim();
        let rest = trimmed
            .strip_prefix("opc.tcp://")
            .or_else(|| {
                trimmed
                    .get(..10)
                    .filter(|scheme| scheme.eq_ignore_ascii_case("opc.tcp://"))
                    .map(|_| &trimmed[10..])
            })
            .ok_or_else(|| format!("“{trimmed}” is not an opc.tcp:// address (for example opc.tcp://192.168.1.20:4840)"))?;
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (host, after) = v6.split_once(']').ok_or_else(|| format!("“{trimmed}” has an unclosed [ in its address"))?;
            (host, after.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            }
        };
        if host.is_empty() {
            return Err(format!("“{trimmed}” has no host name or address"));
        }
        let port = match port {
            None | Some("") => DEFAULT_PORT,
            Some(port) => port.parse().map_err(|_| format!("“{port}” in “{trimmed}” is not a port number"))?,
        };
        Ok(Self { host: host.to_string(), port, path: path.trim_end_matches('/').to_string() })
    }

    pub fn host_port(&self) -> String {
        if self.host.contains(':') { format!("[{}]:{}", self.host, self.port) } else { format!("{}:{}", self.host, self.port) }
    }

    pub fn to_url(&self) -> String {
        format!("opc.tcp://{}{}", self.host_port(), self.path)
    }

    /// The server's advertised endpoint URL with this URL's host and port: the path the server
    /// serves under, at the address the user can reach.
    pub fn with_path_of(&self, advertised: &str) -> String {
        let path = OpcUrl::parse(advertised).map(|u| u.path).unwrap_or_else(|_| self.path.clone());
        OpcUrl { path, ..self.clone() }.to_url()
    }
}

/// Resolve `url`'s host and open a TCP connection to it, trying every address it resolves to
/// (`localhost` is `::1` first on macOS, while many servers listen on IPv4 only). Returns the URL
/// with the address that answered, so the session does not stumble on the same dead address.
pub(crate) async fn reach(url: &OpcUrl) -> Result<OpcUrl, String> {
    let addrs: Vec<SocketAddr> = match tokio::net::lookup_host((url.host.as_str(), url.port)).await {
        Ok(addrs) => addrs.collect(),
        Err(_) => Vec::new(),
    };
    if addrs.is_empty() {
        return Err(format!(
            "This computer cannot resolve the host name “{}”. Use the server's IP address instead \
             (for example opc.tcp://192.168.1.20:{}{}), or add the name to DNS or /etc/hosts.",
            url.host, url.port, url.path
        ));
    }
    let mut refused = false;
    for addr in &addrs {
        match tokio::time::timeout(REACH_WAIT, tokio::net::TcpStream::connect(addr)).await {
            Ok(Ok(_stream)) => {
                // Keep a name the user typed when its first address works; else pin the address.
                if addr == &addrs[0] {
                    return Ok(url.clone());
                }
                return Ok(OpcUrl { host: addr.ip().to_string(), ..url.clone() });
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => refused = true,
            _ => {}
        }
    }
    if refused {
        Err(format!(
            "Nothing is listening on {} (connection refused). Check that the OPC UA server is \
             running and the port is right (Prosys Simulation Server uses 53530, many servers 4840).",
            url.host_port()
        ))
    } else {
        Err(format!(
            "{} did not answer within {} s. Check the address, that this computer and the server \
             are on the same network, and that a firewall on the server (Windows Defender Firewall \
             for a server in a VM or on a PC) allows TCP port {}.",
            url.host_port(),
            REACH_WAIT.as_secs(),
            url.port
        ))
    }
}

/// GetEndpoints failed although the port took the connection.
pub(crate) fn discovery_failed(url: &OpcUrl, error: &str) -> String {
    let path_hint = if url.path.is_empty() {
        " Some servers only answer at their full endpoint URL, path included: copy it from the \
         server (Prosys Simulation Server shows it on its Status tab, for example \
         opc.tcp://<host>:53530/OPCUA/SimulationServer)."
    } else {
        " Check the path after the port; copy the endpoint URL from the server if unsure."
    };
    format!(
        "{} took the connection but did not answer GetEndpoints ({error}). Check that this is the \
         OPC UA port.{path_hint}",
        url.host_port()
    )
}

pub(crate) fn mode_name(mode: MessageSecurityMode) -> &'static str {
    match mode {
        MessageSecurityMode::Sign => "Sign",
        MessageSecurityMode::SignAndEncrypt => "SignAndEncrypt",
        _ => "None",
    }
}

pub(crate) fn policy_name(uri: &str) -> &str {
    match uri.rsplit_once('#') {
        Some((_, name)) => name,
        None if uri.is_empty() => "None",
        None => uri,
    }
}

/// Whether GetEndpoints answered with discovery endpoints only: none takes any login. Prosys OPC
/// UA Simulation Server does this at a URL without its path (one None endpoint at the root), and
/// CreateSession there fails with BadServiceUnsupported.
pub(crate) fn discovery_only(endpoints: &[EndpointDescription]) -> bool {
    !endpoints.is_empty() && endpoints.iter().all(|e| e.user_identity_tokens.as_ref().map_or(true, |t| t.is_empty()))
}

/// The path of the server FindServers lists with a discovery URL that has one, a URL on `port`
/// first: where the server's own endpoints are.
pub(crate) fn server_path(servers: &[ApplicationDescription], port: u16) -> Option<String> {
    let urls: Vec<OpcUrl> = servers
        .iter()
        .flat_map(|s| s.discovery_urls.iter().flatten())
        .filter_map(|u| OpcUrl::parse(u.as_ref()).ok())
        .filter(|u| !u.path.is_empty())
        .collect();
    urls.iter().find(|u| u.port == port).or(urls.first()).map(|u| u.path.clone())
}

/// The server endpoint with `policy_uri` and `mode`, at the address in `typed`. One whose path
/// matches the typed URL wins; any path does when the user typed none (or another one): a server
/// that answered GetEndpoints on this port is the server they meant.
pub(crate) fn select_endpoint(
    endpoints: &[EndpointDescription],
    typed: &OpcUrl,
    policy_uri: &str,
    mode: MessageSecurityMode,
) -> Result<EndpointDescription, String> {
    let fits = |e: &&EndpointDescription| {
        e.security_mode == mode && e.security_policy_uri.as_ref().eq_ignore_ascii_case(policy_uri)
    };
    let same_path = |e: &&EndpointDescription| {
        OpcUrl::parse(e.endpoint_url.as_ref()).is_ok_and(|u| u.path.eq_ignore_ascii_case(&typed.path))
    };
    let chosen = endpoints.iter().filter(fits).find(same_path).or_else(|| endpoints.iter().find(fits));
    let Some(chosen) = chosen else {
        let mut offered: Vec<String> = endpoints
            .iter()
            .map(|e| format!("{} / {}", policy_name(e.security_policy_uri.as_ref()), mode_name(e.security_mode)))
            .collect();
        offered.dedup();
        return Err(format!(
            "The server does not offer security {} / {} (BadSecurityPolicyRejected). It offers: {}. \
             Pick one of these, or use Discover to choose an endpoint.",
            policy_name(policy_uri),
            mode_name(mode),
            if offered.is_empty() { "no endpoints".to_string() } else { offered.join(", ") }
        ));
    };
    let mut endpoint = chosen.clone();
    endpoint.endpoint_url = typed.with_path_of(chosen.endpoint_url.as_ref()).into();
    Ok(endpoint)
}

/// Which kind of login the session will try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Login {
    Anonymous,
    UserName,
    Certificate,
}

impl Login {
    fn token_type(self) -> UserTokenType {
        match self {
            Login::Anonymous => UserTokenType::Anonymous,
            Login::UserName => UserTokenType::UserName,
            Login::Certificate => UserTokenType::Certificate,
        }
    }
}

/// Refuse up front a login the endpoint does not take, saying which ones it does.
pub(crate) fn check_login(endpoint: &EndpointDescription, login: Login) -> Result<(), String> {
    let offered: Vec<UserTokenType> =
        endpoint.user_identity_tokens.iter().flatten().map(|policy| policy.token_type).collect();
    if offered.is_empty() || offered.contains(&login.token_type()) {
        return Ok(());
    }
    let mut names: Vec<&str> = offered
        .iter()
        .map(|t| match t {
            UserTokenType::Anonymous => "anonymous",
            UserTokenType::UserName => "user name and password",
            UserTokenType::Certificate => "user certificate",
            _ => "issued token",
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    Err(match login {
        Login::Anonymous => format!(
            "This server does not allow anonymous logins (BadIdentityTokenRejected). Enter a user name \
             and password (it accepts: {}).",
            names.join(", ")
        ),
        Login::UserName => format!(
            "This endpoint does not take a user name and password (BadIdentityTokenRejected). It \
             accepts: {}. Clear the user name, or enable user name logins on the server (Prosys: Users tab).",
            names.join(", ")
        ),
        Login::Certificate => format!(
            "This endpoint does not take a user certificate (BadIdentityTokenRejected). It accepts: {}.",
            names.join(", ")
        ),
    })
}

/// What the user was doing when a connection failed, for the explanation.
pub(crate) struct Attempt<'a> {
    pub address: &'a str,
    pub secure: bool,
    pub login: Login,
    /// The name and thumbprint of this app's certificate, as the server lists it.
    pub certificate: Option<(String, String)>,
}

/// A failed connection's status in plain words, with the next step. The status name stays in
/// the text (callers and logs match on it).
pub(crate) fn explain(status: StatusCode, attempt: &Attempt<'_>) -> String {
    let code = format!("{status}");
    let name = code.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or(&code).to_string();
    let certificate = match &attempt.certificate {
        Some((name, thumbprint)) => format!("“{name}” (thumbprint {})", &thumbprint[..thumbprint.len().min(8)]),
        None => "this app's certificate".to_string(),
    };
    let base = status.bits() & 0xFFFF_0000;
    let is = |s: StatusCode| base == s.bits();
    if attempt.secure
        && (is(StatusCode::BadSecurityChecksFailed)
            || is(StatusCode::BadCertificateUntrusted)
            || is(StatusCode::BadCertificateInvalid)
            || is(StatusCode::BadCertificateIssuerUseNotAllowed)
            || is(StatusCode::BadCertificateUseNotAllowed)
            || is(StatusCode::BadCertificateChainIncomplete))
    {
        return format!(
            "The server rejected this app's certificate ({name}). Servers turn away unknown client \
             certificates on secure connections until someone trusts them. On the server, trust \
             {certificate}: in Prosys OPC UA Simulation Server open the Certificates tab, right-click \
             it and choose Trust; on other servers move it from the PKI “rejected” folder to \
             “trusted”. Then connect again. Security None needs no certificate."
        );
    }
    if is(StatusCode::BadUserAccessDenied) || is(StatusCode::BadIdentityTokenRejected) || is(StatusCode::BadIdentityTokenInvalid) {
        return match attempt.login {
            Login::Anonymous => format!(
                "The server refused an anonymous login ({name}). Enter a user name and password that \
                 the server knows (Prosys: Users tab)."
            ),
            Login::UserName => format!(
                "The server refused the user name or password ({name}). Check both (they are case \
                 sensitive) and that the user exists on the server (Prosys: Users tab)."
            ),
            Login::Certificate => format!(
                "The server refused the user certificate ({name}). Trust it on the server (Prosys: \
                 copy it to USERS_PKI/CA/certs)."
            ),
        };
    }
    if is(StatusCode::BadCertificateTimeInvalid) || is(StatusCode::BadCertificateIssuerTimeInvalid) {
        return format!(
            "A certificate is outside its valid dates ({name}). Check that the clock of this computer \
             and of the server are right."
        );
    }
    if is(StatusCode::BadSecurityPolicyRejected) || is(StatusCode::BadSecurityModeRejected) {
        return format!(
            "The server refused the security policy or mode ({name}). Use Discover to pick an \
             endpoint the server offers."
        );
    }
    if is(StatusCode::BadTooManySessions) || is(StatusCode::BadTcpServerTooBusy) || is(StatusCode::BadTooManyOperations) {
        return format!(
            "The server is at its session limit ({name}). Close other clients' sessions or wait a \
             minute, then connect again."
        );
    }
    if is(StatusCode::BadLicenseExpired) || is(StatusCode::BadLicenseLimitsExceeded) || is(StatusCode::BadLicenseNotAvailable) {
        return format!("The server's own licence refused the session ({name}). Check the server's licence.");
    }
    if is(StatusCode::BadConnectionClosed) || is(StatusCode::BadCommunicationError) || is(StatusCode::BadTimeout) || is(StatusCode::BadConnectionRejected) {
        let hint = if attempt.secure {
            " On a secure connection this often means the server rejected this app's certificate: \
             trust it on the server (Prosys: Certificates tab, right-click, Trust) and connect again."
        } else {
            ""
        };
        return format!("The server at {} closed the connection ({name}).{hint}", attempt.address);
    }
    format!("Connecting to {} failed: {code}", attempt.address)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opcua::types::{UAString, UserTokenPolicy};

    fn endpoint(url: &str, policy: &str, mode: MessageSecurityMode, tokens: &[UserTokenType]) -> EndpointDescription {
        EndpointDescription {
            endpoint_url: url.into(),
            security_policy_uri: policy.into(),
            security_mode: mode,
            user_identity_tokens: Some(
                tokens
                    .iter()
                    .map(|t| UserTokenPolicy { token_type: *t, policy_id: UAString::from("p"), ..Default::default() })
                    .collect(),
            ),
            ..Default::default()
        }
    }

    const NONE: &str = "http://opcfoundation.org/UA/SecurityPolicy#None";
    const B256: &str = "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256";

    /// What Prosys OPC UA Simulation Server advertises from a VM called WIN11-VM.
    fn prosys() -> Vec<EndpointDescription> {
        let url = "opc.tcp://WIN11-VM:53530/OPCUA/SimulationServer";
        let all = [UserTokenType::Anonymous, UserTokenType::UserName, UserTokenType::Certificate];
        vec![
            endpoint(url, NONE, MessageSecurityMode::None, &all),
            endpoint(url, B256, MessageSecurityMode::Sign, &all),
            endpoint(url, B256, MessageSecurityMode::SignAndEncrypt, &all),
        ]
    }

    #[test]
    fn parses_opc_tcp_urls() {
        let u = OpcUrl::parse(" opc.tcp://10.211.55.3:53530/OPCUA/SimulationServer/ ").unwrap();
        assert_eq!(u, OpcUrl { host: "10.211.55.3".into(), port: 53530, path: "/OPCUA/SimulationServer".into() });
        assert_eq!(OpcUrl::parse("opc.tcp://plc").unwrap().port, 4840);
        assert_eq!(OpcUrl::parse("OPC.TCP://plc:49320").unwrap().port, 49320);
        let v6 = OpcUrl::parse("opc.tcp://[fe80::1]:4840/x").unwrap();
        assert_eq!(v6.host, "fe80::1");
        assert_eq!(v6.to_url(), "opc.tcp://[fe80::1]:4840/x");
        assert!(OpcUrl::parse("http://plc:4840").is_err());
        assert!(OpcUrl::parse("opc.tcp://:4840").is_err());
        assert!(OpcUrl::parse("opc.tcp://plc:port").is_err());
    }

    #[test]
    fn keeps_the_typed_host_and_port_and_takes_the_servers_path() {
        let typed = OpcUrl::parse("opc.tcp://10.211.55.3:53530/OPCUA/SimulationServer").unwrap();
        let chosen = select_endpoint(&prosys(), &typed, B256, MessageSecurityMode::SignAndEncrypt).unwrap();
        assert_eq!(chosen.endpoint_url.as_ref(), "opc.tcp://10.211.55.3:53530/OPCUA/SimulationServer");
        assert_eq!(chosen.security_mode, MessageSecurityMode::SignAndEncrypt);

        // A port forward (NAT, Docker, a VM) maps another port onto the server's.
        let forwarded = OpcUrl::parse("opc.tcp://localhost:15353").unwrap();
        let chosen = select_endpoint(&prosys(), &forwarded, NONE, MessageSecurityMode::None).unwrap();
        assert_eq!(chosen.endpoint_url.as_ref(), "opc.tcp://localhost:15353/OPCUA/SimulationServer");
    }

    #[test]
    fn a_url_without_the_path_still_finds_the_endpoint() {
        let typed = OpcUrl::parse("opc.tcp://10.211.55.3:53530").unwrap();
        let chosen = select_endpoint(&prosys(), &typed, NONE, MessageSecurityMode::None).unwrap();
        assert_eq!(chosen.endpoint_url.as_ref(), "opc.tcp://10.211.55.3:53530/OPCUA/SimulationServer");
    }

    #[test]
    fn a_matching_path_wins_over_another_one() {
        let mut endpoints = vec![endpoint("opc.tcp://h:4840/other", NONE, MessageSecurityMode::None, &[])];
        endpoints.extend(prosys());
        let typed = OpcUrl::parse("opc.tcp://h:53530/opcua/simulationserver").unwrap();
        let chosen = select_endpoint(&endpoints, &typed, NONE, MessageSecurityMode::None).unwrap();
        assert_eq!(chosen.endpoint_url.as_ref(), "opc.tcp://h:53530/OPCUA/SimulationServer");
    }

    #[test]
    fn a_root_url_on_prosys_finds_the_server_path() {
        // What the real Prosys Simulation Server 2026.2.4 answers at opc.tcp://host:53530.
        let root = vec![endpoint("opc.tcp://127.0.0.1:53530", NONE, MessageSecurityMode::None, &[])];
        assert!(discovery_only(&root));
        assert!(!discovery_only(&prosys()));
        assert!(!discovery_only(&[]));
        let servers = vec![ApplicationDescription {
            discovery_urls: Some(vec![
                "opc.tcp://other:4840/elsewhere".into(),
                "opc.tcp://127.0.0.1:53530/OPCUA/SimulationServer".into(),
            ]),
            ..Default::default()
        }];
        assert_eq!(server_path(&servers, 53530).as_deref(), Some("/OPCUA/SimulationServer"));
        assert_eq!(server_path(&servers, 1).as_deref(), Some("/elsewhere"));
        assert_eq!(server_path(&[], 53530), None);
    }

    #[test]
    fn a_missing_security_mode_lists_what_the_server_offers() {
        let typed = OpcUrl::parse("opc.tcp://h:53530").unwrap();
        let err = select_endpoint(&prosys(), &typed, NONE, MessageSecurityMode::Sign).unwrap_err();
        assert!(err.contains("None / Sign"), "{err}");
        assert!(err.contains("Basic256Sha256 / SignAndEncrypt"), "{err}");
        assert!(err.contains("BadSecurityPolicyRejected"), "{err}");
    }

    #[test]
    fn a_login_the_endpoint_lacks_is_refused_up_front() {
        let users_only = endpoint("opc.tcp://h:1/x", NONE, MessageSecurityMode::None, &[UserTokenType::UserName]);
        let err = check_login(&users_only, Login::Anonymous).unwrap_err();
        assert!(err.contains("does not allow anonymous"), "{err}");
        assert!(check_login(&users_only, Login::UserName).is_ok());
        let anonymous_only = endpoint("opc.tcp://h:1/x", NONE, MessageSecurityMode::None, &[UserTokenType::Anonymous]);
        assert!(check_login(&anonymous_only, Login::UserName).unwrap_err().contains("user name"));
    }

    fn attempt(secure: bool, login: Login) -> Attempt<'static> {
        Attempt {
            address: "10.211.55.3:53530",
            secure,
            login,
            certificate: Some(("OPC UA Explorer Client".into(), "ddf17f86af3109af".into())),
        }
    }

    #[test]
    fn a_rejected_certificate_says_how_to_trust_it() {
        let text = explain(StatusCode::BadSecurityChecksFailed, &attempt(true, Login::Anonymous));
        assert!(text.contains("rejected this app's certificate"), "{text}");
        assert!(text.contains("Certificates tab"), "{text}");
        assert!(text.contains("OPC UA Explorer Client"), "{text}");
        assert!(text.contains("ddf17f86"), "{text}");
        assert!(text.contains("BadSecurityChecksFailed"), "{text}");
        let untrusted = explain(StatusCode::BadCertificateUntrusted, &attempt(true, Login::Anonymous));
        assert!(untrusted.contains("Trust"), "{untrusted}");
    }

    #[test]
    fn refused_logins_name_the_cause() {
        let text = explain(StatusCode::BadUserAccessDenied, &attempt(false, Login::UserName));
        assert!(text.contains("user name or password"), "{text}");
        assert!(text.contains("BadUserAccessDenied"), "{text}");
        let text = explain(StatusCode::BadIdentityTokenRejected, &attempt(false, Login::Anonymous));
        assert!(text.contains("anonymous"), "{text}");
    }

    #[test]
    fn other_statuses_keep_their_name() {
        let text = explain(StatusCode::BadNotSupported, &attempt(false, Login::Anonymous));
        assert!(text.contains("BadNotSupported") && text.contains("10.211.55.3:53530"), "{text}");
    }

    #[tokio::test]
    async fn an_unresolvable_host_says_to_use_the_ip() {
        let url = OpcUrl::parse("opc.tcp://prosys-vm.invalid:53530/OPCUA/SimulationServer").unwrap();
        let err = reach(&url).await.unwrap_err();
        assert!(err.contains("cannot resolve the host name “prosys-vm.invalid”"), "{err}");
    }

    #[tokio::test]
    async fn a_closed_port_says_nothing_listens() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let url = OpcUrl::parse(&format!("opc.tcp://127.0.0.1:{port}")).unwrap();
        let err = reach(&url).await.unwrap_err();
        assert!(err.contains("connection refused"), "{err}");
    }

    #[tokio::test]
    async fn localhost_falls_through_to_the_address_that_listens() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = OpcUrl::parse(&format!("opc.tcp://localhost:{port}/x")).unwrap();
        let reached = reach(&url).await.unwrap();
        assert!(reached.host == "localhost" || reached.host == "127.0.0.1", "{reached:?}");
        assert_eq!(reached.port, port);
    }
}
