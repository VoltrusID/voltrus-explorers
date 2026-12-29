//! Voltrus public test servers: Modbus TCP, OPC UA and an MQTT feeder, all showing the live
//! Voltrus demo plant (read-only) plus a sandbox anyone may write that resets on a timer, and S7
//! and EtherNet/IP endpoints showing the plant's packaging line (read-only, no sandbox), MC (SLMP)
//! and FINS endpoints showing the line's Mitsubishi labeller and Omron capper, and a BACnet/IP
//! device showing the data hall (chiller, CRAC/AHU, racks), all read-only.
//! Built for a shared host: small, capped and never forwarding a visitor's write anywhere.
//!
//! Options (all optional):
//!   --plant ADDR              demo plant Modbus TCP to read     [127.0.0.1:5030]
//!   --modbus ADDR             public Modbus TCP listener        [0.0.0.0:502]
//!   --opcua ADDR              public OPC UA listener (proxy)    [0.0.0.0:4840]
//!   --opcua-internal ADDR     loopback OPC UA server            [127.0.0.1:14840]
//!   --opcua-host NAME         host name in endpoint URLs        [demo-opcua.voltrus.id]
//!   --opcua-port PORT         port in endpoint URLs             [4840]
//!   --opcua-user USER:PASS    the demo user                     [demo:voltrus-demo]
//!   --pki DIR                 OPC UA certificates               [./pki]
//!   --mqtt ADDR               local broker for the feeder (off when absent)
//!   --mqtt-user USER          feeder user                       [feeder]
//!   --mqtt-password-file F    feeder password (first line)
//!   --sandbox-period SECS     sandbox reset period              [300]
//!   --line-filler ADDR        plant S7 filler to read           [127.0.0.1:5102]
//!   --line-packer ADDR        plant S7 case packer to read      [127.0.0.1:5103]
//!   --line-capper ADDR        plant EtherNet/IP capper to read  [127.0.0.1:5144]
//!   --s7 ADDR                 public S7 listener (proxy)        [0.0.0.0:102]
//!   --s7-internal ADDR        loopback S7 server                [127.0.0.1:11102]
//!   --enip ADDR               public EtherNet/IP TCP (proxy) and UDP ListIdentity [0.0.0.0:44818]
//!   --enip-internal ADDR      loopback EtherNet/IP server       [127.0.0.1:14818]
//!   --enip-ip IPV4            address ListIdentity advertises   [0.0.0.0]
//!   --mc LIST                 public MC (SLMP) TCP listeners, comma list (proxy) [0.0.0.0:5000,0.0.0.0:5007]
//!   --mc-internal ADDR        loopback MC server                [127.0.0.1:15000]
//!   --fins ADDR               public FINS/TCP (proxy) and FINS/UDP [0.0.0.0:9600]
//!   --fins-internal ADDR      loopback FINS server              [127.0.0.1:19600]
//!   --bacnet ADDR             public BACnet/IP (UDP)            [0.0.0.0:47808]
//!   --disable LIST            comma list of modbus,opcua,mqtt,s7,enip,mc,fins,bacnet to skip

mod bacnet;
mod enip;
mod fins;
mod guard;
mod line;
mod mc;
mod modbus;
mod mqtt;
mod opcua;
mod plant;
mod s7;
mod sites;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow};
use tokio::net::{TcpListener, TcpStream};

use crate::guard::{Guard, Limits};

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Args(HashMap<String, String>);

impl Args {
    fn parse() -> Result<Self> {
        let mut map = HashMap::new();
        let mut it = std::env::args().skip(1);
        while let Some(key) = it.next() {
            if key == "--help" || key == "-h" {
                println!(
                    "voltrus-test-servers {VERSION}: see the comment at the top of main.rs for options"
                );
                std::process::exit(0);
            }
            let name = key
                .strip_prefix("--")
                .ok_or_else(|| anyhow!("unexpected argument {key}"))?;
            let value = it.next().ok_or_else(|| anyhow!("{key} needs a value"))?;
            map.insert(name.to_owned(), value);
        }
        Ok(Self(map))
    }

    fn get(&self, key: &str, default: &str) -> String {
        self.0
            .get(key)
            .cloned()
            .unwrap_or_else(|| default.to_owned())
    }

    fn addr(&self, key: &str, default: &str) -> Result<SocketAddr> {
        self.get(key, default)
            .parse()
            .with_context(|| format!("--{key}"))
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            "info,opcua=warn,opcua_server=warn,opcua_core=warn,opcua_crypto=error,rumqttc=warn".into()
        }))
        .without_time()
        .with_ansi(false)
        .init();
    let args = Args::parse()?;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(run(args))
}

async fn run(args: Args) -> Result<()> {
    let disabled = args.get("disable", "");
    let enabled = |name: &str| !disabled.split(',').any(|d| d.trim() == name);
    let reset_period: u64 = args
        .get("sandbox-period", "300")
        .parse()
        .context("--sandbox-period")?;
    let reset_period = reset_period.max(30);

    let plant = plant::shared();
    tokio::spawn(plant::run_poller(
        args.addr("plant", "127.0.0.1:5030")?,
        plant.clone(),
    ));

    let sandbox = Arc::new(Mutex::new(modbus::Sandbox::new()));
    let mut guards: Vec<(&str, Arc<Guard>)> = Vec::new();

    if enabled("modbus") {
        let addr = args.addr("modbus", "0.0.0.0:502")?;
        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("Modbus TCP on {addr}"))?;
        let guard = Guard::new(
            "modbus",
            Limits {
                max_total: 64,
                max_per_ip: 4,
                max_new_per_minute: 30,
            },
        );
        guards.push(("modbus", guard.clone()));
        let ctx = Arc::new(modbus::Ctx {
            plant: plant.clone(),
            sandbox: sandbox.clone(),
            reset_period,
            version: VERSION,
        });
        tracing::info!("Modbus TCP on {addr}");
        tokio::spawn(modbus::serve(listener, guard, ctx));
    }

    let mut ua: Option<Arc<opcua::Opcua>> = None;
    let pki = PathBuf::from(args.get("pki", "pki"));
    if enabled("opcua") {
        let public = args.addr("opcua", "0.0.0.0:4840")?;
        let internal = args.addr("opcua-internal", "127.0.0.1:14840")?;
        let user = args.get("opcua-user", "demo:voltrus-demo");
        let (name, password) = user
            .split_once(':')
            .ok_or_else(|| anyhow!("--opcua-user USER:PASS"))?;
        let inner = TcpListener::bind(internal)
            .await
            .with_context(|| format!("OPC UA on {internal}"))?;
        let cfg = opcua::Config {
            public_host: args.get("opcua-host", "demo-opcua.voltrus.id"),
            public_port: args
                .get("opcua-port", "4840")
                .parse()
                .context("--opcua-port")?,
            pki: pki.clone(),
            user: (name.to_owned(), password.to_owned()),
        };
        ua = Some(opcua::start(cfg, inner).await?);
        let outer = TcpListener::bind(public)
            .await
            .with_context(|| format!("OPC UA proxy on {public}"))?;
        let guard = Guard::new(
            "opcua",
            Limits {
                max_total: 40,
                max_per_ip: 3,
                max_new_per_minute: 20,
            },
        );
        guards.push(("opcua", guard.clone()));
        tracing::info!("OPC UA admission proxy on {public} -> {internal}");
        // A session may last up to an hour; the server's own timeouts end idle ones sooner.
        tokio::spawn(proxy(outer, internal, guard, Duration::from_secs(3600)));
    }

    // Line 2 (S7 and EtherNet/IP): read from the plant, served from our own read-only copies.
    let line = line::shared();
    let mut s7_server: Option<mt_s7::S7Server> = None;
    let mut enip_server: Option<Arc<mt_enip::EnipServerState>> = None;
    if enabled("s7") || enabled("enip") || enabled("fins") {
        tokio::spawn(line::run_poller(
            line::Sources {
                filler: args.addr("line-filler", "127.0.0.1:5102")?,
                packer: args.addr("line-packer", "127.0.0.1:5103")?,
                capper: args.addr("line-capper", "127.0.0.1:5144")?,
            },
            line.clone(),
        ));
    }
    if enabled("s7") {
        let public = args.addr("s7", "0.0.0.0:102")?;
        let internal = args.addr("s7-internal", "127.0.0.1:11102")?;
        s7_server = Some(s7::start(internal).await?);
        let outer = TcpListener::bind(public)
            .await
            .with_context(|| format!("S7 proxy on {public}"))?;
        let guard = Guard::new(
            "s7",
            Limits {
                max_total: 48,
                max_per_ip: 4,
                max_new_per_minute: 30,
            },
        );
        guards.push(("s7", guard.clone()));
        tracing::info!("S7 admission proxy on {public} -> {internal}");
        tokio::spawn(proxy(outer, internal, guard, Duration::from_secs(30 * 60)));
    }
    if enabled("enip") {
        let public = args.addr("enip", "0.0.0.0:44818")?;
        let internal = args.addr("enip-internal", "127.0.0.1:14818")?;
        let advertised: std::net::Ipv4Addr = args
            .get("enip-ip", "0.0.0.0")
            .parse()
            .context("--enip-ip")?;
        enip_server = Some(enip::start(internal).await?);
        let outer = TcpListener::bind(public)
            .await
            .with_context(|| format!("EtherNet/IP proxy on {public}"))?;
        let udp = tokio::net::UdpSocket::bind(public)
            .await
            .with_context(|| format!("EtherNet/IP UDP on {public}"))?;
        let guard = Guard::new(
            "enip",
            Limits {
                max_total: 48,
                max_per_ip: 4,
                max_new_per_minute: 30,
            },
        );
        guards.push(("enip", guard.clone()));
        tracing::info!("EtherNet/IP admission proxy on {public} -> {internal}, UDP ListIdentity");
        tokio::spawn(proxy(outer, internal, guard, Duration::from_secs(30 * 60)));
        tokio::spawn(enip::answer_list_identity(udp, advertised, public.port()));
    }

    // MC, FINS and BACnet: the labeller and the data hall from the plant's Modbus port, the capper
    // from the line 2 snapshot; each served from our own read-only copy.
    let sites = sites::shared();
    if enabled("mc") || enabled("bacnet") {
        tokio::spawn(sites::run_poller(
            args.addr("plant", "127.0.0.1:5030")?,
            sites.clone(),
        ));
    }
    let mut mc_server: Option<mt_melsec::McServer> = None;
    if enabled("mc") {
        let internal = args.addr("mc-internal", "127.0.0.1:15000")?;
        mc_server = Some(mc::start(internal).await?);
        let guard = Guard::new(
            "mc",
            Limits {
                max_total: 48,
                max_per_ip: 4,
                max_new_per_minute: 30,
            },
        );
        guards.push(("mc", guard.clone()));
        for public in args.get("mc", "0.0.0.0:5000,0.0.0.0:5007").split(',') {
            let public: SocketAddr = public.trim().parse().context("--mc")?;
            let outer = TcpListener::bind(public)
                .await
                .with_context(|| format!("MC proxy on {public}"))?;
            tracing::info!("MC (SLMP) admission proxy on {public} -> {internal}");
            tokio::spawn(proxy(
                outer,
                internal,
                guard.clone(),
                Duration::from_secs(30 * 60),
            ));
        }
    }
    let mut fins_server: Option<Arc<mt_fins::FinsServer>> = None;
    if enabled("fins") {
        let public = args.addr("fins", "0.0.0.0:9600")?;
        let internal = args.addr("fins-internal", "127.0.0.1:19600")?;
        let server = Arc::new(fins::start(internal).await?);
        let outer = TcpListener::bind(public)
            .await
            .with_context(|| format!("FINS/TCP proxy on {public}"))?;
        let udp = tokio::net::UdpSocket::bind(public)
            .await
            .with_context(|| format!("FINS/UDP on {public}"))?;
        let guard = Guard::new(
            "fins",
            Limits {
                max_total: 48,
                max_per_ip: 4,
                max_new_per_minute: 30,
            },
        );
        guards.push(("fins", guard.clone()));
        tracing::info!("FINS/TCP admission proxy on {public} -> {internal}, FINS/UDP");
        tokio::spawn(proxy(outer, internal, guard, Duration::from_secs(30 * 60)));
        tokio::spawn(fins::serve_udp(udp, server.clone()));
        fins_server = Some(server);
    }
    let mut bacnet_dev: Option<Arc<Mutex<mt_bacnet::Responder>>> = None;
    if enabled("bacnet") {
        let public = args.addr("bacnet", "0.0.0.0:47808")?;
        let udp = tokio::net::UdpSocket::bind(public)
            .await
            .with_context(|| format!("BACnet/IP on {public}"))?;
        let dev = Arc::new(Mutex::new(bacnet::responder(VERSION)?));
        tracing::info!("BACnet/IP device {} on {public}", bacnet::DEVICE_ID);
        tokio::spawn(bacnet::serve(udp, dev.clone()));
        bacnet_dev = Some(dev);
    }

    let feeder = match args.0.get("mqtt") {
        Some(addr) if enabled("mqtt") => {
            let addr: SocketAddr = addr.parse().context("--mqtt")?;
            let password = match args.0.get("mqtt-password-file") {
                Some(path) => std::fs::read_to_string(path)
                    .with_context(|| format!("reading {path}"))?
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_owned(),
                None => String::new(),
            };
            Some(mqtt::start(&mqtt::Config {
                host: addr.ip().to_string(),
                port: addr.port(),
                user: args.get("mqtt-user", "feeder"),
                password,
            }))
        }
        _ => None,
    };

    // One loop drives updates, sandbox resets, events and housekeeping.
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_reset_slot = plant::unix_secs() / reset_period;
    let mut last_fault: Option<bool> = None;
    let fault = plant::index_of("p101b_fault").expect("p101b_fault tag");
    let mut n: u64 = 0;
    loop {
        tick.tick().await;
        n += 1;
        if let Some(ua) = &ua {
            ua.update(&plant, reset_period);
        }
        let unix = plant::unix_secs() as u32;
        if let Some(server) = &s7_server {
            s7::update(server, &line, unix).await;
        }
        if let Some(state) = &enip_server {
            enip::update(state, &line, unix).await;
        }
        if let Some(server) = &mc_server {
            mc::update(server, &sites, unix);
        }
        if let Some(server) = &fins_server {
            fins::update(server, &line, unix);
        }
        if let Some(dev) = &bacnet_dev {
            bacnet::update(dev, &sites);
        }
        if let Some(f) = &feeder
            && n % 2 == 0
        {
            f.publish(&plant, reset_period);
        }
        let slot = plant::unix_secs() / reset_period;
        if slot != last_reset_slot {
            last_reset_slot = slot;
            sandbox.lock().unwrap().reset();
            if let Some(ua) = &ua {
                ua.reset_sandbox();
            }
            tracing::debug!("sandbox reset");
        }
        let tripped = plant.read().unwrap().values[fault] >= 0.5;
        if last_fault.is_some_and(|was| was != tripped) {
            let (message, severity) = if tripped {
                ("Intake pump P-101B tripped; standby pump takes over", 700)
            } else {
                ("Intake pump P-101B trip cleared", 300)
            };
            if let Some(ua) = &ua {
                ua.raise("WTP.p101b_fault", "P-101B", message, severity);
            }
            if let Some(f) = &feeder {
                f.event("p101b_fault", message, severity, tripped);
            }
        }
        last_fault = Some(tripped);
        if n % 60 == 0 {
            for (_, g) in &guards {
                g.sweep();
            }
        }
        if n % 600 == 0 {
            let open: Vec<String> = guards
                .iter()
                .map(|(name, g)| format!("{name}={}", g.open()))
                .collect();
            tracing::info!("open connections: {}", open.join(" "));
            clean_pki(&pki);
        }
    }
}

/// Forward admitted public connections to a loopback server, each for at most `lifetime`.
async fn proxy(listener: TcpListener, target: SocketAddr, guard: Arc<Guard>, lifetime: Duration) {
    loop {
        let (mut client, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!("accept on {target}: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Some(permit) = guard.admit(peer.ip()) else {
            drop(client);
            continue;
        };
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(Ok(mut server)) =
                tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(target)).await
            else {
                return;
            };
            let _ = client.set_nodelay(true);
            let _ = server.set_nodelay(true);
            let _ = tokio::time::timeout(
                lifetime,
                tokio::io::copy_bidirectional(&mut client, &mut server),
            )
            .await;
        });
    }
}

/// Client certificates the server stored (it trusts any): drop those older than an hour, all of
/// them past 300 files, so the folders stay small.
fn clean_pki(pki: &std::path::Path) {
    for dir in ["trusted", "rejected"] {
        let Ok(entries) = std::fs::read_dir(pki.join(dir)) else {
            continue;
        };
        let files: Vec<_> = entries.flatten().filter(|e| e.path().is_file()).collect();
        let many = files.len() > 300;
        for entry in files {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .map(|t| {
                    SystemTime::now().duration_since(t).unwrap_or_default()
                        > Duration::from_secs(3600)
                })
                .unwrap_or(true);
            if many || old {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}
