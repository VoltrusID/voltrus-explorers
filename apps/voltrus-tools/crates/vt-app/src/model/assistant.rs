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
use vt_protocol::{
    Command as EngineCommand, DataType, LogEntry, LogLevel, ModbusSlaveSpec, Protocol, Role,
    SessionSpec, WordOrder,
};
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

/// One row of the panel's transcript.
pub enum Entry {
    /// What the user typed.
    User(String),
    /// A line from the app: what happened, what's missing, what to do.
    Notice { text: String, tone: Tone },
    /// A document read into a proposal; `done` once applied or discarded.
    Proposal {
        id: ProposalId,
        file: String,
        done: Option<String>,
    },
    /// Reading this PDF sends it to the assistant service: agree first.
    Consent { file: String },
    /// A write or scan the assistant asked for, waiting for the user;
    /// `done` once sent or dropped.
    Pending {
        id: u64,
        summary: String,
        done: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Info,
    Warn,
    Upsell,
}

/// How AI features are sold. The console decides who has what; this only
/// picks which entitlement the app reads, so the switch is one constant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiGating {
    /// Voltrus Tools Pro (or a Team seat) includes the AI features.
    ProIncludesAi,
    /// AI features need the `ai_plus` add-on; everyone gets
    /// [`FREE_AI_IMPORTS`] AI document imports. Chosen by changing
    /// [`AI_GATING`].
    #[allow(dead_code)]
    AiPlus,
}

/// Today's gating (owner decision pending: see docs/ai-assistant.md).
pub const AI_GATING: AiGating = AiGating::ProIncludesAi;
/// AI document imports everyone gets, ever, under [`AiGating::AiPlus`].
pub const FREE_AI_IMPORTS: u32 = 3;

/// What the assistant's AI side can do for this copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistantPlan {
    /// Entitled: chat and AI imports, once the service exists.
    Ready,
    /// Not entitled: the one-line offer (structured imports still work).
    Upsell,
    /// Entitled through the App Store, not signed in yet.
    SignIn,
    /// Signed in, the subscription ended.
    Renew,
    /// The console has the AI switched off.
    Unavailable,
}

impl AssistantPlan {
    /// The one-line explanation shown on every AI entry point that can't run.
    pub fn offer(self, gating: AiGating) -> Option<String> {
        let what =
            "Map a device's registers from its manual and ask the assistant to work in the app";
        match (self, gating) {
            (Self::Ready, _) => None,
            (Self::Upsell, AiGating::ProIncludesAi) => {
                Some(format!("{what}: included in Voltrus Tools Pro."))
            }
            (Self::Upsell, AiGating::AiPlus) => Some(format!(
                "{what}: with AI Plus, coming soon. Everyone gets {FREE_AI_IMPORTS} free AI \
                 imports; yours are used."
            )),
            (Self::SignIn, _) => Some(format!(
                "{what}: sign in with your Voltrus account to use it with your Pro subscription."
            )),
            (Self::Renew, _) => Some(format!("{what}: renew Voltrus Tools Pro to use it again.")),
            (Self::Unavailable, _) => Some("The AI assistant isn't available right now.".into()),
        }
    }
}

/// Everything the assistant keeps while the app runs.
pub struct Assistant {
    pub transcript: Vec<Entry>,
    /// The panel's message field (made with the window).
    pub input: Option<Entity<TextInput>>,
    /// The chat behind the panel: the console client later, a placeholder now.
    pub chat: Box<dyn vt_assist::chat::ChatService>,
    /// The console's AI status for this account (plan, free imports), once asked.
    pub status: Option<vt_store::ai::AiStatus>,
    /// A dropped PDF waiting for the consent card's answer.
    pub pending_pdf: Option<(String, Vec<u8>)>,
    /// The PDF the assistant service is reading now.
    pub reading: Option<String>,
    /// A proposal to open in the review at the next frame (an answer that
    /// arrived without a window at hand).
    pub review_wanted: Option<ProposalId>,
    /// Shared with the engine wrapper (`licence::GatedEngine`).
    pub gate: Rc<AssistGate>,
    pub confirm: Option<Confirm>,
    next_call: u64,
    /// Proposals not applied or dismissed yet, oldest first.
    pub proposals: Vec<Proposal>,
    pub review: Option<Review>,
    next_proposal: u64,
}

impl Default for Assistant {
    fn default() -> Self {
        Self {
            transcript: Vec::new(),
            input: None,
            chat: Box::new(vt_assist::chat::Unavailable),
            status: None,
            pending_pdf: None,
            reading: None,
            review_wanted: None,
            gate: Rc::default(),
            confirm: None,
            next_call: 0,
            proposals: Vec::new(),
            review: None,
            next_proposal: 0,
        }
    }
}

impl Assistant {
    /// Mark a transcript card done ("Added", "Discarded", "Sent").
    fn finish_proposal(&mut self, id: ProposalId, outcome: &str) {
        for entry in &mut self.transcript {
            if let Entry::Proposal { id: card, done, .. } = entry
                && *card == id
            {
                *done = Some(outcome.to_owned());
            }
        }
    }

    fn finish_pending(&mut self, id: u64, outcome: &str) {
        for entry in &mut self.transcript {
            if let Entry::Pending { id: card, done, .. } = entry
                && *card == id
            {
                *done = Some(outcome.to_owned());
            }
        }
    }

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
                self.assistant.transcript.push(Entry::Proposal {
                    id,
                    file: name.to_owned(),
                    done: None,
                });
                self.open_review(id, window, cx);
            }
            Err(ImportError::NeedsModel {
                kind: DocKind::Pdf, ..
            }) => self.read_pdf(name, bytes, window, cx),
            Err(ImportError::NeedsModel { kind, .. }) => {
                let text = match kind {
                    DocKind::Pdf => format!(
                        "“{name}”: reading PDF manuals arrives with the assistant service. \
                         Meanwhile, drop the register table as a CSV or Excel file, or look the \
                         device up by manufacturer and model."
                    ),
                    DocKind::Image => format!(
                        "“{name}”: reading photos arrives with the assistant service. Meanwhile, \
                         drop the register table as a CSV or Excel file."
                    ),
                    _ => format!(
                        "“{name}”: Tools couldn't tell which column holds the register addresses. \
                         Name the columns Address, Name and Type (or Register, Description, Data \
                         type) and drop it again; mapping any columns arrives with the assistant \
                         service."
                    ),
                };
                self.assistant.transcript.push(Entry::Notice {
                    text,
                    tone: Tone::Warn,
                });
                self.open_assistant(window, cx);
            }
            Err(error) => {
                self.assistant.transcript.push(Entry::Notice {
                    text: error.to_string(),
                    tone: Tone::Warn,
                });
                self.show_toast(error.to_string(), true, cx);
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
        self.assistant.finish_proposal(id, "Discarded");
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

    /// "Addresses in this document start at 0 / 1": shift every plain
    /// printed address before Apply.
    pub fn set_review_base(&mut self, base: u16, cx: &mut Context<Self>) {
        let Some(id) = self.assistant.review.as_ref().map(|review| review.proposal) else {
            return;
        };
        if let Some(proposal) = self.assistant.proposal_mut(id) {
            apply::set_address_base(proposal, base);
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
        self.assistant.finish_proposal(
            proposal.id,
            &format!("Added {} with {points} points", names.join(", ")),
        );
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
            match decision.outcome {
                Outcome::Pending { id } => {
                    let summary = self
                        .assistant
                        .gate
                        .pending()
                        .into_iter()
                        .find(|pending| pending.id == id)
                        .map(|pending| self.pending_summary(&pending))
                        .unwrap_or_default();
                    self.assistant.transcript.push(Entry::Pending {
                        id,
                        summary,
                        done: None,
                    });
                    self.workspace.ui.assistant_open = true;
                }
                Outcome::Confirmed { id } => self.assistant.finish_pending(id, "Sent"),
                Outcome::Cancelled { id } => self.assistant.finish_pending(id, "Not sent"),
                Outcome::Refused { reason } => self.assistant.transcript.push(Entry::Notice {
                    text: format!("Refused: {reason}"),
                    tone: Tone::Warn,
                }),
                Outcome::Passed => {}
            }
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

    /// One line for a pending card: "Write 4.5 to HR 40 Power · Inverter".
    fn pending_summary(&self, pending: &Pending) -> String {
        let details = self.describe_pending(pending);
        let get = |label: &str| {
            details
                .iter()
                .find(|(key, _)| *key == label)
                .map(|(_, value)| value.clone())
        };
        match &pending.command {
            EngineCommand::Write { value, .. } => format!(
                "Write {value} to {} · {}",
                get("Point").unwrap_or_default(),
                get("Connection").unwrap_or_default()
            ),
            command => format!(
                "{} · {}",
                history::command_name(command).replace('_', " "),
                get("Connection").unwrap_or_else(|| "the network".into())
            ),
        }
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

impl AppModel {
    /// What the AI side can do here, under [`AI_GATING`]: the one switch
    /// between "Pro includes AI" and "AI needs AI Plus".
    pub fn assistant_plan(&self) -> AssistantPlan {
        use super::register_map::AiAccess;
        let pro = match self.ai_access() {
            // Source builds sell nothing and have no account: no gate.
            AiAccess::Hidden | AiAccess::Ready => AssistantPlan::Ready,
            AiAccess::SignIn => AssistantPlan::SignIn,
            AiAccess::Renew => AssistantPlan::Renew,
            AiAccess::Upsell => AssistantPlan::Upsell,
            AiAccess::Unavailable => AssistantPlan::Unavailable,
        };
        // The console's answer wins: AI Plus, grandfathered Pro, or free
        // imports left.
        if let Some(status) = &self.assistant.status {
            return if !status.enabled {
                AssistantPlan::Unavailable
            } else if status.may_extract() {
                AssistantPlan::Ready
            } else {
                AssistantPlan::Upsell
            };
        }
        match self.ai_gating() {
            AiGating::ProIncludesAi => pro,
            // Signed in, status not known yet: the free imports may be left.
            AiGating::AiPlus if self.licensing.signed_in_account().is_some() => {
                AssistantPlan::Ready
            }
            AiGating::AiPlus => AssistantPlan::SignIn,
        }
    }

    /// How AI is sold: the console's `plan_mode` once known, else [`AI_GATING`].
    pub fn ai_gating(&self) -> AiGating {
        match self
            .assistant
            .status
            .as_ref()
            .and_then(|status| status.plan_mode.as_deref())
        {
            Some("addon") => AiGating::AiPlus,
            Some("pro") => AiGating::ProIncludesAi,
            _ => AI_GATING,
        }
    }

    /// "2 of 3 free AI imports left", for accounts living on the free imports.
    pub fn free_imports_line(&self) -> Option<String> {
        let status = self.assistant.status.as_ref()?;
        if status.ai_plus || status.grandfathered {
            return None;
        }
        let left = status.free_left?;
        let limit = status.free_limit.unwrap_or(FREE_AI_IMPORTS);
        Some(format!("{left} of {limit} free AI imports left"))
    }

    /// Ask the console for the plan and the free imports (signed in only).
    pub fn refresh_assist_status(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.licensing.signed_in_account() else {
            return;
        };
        super::licence::off_thread(
            cx,
            move || account.assist_status(),
            |model, status, cx| {
                if let Ok(status) = status {
                    model.assistant.status = Some(status);
                    cx.notify();
                }
            },
        );
    }

    /// A dropped PDF: to the assistant service, after the consent and the
    /// plan allow it; otherwise what to do instead.
    fn read_pdf(&mut self, name: &str, bytes: &[u8], window: &mut Window, cx: &mut Context<Self>) {
        self.open_assistant(window, cx);
        let fallback = "Meanwhile, drop the register table as a CSV or Excel file, or look the \
                        device up by manufacturer and model.";
        let notice = |text: String| Entry::Notice {
            text,
            tone: Tone::Warn,
        };
        if bytes.len() > vt_assist::remote::MAX_PDF_BYTES {
            self.assistant.transcript.push(notice(format!(
                "“{name}” is larger than 6 MB, more than the assistant takes in one go. Save just \
                 the register-table pages as a PDF and drop that. {fallback}"
            )));
            return;
        }
        if self.licensing.signed_in_account().is_none() {
            self.assistant.transcript.push(notice(format!(
                "“{name}”: reading PDF manuals needs a Voltrus account (Settings › Sign in); \
                 everyone gets {FREE_AI_IMPORTS} free AI imports. {fallback}"
            )));
            return;
        }
        if let Some(offer) = self.assistant_plan().offer(self.ai_gating()) {
            self.assistant.transcript.push(Entry::Notice {
                text: format!("“{name}”: {offer} {fallback}"),
                tone: Tone::Upsell,
            });
            return;
        }
        if self.assistant.reading.is_some() {
            self.assistant.transcript.push(notice(
                "One PDF at a time: wait for the one being read.".into(),
            ));
            return;
        }
        if self.workspace.ai_consent < vt_store::ai::CONSENT_VERSION {
            self.assistant.pending_pdf = Some((name.to_owned(), bytes.to_vec()));
            self.assistant.transcript.push(Entry::Consent {
                file: name.to_owned(),
            });
            cx.notify();
            return;
        }
        self.send_pdf(name.to_owned(), bytes.to_vec(), cx);
    }

    /// Open a review that was asked for without a window at hand (an
    /// answer from the assistant service). Called while rendering.
    pub fn sync_review_wanted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.assistant.review.is_none()
            && let Some(id) = self.assistant.review_wanted.take()
        {
            self.open_review(id, window, cx);
        }
    }

    /// Demo runs: the consent card for `name`, as a drop would show it.
    pub fn show_pdf_consent(&mut self, name: &str, bytes: &[u8], cx: &mut Context<Self>) {
        self.assistant.pending_pdf = Some((name.to_owned(), bytes.to_vec()));
        self.assistant.transcript.push(Entry::Consent {
            file: name.to_owned(),
        });
        cx.notify();
    }

    /// Demo runs: a recorded assistant-service answer for `name`, in review.
    pub fn show_extract_answer(
        &mut self,
        name: &str,
        answer: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.assistant.next_id();
        let value = serde_json_value(answer);
        if let Ok(proposal) = vt_assist::remote::proposal_from_extract(id, name, b"%PDF", &value) {
            self.assistant.proposals.push(proposal);
            self.assistant.transcript.push(Entry::Proposal {
                id,
                file: name.to_owned(),
                done: None,
            });
            self.open_review(id, window, cx);
        }
    }

    /// The consent card's "Agree and read".
    pub fn agree_and_read(&mut self, cx: &mut Context<Self>) {
        self.workspace.ai_consent = vt_store::ai::CONSENT_VERSION;
        self.save_without_sync(cx);
        self.assistant
            .transcript
            .retain(|entry| !matches!(entry, Entry::Consent { .. }));
        if let Some((name, bytes)) = self.assistant.pending_pdf.take() {
            self.send_pdf(name, bytes, cx);
        }
        cx.notify();
    }

    /// The consent card's "Not now".
    pub fn decline_pdf(&mut self, cx: &mut Context<Self>) {
        self.assistant.pending_pdf = None;
        self.assistant
            .transcript
            .retain(|entry| !matches!(entry, Entry::Consent { .. }));
        self.assistant.transcript.push(Entry::Notice {
            text: "Nothing was sent. Drop the register table as a CSV or Excel file to map it on \
                   this computer."
                .into(),
            tone: Tone::Info,
        });
        cx.notify();
    }

    fn send_pdf(&mut self, name: String, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let Some(account) = self.licensing.signed_in_account() else {
            return;
        };
        self.assistant.reading = Some(name.clone());
        self.assistant.transcript.push(Entry::Notice {
            text: format!(
                "Reading “{name}” with the assistant service. A long manual takes up to a minute."
            ),
            tone: Tone::Info,
        });
        cx.notify();
        let id = self.assistant.next_id();
        super::licence::off_thread(
            cx,
            {
                let name = name.clone();
                let bytes = bytes.clone();
                move || account.assist_extract(&name, &bytes)
            },
            move |model, answer, cx| {
                model.assistant.reading = None;
                match answer {
                    Ok(value) => {
                        match vt_assist::remote::proposal_from_extract(id, &name, &bytes, &value) {
                            Ok(proposal) => {
                                let points = proposal.tally().selected.saturating_sub(1);
                                model.record_history(&history::Entry::note(
                                    now_ms(),
                                    "import",
                                    format!("{name}: read by the assistant service, {points} points selected"),
                                ));
                                model.assistant.proposals.push(proposal);
                                model.assistant.transcript.push(Entry::Proposal {
                                    id,
                                    file: name.clone(),
                                    done: None,
                                });
                                model.assistant.review_wanted = Some(id);
                            }
                            Err(message) => model.assistant.transcript.push(Entry::Notice {
                                text: format!("“{name}”: {message}"),
                                tone: Tone::Warn,
                            }),
                        }
                    }
                    Err(error) => model.assistant.transcript.push(Entry::Notice {
                        text: format!("“{name}”: {}", error.message()),
                        tone: Tone::Warn,
                    }),
                }
                model.refresh_assist_status(cx);
                cx.notify();
            },
        );
    }

    pub fn open_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.assistant.status.is_none() {
            self.refresh_assist_status(cx);
        }
        self.workspace.ui.assistant_open = true;
        self.ensure_assistant_input(window, cx);
        self.save_quietly();
        cx.notify();
    }

    pub fn toggle_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.ui.assistant_open {
            self.workspace.ui.assistant_open = false;
            window.focus(&self.focus);
            self.save_quietly();
            cx.notify();
        } else {
            self.open_assistant(window, cx);
            if let Some(input) = &self.assistant.input {
                input.read(cx).focus(window);
            }
        }
    }

    pub fn ensure_assistant_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.assistant.input.is_some() {
            return;
        }
        let input = cx.new(|cx| TextInput::new(cx).placeholder("Ask, or drop a file…"));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |model, _, event: &vt_ui::text_input::InputEvent, window, cx| {
                if matches!(event, vt_ui::text_input::InputEvent::Submitted) {
                    model.submit_chat(window, cx);
                }
            },
        );
        self._subscriptions.push(subscription);
        self.assistant.input = Some(input);
    }

    /// The message field's Enter: chat isn't there yet, and says so (or
    /// says what unlocks it).
    pub fn submit_chat(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.assistant.input.clone() else {
            return;
        };
        let text = input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        input.update(cx, |input, cx| input.set_text("", cx));
        self.assistant.transcript.push(Entry::User(text.clone()));
        if let Some(offer) = self.assistant_plan().offer(self.ai_gating()) {
            self.assistant.transcript.push(Entry::Notice {
                text: format!("{offer} Dropping device files works in every plan."),
                tone: Tone::Upsell,
            });
        } else if let Err(why) = self
            .assistant
            .chat
            .send(&[vt_assist::chat::Message::User { text }])
        {
            self.assistant.transcript.push(Entry::Notice {
                text: why,
                tone: Tone::Info,
            });
        }
        cx.notify();
    }

    /// "Choose file…": the system's file picker, then the import.
    pub fn choose_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let _ = this.update_in(cx, |model, window, cx| {
                model.import_paths(&paths, window, cx);
            });
        })
        .detach();
    }

    /// "Try with a sample": the bundled register list of a three-phase
    /// meter and, where simulators run, a simulator serving that map on this
    /// computer, so the added connection shows live values.
    pub fn try_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_assistant(window, cx);
        let port = self.start_sample_meter(cx);
        self.assistant.transcript.push(Entry::Notice {
            text: match port {
                Some(port) => format!(
                    "The sample is the register list of a three-phase energy meter. A simulator \
                     of that meter now runs on this computer (port {port}): add the connection, \
                     press Connect, and its values appear."
                ),
                None => "The sample is the register list of a three-phase energy meter. Add the \
                         connection to see how it's set up, with your own meter's address."
                    .into(),
            },
            tone: Tone::Info,
        });
        self.import_document(SAMPLE_NAME, SAMPLE_CSV, window, cx);
        if let (Some(port), Some(review)) = (port, self.assistant.review.as_ref())
            && let Some((_, input)) = review.addresses.first()
        {
            input.update(cx, |input, cx| {
                input.set_text(format!("127.0.0.1:{port}"), cx);
            });
        }
        cx.notify();
    }

    /// The sample meter's simulator on a free port, when this copy runs
    /// simulators (Community doesn't).
    fn start_sample_meter(&mut self, cx: &mut Context<Self>) -> Option<u16> {
        if self.licensing.locked(Protocol::Modbus, Role::Simulator) {
            return None;
        }
        let port = self.free_port(5020..5100)?;
        let simulator = self.workspace.add_connection(
            "Sample meter simulator",
            SessionSpec::ModbusSlave(ModbusSlaveSpec {
                port,
                template: Some(vt_engine::templates::SAMPLE_METER.into()),
                ..ModbusSlaveSpec::default()
            }),
        );
        self.connect(simulator, cx);
        self.save(cx);
        Some(port)
    }
}

/// The bundled sample: our own list of the Eastron SDM630's public register
/// addresses (protocol V1.5), 14 input registers.
pub const SAMPLE_NAME: &str = "eastron-sdm630-registers.csv";
pub const SAMPLE_CSV: &[u8] =
    include_bytes!("../../../vt-assist/tests/golden/eastron-sdm630-registers.csv");

fn serde_json_value(text: &str) -> vt_assist::remote::Value {
    vt_assist::remote::parse_answer(text)
}
