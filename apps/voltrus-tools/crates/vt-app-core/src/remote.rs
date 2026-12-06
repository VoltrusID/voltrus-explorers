//! Voltrus Remote sites, the local half: which sites this computer joined,
//! whether a connection's device is behind one, and the join flow.
//!
//! Joining is the Tailscale client's work, with an enrolment key an admin
//! of the site's install gives out: the app shows the steps and the
//! command, and the user says when it is done. It never runs the command,
//! never keeps the key, and never connects to a device by itself.
//!
//! A joined site is kept with its networks, so a connection to an address
//! in one of them says it goes through Voltrus Remote even offline or after
//! the subscription lapses (the tunnel is Tailscale's, not the app's).

use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

/// A site, as the sidebar lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub id: String,
    pub name: String,
    pub team_id: Option<String>,
    pub login_server: String,
    pub dashboard_url: Option<String>,
    pub subnets: Vec<String>,
    pub notes: Option<String>,
}

/// A site this computer joined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinedSite {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub subnets: Vec<String>,
}

/// What the join steps say to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinSteps {
    pub command: String,
    pub steps: Vec<String>,
    pub limits: Vec<String>,
    pub needs_key: bool,
}

/// The join flow of one site at a time.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Join {
    #[default]
    Idle,
    /// Asking the console for the steps.
    Fetching {
        site: String,
    },
    /// Showing the steps; waiting for the user to say it is done.
    Steps {
        site: String,
        steps: JoinSteps,
    },
    Failed {
        site: String,
        message: String,
    },
}

impl Join {
    pub fn site(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Fetching { site } | Self::Steps { site, .. } | Self::Failed { site, .. } => {
                Some(site)
            }
        }
    }
}

/// Remote sites in the sidebar, and the join flow.
#[derive(Debug, Clone, Default)]
pub struct RemoteSites {
    /// The last list the console gave; `None`: not read yet.
    pub sites: Option<Vec<Site>>,
    pub loading: bool,
    /// Why the last read failed.
    pub error: Option<String>,
    pub join: Join,
}

impl RemoteSites {
    /// A list arrived: a join in progress for a site no longer listed ends.
    pub fn listed(&mut self, sites: Vec<Site>) {
        self.loading = false;
        self.error = None;
        if let Some(site) = self.join.site()
            && !sites.iter().any(|listed| listed.id == site)
        {
            self.join = Join::Idle;
        }
        self.sites = Some(sites);
    }

    /// Reading the list failed: the last list stays.
    pub fn list_failed(&mut self, message: String) {
        self.loading = false;
        self.error = Some(message);
    }

    /// Cloud services ended (lapsed, signed out): the list and any join in
    /// progress go; joined sites stay.
    pub fn lock(&mut self) {
        *self = Self::default();
    }

    pub fn site(&self, id: &str) -> Option<&Site> {
        self.sites.as_ref()?.iter().find(|site| site.id == id)
    }

    /// Start joining `site`: `true` when the steps should be fetched now.
    pub fn begin_join(&mut self, site: &str) -> bool {
        if self.site(site).is_none() {
            return false;
        }
        if matches!(&self.join, Join::Fetching { site: s } if s == site) {
            return false;
        }
        self.join = Join::Fetching {
            site: site.to_owned(),
        };
        true
    }

    /// The steps for `site` arrived; an answer for another site, or after
    /// a cancel, is dropped.
    pub fn fetched(&mut self, site: &str, answer: Result<JoinSteps, String>) {
        if !matches!(&self.join, Join::Fetching { site: s } if s == site) {
            return;
        }
        self.join = match answer {
            Ok(steps) => Join::Steps {
                site: site.to_owned(),
                steps,
            },
            Err(message) => Join::Failed {
                site: site.to_owned(),
                message,
            },
        };
    }

    /// The user ran the command: the site joins `joined`. Only from its
    /// steps, so a click on a stale sheet does nothing.
    pub fn confirm_joined(&mut self, site: &str, joined: &mut Vec<JoinedSite>) -> bool {
        if !matches!(&self.join, Join::Steps { site: s, .. } if s == site) {
            return false;
        }
        let Some(listed) = self.site(site) else {
            return false;
        };
        let entry = JoinedSite {
            id: listed.id.clone(),
            name: listed.name.clone(),
            subnets: listed.subnets.clone(),
        };
        joined.retain(|j| j.id != site);
        joined.push(entry);
        self.join = Join::Idle;
        true
    }

    pub fn cancel(&mut self) {
        self.join = Join::Idle;
    }
}

/// Keep each joined site's name and networks as the console last listed
/// them; sites no longer listed stay (only the user leaves a site).
pub fn refresh_joined(joined: &mut [JoinedSite], sites: &[Site]) {
    for entry in joined.iter_mut() {
        if let Some(site) = sites.iter().find(|site| site.id == entry.id) {
            entry.name.clone_from(&site.name);
            entry.subnets.clone_from(&site.subnets);
        }
    }
}

/// An IPv4 network `a.b.c.d/n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subnet {
    network: u32,
    prefix: u8,
}

impl Subnet {
    pub fn parse(text: &str) -> Option<Self> {
        let (address, prefix) = text.trim().split_once('/')?;
        let address: Ipv4Addr = address.parse().ok()?;
        let prefix: u8 = prefix.parse().ok()?;
        if prefix > 32 {
            return None;
        }
        Some(Self {
            network: u32::from(address) & Self::mask(prefix),
            prefix,
        })
    }

    fn mask(prefix: u8) -> u32 {
        if prefix == 0 {
            0
        } else {
            u32::MAX << (32 - u32::from(prefix))
        }
    }

    pub fn contains(self, address: Ipv4Addr) -> bool {
        u32::from(address) & Self::mask(self.prefix) == self.network
    }

    /// What to put in a new connection's host field: the network's leading
    /// octets with a trailing dot ("192.168.10."), the address itself for a
    /// single host.
    pub fn host_prefix(self) -> String {
        let octets = Ipv4Addr::from(self.network).octets();
        match self.prefix {
            32 => Ipv4Addr::from(self.network).to_string(),
            24..=31 => format!("{}.{}.{}.", octets[0], octets[1], octets[2]),
            16..=23 => format!("{}.{}.", octets[0], octets[1]),
            8..=15 => format!("{}.", octets[0]),
            _ => String::new(),
        }
    }
}

/// The IPv4 address in a connection's address ("192.168.10.5:502",
/// "opc.tcp://192.168.10.5:4840" shortened to its host and port); `None`
/// for names, IPv6 and serial ports.
pub fn ipv4_of(address: &str) -> Option<Ipv4Addr> {
    let host = address.rsplit_once(':').map_or(address, |(host, _)| host);
    host.trim().parse().ok()
}

/// The joined site whose networks hold `address`, if any.
pub fn site_for<'a>(joined: &'a [JoinedSite], address: &str) -> Option<&'a JoinedSite> {
    let ip = ipv4_of(address)?;
    joined.iter().find(|site| {
        site.subnets
            .iter()
            .filter_map(|subnet| Subnet::parse(subnet))
            .any(|subnet| subnet.contains(ip))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(id: &str, subnets: &[&str]) -> Site {
        Site {
            id: id.into(),
            name: format!("Site {id}"),
            team_id: None,
            login_server: "https://hs.example.com".into(),
            dashboard_url: None,
            subnets: subnets.iter().map(|s| (*s).to_owned()).collect(),
            notes: None,
        }
    }

    fn steps() -> JoinSteps {
        JoinSteps {
            command: "tailscale up --authkey=<ENROLMENT_KEY>".into(),
            steps: vec!["Install Tailscale".into()],
            limits: vec![],
            needs_key: true,
        }
    }

    #[test]
    fn subnets_hold_addresses() {
        let net = Subnet::parse("192.168.10.0/24").unwrap();
        assert!(net.contains("192.168.10.77".parse().unwrap()));
        assert!(!net.contains("192.168.11.1".parse().unwrap()));
        assert_eq!(net.host_prefix(), "192.168.10.");
        assert_eq!(
            Subnet::parse("10.20.0.0/16").unwrap().host_prefix(),
            "10.20."
        );
        assert_eq!(
            Subnet::parse("10.0.0.9/32").unwrap().host_prefix(),
            "10.0.0.9"
        );
        assert!(
            Subnet::parse("0.0.0.0/0")
                .unwrap()
                .contains(Ipv4Addr::LOCALHOST)
        );
        assert_eq!(Subnet::parse("10.0.0.0/33"), None);
        assert_eq!(Subnet::parse("plant.local/24"), None);
        assert_eq!(Subnet::parse("10.0.0.0"), None);
    }

    #[test]
    fn connections_behind_a_joined_site() {
        let joined = vec![JoinedSite {
            id: "a".into(),
            name: "Plant A".into(),
            subnets: vec!["192.168.10.0/24".into(), "bogus".into()],
        }];
        assert_eq!(
            site_for(&joined, "192.168.10.5:502").map(|s| s.name.as_str()),
            Some("Plant A")
        );
        assert_eq!(
            site_for(&joined, "192.168.10.5").map(|s| s.id.as_str()),
            Some("a")
        );
        assert!(site_for(&joined, "192.168.1.5:502").is_none());
        assert!(site_for(&joined, "plc.plant.local:502").is_none());
        assert!(site_for(&joined, "[fe80::1]:502").is_none());
        assert!(site_for(&joined, "COM3").is_none());
    }

    #[test]
    fn join_flow() {
        let mut remote = RemoteSites::default();
        let mut joined = Vec::new();
        // Nothing listed yet: nothing to join.
        assert!(!remote.begin_join("a"));
        remote.listed(vec![site("a", &["192.168.10.0/24"]), site("b", &[])]);

        assert!(remote.begin_join("a"));
        assert!(!remote.begin_join("a"), "one fetch at a time");
        // Not done before the steps were shown.
        assert!(!remote.confirm_joined("a", &mut joined));
        // An answer for another site is dropped.
        remote.fetched("b", Ok(steps()));
        assert_eq!(remote.join, Join::Fetching { site: "a".into() });
        remote.fetched("a", Ok(steps()));
        assert!(matches!(&remote.join, Join::Steps { site, .. } if site == "a"));
        assert!(remote.confirm_joined("a", &mut joined));
        assert_eq!(remote.join, Join::Idle);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].subnets, vec!["192.168.10.0/24".to_owned()]);

        // Joining again replaces the entry; a failure says why.
        assert!(remote.begin_join("a"));
        remote.fetched("a", Err("offline".into()));
        assert!(matches!(&remote.join, Join::Failed { message, .. } if message == "offline"));
        assert!(!remote.confirm_joined("a", &mut joined));

        // A cancelled fetch's late answer is dropped.
        assert!(remote.begin_join("b"));
        remote.cancel();
        remote.fetched("b", Ok(steps()));
        assert_eq!(remote.join, Join::Idle);
    }

    #[test]
    fn a_site_leaving_the_list_ends_its_join_and_locking_clears() {
        let mut remote = RemoteSites::default();
        remote.listed(vec![site("a", &[]), site("b", &[])]);
        assert!(remote.begin_join("b"));
        remote.fetched("b", Ok(steps()));
        remote.listed(vec![site("a", &[])]);
        assert_eq!(remote.join, Join::Idle);

        remote.list_failed("offline".into());
        assert_eq!(
            remote.sites.as_ref().map(Vec::len),
            Some(1),
            "the last list stays"
        );
        assert_eq!(remote.error.as_deref(), Some("offline"));

        remote.lock();
        assert!(remote.sites.is_none() && remote.join == Join::Idle);
    }

    #[test]
    fn joined_sites_follow_the_list_and_stay_when_unlisted() {
        let mut joined = vec![
            JoinedSite {
                id: "a".into(),
                name: "Old".into(),
                subnets: vec![],
            },
            JoinedSite {
                id: "gone".into(),
                name: "Gone".into(),
                subnets: vec!["10.0.0.0/8".into()],
            },
        ];
        refresh_joined(&mut joined, &[site("a", &["192.168.10.0/24"])]);
        assert_eq!(joined[0].name, "Site a");
        assert_eq!(joined[0].subnets, vec!["192.168.10.0/24".to_owned()]);
        assert_eq!(joined[1].name, "Gone");
    }
}
