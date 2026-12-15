//! The command line.

use clap::{Args, Parser, Subcommand};

use crate::output::Format;

#[derive(Debug, Parser)]
#[command(
    name = "voltrus",
    version,
    about = "Voltrus Tools from the command line: read, watch, scan and simulate industrial devices, \
             and serve them to AI agents over MCP.",
    after_help = "Addresses are 0-based protocol addresses (HR 0 is 40001). \
                  Docs: https://voltrus.id/tools/cli"
)]
pub struct Cli {
    /// Output: table (default on a terminal), json, ndjson or csv (defaults to json when piped).
    #[arg(long, short = 'o', global = true, value_enum)]
    pub format: Option<Format>,
    /// How long to wait for a device to answer, in milliseconds.
    #[arg(long, global = true, default_value_t = 5000)]
    pub timeout: u64,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Read points from a device once, a few times, or until Ctrl-C.
    #[command(subcommand)]
    Read(Read),
    /// Browse a server's address space (OPC UA).
    #[command(subcommand)]
    Browse(Browse),
    /// Print messages as they arrive (MQTT).
    #[command(subcommand)]
    Subscribe(Subscribe),
    /// Find devices on the network: BACnet Who-Is, EtherNet/IP ListIdentity.
    #[command(subcommand)]
    Scan(Scan),
    /// Run a simulator on this computer until Ctrl-C.
    #[command(subcommand)]
    Sim(Sim),
    /// The connections saved in Voltrus Tools (read only).
    #[command(subcommand)]
    Connections(Connections),
    /// Write one value to a device. Prints what it will send; sends only with --yes.
    #[command(subcommand)]
    Write(Write),
    /// What this computer's Voltrus Tools licence allows.
    #[command(alias = "license")]
    Licence,
    /// Serve the read tools to an AI agent over MCP (stdio, or HTTP on this computer).
    Mcp(McpArgs),
    /// OPC UA tools: export a server's address-space inventory.
    #[command(subcommand)]
    Opcua(Opcua),
    /// Start the demo line on this computer (Modbus TCP, OPC UA, MQTT and S7 simulators on
    /// 127.0.0.1) and print its watch list until Ctrl-C. Free in every licence.
    Demo(DemoArgs),
    /// Electrical drawings: the PLC I/O list they give, and how it drifts from the PLC's tags.
    #[command(subcommand)]
    Drawings(Drawings),
}

#[derive(Debug, Subcommand)]
pub enum Drawings {
    /// The PLC I/O points of drawing exports: EPLAN PLC data or assignment list (CSV, text, SDF,
    /// AutomationML), AutoCAD Electrical PLC I/O spreadsheet or report (CSV, XLSX, XLS) or
    /// drawings (DWG, DXF; several sheets at once), QElectroTech projects (.qet), Siemens PLC tag
    /// tables (XML, XLSX or CSV export). Free in every licence.
    /// Example: voltrus drawings read Lab.qet --format csv
    Read {
        /// The files (several AutoCAD drawings are read together).
        #[arg(required = true, value_name = "FILE")]
        files: Vec<std::path::PathBuf>,
    },
    /// Compare drawing exports with the PLC's tags in a tag table file (a Siemens PLC tag table
    /// as XML, XLSX or CSV export, or any list `read` takes): matched by address, then by name.
    /// Exit code 4 when they differ. Example: voltrus drawings drift Lab.qet --plc PLCTags.xlsx
    Drift {
        #[arg(required = true, value_name = "FILE")]
        files: Vec<std::path::PathBuf>,
        /// The PLC's tag table.
        #[arg(long, value_name = "FILE")]
        plc: std::path::PathBuf,
        /// Only the rows that differ.
        #[arg(long)]
        differences: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum Opcua {
    /// Browse the whole address space from the Objects folder (Browse and Read only, never a
    /// write or a subscription) and save one row per node: node id as ns= and nsu=, browse path,
    /// names, node class, data type, reference type, access level and namespace URI. Free in
    /// every licence. Example: voltrus opcua inventory opc.tcp://10.0.0.5:4840 -o plant.csv
    #[command(
        after_help = "Here -o is the file to write (elsewhere it is the output format). \
                            --format csv|json picks the file's format; without it the file's \
                            extension decides (.json is JSON, anything else CSV). \
                            Docs: https://voltrus.id/tools/cli"
    )]
    Inventory(InventoryArgs),
}

#[derive(Debug, Args, Clone)]
pub struct InventoryArgs {
    #[command(flatten)]
    pub server: OpcuaArgs,
    /// The file to write (-o works too).
    #[arg(long = "output", value_name = "FILE")]
    pub output: std::path::PathBuf,
    /// Levels below the root to walk.
    #[arg(long, default_value_t = vt_engine::opcua::inventory::DEFAULT_MAX_DEPTH)]
    pub max_depth: u32,
    /// Nodes at most; the file says when the limit cut the walk short.
    #[arg(long, default_value_t = vt_engine::opcua::inventory::DEFAULT_MAX_NODES)]
    pub max_nodes: u32,
    /// Start here instead of the Objects folder: a node id, an nsu= id or a browse path.
    #[arg(long)]
    pub root: Option<String>,
    /// Print nothing while it walks.
    #[arg(long, short = 'q')]
    pub quiet: bool,
}

/// `-o FILE` after `voltrus opcua inventory` names the file to write, as the command's usage
/// shows; everywhere else `-o` is the global output format. Rewrites the arguments so the parser
/// sees `--output FILE` there.
pub fn with_inventory_output(args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let words: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let Some(at) = words
        .windows(2)
        .position(|pair| pair[0] == "opcua" && pair[1] == "inventory")
    else {
        return args;
    };
    let mut out: Vec<std::ffi::OsString> = Vec::with_capacity(args.len());
    let mut iter = args.into_iter().enumerate();
    while let Some((index, arg)) = iter.next() {
        if index <= at + 1 {
            out.push(arg);
            continue;
        }
        match arg.to_str() {
            Some("--") => {
                out.push(arg);
                out.extend(iter.by_ref().map(|(_, rest)| rest));
            }
            Some("-o") => out.push("--output".into()),
            Some(short) if short.starts_with("-o") && short.len() > 2 => {
                let value = short[2..].trim_start_matches('=');
                out.push(format!("--output={value}").into());
            }
            _ => out.push(arg),
        }
    }
    out
}

#[derive(Debug, Args, Clone)]
pub struct DemoArgs {
    /// A register page's point list (modbus-point-list.csv) for the Modbus PLC, instead of the
    /// built-in line 3 PLC: its registers are simulated, read and watched.
    #[arg(long)]
    pub points: Option<std::path::PathBuf>,
    /// Stop after this many seconds (default: at Ctrl-C).
    #[arg(long)]
    pub seconds: Option<u64>,
    /// Seconds without an update before a row shows as stale.
    #[arg(long, default_value_t = 30)]
    pub stale: u64,
    /// Milliseconds between watch list prints.
    #[arg(long, default_value_t = 1000)]
    pub refresh: u64,
    /// Stop as soon as every watched point has a good value (a quick check that the demo runs).
    #[arg(long)]
    pub until_live: bool,
    /// Leave out the S7 simulator.
    #[arg(long)]
    pub no_s7: bool,
    /// When it stops, save the watch list there: .csv for CSV, anything else as an HTML report.
    #[arg(long)]
    pub report: Option<std::path::PathBuf>,
    /// Seconds after the start when the scripted fault fires: the MQTT gateway stops publishing
    /// one topic while everything else keeps flowing, so its watch list row goes stale.
    #[arg(long, value_name = "SECS", default_value_t = vt_app_core::demo::FAULT_AFTER_S)]
    pub fault_after: u64,
    /// Run without the scripted fault: every watched point keeps updating.
    #[arg(long, conflicts_with = "fault_after")]
    pub no_fault: bool,
}

/// How many times to read.
#[derive(Debug, Args, Clone, Copy)]
pub struct Repeat {
    /// Read this many times.
    #[arg(long, short = 'n', default_value_t = 1, conflicts_with = "watch")]
    pub samples: u32,
    /// Keep reading until Ctrl-C.
    #[arg(long, short = 'w')]
    pub watch: bool,
    /// Milliseconds between reads.
    #[arg(long, short = 'i', default_value_t = 1000)]
    pub interval: u64,
}

impl Repeat {
    /// `None`: until Ctrl-C.
    pub fn count(self) -> Option<u32> {
        (!self.watch).then_some(self.samples.max(1))
    }
}

/// Modbus registers to read: any mix of areas.
#[derive(Debug, Args, Clone)]
pub struct ModbusArgs {
    /// tcp://host[:502], host[:port], or rtu://PORT?baud=9600&parity=N&stop=1.
    pub target: String,
    /// Unit (slave) id.
    #[arg(long, short = 'u', default_value_t = 1, alias = "slave")]
    pub unit: u8,
    /// Holding registers: 3000, 3000..3010 (end excluded), 3000..=3009, 3000+5 (five values).
    #[arg(long = "hr")]
    pub holding: Vec<String>,
    /// Input registers, as --hr.
    #[arg(long = "ir")]
    pub input: Vec<String>,
    /// Coils, as --hr.
    #[arg(long = "coil")]
    pub coil: Vec<String>,
    /// Discrete inputs, as --hr.
    #[arg(long = "di")]
    pub discrete: Vec<String>,
    /// Register type: u16, i16, u32, i32, u64, i64, f32 or f64.
    #[arg(long = "type", short = 't', default_value = "u16")]
    pub data_type: String,
    /// Word order of 32- and 64-bit values: abcd, cdab, badc or dcba.
    #[arg(long, default_value = "abcd")]
    pub order: String,
    /// Multiply register values by this (e.g. 0.1).
    #[arg(long, default_value_t = 1.0)]
    pub scale: f64,
}

#[derive(Debug, Args, Clone)]
pub struct OpcuaArgs {
    /// opc.tcp://host:4840/path
    pub endpoint: String,
    /// Sign in as this user (anonymous otherwise).
    #[arg(long)]
    pub user: Option<String>,
    /// The environment variable holding the user's password.
    #[arg(long, default_value = "VOLTRUS_PASSWORD")]
    pub password_env: String,
    /// Security policy: None, Basic256Sha256, Aes128Sha256RsaOaep, Aes256Sha256RsaPss.
    #[arg(long, default_value = "None")]
    pub policy: String,
    /// Security mode: None, Sign or SignAndEncrypt.
    #[arg(long, default_value = "None")]
    pub mode: String,
}

#[derive(Debug, Args, Clone)]
pub struct S7Args {
    /// host[:102]
    pub host: String,
    #[arg(long, default_value_t = 0)]
    pub rack: u8,
    /// S7-300: 2; S7-1200/1500: 1.
    #[arg(long, default_value_t = 1)]
    pub slot: u8,
}

#[derive(Debug, Subcommand)]
pub enum Read {
    /// Modbus TCP or RTU registers and bits.
    Modbus {
        #[command(flatten)]
        modbus: ModbusArgs,
        #[command(flatten)]
        repeat: Repeat,
    },
    /// OPC UA variables.
    Opcua {
        #[command(flatten)]
        server: OpcuaArgs,
        /// A variable's node id, e.g. "ns=2;s=Plant.Temperature" (repeat for more).
        #[arg(long, required = true)]
        node: Vec<String>,
        #[command(flatten)]
        repeat: Repeat,
    },
    /// Siemens S7 tags.
    S7 {
        #[command(flatten)]
        plc: S7Args,
        /// DB1.DBD0, MW20:int, I0.3 (repeat for more; the type after : is optional).
        #[arg(long, required = true)]
        tag: Vec<String>,
        #[command(flatten)]
        repeat: Repeat,
    },
    /// A connection saved in Voltrus Tools, by name or id: all its points.
    Connection {
        /// Its name or id (`voltrus connections list`).
        name: String,
        /// Only these points, by name or address (repeat for more).
        #[arg(long)]
        point: Vec<String>,
        #[command(flatten)]
        repeat: Repeat,
    },
}

#[derive(Debug, Subcommand)]
pub enum Browse {
    /// One level of an OPC UA server's address space.
    Opcua {
        #[command(flatten)]
        server: OpcuaArgs,
        /// The node to list the children of.
        #[arg(long, default_value = "Objects")]
        node: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum Subscribe {
    /// MQTT messages.
    Mqtt {
        /// host[:1883], mqtt://host:port or mqtts://host:port.
        broker: String,
        /// Topic filter (repeat for more).
        #[arg(long, short = 't', default_value = "#")]
        topic: Vec<String>,
        /// Stop after this many messages (Ctrl-C otherwise).
        #[arg(long, short = 'c')]
        count: Option<u32>,
        #[arg(long)]
        user: Option<String>,
        /// The environment variable holding the password.
        #[arg(long, default_value = "VOLTRUS_PASSWORD")]
        password_env: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum Scan {
    /// BACnet/IP devices (Who-Is).
    Bacnet {
        #[command(flatten)]
        scan: ScanArgs,
    },
    /// EtherNet/IP devices (ListIdentity).
    Enip {
        #[command(flatten)]
        scan: ScanArgs,
    },
}

#[derive(Debug, Args, Clone)]
pub struct ScanArgs {
    /// Also ask this host:port directly (repeat; devices behind routers or on this computer).
    #[arg(long)]
    pub target: Vec<String>,
    /// Broadcast to this UDP port (BACnet 47808, EtherNet/IP 44818 by default).
    #[arg(long)]
    pub port: Option<u16>,
    /// Ask only the --target addresses.
    #[arg(long)]
    pub no_broadcast: bool,
    /// How long to collect answers, in milliseconds.
    #[arg(long, default_value_t = 3000)]
    pub wait: u64,
}

#[derive(Debug, Subcommand)]
pub enum Sim {
    /// The simulators' device templates.
    List,
    /// A Modbus TCP device.
    Modbus {
        /// A template id (`voltrus sim list`); a plain register image without one.
        #[arg(long)]
        template: Option<String>,
        #[arg(long, default_value_t = 5020)]
        port: u16,
        /// 127.0.0.1 for this computer only; 0.0.0.0 for the network.
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        #[arg(long, short = 'u', default_value_t = 1)]
        unit: u8,
        /// Registers in a plain image.
        #[arg(long, default_value_t = 200)]
        registers: u16,
    },
    /// An OPC UA server with a simulated plant.
    Opcua {
        #[arg(long, default_value_t = 4840)]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
    },
    /// An MQTT broker publishing a simulated device.
    Mqtt {
        #[arg(long, default_value_t = 1883)]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        /// A Modbus template the broker publishes; "none" for only the broker.
        #[arg(long, default_value = "sma-inverter")]
        template: String,
        #[arg(long, default_value = "plant/inverter")]
        prefix: String,
    },
    /// A Siemens S7 CPU.
    S7 {
        /// A template id (`voltrus sim list`).
        #[arg(long)]
        template: Option<String>,
        #[arg(long, default_value_t = 1102)]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum Connections {
    /// Every saved connection: id, name, protocol, address.
    List,
}

#[derive(Debug, Subcommand)]
pub enum Write {
    /// One point of a connection saved in Voltrus Tools, by name or address.
    /// Connects first to show the point and its current value.
    Connection {
        /// Its name or id (`voltrus connections list`).
        name: String,
        /// The point's name or address, as `voltrus read connection` shows it.
        #[arg(long)]
        point: String,
        /// The value (a number; OPC UA takes text for its data type).
        #[arg(long, allow_hyphen_values = true)]
        value: String,
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// One holding register value (of --type) or one coil.
    Modbus {
        /// tcp://host[:502], host[:port], or rtu://PORT?baud=9600.
        target: String,
        #[arg(long, short = 'u', default_value_t = 1, alias = "slave")]
        unit: u8,
        /// The holding register's address.
        #[arg(long = "hr", conflicts_with = "coil", required_unless_present = "coil")]
        holding: Option<u16>,
        /// The coil's address (value 0 or 1).
        #[arg(long)]
        coil: Option<u16>,
        #[arg(long = "type", short = 't', default_value = "u16")]
        data_type: String,
        #[arg(long, default_value = "abcd")]
        order: String,
        /// The value to write.
        #[arg(long, allow_negative_numbers = true)]
        value: f64,
        /// Send it. Without --yes nothing is sent.
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// One OPC UA variable, typed as text for its data type.
    Opcua {
        #[command(flatten)]
        server: OpcuaArgs,
        #[arg(long)]
        node: String,
        #[arg(long, allow_hyphen_values = true)]
        value: String,
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// One Siemens S7 tag.
    S7 {
        #[command(flatten)]
        plc: S7Args,
        /// DB1.DBD0, MW20:int, Q0.1 ...
        #[arg(long)]
        tag: String,
        #[arg(long, allow_negative_numbers = true)]
        value: f64,
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Debug, Args, Clone, Default)]
pub struct McpArgs {
    /// Serve streamable HTTP on this address (loopback only, e.g. 127.0.0.1:8765) instead of stdio.
    #[arg(long)]
    pub http: Option<String>,
    /// Also let the agent read this host:port, which isn't a saved connection (repeat).
    #[arg(long)]
    pub allow: Vec<String>,
    /// Let the agent scan the network (BACnet, EtherNet/IP); otherwise it gets the command to run.
    #[arg(long)]
    pub allow_scan: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(line: &str) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(line.split_whitespace())
    }

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    fn parse_inventory(line: &str) -> Result<Cli, clap::Error> {
        let args = line
            .split_whitespace()
            .map(std::ffi::OsString::from)
            .collect();
        Cli::try_parse_from(with_inventory_output(args))
    }

    #[test]
    fn inventory_takes_dash_o_as_its_file() {
        let cli = parse_inventory(
            "voltrus opcua inventory opc.tcp://10.0.0.5:4840 -o plant.csv --max-depth 4 --root /2:Plant",
        )
        .unwrap();
        let Command::Opcua(Opcua::Inventory(args)) = cli.command else {
            panic!("{:?}", cli.command)
        };
        assert_eq!(args.output, std::path::PathBuf::from("plant.csv"));
        assert_eq!(args.max_depth, 4);
        assert_eq!(args.max_nodes, 50_000);
        assert_eq!(args.root.as_deref(), Some("/2:Plant"));
        assert_eq!(args.server.endpoint, "opc.tcp://10.0.0.5:4840");
        assert!(cli.format.is_none());

        // --format still picks the file's format; -oFILE and --output work too.
        let cli = parse_inventory(
            "voltrus opcua inventory opc.tcp://h:4840 -oplant.data --format json --user op --policy Basic256Sha256 --mode SignAndEncrypt",
        )
        .unwrap();
        assert_eq!(cli.format, Some(Format::Json));
        let Command::Opcua(Opcua::Inventory(args)) = cli.command else {
            panic!()
        };
        assert_eq!(args.output, std::path::PathBuf::from("plant.data"));
        assert_eq!(args.server.user.as_deref(), Some("op"));
        assert_eq!(args.server.policy, "Basic256Sha256");
        assert!(
            parse_inventory("voltrus opcua inventory opc.tcp://h:4840 --output a.json").is_ok()
        );
        // The file is required.
        assert!(parse_inventory("voltrus opcua inventory opc.tcp://h:4840").is_err());
        // Elsewhere -o is still the output format.
        assert!(parse_inventory("voltrus -o json browse opcua opc.tcp://h:4840").is_ok());
    }

    #[test]
    fn reads_a_modbus_float_range() {
        let cli = parse(
            "voltrus read modbus tcp://10.0.0.5:502 --unit 1 --hr 3000..3010 --type f32 --order abcd",
        )
        .unwrap();
        let Command::Read(Read::Modbus { modbus, repeat }) = cli.command else {
            panic!("not a Modbus read");
        };
        assert_eq!(modbus.target, "tcp://10.0.0.5:502");
        assert_eq!(modbus.holding, ["3000..3010"]);
        assert_eq!(modbus.data_type, "f32");
        assert_eq!(repeat.count(), Some(1));
        assert_eq!(cli.timeout, 5000);
    }

    #[test]
    fn format_and_watch_go_anywhere() {
        let cli = parse("voltrus read modbus host --hr 0 --watch -o csv").unwrap();
        assert_eq!(cli.format, Some(Format::Csv));
        let Command::Read(Read::Modbus { repeat, .. }) = cli.command else {
            panic!();
        };
        assert_eq!(repeat.count(), None);
        assert!(parse("voltrus read modbus host --hr 0 --watch --samples 3").is_err());
    }

    #[test]
    fn writes_need_a_value_and_one_target() {
        let cli = parse("voltrus write modbus host --hr 200 --type f32 --value -55.5").unwrap();
        let Command::Write(Write::Modbus { value, yes, .. }) = cli.command else {
            panic!();
        };
        assert!((value + 55.5).abs() < f64::EPSILON);
        assert!(!yes);
        assert!(parse("voltrus write modbus host --value 1").is_err());
        assert!(parse("voltrus write modbus host --hr 1 --coil 2 --value 1").is_err());
        assert!(parse("voltrus write modbus host --hr 1").is_err());
    }

    #[test]
    fn opcua_reads_need_a_node() {
        assert!(parse("voltrus read opcua opc.tcp://h:4840").is_err());
        let cli =
            parse("voltrus read opcua opc.tcp://h:4840 --node ns=2;s=A --node i=2258").unwrap();
        let Command::Read(Read::Opcua { node, .. }) = cli.command else {
            panic!();
        };
        assert_eq!(node, ["ns=2;s=A", "i=2258"]);
    }

    #[test]
    fn mcp_takes_an_allowlist() {
        let cli = parse("voltrus mcp --allow 10.0.0.5:502 --allow plc:102 --allow-scan").unwrap();
        let Command::Mcp(mcp) = cli.command else {
            panic!();
        };
        assert_eq!(mcp.allow, ["10.0.0.5:502", "plc:102"]);
        assert!(mcp.allow_scan);
        assert!(mcp.http.is_none());
    }
}
