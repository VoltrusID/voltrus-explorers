//! The assistant inside the app: documents dropped on the window become
//! proposals (`vt_assist`), reviewed in a sheet and applied through the
//! editors' validation.
//!
//! Structured documents (DBC, EDS, NodeSet, EDE, GSDML, CSV and spreadsheet
//! register lists with recognisable headers) are read on this computer, with
//! no account, no network and no consent: they work in every plan and
//! offline. Applying never connects: the new connection opens in a tab and
//! waits for Connect.
//!
//! Every assistant action runs through [`AppModel::act_for_assistant`],
//! inside the gate's `ActingFor` guard: any engine command sent meanwhile,
//! by whatever model code, is the assistant's. Its writes and scans wait in
//! the gate until the user confirms them in the confirmation sheet
//! (`views/confirm.rs`), whose button is the only caller of
//! [`AppModel::confirm_pending`]. Each decision is logged in the session's
//! Log view and the history file.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{AppContext as _, ClickEvent, Context, Entity, Subscription, Window};
use vt_app_core::ConnectionId;
use vt_assist::gate::{AssistGate, CallId, Decision, Edit, Outcome, Pending, target_of};
use vt_assist::proposal::{Change, ItemId, PointDraft, Proposal, ProposalId};
use vt_assist::{DocKind, ImportError, apply, history};
use vt_protocol::{Command as EngineCommand, DataType, LogEntry, LogLevel, SessionSpec, WordOrder};
use vt_ui::text_input::TextInput;

use super::AppModel;

/// The largest file the assistant reads (register lists and device files
/// are far smaller).
pub const MAX_FILE: u64 = 32 * 1024 * 1024;

/// The review sheet's state.
pub struct Review {
    pub proposal: ProposalId,
    /// The address field of each new connection, by item.
    pub addresses: Vec<(ItemId, Entity<TextInput>)>,
    /// The connection name fields, by item.
    pub names: Vec<(ItemId, Entity<TextInput>)>,
    /// A point being renamed, and its field.
    pub editing: Option<(ItemId, Entity<TextInput>, Subscription)>,
    /// Why Apply refused, shown above the buttons.
    pub error: Option<String>,
}

/// The confirmation sheet's state: the pending command shown and the value
/// field of a point write.
pub struct Confirm {
    pub id: u64,
    pub value: Entity<TextInput>,
    pub error: Option<String>,
}

/// Proof that a confirmation comes from a click in the sheet. Made only
/// from a click event, which assistant actions never have.
pub struct UserClick(());

impl UserClick {
    pub fn from_click(_: &ClickEvent) -> Self {
        Self(())
    }
}

/// Everything the assistant keeps while the app runs.
#[derive(Default)]
pub struct Assistant {
    /// Shared with the engine wrapper (`licence::GatedEngine`).
    pub gate: Rc<AssistGate>,
    pub confirm: Option<Confirm>,
    next_call: u64,
    /// Proposals not applied or dismissed yet, oldest first.
    pub proposals: Vec<Proposal>,
    pub review: Option<Review>,
    next_proposal: u64,
}

impl Assistant {
    pub fn proposal(&self, id: ProposalId) -> Option<&Proposal> {
        self.proposals.iter().find(|proposal| proposal.id == id)
    }

    pub fn proposal_mut(&mut self, id: ProposalId) -> Option<&mut Proposal> {
        self.proposals.iter_mut().find(|proposal| proposal.id == id)
    }

    /// The proposal under review.
    pub fn reviewed(&self) -> Option<&Proposal> {
        self.review
            .as_ref()
            .and_then(|review| self.proposal(review.proposal))
    }

    fn next_id(&mut self) -> ProposalId {
        self.next_proposal += 1;
        ProposalId(self.next_proposal)
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

impl AppModel {
    /// The app's data folder, beside the workspace file; `None` in demo runs.
    pub fn data_dir(&self) -> Option<PathBuf> {
        self.store
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    }

    /// One line in the assistant's history file (never sent anywhere).
    pub fn record_history(&self, entry: &history::Entry) {
        // The history is a convenience: a full disk mustn't stop the action.
        if let Some(dir) = self.data_dir() {
            let _ = history::append(&dir, entry);
        }
    }

    /// Files dropped on the window or picked in "Import document…".
    pub fn import_paths(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        for path in paths {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let read = std::fs::metadata(path).and_then(|meta| {
                if meta.len() > MAX_FILE {
                    Err(std::io::Error::other("it is larger than 32 MB"))
                } else {
                    std::fs::read(path)
                }
            });
            match read {
                Ok(bytes) => self.import_document(&name, &bytes, window, cx),
                Err(error) => {
                    self.show_toast(format!("“{name}” can't be read: {error}"), true, cx);
                }
            }
        }
    }

    /// Read one document into a proposal and open its review.
    pub fn import_document(
        &mut self,
        name: &str,
        bytes: &[u8],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.assistant.next_id();
        match vt_assist::import(name, bytes, id) {
            Ok(proposal) => {
                if proposal.sources.first().map(|source| source.kind) == Some(DocKind::Gsdml) {
                    self.workspace.profinet_demand =
                        self.workspace.profinet_demand.saturating_add(1);
                    self.save_quietly();
                }
                let tally = proposal.tally();
                self.record_history(&history::Entry::note(
                    now_ms(),
                    "import",
                    format!(
                        "{name}: {} items, {} selected",
                        proposal.items().count(),
                        tally.selected
                    ),
                ));
                self.assistant.proposals.push(proposal);
                self.open_review(id, window, cx);
            }
            Err(error) => {
                let message = match &error {
                    ImportError::NeedsModel { .. } => format!("“{name}”: {error}"),
                    _ => error.to_string(),
                };
                self.show_toast(message, true, cx);
            }
        }
    }

    pub fn open_review(&mut self, id: ProposalId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(proposal) = self.assistant.proposal(id) else {
            return;
        };
        let mut addresses = Vec::new();
        let mut names = Vec::new();
        for item in proposal.items() {
            let Change::NewConnection {
                name,
                spec,
                document_host,
            } = &item.change
            else {
                continue;
            };
            let name = name.clone();
            names.push((item.id, cx.new(|cx| TextInput::new(cx).text(name))));
            if let Some((_, placeholder)) = apply::address_field(spec) {
                let prefill = document_host.clone().unwrap_or_default();
                addresses.push((
                    item.id,
                    cx.new(|cx| {
                        TextInput::new(cx)
                            .placeholder(placeholder)
                            .text(prefill)
                            .mono()
                    }),
                ));
            }
        }
        if let Some((_, first)) = addresses.first() {
            first.read(cx).focus(window);
        }
        self.assistant.review = Some(Review {
            proposal: id,
            addresses,
            names,
            editing: None,
            error: None,
        });
        cx.notify();
    }

    pub fn close_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.assistant.review = None;
        window.focus(&self.focus);
        cx.notify();
    }

    /// Drop a proposal without applying it.
    pub fn dismiss_proposal(
        &mut self,
        id: ProposalId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.assistant
            .proposals
            .retain(|proposal| proposal.id != id);
        if self
            .assistant
            .review
            .as_ref()
            .is_some_and(|review| review.proposal == id)
        {
            self.close_review(window, cx);
        }
        cx.notify();
    }

    /// Tick or untick one row of the review.
    pub fn toggle_review_item(&mut self, item: ItemId, cx: &mut Context<Self>) {
        let Some(id) = self.assistant.review.as_ref().map(|review| review.proposal) else {
            return;
        };
        if let Some(found) = self
            .assistant
            .proposal_mut(id)
            .and_then(|proposal| proposal.item_mut(item))
        {
            let selected = found.is_selected();
            found.select(!selected);
        }
        cx.notify();
    }

    /// Tick every row, or none when all are ticked.
    pub fn toggle_review_all(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.assistant.review.as_ref().map(|review| review.proposal) else {
            return;
        };
        if let Some(proposal) = self.assistant.proposal_mut(id) {
            let selectable = proposal
                .items()
                .filter(|item| item.change.applies() && item.unsupported.is_none())
                .count();
            let all = proposal.selected().count() == selectable;
            proposal.select_all(!all);
        }
        cx.notify();
    }

    /// Rename a point: its name becomes a field until Enter or Escape.
    pub fn edit_review_item(&mut self, item: ItemId, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_review_edit(cx);
        let Some(name) = self
            .assistant
            .reviewed()
            .and_then(|proposal| proposal.item(item))
            .and_then(|found| match &found.change {
                Change::Point { point, .. } if renamable(point) => Some(point.name()),
                _ => None,
            })
        else {
            return;
        };
        let input = cx.new(|cx| TextInput::new(cx).text(name));
        input.read(cx).focus(window);
        let subscription = cx.subscribe_in(
            &input,
            window,
            |model, _, event: &vt_ui::text_input::InputEvent, _, cx| {
                use vt_ui::text_input::InputEvent;
                match event {
                    InputEvent::Submitted | InputEvent::Blurred => model.commit_review_edit(cx),
                    InputEvent::Cancelled => {
                        if let Some(review) = model.assistant.review.as_mut() {
                            review.editing = None;
                        }
                        cx.notify();
                    }
                    InputEvent::Changed => {}
                }
            },
        );
        if let Some(review) = self.assistant.review.as_mut() {
            review.editing = Some((item, input, subscription));
        }
        cx.notify();
    }

    /// Keep the name typed in the row being renamed.
    fn commit_review_edit(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.assistant.review.as_mut() else {
            return;
        };
        let Some((item, input, _)) = review.editing.take() else {
            return;
        };
        let proposal = review.proposal;
        let name = input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        if let Some(found) = self
            .assistant
            .proposal_mut(proposal)
            .and_then(|proposal| proposal.item_mut(item))
            && let Change::Point { point, .. } = &mut found.change
            && rename(point, &name)
        {
            found.decision = vt_assist::Decision::Edited;
        }
        cx.notify();
    }

    /// Save the selected connections with their points, open each in a tab
    /// (not connected), and drop the proposal.
    pub fn apply_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_review_edit(cx);
        let Some(review) = self.assistant.review.as_ref() else {
            return;
        };
        let Some(proposal) = self.assistant.proposal(review.proposal).cloned() else {
            return;
        };
        let mut proposal = proposal;
        // Names the user typed.
        for (item, input) in &review.names {
            let typed = input.read(cx).value().trim().to_owned();
            if let Some(Change::NewConnection { name, .. }) =
                proposal.item_mut(*item).map(|found| &mut found.change)
            {
                *name = typed;
            }
        }
        let address_of = |item: ItemId, cx: &Context<Self>| {
            review
                .addresses
                .iter()
                .find(|(id, _)| *id == item)
                .map(|(_, input)| input.read(cx).value().to_owned())
                .unwrap_or_default()
        };
        let mut built = Vec::new();
        for item in apply::connections(&proposal) {
            match apply::build_connection(&proposal, item, &address_of(item, cx)) {
                Ok(connection) => built.push(connection),
                Err(error) => {
                    if let Some(review) = self.assistant.review.as_mut() {
                        review.error = Some(error);
                    }
                    cx.notify();
                    return;
                }
            }
        }
        if built.is_empty() {
            if let Some(review) = self.assistant.review.as_mut() {
                review.error = Some("Select a connection to add".into());
            }
            cx.notify();
            return;
        }
        let points = apply::point_count(&proposal);
        let mut first: Option<ConnectionId> = None;
        let mut names = Vec::new();
        for (name, spec) in built {
            let id = self.workspace.add_connection(name.clone(), spec);
            self.workspace.open(id);
            first.get_or_insert(id);
            names.push(name);
        }
        let source = proposal
            .sources
            .first()
            .map(|source| source.name.clone())
            .unwrap_or_default();
        self.record_history(&history::Entry::note(
            now_ms(),
            "apply",
            format!("{source}: {} with {points} points", names.join(", ")),
        ));
        self.assistant
            .proposals
            .retain(|kept| kept.id != proposal.id);
        self.assistant.review = None;
        self.save(cx);
        window.focus(&self.focus);
        let message = match names.as_slice() {
            [one] => {
                format!("Added “{one}” with {points} points. Press Connect when you're ready.")
            }
            many => format!("Added {} connections with {points} points.", many.len()),
        };
        self.show_toast(message, false, cx);
        cx.notify();
    }
}

impl AppModel {
    /// The targets of every saved connection: the only ones the assistant
    /// may connect to.
    pub fn refresh_approved(&self) {
        self.assistant.gate.set_approved(
            self.workspace
                .connections
                .iter()
                .map(|connection| target_of(&connection.spec)),
        );
    }

    /// Run one assistant action (a tool call named `tool`): every engine
    /// command `action` sends, however deep in model code, counts as the
    /// assistant's. Its decisions are logged afterwards.
    pub fn act_for_assistant<R>(
        &mut self,
        tool: &str,
        action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) -> R,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> R {
        self.assistant.next_call += 1;
        let call = CallId(self.assistant.next_call);
        let gate = self.assistant.gate.clone();
        let result = {
            let _acting = gate.acting_for(call);
            action(self, window, cx)
        };
        self.record_history(&history::Entry::note(now_ms(), tool, format!("{call}")));
        self.drain_assistant(cx);
        result
    }

    /// Log the gate's decisions, and open the sheet for the first command
    /// waiting for the user.
    fn drain_assistant(&mut self, cx: &mut Context<Self>) {
        for decision in self.assistant.gate.take_decisions() {
            self.log_decision(&decision);
        }
        if self.assistant.confirm.is_none()
            && let Some(first) = self.assistant.gate.pending().first()
        {
            self.open_confirm(first.id, cx);
        }
        cx.notify();
    }

    fn log_decision(&mut self, decision: &Decision) {
        let connection = decision
            .session
            .and_then(|session| self.sessions.get(&session).copied());
        let name = connection
            .and_then(|id| self.workspace.connection(id))
            .map(|saved| saved.name.clone());
        self.record_history(&vt_assist::gate::history_entry(now_ms(), decision, name));
        let Some(live) = connection.and_then(|id| self.live.get_mut(&id)) else {
            return;
        };
        let point = match &decision.command {
            EngineCommand::Write { point, .. } => live
                .points
                .iter()
                .find(|info| info.id == *point)
                .map(|info| format!("{} {}", info.address, info.name)),
            _ => None,
        };
        let level = match decision.outcome {
            Outcome::Passed | Outcome::Confirmed { .. } => LogLevel::Info,
            Outcome::Pending { .. } | Outcome::Cancelled { .. } => LogLevel::Warn,
            Outcome::Refused { .. } => LogLevel::Error,
        };
        live.log.push_back(LogEntry {
            at_ms: now_ms(),
            level,
            message: vt_assist::gate::log_line(decision, point.as_deref()),
        });
    }

    pub fn open_confirm(&mut self, id: u64, cx: &mut Context<Self>) {
        let value = self
            .assistant
            .gate
            .pending()
            .into_iter()
            .find(|pending| pending.id == id)
            .and_then(|pending| match pending.command {
                EngineCommand::Write { value, .. } => Some(value.to_string()),
                _ => None,
            })
            .unwrap_or_default();
        self.assistant.confirm = Some(Confirm {
            id,
            value: cx.new(|cx| TextInput::new(cx).text(value).mono()),
            error: None,
        });
        cx.notify();
    }

    /// The sheet's send button: release the pending command, exactly as
    /// shown (with the value typed in the sheet), once.
    pub fn confirm_pending(
        &mut self,
        _click: UserClick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(confirm) = self.assistant.confirm.as_ref() else {
            return;
        };
        let id = confirm.id;
        let typed = confirm.value.read(cx).value().trim().to_owned();
        let pending = self
            .assistant
            .gate
            .pending()
            .into_iter()
            .find(|pending| pending.id == id);
        let edit = match pending.as_ref().map(|pending| &pending.command) {
            Some(EngineCommand::Write { value, .. }) => match typed.parse::<f64>() {
                Ok(new) if new.is_finite() => (new != *value).then_some(Edit::Value(new)),
                _ => {
                    if let Some(confirm) = self.assistant.confirm.as_mut() {
                        confirm.error = Some(format!("“{typed}” is not a number"));
                    }
                    cx.notify();
                    return;
                }
            },
            _ => None,
        };
        match self.assistant.gate.confirm(id, edit) {
            Ok(command) => {
                self.engine.send(command);
                self.assistant.confirm = None;
                window.focus(&self.focus);
            }
            Err(error) => {
                if let Some(confirm) = self.assistant.confirm.as_mut() {
                    confirm.error = Some(error.to_string());
                }
            }
        }
        self.drain_assistant(cx);
    }

    /// The sheet's "Don't send": drop the pending command.
    pub fn cancel_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(confirm) = self.assistant.confirm.take() {
            self.assistant.gate.cancel(confirm.id);
        }
        window.focus(&self.focus);
        self.drain_assistant(cx);
    }

    /// What the sheet shows about a pending command: the connection, its
    /// address, the point, the current and new values and the registers the
    /// new value encodes to.
    pub fn describe_pending(&self, pending: &Pending) -> Vec<(&'static str, String)> {
        let session = vt_assist::gate::session_of(&pending.command);
        let connection = session.and_then(|session| self.sessions.get(&session).copied());
        let saved = connection.and_then(|id| self.workspace.connection(id));
        let live = connection.and_then(|id| self.live.get(&id));
        let mut lines = Vec::new();
        if let Some(saved) = saved {
            lines.push(("Connection", saved.name.clone()));
            lines.push((
                "Protocol",
                format!("{} {:?}", saved.spec.protocol().name(), saved.spec.role()),
            ));
            lines.push(("Address", saved.spec.endpoint()));
        }
        match &pending.command {
            EngineCommand::Write { point, value, .. } => {
                let info = live.and_then(|live| live.points.iter().find(|info| info.id == *point));
                match info {
                    Some(info) => {
                        lines.push(("Point", format!("{} {}", info.address, info.name)));
                        lines.push(("Data type", info.data_type.clone()));
                    }
                    None => lines.push(("Point", format!("point {point}"))),
                }
                if let Some(reading) = live.and_then(|live| live.readings.get(*point as usize)) {
                    let unit = info.map(|info| info.unit.as_str()).unwrap_or_default();
                    lines.push(("Current value", format!("{} {unit}", reading.value)));
                }
                lines.push(("Requested value", value.to_string()));
                if let (Some(saved), Some(info)) = (saved, info)
                    && let Some(words) = modbus_words(&saved.spec, &info.data_type, *value)
                {
                    lines.push((
                        "Registers",
                        words
                            .iter()
                            .map(|word| format!("0x{word:04X}"))
                            .collect::<Vec<_>>()
                            .join(" "),
                    ));
                }
            }
            other => {
                let json = history::command_json(other);
                lines.push(("Command", history::command_name(other)));
                lines.push(("Sent as", json));
            }
        }
        lines
    }
}

/// The registers a Modbus client writes for `value` as `data_type` (the
/// point's type name), in the connection's word order.
fn modbus_words(spec: &SessionSpec, data_type: &str, value: f64) -> Option<Vec<u16>> {
    let SessionSpec::ModbusMaster(spec) = spec else {
        return None;
    };
    let data_type = DataType::ALL
        .into_iter()
        .find(|candidate| candidate.name() == data_type)?;
    #[allow(clippy::cast_possible_truncation)]
    let big: Vec<u16> = match data_type {
        DataType::U16 => vec![value as u16],
        DataType::I16 => vec![value as i16 as u16],
        DataType::I32 => {
            let bits = value as i32 as u32;
            vec![(bits >> 16) as u16, bits as u16]
        }
        DataType::U32 => {
            let bits = value as u32;
            vec![(bits >> 16) as u16, bits as u16]
        }
        DataType::U64 | DataType::I64 => {
            let bits = if data_type == DataType::U64 {
                value as u64
            } else {
                value as i64 as u64
            };
            (0..4)
                .rev()
                .map(|word| (bits >> (word * 16)) as u16)
                .collect()
        }
        DataType::F32 => {
            let bits = (value as f32).to_bits();
            vec![(bits >> 16) as u16, bits as u16]
        }
        DataType::F64 => {
            let bits = value.to_bits();
            (0..4)
                .rev()
                .map(|word| (bits >> (word * 16)) as u16)
                .collect()
        }
    };
    Some(match spec.word_order {
        WordOrder::Big => big,
        WordOrder::Little => big.into_iter().rev().collect(),
        WordOrder::Swapped => big.into_iter().map(u16::swap_bytes).collect(),
        WordOrder::Reversed => big.into_iter().rev().map(u16::swap_bytes).collect(),
    })
}

fn renamable(point: &PointDraft) -> bool {
    matches!(
        point,
        PointDraft::Modbus { .. } | PointDraft::Opcua { .. } | PointDraft::Enip { .. }
    )
}

fn rename(point: &mut PointDraft, new: &str) -> bool {
    match point {
        PointDraft::Modbus { block, .. } => block.name = new.to_owned(),
        PointDraft::Opcua { name, .. } => *name = new.to_owned(),
        PointDraft::Enip { point } => point.name = new.to_owned(),
        PointDraft::Bacnet { .. } | PointDraft::Can { .. } => return false,
    }
    true
}
