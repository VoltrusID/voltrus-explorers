//! The UI-free half of the spike, shared by the GPUI and the Rune app so that only the UI layer
//! differs: an OPC UA session over `mt-opcua` on its own tokio runtime, the table of monitored
//! values it fills, the browse tree, the stage palette and a few launch options.
//!
//! The UI thread sends [`Command`]s and reads [`Shared`] under its lock. The session thread calls
//! the `wake` callback the UI gave [`Core::start`] whenever something visible changed; each UI
//! turns that into a repaint in its own way.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use mt_opcua::{
    BrowseChild, MonitoredItemDef, NotificationSink, NotificationValue, OpcUaConfig,
    OpcUaProtocolClient, SubscriptionConfig,
};

pub mod metrics;
pub mod palette;

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// The node the browse tree starts from.
pub const ROOT: &str = "Objects";

#[derive(Debug, Clone)]
pub enum Command {
    Connect(String),
    Disconnect,
    /// Read the children of a node into [`Shared::children`].
    Browse(String),
    /// Monitor every variable directly under a node.
    MonitorChildren(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Idle,
    Connecting,
    Connected,
    Failed(String),
}

/// One monitored value.
#[derive(Debug, Clone)]
pub struct Row {
    pub node_id: String,
    pub name: String,
    pub value: String,
    pub good: bool,
    pub status: String,
    pub source_ts: u64,
    pub updates: u32,
}

/// A visible line of the browse tree.
#[derive(Debug, Clone)]
pub struct TreeLine {
    pub node_id: String,
    pub name: String,
    pub depth: usize,
    pub is_variable: bool,
    pub expanded: bool,
    pub loading: bool,
}

/// Everything the UI draws, behind one lock.
#[derive(Default)]
pub struct Shared {
    pub link: Option<Link>,
    pub rows: Vec<Row>,
    index: HashMap<String, usize>,
    /// Children of each browsed node; absent while a browse is on its way.
    pub children: HashMap<String, Vec<BrowseChild>>,
    pub browsing: HashSet<String>,
    pub notice: Option<String>,
    /// Bumped on every visible change; a UI compares it with the last one it drew.
    pub generation: u64,
    /// Values received since connect, and in the last notification batch.
    pub received: u64,
    pub last_batch: usize,
}

impl Shared {
    pub fn link(&self) -> Link {
        self.link.clone().unwrap_or(Link::Idle)
    }

    /// The browse tree as lines, with the nodes in `expanded` opened.
    pub fn tree_lines(&self, expanded: &HashSet<String>) -> Vec<TreeLine> {
        let mut lines = Vec::new();
        self.push_children(ROOT, 0, expanded, &mut lines);
        lines
    }

    fn push_children(
        &self,
        parent: &str,
        depth: usize,
        expanded: &HashSet<String>,
        lines: &mut Vec<TreeLine>,
    ) {
        let Some(children) = self.children.get(parent) else {
            return;
        };
        for child in children {
            let open = expanded.contains(&child.node_id);
            lines.push(TreeLine {
                node_id: child.node_id.clone(),
                name: if child.display_name.is_empty() {
                    child.browse_name.clone()
                } else {
                    child.display_name.clone()
                },
                depth,
                is_variable: child.is_variable,
                expanded: open,
                loading: open && self.browsing.contains(&child.node_id),
            });
            if open {
                self.push_children(&child.node_id, depth + 1, expanded, lines);
            }
        }
    }

    fn apply(&mut self, values: &[NotificationValue]) {
        for v in values {
            let Some(&i) = self.index.get(&v.node_id) else {
                continue;
            };
            let row = &mut self.rows[i];
            row.value.clear();
            format_value(&v.value, &mut row.value);
            row.good = v.status == "Good";
            if !row.good || row.status != v.status {
                row.status.clone_from(&v.status);
            }
            row.source_ts = v.source_ts;
            row.updates = row.updates.wrapping_add(1);
        }
        self.received += values.len() as u64;
        self.last_batch = values.len();
        self.generation += 1;
    }
}

/// A value as the table shows it: numbers with up to four decimals, strings bare.
pub fn format_value(value: &serde_json::Value, out: &mut String) {
    use std::fmt::Write;
    match value {
        serde_json::Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => {
                let _ = write!(out, "{f:.4}");
            }
            _ => {
                let _ = write!(out, "{n}");
            }
        },
        serde_json::Value::String(s) => out.push_str(s),
        serde_json::Value::Null => out.push('–'),
        other => {
            let _ = write!(out, "{other}");
        }
    }
}

/// `hh:mm:ss.mmm` (UTC) of a Unix time in ms.
pub fn format_time(ms: u64, out: &mut String) {
    use std::fmt::Write;
    if ms == 0 {
        out.push('–');
        return;
    }
    let day = ms % 86_400_000;
    let _ = write!(
        out,
        "{:02}:{:02}:{:02}.{:03}",
        day / 3_600_000,
        day / 60_000 % 60,
        day / 1000 % 60,
        day % 1000
    );
}

struct Sink {
    shared: Arc<Mutex<Shared>>,
    wake: Wake,
}

impl NotificationSink for Sink {
    fn notify(&self, value: NotificationValue) {
        self.notify_batch(vec![value]);
    }

    fn notify_batch(&self, values: Vec<NotificationValue>) {
        lock(&self.shared).apply(&values);
        (self.wake)();
    }

    fn link_state(&self, connected: bool, detail: &str) {
        let mut s = lock(&self.shared);
        s.link = Some(if connected { Link::Connected } else { Link::Failed(detail.to_owned()) });
        s.generation += 1;
        drop(s);
        (self.wake)();
    }
}

pub fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// Handle the UI keeps: send commands, read [`Shared`].
#[derive(Clone)]
pub struct Core {
    pub shared: Arc<Mutex<Shared>>,
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
}

impl Core {
    /// Start the session thread. `wake` is called from it after every visible change.
    pub fn start(wake: Wake) -> Self {
        // Certificates of this spike stay out of the real apps' PKI folder.
        if let Some(dir) = std::env::var_os("SPIKE_PKI") {
            mt_opcua::pki::set_root(std::path::PathBuf::from(dir));
        }
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (commands, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let state = shared.clone();
        std::thread::Builder::new()
            .name("spike-opcua".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        eprintln!("spike: no tokio runtime: {error}");
                        return;
                    }
                };
                runtime.block_on(async move {
                    let mut session = Session { client: None, shared: state, wake };
                    while let Some(command) = rx.recv().await {
                        session.run(command).await;
                    }
                });
            })
            .ok();
        Self { shared, commands }
    }

    /// A core with no session: a `Plant` tree and `n` values, for screenshots and tests that
    /// should not need a server. Commands are dropped.
    pub fn demo(n: usize) -> Self {
        let (commands, _) = tokio::sync::mpsc::unbounded_channel();
        let mut s = Shared { link: Some(Link::Connected), ..Shared::default() };
        let folder = |id: &str, name: &str| BrowseChild {
            node_id: id.into(),
            browse_name: name.into(),
            display_name: name.into(),
            node_class: "Object".into(),
            data_type: String::new(),
            is_variable: false,
        };
        s.children.insert(
            ROOT.into(),
            vec![folder("i=2253", "Server"), folder("ns=2;s=Bench", "Bench"), folder("ns=2;s=Plant", "Plant")],
        );
        s.children.insert(
            "ns=2;s=Bench".into(),
            (0..n.min(200))
                .map(|k| BrowseChild {
                    node_id: format!("ns=2;s=Bench.T{k:06}"),
                    browse_name: format!("T{k:06}"),
                    display_name: format!("T{k:06}"),
                    node_class: "Variable".into(),
                    data_type: "Double".into(),
                    is_variable: true,
                })
                .collect(),
        );
        for k in 0..n {
            let node_id = format!("ns=2;s=Bench.T{k:06}");
            s.index.insert(node_id.clone(), s.rows.len());
            let bad = k % 97 == 13;
            s.rows.push(Row {
                name: format!("T{k:06}"),
                node_id,
                value: format!("{:.4}", 1234.0 + k as f64 * 0.001 + (k as f64).sin()),
                good: !bad,
                status: if bad { "BadCommunicationError".into() } else { "Good".into() },
                source_ts: 1_766_120_000_000 + k as u64 * 7,
                updates: (k % 500) as u32,
            });
        }
        s.received = n as u64 * 42;
        s.notice = Some(format!("Monitoring {n} values (demo data)"));
        s.generation = 1;
        Self { shared: Arc::new(Mutex::new(s)), commands }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    pub fn lock(&self) -> MutexGuard<'_, Shared> {
        lock(&self.shared)
    }
}

struct Session {
    client: Option<OpcUaProtocolClient>,
    shared: Arc<Mutex<Shared>>,
    wake: Wake,
}

impl Session {
    fn update(&self, f: impl FnOnce(&mut Shared)) {
        let mut s = lock(&self.shared);
        f(&mut s);
        s.generation += 1;
        drop(s);
        (self.wake)();
    }

    async fn run(&mut self, command: Command) {
        match command {
            Command::Connect(url) => self.connect(url).await,
            Command::Disconnect => {
                if let Some(mut client) = self.client.take() {
                    let _ = client.disconnect();
                }
                self.update(|s| {
                    *s = Shared::default();
                });
            }
            Command::Browse(node) => self.browse(node).await,
            Command::MonitorChildren(node) => self.monitor_children(node).await,
        }
    }

    async fn connect(&mut self, url: String) {
        if let Some(mut client) = self.client.take() {
            let _ = client.disconnect();
        }
        self.update(|s| {
            *s = Shared::default();
            s.link = Some(Link::Connecting);
        });
        let mut client = OpcUaProtocolClient::new();
        client.set_notification_sink(Arc::new(Sink {
            shared: self.shared.clone(),
            wake: self.wake.clone(),
        }));
        let config = OpcUaConfig {
            endpoint_url: url,
            security_policy: "None".into(),
            security_mode: "None".into(),
            username: None,
            password: None,
            poll_interval_ms: 1000,
        };
        match client.connect(config).await {
            Ok(()) => {
                self.client = Some(client);
                self.update(|s| s.link = Some(Link::Connected));
                self.browse(ROOT.into()).await;
            }
            Err(error) => self.update(|s| s.link = Some(Link::Failed(error))),
        }
    }

    async fn browse(&mut self, node: String) {
        let Some(client) = &self.client else { return };
        self.update(|s| {
            s.browsing.insert(node.clone());
        });
        let result = client.browse_children(&node).await;
        self.update(|s| {
            s.browsing.remove(&node);
            match result {
                Ok(children) => {
                    s.children.insert(node, children);
                }
                Err(error) => s.notice = Some(error),
            }
        });
    }

    async fn monitor_children(&mut self, node: String) {
        if !lock(&self.shared).children.contains_key(&node) {
            self.browse(node.clone()).await;
        }
        if self.client.is_none() {
            return;
        }
        let variables: Vec<BrowseChild> = lock(&self.shared)
            .children
            .get(&node)
            .map(|c| c.iter().filter(|c| c.is_variable).cloned().collect())
            .unwrap_or_default();
        if variables.is_empty() {
            self.update(|s| s.notice = Some("No variables under this node".into()));
            return;
        }
        let started = Instant::now();
        let Some(client) = &mut self.client else { return };
        let config = SubscriptionConfig {
            publishing_interval_ms: 100,
            lifetime_count: 90,
            max_keep_alive_count: 30,
            max_notifications_per_publish: 5000,
            priority: 0,
            publishing_enabled: true,
        };
        let id = match client.create_subscription(config).await {
            Ok(id) => id,
            Err(error) => {
                self.update(|s| s.notice = Some(error));
                return;
            }
        };
        // Rows first, so the first values find them.
        self.update(|s| {
            for v in &variables {
                if s.index.contains_key(&v.node_id) {
                    continue;
                }
                s.index.insert(v.node_id.clone(), s.rows.len());
                s.rows.push(Row {
                    node_id: v.node_id.clone(),
                    name: if v.display_name.is_empty() {
                        v.browse_name.clone()
                    } else {
                        v.display_name.clone()
                    },
                    value: "–".into(),
                    good: true,
                    status: "Good".into(),
                    source_ts: 0,
                    updates: 0,
                });
            }
        });
        let items = variables
            .iter()
            .map(|v| MonitoredItemDef {
                node_id: v.node_id.clone(),
                attribute_id: 13,
                sampling_interval_ms: 100.0,
                queue_size: 1,
                discard_oldest: true,
                monitoring_mode: "Reporting".into(),
                trigger: "StatusValue".into(),
                deadband_type: 0,
                deadband_value: 0.0,
            })
            .collect();
        let Some(client) = &mut self.client else { return };
        let result = client.create_monitored_items(id, items).await;
        let took = started.elapsed();
        self.update(|s| {
            s.notice = Some(match result {
                Ok(n) => format!("Monitoring {n} values ({} ms)", took.as_millis()),
                Err(error) => error,
            })
        });
    }
}

/// Launch options both apps take, so a script can drive either the same way.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// `--connect URL`: connect at launch.
    pub connect: Option<String>,
    /// `--monitor NODE`: after connecting, monitor every variable under NODE (`ns=2;s=Bench`).
    pub monitor: Option<String>,
    /// `--expand NODE[,NODE]`: open these tree nodes at launch.
    pub expand: Vec<String>,
}

impl Options {
    pub fn from_args() -> Self {
        let args: Vec<String> = std::env::args().collect();
        let get = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        Self {
            connect: get("--connect"),
            monitor: get("--monitor"),
            expand: get("--expand")
                .map(|v| v.split(',').map(str::to_owned).collect())
                .unwrap_or_default(),
        }
    }

    /// Send the launch commands. Browse of expanded nodes waits for the connect, since the
    /// session thread runs commands in order.
    pub fn apply(&self, core: &Core) {
        if let Some(url) = &self.connect {
            core.send(Command::Connect(url.clone()));
            for node in &self.expand {
                core.send(Command::Browse(node.clone()));
            }
            if let Some(node) = &self.monitor {
                core.send(Command::MonitorChildren(node.clone()));
            }
        }
    }
}
