//! Voltrus public test servers: Modbus TCP, OPC UA and an MQTT feeder, all showing the live
//! Voltrus demo plant (read-only) plus a sandbox anyone may write that resets on a timer, and S7
//! and EtherNet/IP endpoints showing the plant's packaging line (read-only, no sandbox), MC (SLMP)
//! and FINS endpoints showing the line's Mitsubishi labeller and Omron capper, and a BACnet/IP
//! device showing the data hall (chiller, CRAC/AHU, racks), all read-only. DNP3 and IEC 60870-5-104
//! stations show the plant's intake substation, an MTConnect agent a machining centre, and a
//! Sparkplug B edge node on the MQTT broker publishes the plant. A HART-IP gateway serves four
//! field devices and an IEC 61850 (MMS) server the substation; the OPC UA server also has Alarms &
//! Conditions and Historical Access.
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
//!   --dnp3 ADDR               public DNP3 TCP listener (proxy)  [0.0.0.0:20000]
//!   --dnp3-internal ADDR      loopback DNP3 outstation          [127.0.0.1:12000]
//!   --iec104 ADDR             public IEC 104 listener (proxy)   [0.0.0.0:2404]
//!   --iec104-internal ADDR    loopback IEC 104 station          [127.0.0.1:12404]
//!   --mtconnect ADDR          public MTConnect HTTP (proxy)     [0.0.0.0:5050]
//!   --mtconnect-internal ADDR loopback MTConnect agent          [127.0.0.1:15050]
//!   --sparkplug-bdseq FILE    Sparkplug bdSeq file (with --mqtt) [sparkplug.bdseq]
//!   --hart ADDR               public HART-IP, TCP and UDP       [0.0.0.0:5094]
//!   --iec61850 ADDR           public IEC 61850 MMS (proxy)      [0.0.0.0:10102]
//!   --iec61850-internal ADDR  loopback IEC 61850 server         [127.0.0.1:11850]
//!   --disable LIST            comma list of modbus,opcua,mqtt,s7,enip,mc,fins,bacnet,dnp3,
//!                             iec104,mtconnect,sparkplug,hart,iec61850 to skip

mod bacnet;
mod dnp3;
mod enip;
mod fins;
mod guard;
mod hart;
mod iec104;
mod iec61850;
mod line;
mod mc;
mod modbus;
mod mqtt;
mod mtconnect;
mod opcua;
mod opcua_ac;
mod plant;
mod s7;
mod sites;
mod sparkplug;
mod utility;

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

    // DNP3, IEC 104 and IEC 61850: the intake substation, one model for all.
    let substation = utility::shared();
    if enabled("dnp3") || enabled("iec104") || enabled("iec61850") || enabled("hart") {
        tokio::spawn(utility::run(plant.clone(), substation.clone()));
    }
    // Requests to these stations are small; answers (an integrity poll, a GI) a few KB.
    let station_budget = Throttle {
        up: (2048.0, 8192.0),
        down: (32768.0, 65536.0),
    };
    let mut dnp3_state: Option<dnp3::State> = None;
    if enabled("dnp3") {
        let public = args.addr("dnp3", "0.0.0.0:20000")?;
        let internal = args.addr("dnp3-internal", "127.0.0.1:12000")?;
        dnp3_state = Some(dnp3::start(internal).await?);
        let outer = TcpListener::bind(public)
            .await
            .with_context(|| format!("DNP3 proxy on {public}"))?;
        let guard = Guard::new(
            "dnp3",
            Limits {
                max_total: 48,
                max_per_ip: 4,
                max_new_per_minute: 30,
            },
        );
        guards.push(("dnp3", guard.clone()));
        tracing::info!("DNP3 admission proxy on {public} -> {internal}");
        tokio::spawn(proxy_throttled(
            outer,
            internal,
            guard,
            Duration::from_secs(30 * 60),
            Some(station_budget),
        ));
    }
    let mut iec104_station: Option<iec104::Station> = None;
    if enabled("iec104") {
        let public = args.addr("iec104", "0.0.0.0:2404")?;
        let internal = args.addr("iec104-internal", "127.0.0.1:12404")?;
        iec104_station = Some(iec104::start(internal).await?);
        let outer = TcpListener::bind(public)
            .await
            .with_context(|| format!("IEC 104 proxy on {public}"))?;
        let guard = Guard::new(
            "iec104",
            Limits {
                max_total: 48,
                max_per_ip: 4,
                max_new_per_minute: 30,
            },
        );
        guards.push(("iec104", guard.clone()));
        tracing::info!("IEC 104 admission proxy on {public} -> {internal}");
        tokio::spawn(proxy_throttled(
            outer,
            internal,
            guard,
            Duration::from_secs(30 * 60),
            Some(station_budget),
        ));
    }
    let mut _mtconnect_agent: Option<mt_mtconnect::AgentSimulator> = None;
    if enabled("mtconnect") {
        let public = args.addr("mtconnect", "0.0.0.0:5050")?;
        let internal = args.addr("mtconnect-internal", "127.0.0.1:15050")?;
        _mtconnect_agent = Some(mtconnect::start(internal).await?);
        let outer = TcpListener::bind(public)
            .await
            .with_context(|| format!("MTConnect proxy on {public}"))?;
        let guard = Guard::new(
            "mtconnect",
            Limits {
                max_total: 64,
                max_per_ip: 4,
                max_new_per_minute: 60,
            },
        );
        guards.push(("mtconnect", guard.clone()));
        tracing::info!("MTConnect admission proxy on {public} -> {internal}");
        // HTTP requests are tiny; a /probe is ~6 KB, a full /sample ~25 KB.
        tokio::spawn(proxy_throttled(
            outer,
            internal,
            guard,
            Duration::from_secs(30 * 60),
            Some(Throttle {
                up: (4096.0, 16384.0),
                down: (65536.0, 131072.0),
            }),
        ));
    }

    let mut hart_server: Option<Arc<hart::Hart>> = None;
    if enabled("hart") {
        let public = args.addr("hart", "0.0.0.0:5094")?;
        let listener = TcpListener::bind(public)
            .await
            .with_context(|| format!("HART-IP TCP on {public}"))?;
        let udp = tokio::net::UdpSocket::bind(public)
            .await
            .with_context(|| format!("HART-IP UDP on {public}"))?;
        let guard = Guard::new(
            "hart",
            Limits {
                max_total: 48,
                max_per_ip: 4,
                max_new_per_minute: 30,
            },
        );
        guards.push(("hart", guard.clone()));
        let server = hart::Hart::new(plant.clone(), substation.clone());
        tracing::info!("{}", hart::describe(public));
        tokio::spawn(hart::serve_tcp(listener, guard, server.clone()));
        tokio::spawn(hart::serve_udp(udp, server.clone()));
        hart_server = Some(server);
    }
    let mut iec61850_server: Option<Arc<iec61850::Iec61850>> = None;
    if enabled("iec61850") {
        let public = args.addr("iec61850", "0.0.0.0:10102")?;
        let internal = args.addr("iec61850-internal", "127.0.0.1:11850")?;
        iec61850_server = Some(iec61850::start(internal, VERSION).await?);
        let outer = TcpListener::bind(public)
            .await
            .with_context(|| format!("IEC 61850 proxy on {public}"))?;
        let guard = Guard::new(
            "iec61850",
            Limits {
                max_total: 24,
                max_per_ip: 3,
                max_new_per_minute: 20,
            },
        );
        guards.push(("iec61850", guard.clone()));
        tracing::info!("IEC 61850 MMS admission proxy on {public} -> {internal}");
        // Requests are small; the model directory and type descriptions a client reads at
        // connect are tens of KB.
        tokio::spawn(proxy_throttled(
            outer,
            internal,
            guard,
            Duration::from_secs(30 * 60),
            Some(Throttle {
                up: (4096.0, 16384.0),
                down: (65536.0, 262_144.0),
            }),
        ));
    }

    let mqtt_password = match args.0.get("mqtt-password-file") {
        Some(path) => std::fs::read_to_string(path)
            .with_context(|| format!("reading {path}"))?
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_owned(),
        None => String::new(),
    };
    if let Some(addr) = args.0.get("mqtt")
        && enabled("sparkplug")
    {
        let addr: SocketAddr = addr.parse().context("--mqtt")?;
        sparkplug::start(
            sparkplug::Config {
                host: addr.ip().to_string(),
                port: addr.port(),
                user: args.get("mqtt-user", "feeder"),
                password: mqtt_password.clone(),
                bd_seq_path: PathBuf::from(args.get("sparkplug-bdseq", "sparkplug.bdseq")),
                reset_period,
                version: VERSION,
            },
            plant.clone(),
        );
    }

    let feeder = match args.0.get("mqtt") {
        Some(addr) if enabled("mqtt") => {
            let addr: SocketAddr = addr.parse().context("--mqtt")?;
            Some(mqtt::start(&mqtt::Config {
                host: addr.ip().to_string(),
                port: addr.port(),
                user: args.get("mqtt-user", "feeder"),
                password: mqtt_password,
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
        if let Some(state) = &dnp3_state {
            dnp3::update(state, &substation);
        }
        if let Some(station) = &iec104_station {
            iec104::update(station, &substation);
        }
        if let Some(ied) = &iec61850_server {
            ied.update(&substation);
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
            if let Some(state) = &dnp3_state {
                dnp3::reset_outputs(state);
            }
            if let Some(station) = &iec104_station {
                iec104::reset_sandbox(station);
            }
            if let Some(h) = &hart_server {
                h.reset_sandbox();
            }
            if let Some(ied) = &iec61850_server {
                ied.reset_sandbox();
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

/// Byte budgets of one proxied connection, (bytes per second, burst), each way: `up` from the
/// client, `down` to it. A connection over budget is slowed, not cut.
#[derive(Clone, Copy)]
struct Throttle {
    up: (f64, f64),
    down: (f64, f64),
}

/// Copy `from` to `to` within a byte budget.
async fn throttled_copy<R, W>(
    mut from: R,
    mut to: W,
    (rate, burst): (f64, f64),
) -> std::io::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = vec![0u8; 4096];
    let mut tokens = burst;
    let mut last = std::time::Instant::now();
    loop {
        let n = from.read(&mut buf).await?;
        if n == 0 {
            let _ = to.shutdown().await;
            return Ok(());
        }
        let now = std::time::Instant::now();
        tokens = (tokens + now.duration_since(last).as_secs_f64() * rate).min(burst);
        last = now;
        tokens -= n as f64;
        if tokens < 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(-tokens / rate)).await;
        }
        to.write_all(&buf[..n]).await?;
    }
}

/// Forward admitted public connections to a loopback server, each for at most `lifetime`.
async fn proxy(listener: TcpListener, target: SocketAddr, guard: Arc<Guard>, lifetime: Duration) {
    proxy_throttled(listener, target, guard, lifetime, None).await
}

/// [`proxy`], with byte budgets per connection when `throttle` is given.
async fn proxy_throttled(
    listener: TcpListener,
    target: SocketAddr,
    guard: Arc<Guard>,
    lifetime: Duration,
    throttle: Option<Throttle>,
) {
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
            match throttle {
                None => {
                    let _ = tokio::time::timeout(
                        lifetime,
                        tokio::io::copy_bidirectional(&mut client, &mut server),
                    )
                    .await;
                }
                Some(t) => {
                    let (cr, cw) = client.split();
                    let (sr, sw) = server.split();
                    // Either direction ending closes the connection.
                    let _ = tokio::time::timeout(lifetime, async {
                        tokio::select! {
                            _ = throttled_copy(cr, sw, t.up) => {}
                            _ = throttled_copy(sr, cw, t.down) => {}
                        }
                    })
                    .await;
                }
            }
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
