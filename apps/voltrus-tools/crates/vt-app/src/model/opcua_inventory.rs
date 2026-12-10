//! OPC UA address-space inventories in the app (`docs/opcua-inventory.md`):
//!
//! * the export sheet: a client connection's server walked from the Objects folder (or a node
//!   picked in the tree) to a CSV or JSON file, with limits, progress and Stop;
//! * the offline viewer: an inventory file opened with no server, as a tree with each node's
//!   details and the copy actions;
//! * the tree's node menu (right-click): copy the node id, its `nsu=` form or its browse path;
//! * adding a variable by address (`ns=`, `nsu=` or a browse path) from the browser.
//!
//! The export only browses and reads (Browse, BrowseNext, Read) in a session of its own; nothing
//! is written to the server and nothing is subscribed. It is part of the OPC UA client, so it is
//! in Community like the client.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, PathPromptOptions, Pixels, Point,
    Subscription, UniformListScrollHandle, Window,
};
use vt_app_core::ConnectionId;
use vt_engine::opcua::inventory::{
    self as inv, DEFAULT_MAX_DEPTH, DEFAULT_MAX_NODES, Inventory, InventoryFormat, InventoryNode,
};
use vt_protocol::{
    Command as EngineCommand, OpcuaInventoryEvent, OpcuaInventorySpec, OpcuaInventoryWritten,
    OpcuaNode, OpcuaNodeAddresses, OpcuaRequest, SessionId, SessionSpec,
};
use vt_ui::text_input::{InputEvent, InputKind, TextInput};

use super::opcua::{Load, ROOT};
use super::{AppModel, Overlay};

/// The export sheet's state, kept while it is closed (an export runs on with the sheet closed).
pub struct ExportState {
    pub connection: ConnectionId,
    /// The connection's name and endpoint when the sheet opened.
    pub name: String,
    pub endpoint: String,
    pub root: Entity<TextInput>,
    pub depth: Entity<TextInput>,
    pub nodes: Entity<TextInput>,
    pub format: InventoryFormat,
    /// The export running now, by its request id.
    pub running: Option<SessionId>,
    /// Nodes found, level, nodes waiting.
    pub progress: (u32, u32, u32),
    /// How the last export ended: the file, or why not.
    pub outcome: Option<Result<OpcuaInventoryWritten, String>>,
    /// The last export was stopped.
    pub stopped: bool,
    _subscriptions: Vec<Subscription>,
}

impl ExportState {
    fn number(field: &Entity<TextInput>, cx: &gpui::App) -> Option<u32> {
        field
            .read(cx)
            .value()
            .trim()
            .replace(['_', ','], "")
            .parse()
            .ok()
    }

    /// The limits as typed, checked.
    pub fn limits(&self, cx: &gpui::App) -> Result<(u32, u32), String> {
        let depth = Self::number(&self.depth, cx)
            .filter(|depth| (1..=inv::MAX_DEPTH_LIMIT).contains(depth))
            .ok_or(format!("Levels go from 1 to {}", inv::MAX_DEPTH_LIMIT))?;
        let nodes = Self::number(&self.nodes, cx)
            .filter(|nodes| (1..=inv::MAX_NODES_LIMIT).contains(nodes))
            .ok_or(format!("Nodes go from 1 to {}", inv::MAX_NODES_LIMIT))?;
        Ok((depth, nodes))
    }
}

/// One row of the offline tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfflineRow {
    pub depth: usize,
    /// The node's index in the inventory.
    pub node: usize,
}

/// An inventory file open with no server.
pub struct OfflineInventory {
    pub path: PathBuf,
    pub inventory: Inventory,
    /// Each node's children, by the parent's node id (the root's under [`Inventory::root`]).
    pub children: HashMap<String, Vec<usize>>,
    pub expanded: HashSet<usize>,
    pub selected: Option<usize>,
    /// The right-click menu: the node and where it was clicked.
    pub menu: Option<(usize, Point<Pixels>)>,
    pub scroll: UniformListScrollHandle,
}

/// Deepest level the offline tree draws, against reference cycles in a hand-edited file.
const MAX_OFFLINE_DEPTH: usize = 64;

impl OfflineInventory {
    pub fn new(path: PathBuf, inventory: Inventory) -> Self {
        let mut children: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, node) in inventory.nodes.iter().enumerate() {
            children
                .entry(node.parent_node_id.clone())
                .or_default()
                .push(index);
        }
        // Like the live tree: objects, then variables, then methods, each by name.
        let rank = |class: &str| match class {
            "Object" => 0,
            "Variable" => 1,
            "Method" => 2,
            _ => 3,
        };
        for list in children.values_mut() {
            list.sort_by_cached_key(|&i| {
                let node = &inventory.nodes[i];
                (rank(&node.node_class), node.display_name.to_lowercase())
            });
        }
        Self {
            path,
            inventory,
            children,
            expanded: HashSet::new(),
            selected: None,
            menu: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    /// The root's node id: the file's, or the Objects folder.
    fn root(&self) -> String {
        if self.inventory.root.is_empty() {
            "i=85".to_owned()
        } else {
            self.inventory.root.clone()
        }
    }

    /// The tree as drawn: the root's children, expanded nodes opened.
    pub fn rows(&self) -> Vec<OfflineRow> {
        let mut rows = Vec::new();
        let mut path = Vec::new();
        self.walk(&self.root(), 0, &mut path, &mut rows);
        rows
    }

    fn walk(&self, parent: &str, depth: usize, path: &mut Vec<usize>, rows: &mut Vec<OfflineRow>) {
        let Some(children) = self.children.get(parent) else {
            return;
        };
        for &child in children {
            rows.push(OfflineRow { depth, node: child });
            if self.expanded.contains(&child) && depth < MAX_OFFLINE_DEPTH && !path.contains(&child)
            {
                path.push(child);
                self.walk(&self.inventory.nodes[child].node_id, depth + 1, path, rows);
                path.pop();
            }
        }
    }

    pub fn has_children(&self, node: usize) -> bool {
        self.inventory
            .nodes
            .get(node)
            .and_then(|found| self.children.get(&found.node_id))
            .is_some_and(|children| !children.is_empty())
    }

    pub fn node(&self, node: usize) -> Option<&InventoryNode> {
        self.inventory.nodes.get(node)
    }

    /// How many nodes and variables the file lists.
    pub fn counts(&self) -> (usize, usize) {
        let variables = self
            .inventory
            .nodes
            .iter()
            .filter(|node| node.node_class == "Variable")
            .count();
        (self.inventory.nodes.len(), variables)
    }

    /// Open every ancestor of `node` so its row is drawn.
    fn reveal(&mut self, node: usize) {
        let by_id: HashMap<&str, usize> = self
            .inventory
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.node_id.as_str(), index))
            .collect();
        let mut opened = Vec::new();
        let mut parent = self.inventory.nodes[node].parent_node_id.as_str();
        while let Some(&index) = by_id.get(parent) {
            if opened.contains(&index) || opened.len() > MAX_OFFLINE_DEPTH {
                break;
            }
            opened.push(index);
            parent = self.inventory.nodes[index].parent_node_id.as_str();
        }
        self.expanded.extend(opened);
    }
}

/// What a copy action copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyWhat {
    /// `ns=2;s=…` as the server numbers it.
    NodeId,
    /// `nsu=<uri>;s=…`.
    Nsu,
    /// The browse path with namespaces by URI (the form that survives a new namespace order).
    BrowsePath,
}

impl CopyWhat {
    pub fn label(self) -> &'static str {
        match self {
            Self::NodeId => "Copy node id",
            Self::Nsu => "Copy as nsu=…",
            Self::BrowsePath => "Copy browse path",
        }
    }

    /// The text to copy from a node's addresses; `None` when it has none of this kind.
    pub fn text(self, addresses: &OpcuaNodeAddresses) -> Option<String> {
        let text = match self {
            Self::NodeId => &addresses.node_id,
            Self::Nsu => &addresses.node_id_nsu,
            Self::BrowsePath => &addresses.browse_path_nsu,
        };
        (!text.is_empty()).then(|| text.clone())
    }
}

/// An inventory row's addresses.
pub fn row_addresses(node: &InventoryNode) -> OpcuaNodeAddresses {
    OpcuaNodeAddresses {
        node_id: node.node_id.clone(),
        node_id_nsu: node.node_id_nsu.clone(),
        browse_path: node.browse_path.clone(),
        browse_path_nsu: node.browse_path_nsu.clone(),
    }
}

/// The inventory state of the window.
#[derive(Default)]
pub struct InventoryModel {
    pub export: Option<ExportState>,
    pub offline: Option<OfflineInventory>,
}

fn number_input(
    text: String,
    placeholder: &'static str,
    cx: &mut Context<AppModel>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        TextInput::new(cx)
            .text(text)
            .placeholder(placeholder)
            .kind(InputKind::Unsigned)
            .mono()
    })
}

impl AppModel {
    // ── Export ─────────────────────────────────────────────────────────────

    /// Open the export sheet for an OPC UA client connection, starting at `root` (empty for the
    /// Objects folder).
    pub fn open_inventory_export(
        &mut self,
        connection: ConnectionId,
        root: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self.workspace.connection(connection) else {
            return;
        };
        let SessionSpec::OpcuaClient(spec) = &saved.spec else {
            return;
        };
        let (name, endpoint) = (saved.name.clone(), spec.endpoint.clone());
        let same = self
            .inventory
            .export
            .as_ref()
            .is_some_and(|export| export.connection == connection);
        if !same {
            if let Some(running) = self
                .inventory
                .export
                .as_ref()
                .and_then(|export| export.running)
            {
                self.engine.send(EngineCommand::Close { session: running });
            }
            let root_input = cx.new(|cx| {
                TextInput::new(cx)
                    .placeholder("Objects (or a node id, nsu= id or browse path)")
                    .kind(InputKind::Text)
                    .mono()
            });
            let depth = number_input(DEFAULT_MAX_DEPTH.to_string(), "16", cx);
            let nodes = number_input(DEFAULT_MAX_NODES.to_string(), "50000", cx);
            let mut subscriptions = Vec::new();
            for field in [&root_input, &depth, &nodes] {
                subscriptions.push(cx.subscribe_in(
                    field,
                    window,
                    |model, _, event: &InputEvent, window, cx| match event {
                        InputEvent::Submitted => model.start_inventory_export(cx),
                        InputEvent::Cancelled => model.close_overlay(window, cx),
                        InputEvent::Changed | InputEvent::Blurred => cx.notify(),
                    },
                ));
            }
            self.inventory.export = Some(ExportState {
                connection,
                name: name.clone(),
                endpoint: endpoint.clone(),
                root: root_input,
                depth,
                nodes,
                format: InventoryFormat::Csv,
                running: None,
                progress: (0, 0, 0),
                outcome: None,
                stopped: false,
                _subscriptions: subscriptions,
            });
        }
        if let Some(export) = self.inventory.export.as_mut() {
            export.name = name;
            export.endpoint = endpoint;
            if export.running.is_none() {
                let root = if root == ROOT { "" } else { root };
                let root = root.to_owned();
                export.root.update(cx, |input, cx| input.set_text(root, cx));
            }
        }
        self.overlay = Overlay::InventoryExport;
        cx.notify();
    }

    pub fn set_inventory_format(&mut self, format: InventoryFormat, cx: &mut Context<Self>) {
        if let Some(export) = self.inventory.export.as_mut() {
            export.format = format;
            cx.notify();
        }
    }

    /// Ask where to save, then export.
    pub fn start_inventory_export(&mut self, cx: &mut Context<Self>) {
        let Some(export) = self.inventory.export.as_mut() else {
            return;
        };
        if export.running.is_some() {
            return;
        }
        if let Err(error) = export.limits(cx) {
            export.outcome = Some(Err(error));
            cx.notify();
            return;
        }
        let stem: String = export
            .name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' {
                    c
                } else {
                    ' '
                }
            })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let stamp = chrono::Local::now().format("%Y-%m-%d-%H%M").to_string();
        let suggested = format!(
            "{} inventory {stamp}.{}",
            if stem.is_empty() {
                "OPC UA"
            } else {
                stem.as_str()
            },
            export.format.extension()
        );
        let answer =
            cx.prompt_for_new_path(&super::report::export_directory(), Some(suggested.as_str()));
        cx.spawn(async move |this, cx| {
            let picked = answer.await;
            let _ = this.update(cx, |model, cx| match picked {
                Ok(Ok(Some(path))) => model.export_inventory_to(&path, cx),
                Ok(Err(error)) => {
                    model.show_toast(format!("The save panel failed: {error}"), true, cx);
                }
                Ok(Ok(None)) | Err(_) => {}
            });
        })
        .detach();
    }

    /// Export to `path` (its extension is set to the picked format's).
    pub fn export_inventory_to(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(export) = self.inventory.export.as_ref() else {
            return;
        };
        let Ok((max_depth, max_nodes)) = export.limits(cx) else {
            return;
        };
        let Some(SessionSpec::OpcuaClient(client)) = self
            .workspace
            .connection(export.connection)
            .map(|saved| saved.spec.clone())
        else {
            return;
        };
        let root = export.root.read(cx).value().trim().to_owned();
        let path = match InventoryFormat::from_path(path) {
            Some(format) if format == export.format => path.to_path_buf(),
            _ => path.with_extension(export.format.extension()),
        };
        self.next_session += 1;
        let request = SessionId(self.next_session);
        let spec = OpcuaInventorySpec {
            client: vt_protocol::OpcuaClientSpec {
                nodes: Vec::new(),
                ..client
            },
            root,
            max_depth,
            max_nodes,
            path: path.display().to_string(),
        };
        if self.engine.send(EngineCommand::OpcuaInventory {
            session: request,
            spec,
        }) && let Some(export) = self.inventory.export.as_mut()
        {
            export.running = Some(request);
            export.progress = (0, 0, 0);
            export.outcome = None;
            export.stopped = false;
        }
        cx.notify();
    }

    /// Stop the running export: nothing is written.
    pub fn stop_inventory_export(&mut self, cx: &mut Context<Self>) {
        if let Some(export) = self.inventory.export.as_mut()
            && let Some(running) = export.running.take()
        {
            self.engine.send(EngineCommand::Close { session: running });
            export.stopped = true;
            cx.notify();
        }
    }

    /// An answer to an export: only the running one's counts.
    pub(super) fn inventory_event(
        &mut self,
        request: SessionId,
        event: OpcuaInventoryEvent,
    ) -> bool {
        let Some(export) = self.inventory.export.as_mut() else {
            return false;
        };
        if export.running != Some(request) {
            return false;
        }
        match event {
            OpcuaInventoryEvent::Progress {
                nodes,
                depth,
                queued,
            } => {
                export.progress = (nodes, depth, queued);
            }
            OpcuaInventoryEvent::Done { result, cancelled } => {
                export.running = None;
                export.stopped = cancelled;
                if !cancelled {
                    if let Ok(written) = &result {
                        export.progress.0 = written.nodes;
                    }
                    export.outcome = Some(result);
                }
            }
        }
        true
    }

    // ── Offline viewer ─────────────────────────────────────────────────────

    /// Ask for an inventory file, then open it.
    pub fn choose_inventory_file(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open inventory".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |model, cx| model.open_inventory_file(&path, cx));
        })
        .detach();
    }

    /// Open an inventory file (CSV or JSON) in the offline viewer. Returns whether it opened.
    pub fn open_inventory_file(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        match inv::open(path) {
            Ok(inventory) => {
                let mut offline = OfflineInventory::new(path.to_path_buf(), inventory);
                // The first level open, and its first node picked.
                let first = offline.rows().first().copied();
                if let Some(first) = first {
                    offline.selected = Some(first.node);
                }
                self.inventory.offline = Some(offline);
                self.overlay = Overlay::InventoryOffline;
                cx.notify();
                true
            }
            Err(error) => {
                self.show_toast(error, true, cx);
                false
            }
        }
    }

    pub fn toggle_offline_node(&mut self, node: usize, cx: &mut Context<Self>) {
        if let Some(offline) = self.inventory.offline.as_mut()
            && !offline.expanded.remove(&node)
        {
            offline.expanded.insert(node);
        }
        cx.notify();
    }

    pub fn select_offline_node(&mut self, node: usize, cx: &mut Context<Self>) {
        if let Some(offline) = self.inventory.offline.as_mut() {
            offline.selected = Some(node);
            offline.menu = None;
            offline.reveal(node);
        }
        cx.notify();
    }

    pub fn open_offline_menu(&mut self, node: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(offline) = self.inventory.offline.as_mut() {
            offline.selected = Some(node);
            offline.menu = Some((node, at));
        }
        cx.notify();
    }

    pub fn close_offline_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(offline) = self.inventory.offline.as_mut() {
            offline.menu = None;
        }
        cx.notify();
    }

    /// Copy an address of an offline node.
    pub fn copy_offline(&mut self, node: usize, what: CopyWhat, cx: &mut Context<Self>) {
        let text = self
            .inventory
            .offline
            .as_ref()
            .and_then(|offline| offline.node(node))
            .and_then(|found| what.text(&row_addresses(found)));
        if let Some(offline) = self.inventory.offline.as_mut() {
            offline.menu = None;
        }
        self.copy_address(text, cx);
    }

    // ── The live tree's node menu and addresses ────────────────────────────

    fn copy_address(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        match text {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                self.show_toast(format!("Copied {text}"), false, cx);
            }
            None => self.show_toast(
                "This node has no browse path from the Objects folder",
                true,
                cx,
            ),
        }
    }

    /// Ask the session for a node's addresses (`nsu=` form, browse path), once per node.
    pub(super) fn request_addresses(&mut self, connection: ConnectionId, node: &str) {
        let Some(session) = self
            .live
            .get(&connection)
            .filter(|live| live.state == vt_protocol::SessionState::Connected)
            .and_then(|live| live.session)
        else {
            return;
        };
        let browser = self.opcua.browsers.entry(connection).or_default();
        if matches!(
            browser.addresses.get(node),
            Some(Load::Loaded(_) | Load::Loading)
        ) {
            return;
        }
        browser.addresses.insert(node.to_owned(), Load::Loading);
        self.engine.send(EngineCommand::Opcua {
            session,
            request: OpcuaRequest::Addresses {
                node_id: node.to_owned(),
            },
        });
    }

    /// Right-click on a tree row: select it and show its menu.
    pub fn open_node_menu(
        &mut self,
        connection: ConnectionId,
        parent: String,
        node: String,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.select_node(connection, parent.clone(), node.clone(), cx);
        self.request_addresses(connection, &node);
        self.overlay = Overlay::NodeMenu {
            connection,
            parent,
            node,
            at,
        };
        cx.notify();
    }

    /// Copy an address of a node of the live tree.
    pub fn copy_node(
        &mut self,
        connection: ConnectionId,
        node: &str,
        what: CopyWhat,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.overlay, Overlay::NodeMenu { .. }) {
            self.overlay = Overlay::None;
        }
        let text = match what {
            CopyWhat::NodeId => Some(node.to_owned()),
            _ => match self
                .opcua
                .browsers
                .get(&connection)
                .and_then(|browser| browser.addresses.get(node))
            {
                Some(Load::Loaded(addresses)) => what.text(addresses),
                Some(Load::Failed(error)) => {
                    let error = error.clone();
                    self.show_toast(error, true, cx);
                    return;
                }
                _ => {
                    self.show_toast("Still reading the node's addresses", true, cx);
                    return;
                }
            },
        };
        self.copy_address(text, cx);
    }

    // ── Adding by address ──────────────────────────────────────────────────

    /// Monitor the variable at the address typed in the browser (`ns=`, `nsu=` or a browse
    /// path). The connection keeps the address as typed.
    pub fn add_by_address(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        let text = self.opcua.address_input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let Some(session) = self
            .live
            .get(&connection)
            .filter(|live| live.state == vt_protocol::SessionState::Connected)
            .and_then(|live| live.session)
        else {
            if let Some(browser) = self.opcua.browsers.get_mut(&connection) {
                browser.notice = Some((true, "Connect first, then add by address".into()));
            }
            cx.notify();
            return;
        };
        if let Err(error) = vt_engine::opcua::address::parse(&text) {
            let browser = self.opcua.browsers.entry(connection).or_default();
            browser.notice = Some((true, error));
            cx.notify();
            return;
        }
        let wanted = OpcuaNode::new(text.clone(), String::new());
        let browser = self.opcua.browsers.entry(connection).or_default();
        if !browser.pending.iter().any(|known| known.node_id == text) {
            browser.pending.push(wanted.clone());
        }
        browser.notice = None;
        self.engine.send(EngineCommand::Opcua {
            session,
            request: OpcuaRequest::Monitor {
                nodes: vec![wanted],
            },
        });
        self.opcua
            .address_input
            .update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, parent: &str, name: &str, class: &str) -> InventoryNode {
        InventoryNode {
            node_id: id.into(),
            node_id_nsu: id.replace("ns=2;", "nsu=urn:voltrus:plant;"),
            browse_path: format!("/2:{name}"),
            browse_path_nsu: format!("/{{urn:voltrus:plant}}{name}"),
            display_name: name.into(),
            node_class: class.into(),
            parent_node_id: parent.into(),
            ..InventoryNode::default()
        }
    }

    fn sample() -> OfflineInventory {
        OfflineInventory::new(
            PathBuf::from("plant.csv"),
            Inventory {
                root: "i=85".into(),
                nodes: vec![
                    node("ns=2;s=Plant", "i=85", "Plant", "Object"),
                    node("i=2253", "i=85", "Server", "Object"),
                    node("ns=2;s=Plant.Temp", "ns=2;s=Plant", "Temp", "Variable"),
                    node("ns=2;s=Plant.Line", "ns=2;s=Plant", "Line", "Object"),
                    node(
                        "ns=2;s=Plant.Line.Speed",
                        "ns=2;s=Plant.Line",
                        "Speed",
                        "Variable",
                    ),
                ],
                ..Inventory::default()
            },
        )
    }

    #[test]
    fn the_offline_tree_opens_level_by_level() {
        let mut offline = sample();
        let names = |offline: &OfflineInventory| -> Vec<(usize, String)> {
            offline
                .rows()
                .iter()
                .map(|row| {
                    (
                        row.depth,
                        offline.inventory.nodes[row.node].display_name.clone(),
                    )
                })
                .collect()
        };
        assert_eq!(names(&offline), [(0, "Plant".into()), (0, "Server".into())]);
        assert!(offline.has_children(0) && !offline.has_children(1));
        offline.expanded.insert(0);
        // Objects before variables, as the live tree.
        assert_eq!(
            names(&offline),
            [
                (0, "Plant".into()),
                (1, "Line".into()),
                (1, "Temp".into()),
                (0, "Server".into())
            ]
        );
        offline.expanded.clear();
        offline.reveal(4);
        assert_eq!(names(&offline).len(), 5);
        assert_eq!(offline.counts(), (5, 2));
    }

    #[test]
    fn copy_actions_take_the_rows_forms() {
        let offline = sample();
        let addresses = row_addresses(&offline.inventory.nodes[2]);
        assert_eq!(
            CopyWhat::NodeId.text(&addresses).unwrap(),
            "ns=2;s=Plant.Temp"
        );
        assert_eq!(
            CopyWhat::Nsu.text(&addresses).unwrap(),
            "nsu=urn:voltrus:plant;s=Plant.Temp"
        );
        assert_eq!(
            CopyWhat::BrowsePath.text(&addresses).unwrap(),
            "/{urn:voltrus:plant}Temp"
        );
        assert!(
            CopyWhat::BrowsePath
                .text(&OpcuaNodeAddresses::default())
                .is_none()
        );
    }
}
