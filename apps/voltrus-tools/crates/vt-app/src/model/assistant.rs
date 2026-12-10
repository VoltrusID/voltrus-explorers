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
use vt_app_core::{ConnectionId, PaneView};
use vt_assist::gate::{AssistGate, CallId, Decision, Edit, Outcome, Pending, target_of};
use vt_assist::parse::table::{AiMapping, Unmapped};
use vt_assist::proposal::{Change, ItemId, PointDraft, Proposal, ProposalId};
use vt_assist::{DocKind, ImportError, apply, history};
use vt_protocol::{
    Command as EngineCommand, DataType, LogEntry, LogLevel, ModbusSlaveSpec, Protocol, Role,
    SessionSpec, WordOrder,
};
use vt_ui::text_input::TextInput;

use super::{AppModel, ToastAction};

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
    /// What the assistant answered.
    Reply(String),
    /// A tool the assistant ran: "Opened Boiler PLC", and whether it worked.
    Tool { summary: String, ok: bool },
    /// A line from the app: what happened, what's missing, what to do.
    Notice { text: String, tone: Tone },
    /// A document read into a proposal; `done` once applied or discarded.
    Proposal {
        id: ProposalId,
        file: String,
        done: Option<String>,
    },
    /// Reading this PDF, or mapping this list's columns, sends it (or its
    /// header and a few rows) to the assistant service: agree first.
    Consent { file: String, what: AiWork },
    /// The assistant's mapping of a register list's columns, to check
    /// before the rows are read with it; `done` once used or discarded.
    ColumnMap {
        id: u64,
        file: String,
        done: Option<String>,
    },
    /// A write or scan the assistant asked for, waiting for the user;
    /// `done` once sent or dropped.
    Pending {
        id: u64,
        summary: String,
        done: Option<String>,
    },
}

/// What a consent card asks to send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiWork {
    /// The whole PDF, read with AI.
    Pdf,
    /// A register list's header and a few rows, to map its columns.
    Columns,
    /// The chat: the live values and log lines the assistant reads.
    LiveData,
}

/// Tool calls whose results carry live device data (point values, log
/// lines): they need the chat consent ([`AppModel::allow_live_data`]).
pub fn sends_live_data(tool: &str) -> bool {
    matches!(tool, "read_points" | "read_log" | "read_logs")
}

/// What a tool that reads live data answers without the chat consent.
pub const LIVE_DATA_REFUSED: &str = "the user has not allowed the assistant to read live values \
     or log lines (Settings › Privacy); answer without them";

/// A turn's tool calls held until the chat consent card is answered.
pub struct PendingChat {
    pub calls: Vec<vt_assist::conversation::Call>,
    pub service: std::sync::Arc<dyn vt_assist::chat::TurnService>,
}

/// Work for the assistant service waiting for the consent card.
pub enum PendingAi {
    Pdf {
        name: String,
        bytes: Vec<u8>,
    },
    Columns {
        name: String,
        bytes: Vec<u8>,
        table: Unmapped,
    },
}

/// A register list's column mapping, shown for review before it is used.
pub struct ColumnReview {
    pub id: u64,
    pub name: String,
    pub bytes: Vec<u8>,
    pub table: Unmapped,
    pub mapping: AiMapping,
    /// From the mapping cache: nothing was sent this time.
    pub remembered: bool,
}

/// One piece of a streaming chat turn, from the reading thread.
enum TurnPiece {
    Chunk(String),
    /// The user pressed Stop.
    Stopped,
    End(Result<(), String>),
}

/// Why a turn ended early when the user pressed Stop.
pub const STOPPED: &str = "You stopped the answer.";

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
                "{what}: with AI Plus. Everyone gets {FREE_AI_IMPORTS} free AI imports; yours \
                 are used."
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
#[derive(Default)]
pub struct Assistant {
    pub transcript: Vec<Entry>,
    /// The panel's message field (made with the window).
    pub input: Option<Entity<TextInput>>,
    /// The chat so far, as the service sees it.
    pub conversation: vt_assist::conversation::Conversation,
    /// A test's or demo's turn service instead of the account's.
    pub service: Option<std::sync::Arc<dyn vt_assist::chat::TurnService>>,
    /// A chat turn is on its way.
    pub thinking: bool,
    /// The transcript entry the answer streams into.
    pub streaming: Option<usize>,
    /// Stops the turn on its way: the flag the reading thread checks, and
    /// the line to the turn's loop.
    stop: Option<(
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        async_channel::Sender<TurnPiece>,
    )>,
    /// The transcript's scroll, kept at the bottom as answers stream in.
    pub scroll: gpui::ScrollHandle,
    /// The console's AI status for this account (plan, free imports), once asked.
    pub status: Option<vt_store::ai::AiStatus>,
    /// A dropped PDF or register list waiting for the consent card's answer.
    pub pending_ai: Option<PendingAi>,
    /// Tool calls waiting for the chat consent card's answer.
    pub pending_chat: Option<PendingChat>,
    /// "Not now" on the chat consent card, this session: live reads are
    /// refused without asking again until the app restarts.
    pub chat_declined: bool,
    /// The file the assistant service is reading now.
    pub reading: Option<String>,
    /// Column mappings waiting for review.
    pub column_reviews: Vec<ColumnReview>,
    next_column_review: u64,
    /// Column mappings by header signature (`assistant-columns.json` in
    /// the data folder): a list with a header seen before costs nothing.
    column_cache: Option<std::collections::BTreeMap<String, AiMapping>>,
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
            Err(ImportError::NeedsModel {
                kind: kind @ (DocKind::Csv | DocKind::Spreadsheet),
                ..
            }) => self.map_columns(name, bytes, kind, window, cx),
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
        // One connection: the toast's button connects it.
        let (message, action) = match (names.as_slice(), first) {
            ([one], Some(id)) => (
                format!("Added “{one}” with {points} points."),
                Some(ToastAction::Connect(id)),
            ),
            (many, _) => (
                format!("Added {} connections with {points} points.", many.len()),
                None,
            ),
        };
        self.show_toast_with(message, false, action, cx);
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
                    lines.push((
                        "Current value",
                        format!("{} {unit}", short_number(reading.value)),
                    ));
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
                "“{name}” is larger than 24 MB, more than the assistant takes in one go. Save just \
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
            self.ask_consent(
                PendingAi::Pdf {
                    name: name.to_owned(),
                    bytes: bytes.to_vec(),
                },
                cx,
            );
            return;
        }
        self.send_pdf(name.to_owned(), bytes.to_vec(), cx);
    }

    /// Take the file consent cards away, or (`chat`) the chat's one. The
    /// streaming answer keeps its place.
    fn remove_consent_cards(&mut self, chat: bool) {
        let consent = |entry: &Entry| matches!(entry, Entry::Consent { what, .. } if (*what == AiWork::LiveData) == chat);
        if let Some(at) = self.assistant.streaming.as_mut() {
            *at -= self
                .assistant
                .transcript
                .iter()
                .take(*at)
                .filter(|entry| consent(entry))
                .count();
        }
        self.assistant.transcript.retain(|entry| !consent(entry));
    }

    /// Show the consent card for `work` (one at a time: a newer drop
    /// replaces the card).
    fn ask_consent(&mut self, work: PendingAi, cx: &mut Context<Self>) {
        let (file, what) = match &work {
            PendingAi::Pdf { name, .. } => (name.clone(), AiWork::Pdf),
            PendingAi::Columns { name, .. } => (name.clone(), AiWork::Columns),
        };
        self.remove_consent_cards(false);
        self.assistant.pending_ai = Some(work);
        self.assistant
            .transcript
            .push(Entry::Consent { file, what });
        cx.notify();
    }

    /// Why the AI can't run for this copy, as a transcript notice; `None`
    /// when it can (signed in, the plan allows, nothing else being read).
    fn ai_refusal(&self, name: &str, fallback: &str) -> Option<Entry> {
        let notice = |text: String| Entry::Notice {
            text,
            tone: Tone::Warn,
        };
        if self.licensing.signed_in_account().is_none() {
            return Some(notice(format!(
                "“{name}”: this needs a Voltrus account (Settings › Sign in); everyone gets \
                 {FREE_AI_IMPORTS} free AI imports. {fallback}"
            )));
        }
        if let Some(offer) = self.assistant_plan().offer(self.ai_gating()) {
            return Some(Entry::Notice {
                text: format!("“{name}”: {offer} {fallback}"),
                tone: Tone::Upsell,
            });
        }
        if self.assistant.reading.is_some() {
            return Some(notice(
                "One file at a time: wait for the one being read.".into(),
            ));
        }
        None
    }

    /// A CSV or Excel register list whose header Tools couldn't map: a
    /// mapping remembered for this header, or (after the plan and the
    /// consent allow it) the assistant service maps the columns from the
    /// header and a few rows. Either way the mapping is shown for review.
    fn map_columns(
        &mut self,
        name: &str,
        bytes: &[u8],
        kind: DocKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_assistant(window, cx);
        let fallback = "Or name the columns Address, Name and Type (or Register, Description, \
                        Data type) and drop it again.";
        let table = match vt_assist::parse::table::unmapped(kind, bytes) {
            Ok(Some(table)) => table,
            Ok(None) => {
                self.assistant.transcript.push(Entry::Notice {
                    text: format!(
                        "“{name}”: Tools found no table of register numbers in it. Name the \
                         columns Address, Name and Type (or Register, Description, Data type) \
                         and drop it again."
                    ),
                    tone: Tone::Warn,
                });
                cx.notify();
                return;
            }
            Err(error) => {
                self.assistant.transcript.push(Entry::Notice {
                    text: error.to_string(),
                    tone: Tone::Warn,
                });
                cx.notify();
                return;
            }
        };
        if let Some(mapping) = self.cached_columns(&table.signature()) {
            self.add_column_review(name.to_owned(), bytes.to_vec(), table, mapping, true);
            cx.notify();
            return;
        }
        if let Some(refusal) = self.ai_refusal(
            name,
            &format!("Tools couldn't tell which column holds the register addresses. {fallback}"),
        ) {
            self.assistant.transcript.push(refusal);
            cx.notify();
            return;
        }
        let work = PendingAi::Columns {
            name: name.to_owned(),
            bytes: bytes.to_vec(),
            table,
        };
        if self.workspace.ai_columns_consent < vt_store::ai::COLUMNS_CONSENT_VERSION {
            self.ask_consent(work, cx);
            return;
        }
        self.send_columns(work, cx);
    }

    /// The column mappings remembered on this computer.
    fn column_cache(&mut self) -> &mut std::collections::BTreeMap<String, AiMapping> {
        if self.assistant.column_cache.is_none() {
            let loaded = self
                .data_dir()
                .and_then(|dir| std::fs::read(dir.join(COLUMN_CACHE)).ok())
                .and_then(|text| serde_json::from_slice(&text).ok())
                .unwrap_or_default();
            self.assistant.column_cache = Some(loaded);
        }
        self.assistant.column_cache.get_or_insert_default()
    }

    fn cached_columns(&mut self, signature: &str) -> Option<AiMapping> {
        self.column_cache().get(signature).cloned()
    }

    /// Remember (or, with `None`, forget) the mapping of a header.
    pub(crate) fn remember_columns(&mut self, signature: String, mapping: Option<AiMapping>) {
        let cache = self.column_cache();
        match mapping {
            Some(mapping) => {
                cache.insert(signature, mapping);
            }
            None => {
                cache.remove(&signature);
            }
        }
        let text = serde_json::to_vec_pretty(&*cache).unwrap_or_default();
        // The cache is a convenience: a full disk mustn't stop the import.
        if let Some(dir) = self.data_dir() {
            let _ = std::fs::write(dir.join(COLUMN_CACHE), text);
        }
    }

    fn add_column_review(
        &mut self,
        name: String,
        bytes: Vec<u8>,
        table: Unmapped,
        mapping: AiMapping,
        remembered: bool,
    ) {
        self.assistant.next_column_review += 1;
        let id = self.assistant.next_column_review;
        self.assistant.transcript.push(Entry::ColumnMap {
            id,
            file: name.clone(),
            done: None,
        });
        self.assistant.column_reviews.push(ColumnReview {
            id,
            name,
            bytes,
            table,
            mapping,
            remembered,
        });
    }

    fn send_columns(&mut self, work: PendingAi, cx: &mut Context<Self>) {
        let PendingAi::Columns { name, bytes, table } = work else {
            return;
        };
        let Some(account) = self.licensing.signed_in_account() else {
            return;
        };
        self.assistant.reading = Some(name.clone());
        cx.notify();
        let (header, sample) = (table.header.clone(), table.sample.clone());
        super::licence::off_thread(
            cx,
            move || account.assist_map_columns(&header, &sample),
            move |model, answer, cx| {
                model.assistant.reading = None;
                let mapped = answer
                    .map_err(|error| error.message())
                    .and_then(|value| AiMapping::from_answer(&value, table.header.len()));
                match mapped {
                    Ok(mapping) => {
                        model.record_history(&history::Entry::note(
                            now_ms(),
                            "import",
                            format!("{name}: columns mapped by the assistant service"),
                        ));
                        model.remember_columns(table.signature(), Some(mapping.clone()));
                        model.add_column_review(name, bytes, table, mapping, false);
                    }
                    Err(message) => model.assistant.transcript.push(Entry::Notice {
                        text: format!("“{name}”: {message}"),
                        tone: Tone::Warn,
                    }),
                }
                model.refresh_assist_status(cx);
                cx.notify();
            },
        );
    }

    pub fn column_review(&self, id: u64) -> Option<&ColumnReview> {
        self.assistant
            .column_reviews
            .iter()
            .find(|review| review.id == id)
    }

    fn finish_column_review(&mut self, id: u64, outcome: &str) -> Option<ColumnReview> {
        for entry in &mut self.assistant.transcript {
            if let Entry::ColumnMap { id: card, done, .. } = entry
                && *card == id
            {
                *done = Some(outcome.to_owned());
            }
        }
        let index = self
            .assistant
            .column_reviews
            .iter()
            .position(|review| review.id == id)?;
        Some(self.assistant.column_reviews.remove(index))
    }

    /// The mapping card's "Use these columns": every row read here with
    /// the mapping, into the usual review.
    pub fn use_column_map(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.finish_column_review(id, "Used") else {
            return;
        };
        let proposal_id = self.assistant.next_id();
        match vt_assist::parse::table::import_mapped(
            &review.name,
            &review.bytes,
            proposal_id,
            &review.table,
            &review.mapping,
        ) {
            Ok(proposal) => {
                let tally = proposal.tally();
                self.record_history(&history::Entry::note(
                    now_ms(),
                    "import",
                    format!(
                        "{}: {} items with the assistant's columns, {} selected",
                        review.name,
                        proposal.items().count(),
                        tally.selected
                    ),
                ));
                self.assistant.proposals.push(proposal);
                self.assistant.transcript.push(Entry::Proposal {
                    id: proposal_id,
                    file: review.name,
                    done: None,
                });
                self.open_review(proposal_id, window, cx);
            }
            Err(error) => self.assistant.transcript.push(Entry::Notice {
                text: format!("“{}”: {error}", review.name),
                tone: Tone::Warn,
            }),
        }
        cx.notify();
    }

    /// The mapping card's "Discard": the mapping is forgotten too, so the
    /// next drop asks again.
    pub fn discard_column_map(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(review) = self.finish_column_review(id, "Discarded") {
            self.remember_columns(review.table.signature(), None);
        }
        cx.notify();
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
        self.ask_consent(
            PendingAi::Pdf {
                name: name.to_owned(),
                bytes: bytes.to_vec(),
            },
            cx,
        );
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
        self.remove_consent_cards(false);
        match self.assistant.pending_ai.take() {
            Some(PendingAi::Pdf { name, bytes }) => {
                self.workspace.ai_consent = vt_store::ai::CONSENT_VERSION;
                self.save_without_sync(cx);
                self.send_pdf(name, bytes, cx);
            }
            Some(work @ PendingAi::Columns { .. }) => {
                self.workspace.ai_columns_consent = vt_store::ai::COLUMNS_CONSENT_VERSION;
                self.save_without_sync(cx);
                self.send_columns(work, cx);
            }
            None => {}
        }
        cx.notify();
    }

    /// The consent card's "Not now".
    pub fn decline_pdf(&mut self, cx: &mut Context<Self>) {
        self.assistant.pending_ai = None;
        self.remove_consent_cards(false);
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
                let bytes = bytes.clone();
                move || account.assist_extract(&bytes)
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

/// The column-mapping cache's file in the data folder.
const COLUMN_CACHE: &str = "assistant-columns.json";

fn serde_json_value(text: &str) -> vt_assist::remote::Value {
    vt_assist::remote::parse_answer(text)
}

/// The signed-in account as the chat's turn service.
struct AccountTurns(std::sync::Arc<vt_store::account::Account>);

impl vt_assist::chat::TurnService for AccountTurns {
    fn turn(&self, request: &serde_json::Value) -> Result<String, String> {
        self.0.assist_turn(request).map_err(turn_error)
    }

    fn turn_stream(
        &self,
        request: &serde_json::Value,
        chunk: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        self.0
            .assist_turn_stream(request, chunk)
            .map_err(turn_error)
    }
}

fn turn_error(error: vt_store::ai::AiError) -> String {
    match error {
        vt_store::ai::AiError::AiPlusRequired | vt_store::ai::AiError::EntitlementRequired => {
            CHAT_NEEDS_AI_PLUS.to_owned()
        }
        other => other.message(),
    }
}

/// Why chat can't run for an account without AI Plus.
pub const CHAT_NEEDS_AI_PLUS: &str = "Chat that works in the app needs AI Plus (Settings › AI \
     Plus). Dropping manuals and device files works now.";

impl AppModel {
    /// The chat's turn service: a test's, or the signed-in account's.
    fn turn_service(&self) -> Option<std::sync::Arc<dyn vt_assist::chat::TurnService>> {
        if let Some(service) = &self.assistant.service {
            return Some(service.clone());
        }
        let account = self.licensing.signed_in_account()?;
        Some(std::sync::Arc::new(AccountTurns(account)))
    }

    /// Tests and demos: answer chat turns with `service`.
    pub fn set_turn_service(&mut self, service: std::sync::Arc<dyn vt_assist::chat::TurnService>) {
        self.assistant.service = Some(service);
    }

    /// The app as the model may see it: connection ids, names, protocols,
    /// roles and states. Never hosts, ports or credentials.
    fn app_state(&self) -> serde_json::Value {
        let connections: Vec<serde_json::Value> = self
            .workspace
            .connections
            .iter()
            .map(|connection| {
                // The state's name only: its details carry addresses.
                let state = match self.live.get(&connection.id) {
                    Some(live) if live.session.is_some() => match live.state {
                        vt_protocol::SessionState::Connecting => "connecting",
                        vt_protocol::SessionState::Connected => "connected",
                        vt_protocol::SessionState::Listening { .. } => "listening",
                        vt_protocol::SessionState::Reconnecting { .. } => "reconnecting",
                        vt_protocol::SessionState::Closed { .. } => "disconnected",
                    },
                    _ => "disconnected",
                };
                serde_json::json!({
                    "id": format!("conn-{}", connection.id.0),
                    "name": connection.name,
                    "protocol": connection.spec.protocol().name(),
                    "role": format!("{:?}", connection.spec.role()).to_lowercase(),
                    "state": state,
                })
            })
            .collect();
        serde_json::json!({
            "app": "voltrus-tools",
            "summary": format!("{} saved connections.", connections.len()),
            "connections": connections,
        })
    }

    fn connection_by_tool_id(&self, arguments: &serde_json::Value) -> Option<ConnectionId> {
        let id = arguments.get("id")?.as_str()?;
        let number: u64 = id.strip_prefix("conn-")?.parse().ok()?;
        self.workspace
            .connection(ConnectionId(number))
            .map(|connection| connection.id)
    }

    /// The message field's Enter: one user message, then turns until the
    /// assistant is done.
    pub fn submit_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.assistant.input.clone() else {
            return;
        };
        let text = input.read(cx).value().trim().to_owned();
        if text.is_empty() || self.assistant.thinking {
            return;
        }
        if self.assistant.pending_chat.is_some() {
            // The last turn waits for the card: answer it first.
            self.assistant.transcript.push(Entry::Notice {
                text: "Choose Allow or Not now above first.".into(),
                tone: Tone::Info,
            });
            cx.notify();
            return;
        }
        input.update(cx, |input, cx| input.set_text("", cx));
        self.assistant.transcript.push(Entry::User(text.clone()));
        let Some(service) = self.turn_service() else {
            self.assistant.transcript.push(Entry::Notice {
                text: "Chat needs a Voltrus account with AI Plus (Settings › Sign in). Dropping \
                       device files works in every plan."
                    .into(),
                tone: Tone::Upsell,
            });
            cx.notify();
            return;
        };
        if self.assistant.service.is_none()
            && self
                .assistant
                .status
                .as_ref()
                .is_some_and(|status| !status.may_chat())
        {
            self.assistant.transcript.push(Entry::Notice {
                text: CHAT_NEEDS_AI_PLUS.into(),
                tone: Tone::Upsell,
            });
            cx.notify();
            return;
        }
        if self.assistant.conversation.id.is_empty() {
            self.assistant.conversation =
                vt_assist::conversation::Conversation::new(format!("c_{}", now_ms()));
        }
        self.assistant.conversation.user(text);
        self.run_turn(service, window, cx);
    }

    /// One turn: the answer streams into the transcript as it arrives; its
    /// tool calls run (through the gate) only once the turn is complete.
    fn run_turn(
        &mut self,
        service: std::sync::Arc<dyn vt_assist::chat::TurnService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use std::sync::atomic::{AtomicBool, Ordering};
        let request = self.assistant.conversation.request(self.app_state());
        self.assistant.thinking = true;
        self.assistant.streaming = None;
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let (pieces, arriving) = async_channel::unbounded();
        self.assistant.stop = Some((stop.clone(), pieces.clone()));
        cx.notify();
        let next_service = service.clone();
        std::thread::spawn(move || {
            let result = service.turn_stream(&request, &mut |piece| {
                !stop.load(Ordering::Relaxed)
                    && pieces
                        .send_blocking(TurnPiece::Chunk(piece.to_owned()))
                        .is_ok()
            });
            let _ = pieces.send_blocking(TurnPiece::End(result));
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut parser = vt_assist::conversation::SseParser::default();
            let mut events = Vec::new();
            while let Ok(piece) = arriving.recv().await {
                let end = match piece {
                    TurnPiece::Chunk(text) => {
                        let new = parser.push(&text);
                        let delta: String = new
                            .iter()
                            .filter_map(|event| match event {
                                vt_assist::conversation::TurnEvent::Text(delta) => {
                                    Some(delta.as_str())
                                }
                                _ => None,
                            })
                            .collect();
                        events.extend(new);
                        if !delta.is_empty()
                            && this
                                .update(cx, |model, cx| model.stream_text(&delta, cx))
                                .is_err()
                        {
                            return;
                        }
                        continue;
                    }
                    TurnPiece::Stopped => Err(STOPPED.to_owned()),
                    TurnPiece::End(result) => result,
                };
                events.extend(parser.finish());
                let service = next_service.clone();
                let _ = this.update_in(cx, |model, window, cx| {
                    model.end_turn(&events, end, service, window, cx);
                });
                return;
            }
        })
        .detach();
    }

    /// Text that arrived: into the answer's transcript entry.
    fn stream_text(&mut self, delta: &str, cx: &mut Context<Self>) {
        match self.assistant.streaming {
            Some(index) => {
                if let Some(Entry::Reply(text)) = self.assistant.transcript.get_mut(index) {
                    text.push_str(delta);
                }
            }
            None if !delta.trim().is_empty() => {
                self.assistant
                    .transcript
                    .push(Entry::Reply(delta.trim_start().to_owned()));
                self.assistant.streaming = Some(self.assistant.transcript.len() - 1);
            }
            None => return,
        }
        self.assistant.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// The panel's Stop while an answer streams: what arrived stays, its
    /// tool calls don't run.
    pub fn stop_turn(&mut self, cx: &mut Context<Self>) {
        if let Some((flag, pieces)) = self.assistant.stop.take() {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = pieces.try_send(TurnPiece::Stopped);
        }
        cx.notify();
    }

    /// A turn's stream ended (complete, broken, refused or stopped).
    fn end_turn(
        &mut self,
        events: &[vt_assist::conversation::TurnEvent],
        end: Result<(), String>,
        service: std::sync::Arc<dyn vt_assist::chat::TurnService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use vt_assist::conversation::Next;
        self.assistant.thinking = false;
        self.assistant.stop = None;
        let streamed = self.assistant.streaming.take();
        let mut next = self.assistant.conversation.apply(events);
        // The stream ended before `done`: say why it really did.
        if let (Next::Failed(message), Err(why)) = (&mut next, end)
            && message == vt_assist::conversation::CUT_OFF
        {
            *message = why;
        }
        // The answer as kept: trimmed, or gone if only blanks arrived.
        if let Some(index) = streamed
            && let Some(Entry::Reply(text)) = self.assistant.transcript.get_mut(index)
        {
            let trimmed = text.trim().to_owned();
            if trimmed.is_empty() {
                self.assistant.transcript.remove(index);
            } else {
                *text = trimmed;
            }
        }
        match next {
            Next::Done => {}
            Next::Failed(message) => {
                self.assistant.transcript.push(Entry::Notice {
                    text: if streamed.is_some() && message != STOPPED {
                        format!("The answer stopped early: {message}")
                    } else {
                        message
                    },
                    tone: Tone::Warn,
                });
            }
            Next::RunTools(calls) => {
                if self.workspace.ai_chat_consent < vt_store::ai::CHAT_CONSENT_VERSION
                    && !self.assistant.chat_declined
                    && calls.iter().any(|call| sends_live_data(&call.name))
                {
                    // Nothing runs until the person answers the card.
                    self.remove_consent_cards(true);
                    self.assistant.pending_chat = Some(PendingChat { calls, service });
                    self.assistant.transcript.push(Entry::Consent {
                        file: String::new(),
                        what: AiWork::LiveData,
                    });
                } else {
                    self.run_tools(calls, service, window, cx);
                }
            }
        }
        self.assistant.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// A turn's tool calls, then the next turn with their results.
    fn run_tools(
        &mut self,
        calls: Vec<vt_assist::conversation::Call>,
        service: std::sync::Arc<dyn vt_assist::chat::TurnService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for call in calls {
            let result = self.run_tool(&call, window, cx);
            self.assistant.conversation.result(&call.id, result);
        }
        self.run_turn(service, window, cx);
    }

    /// The chat consent card's "Allow": remembered on this computer (Settings
    /// › Privacy takes it back), then the held tool calls run.
    pub fn allow_live_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remove_consent_cards(true);
        self.workspace.ai_chat_consent = vt_store::ai::CHAT_CONSENT_VERSION;
        self.assistant.chat_declined = false;
        self.save_without_sync(cx);
        if let Some(PendingChat { calls, service }) = self.assistant.pending_chat.take() {
            self.run_tools(calls, service, window, cx);
        }
        cx.notify();
    }

    /// The chat consent card's "Not now": the chat goes on, and reads of
    /// live values and log lines are refused for the rest of the session.
    pub fn decline_live_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remove_consent_cards(true);
        self.assistant.chat_declined = true;
        self.assistant.transcript.push(Entry::Notice {
            text: "The assistant won't read live values or log lines. Turn it on in Settings › \
                   Privacy."
                .into(),
            tone: Tone::Info,
        });
        if let Some(PendingChat { calls, service }) = self.assistant.pending_chat.take() {
            self.run_tools(calls, service, window, cx);
        }
        cx.notify();
    }

    /// Settings › Privacy's "Let the assistant read live values and log
    /// lines".
    pub fn set_chat_consent(&mut self, allowed: bool, cx: &mut Context<Self>) {
        self.workspace.ai_chat_consent = if allowed {
            vt_store::ai::CHAT_CONSENT_VERSION
        } else {
            0
        };
        // Off: the next read asks again; on: it doesn't.
        self.assistant.chat_declined = false;
        self.save_without_sync(cx);
        cx.notify();
    }

    /// One tool call, as the assistant: engine commands go through the
    /// gate, writes become pending cards. Returns the result for the model.
    fn run_tool(
        &mut self,
        call: &vt_assist::conversation::Call,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> serde_json::Value {
        use serde_json::json;
        let connection = self.connection_by_tool_id(&call.arguments);
        let name = connection
            .and_then(|id| self.workspace.connection(id))
            .map(|saved| saved.name.clone())
            .unwrap_or_default();
        let (summary, result) = match (call.name.as_str(), connection) {
            ("list_connections", _) => (
                "Listed the connections".to_owned(),
                json!({ "ok": true, "connections": self.app_state()["connections"] }),
            ),
            (_, None) => (
                format!("{}: no such connection", call.name.replace('_', " ")),
                json!({ "ok": false, "error": "no connection with that id; call list_connections" }),
            ),
            ("open_connection", Some(id)) => {
                self.workspace.open(id);
                self.save(cx);
                (
                    format!("Opened {name}"),
                    json!({ "ok": true, "opened": name }),
                )
            }
            ("show_view", Some(id)) => {
                let view = match call
                    .arguments
                    .get("view")
                    .and_then(serde_json::Value::as_str)
                {
                    Some("trend") => PaneView::Trend,
                    Some("traffic") => PaneView::Traffic,
                    Some("log") => PaneView::Log,
                    _ => PaneView::Points,
                };
                self.workspace.open(id);
                self.set_view(view, cx);
                (
                    format!("Showed {name}'s {}", view.name().to_lowercase()),
                    json!({ "ok": true }),
                )
            }
            ("connect", Some(id)) => {
                self.act_for_assistant("connect", |model, _, cx| model.connect(id, cx), window, cx);
                let running = self.is_running(id);
                (
                    if running {
                        format!("Connected {name}")
                    } else {
                        format!("Didn't connect {name}")
                    },
                    if running {
                        json!({ "ok": true })
                    } else {
                        json!({ "ok": false, "error": "not connected: refused or not allowed" })
                    },
                )
            }
            ("disconnect", Some(id)) => {
                self.act_for_assistant(
                    "disconnect",
                    |model, _, cx| model.disconnect(id, cx),
                    window,
                    cx,
                );
                (format!("Disconnected {name}"), json!({ "ok": true }))
            }
            (tool, Some(_))
                if sends_live_data(tool)
                    && self.workspace.ai_chat_consent < vt_store::ai::CHAT_CONSENT_VERSION =>
            {
                (
                    format!("Didn't read {name}: not allowed (Settings › Privacy)"),
                    json!({ "ok": false, "error": LIVE_DATA_REFUSED }),
                )
            }
            ("read_points", Some(id)) => {
                match self.live.get(&id).filter(|live| live.session.is_some()) {
                    None => (
                        format!("{name} isn't connected"),
                        json!({ "ok": false, "error": "not connected; call connect first" }),
                    ),
                    Some(live) => {
                        let points: Vec<serde_json::Value> = live
                        .points
                        .iter()
                        .take(80)
                        .map(|info| {
                            json!({
                                "name": info.name,
                                "address": info.address,
                                "value": live.readings.get(info.id as usize).map(|reading| reading.value),
                                "unit": info.unit,
                                "writable": info.writable,
                            })
                        })
                        .collect();
                        (
                            format!("Read {} points of {name}", points.len()),
                            json!({ "ok": true, "points": points }),
                        )
                    }
                }
            }
            ("request_write", Some(id)) => {
                self.request_write_tool(id, &name, &call.arguments, window, cx)
            }
            (other, Some(_)) => (
                format!("{other}: not available"),
                json!({ "ok": false, "error": "unknown tool" }),
            ),
        };
        let ok = result.get("ok").and_then(serde_json::Value::as_bool) != Some(false);
        self.assistant.transcript.push(Entry::Tool { summary, ok });
        result
    }

    fn request_write_tool(
        &mut self,
        id: ConnectionId,
        name: &str,
        arguments: &serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (String, serde_json::Value) {
        use serde_json::json;
        let wanted = arguments
            .get("point")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let value = arguments.get("value").and_then(serde_json::Value::as_f64);
        let found = self.live.get(&id).and_then(|live| {
            let session = live.session?;
            live.points
                .iter()
                .find(|info| {
                    info.name.to_lowercase() == wanted || info.address.to_lowercase() == wanted
                })
                .map(|info| (session, info.id, info.name.clone()))
        });
        let (Some((session, point, label)), Some(value)) = (found, value) else {
            return (
                format!("Couldn't find that point on {name}"),
                json!({ "ok": false, "error": "no such point, or not connected; call read_points" }),
            );
        };
        self.act_for_assistant(
            "request_write",
            |model, _, _| {
                model.engine.send(EngineCommand::Write {
                    session,
                    point,
                    value,
                });
            },
            window,
            cx,
        );
        (
            format!("Asked to write {value} to {label} on {name}"),
            json!({ "ok": true, "status": "waiting for the user to confirm it in Voltrus Tools; nothing was sent yet" }),
        )
    }
}

/// A reading for the confirmation sheet: at most four decimals, no trailing zeros.
fn short_number(value: f64) -> String {
    let text = format!("{value:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}
