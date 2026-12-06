//! AI register mapping, in the Modbus connection editor: name a device (and
//! paste its register table if the console has none), review the blocks the
//! assistant found with where each came from, and add the chosen ones to the
//! connection. Read and suggest only: nothing is added until the user picks
//! the blocks, and nothing is kept until the editor is saved.
//!
//! A Voltrus Tools Pro cloud service: it runs only in a live sold build,
//! signed in, while [`vt_store::Entitlements::cloud_services`] holds (never
//! the trial, the fallback licence, the old unlock or Community); otherwise
//! the button stays visible with "Renew to use" or "Pro" and nothing is sent.

use gpui::{AppContext as _, Context, Entity, SharedString, Subscription, Window};
use vt_app_core::ConnectionId;
use vt_app_core::forms::{BlockForm, MasterForm};
use vt_protocol::{Area, DataType, ModbusMasterSpec, WordOrder};
use vt_store::Licence;
use vt_store::ai::{
    AiArea, AiBlock, AiError, AiType, AiWordOrder, CONSENT_VERSION, Quota, RegisterMap,
    RegisterMapRequest,
};
use vt_ui::text_input::{InputEvent, InputKind, TextInput};

use super::editor::EditorKind;
use super::licence::{Sheet, Upsell, off_thread};
use super::{AppModel, Overlay};

/// What the "Find register map…" button does for this copy and account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiAccess {
    /// Builds that sell nothing have no cloud services: no button.
    Hidden,
    /// Subscribed and signed in.
    Ready,
    /// Pro from the App Store without a Voltrus sign-in yet.
    SignIn,
    /// Signed in, no active subscription or Team seat: "Renew to use".
    Renew,
    /// Community, the trial or the old unlock: "Pro".
    Upsell,
    /// The console has the assistant switched off: "Not available right now".
    Unavailable,
}

impl AiAccess {
    /// Whether the entry points show at all: in every sold copy, whatever
    /// the licence (they say what running needs). Only builds that sell
    /// nothing, and so have no cloud services, leave them out.
    pub fn shown(self) -> bool {
        self != Self::Hidden
    }

    /// Whether the Modbus editor suggests the map: it is shown, and the
    /// connection has no blocks of its own yet (none, or a new connection's
    /// untouched default).
    pub fn suggest_in_editor(self, blocks: &[BlockForm]) -> bool {
        self.shown() && (blocks.is_empty() || is_untouched_default(blocks))
    }

    /// The short note beside the button, when it can't run.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Self::Hidden | Self::Ready => None,
            Self::SignIn => Some("Sign in to use"),
            Self::Renew => Some("Renew to use"),
            Self::Upsell => Some("Pro"),
            Self::Unavailable => Some("Not available right now"),
        }
    }
}

/// The access for a copy: `sells` (an account in this build), what the
/// console said about the flag (`None`: not asked yet), cloud services, a
/// signed-in account and the licence.
pub fn access_for(
    sells: bool,
    available: Option<bool>,
    cloud: bool,
    signed_in: bool,
    licence: &Licence,
) -> AiAccess {
    if !sells {
        return AiAccess::Hidden;
    }
    if available == Some(false) {
        return AiAccess::Unavailable;
    }
    match (cloud, signed_in) {
        (true, true) => AiAccess::Ready,
        (true, false) => AiAccess::SignIn,
        (false, _) if matches!(licence, Licence::Trial { .. } | Licence::NotStarted) => {
            AiAccess::Upsell
        }
        (false, true) => AiAccess::Renew,
        (false, false) => match licence {
            Licence::Fallback { .. } | Licence::Pro { .. } => AiAccess::Renew,
            _ => AiAccess::Upsell,
        },
    }
}

/// Where a lookup is.
pub enum Lookup {
    Idle,
    Running,
    Answer(RegisterMap),
    /// Why there is no answer, quietly under the form.
    Failed(SharedString),
}

/// The register-map panel, shown in place of the Modbus editor's form.
pub struct RegisterMapPanel {
    pub manufacturer: Entity<TextInput>,
    pub model: Entity<TextInput>,
    /// The register table pasted from the manual, line breaks kept.
    pub manual: String,
    pub lookup: Lookup,
    /// Per answer block: chosen to add.
    pub chosen: Vec<bool>,
    pub quota: Option<Quota>,
    /// First use: the consent note shows before anything can be sent.
    pub asking_consent: bool,
    /// Only the latest lookup's answer is taken.
    ticket: u64,
    _subscriptions: Vec<Subscription>,
}

impl RegisterMapPanel {
    fn new(asking_consent: bool, window: &mut Window, cx: &mut Context<AppModel>) -> Self {
        let field = |placeholder: &'static str, cx: &mut Context<AppModel>| {
            cx.new(|cx| {
                TextInput::new(cx)
                    .placeholder(placeholder)
                    .kind(InputKind::Text)
            })
        };
        let manufacturer = field("Schneider Electric", cx);
        let model = field("PM5560", cx);
        let subscriptions = [manufacturer.clone(), model.clone()]
            .iter()
            .map(|input| {
                cx.subscribe_in(input, window, |model, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Submitted => model.run_register_map(cx),
                        InputEvent::Cancelled => model.close_register_map(window, cx),
                        InputEvent::Changed | InputEvent::Blurred => {}
                    }
                })
            })
            .collect();
        if !asking_consent {
            manufacturer.update(cx, |input, _| input.focus(window));
        }
        Self {
            manufacturer,
            model,
            manual: String::new(),
            lookup: Lookup::Idle,
            chosen: Vec::new(),
            quota: None,
            asking_consent,
            ticket: 0,
            _subscriptions: subscriptions,
        }
    }

    /// A panel showing `answer`, without asking anyone (demo screenshots).
    pub fn preview(
        manufacturer: &str,
        model: &str,
        answer: vt_store::ai::RegisterMapAnswer,
        window: &mut Window,
        cx: &mut Context<AppModel>,
    ) -> Self {
        let mut panel = Self::new(false, window, cx);
        panel
            .manufacturer
            .update(cx, |input, cx| input.set_text(manufacturer.to_owned(), cx));
        panel
            .model
            .update(cx, |input, cx| input.set_text(model.to_owned(), cx));
        panel.chosen = vec![true; answer.map.blocks.len()];
        panel.quota = answer.quota;
        panel.lookup = Lookup::Answer(answer.map);
        panel
    }

    pub fn running(&self) -> bool {
        matches!(self.lookup, Lookup::Running)
    }

    /// The answer's blocks the user kept ticked.
    pub fn chosen_blocks(&self) -> Vec<&AiBlock> {
        match &self.lookup {
            Lookup::Answer(map) => map
                .blocks
                .iter()
                .zip(&self.chosen)
                .filter_map(|(block, chosen)| chosen.then_some(block))
                .collect(),
            _ => Vec::new(),
        }
    }
}

fn area(area: AiArea) -> Area {
    match area {
        AiArea::Holding => Area::Holding,
        AiArea::Input => Area::Input,
        AiArea::Coil => Area::Coil,
        AiArea::Discrete => Area::Discrete,
    }
}

fn data_type(data_type: AiType) -> DataType {
    match data_type {
        AiType::Uint16 => DataType::U16,
        AiType::Int16 => DataType::I16,
        AiType::Int32 => DataType::I32,
        AiType::Float32 => DataType::F32,
        AiType::Float64 => DataType::F64,
    }
}

fn word_order(order: AiWordOrder) -> WordOrder {
    match order {
        AiWordOrder::Big => WordOrder::Big,
        AiWordOrder::Little => WordOrder::Little,
        AiWordOrder::Swapped => WordOrder::Swapped,
    }
}

/// The editor's blocks for the chosen answer blocks: one point per value,
/// at the block's protocol address, with its type, scale and unit.
pub fn block_forms(blocks: &[&AiBlock]) -> Vec<BlockForm> {
    blocks
        .iter()
        .filter(|block| block.values() > 0)
        .map(|block| {
            let area = area(block.area);
            let scale = block
                .scale
                .filter(|scale| scale.is_finite() && *scale != 0.0 && !area.is_bit())
                .unwrap_or(1.0);
            BlockForm {
                name: block.name.trim().chars().take(80).collect(),
                area,
                start: block.address.to_string(),
                count: block.values().to_string(),
                data_type: if area.is_bit() {
                    DataType::U16
                } else {
                    data_type(block.data_type)
                },
                unit: block
                    .unit
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_owned(),
                scale,
                offset: 0.0,
            }
        })
        .collect()
}

/// The word order the chosen multi-register blocks agree on; `None` when
/// there are none or they disagree (a connection has one word order).
pub fn common_word_order(blocks: &[&AiBlock]) -> Option<WordOrder> {
    let mut orders = blocks
        .iter()
        .filter(|block| !block.area.is_bit() && block.data_type.words() > 1)
        .map(|block| block.word_order);
    let first = orders.next()?;
    orders
        .all(|order| order == first)
        .then(|| word_order(first))
}

/// The one block a new connection starts with, untouched: replaced by the
/// map instead of polled beside it.
fn is_untouched_default(forms: &[BlockForm]) -> bool {
    let default = MasterForm::from_spec("", &ModbusMasterSpec::default());
    forms == default.blocks.as_slice()
}

impl AppModel {
    /// What "Find register map…" does now.
    pub fn ai_access(&self) -> AiAccess {
        let licensing = &self.licensing;
        access_for(
            licensing.has_account(),
            self.ai_available,
            licensing.cloud,
            licensing.user.is_some(),
            &licensing.licence,
        )
    }

    /// "Find register map…" in the Modbus editor: the panel when the
    /// account has cloud services, otherwise sign in, renew or Pro.
    pub fn open_register_map(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.ai_access() {
            AiAccess::Hidden | AiAccess::Unavailable => {}
            AiAccess::SignIn => self.sign_in(window, cx),
            AiAccess::Renew => self.see_plans(cx),
            AiAccess::Upsell => self.open_licence_sheet(Sheet::Upsell(Upsell::Pro), cx),
            AiAccess::Ready => {
                let asking = self.workspace.ai_consent < CONSENT_VERSION;
                let panel = RegisterMapPanel::new(asking, window, cx);
                let Some(editor) = self.editor_mut() else {
                    return;
                };
                if editor.kind != EditorKind::Master || editor.locked {
                    return;
                }
                editor.register_map = Some(Box::new(panel));
                editor.error = None;
                if !asking {
                    self.refresh_ai_status(cx);
                }
                cx.notify();
            }
        }
    }

    /// "Find register map…" from a Modbus points pane: its editor, on the
    /// register map.
    pub fn find_register_map(
        &mut self,
        connection: ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ai_access() == AiAccess::Ready {
            self.open_editor(EditorKind::Master, Some(connection), window, cx);
        }
        self.open_register_map(window, cx);
    }

    /// "Find Modbus register map…" from the palette, the new-connection
    /// menu or the welcome screen: the focused Modbus connection's editor on
    /// the map, else a new Modbus connection's. Without the subscription it
    /// asks for what is missing (Pro, a sign-in, a renewal), as the buttons do.
    pub fn find_register_map_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focused_connection().filter(|id| {
            self.workspace.connection(*id).is_some_and(|connection| {
                matches!(connection.spec, vt_protocol::SessionSpec::ModbusMaster(_))
                    && !self.connection_locked(connection)
            })
        });
        if let Some(connection) = focused {
            self.find_register_map(connection, window, cx);
            return;
        }
        if self.ai_access() == AiAccess::Ready {
            self.open_editor(EditorKind::Master, None, window, cx);
        }
        self.open_register_map(window, cx);
    }

    fn register_map_mut(&mut self) -> Option<&mut RegisterMapPanel> {
        match &mut self.overlay {
            Overlay::Editor(editor) => editor.register_map.as_deref_mut(),
            _ => None,
        }
    }

    /// Back to the connection's form.
    pub fn close_register_map(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor_mut() {
            editor.register_map = None;
            editor.name.update(cx, |name, _| name.focus(window));
            cx.notify();
        }
    }

    /// The consent note's "Agree and continue": kept for the next time.
    pub fn agree_to_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.ai_consent = CONSENT_VERSION;
        self.save_without_sync(cx);
        if let Some(panel) = self.register_map_mut() {
            panel.asking_consent = false;
            let field = panel.manufacturer.clone();
            field.update(cx, |input, _| input.focus(window));
        }
        self.refresh_ai_status(cx);
        cx.notify();
    }

    /// The quota line, and whether the console has the assistant on.
    /// Failures stay quiet: the lookup reports its own.
    fn refresh_ai_status(&mut self, cx: &mut Context<Self>) {
        let Some((account, entitlements, now, _)) = self.licensing.cloud_account() else {
            return;
        };
        off_thread(
            cx,
            move || account.ai_status(&entitlements, now),
            |model, status, cx| {
                let Ok(status) = status else {
                    return;
                };
                model.ai_available = Some(status.enabled);
                if let Some(panel) = model.register_map_mut() {
                    if status.quota.is_some() {
                        panel.quota = status.quota;
                    }
                    if !status.enabled && !panel.running() {
                        panel.lookup = Lookup::Failed(AiError::Unavailable.message().into());
                    }
                }
                cx.notify();
            },
        );
    }

    /// "Paste register table": the clipboard's text, line breaks kept.
    pub fn paste_manual(&mut self, cx: &mut Context<Self>) {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        if let Some(panel) = self.register_map_mut() {
            panel.manual = text.trim().to_owned();
            cx.notify();
        }
    }

    pub fn clear_manual(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.register_map_mut() {
            panel.manual.clear();
            cx.notify();
        }
    }

    /// "Find registers": one lookup with the manufacturer, the model and
    /// the pasted table. Nothing is sent without cloud services.
    pub fn run_register_map(&mut self, cx: &mut Context<Self>) {
        let cloud = self.licensing.cloud_account();
        let Some(panel) = self.register_map_mut() else {
            return;
        };
        if panel.asking_consent || panel.running() {
            return;
        }
        let request = match RegisterMapRequest::new(
            panel.manufacturer.read(cx).value(),
            panel.model.read(cx).value(),
            &panel.manual,
        ) {
            Ok(request) => request,
            Err(message) => {
                panel.lookup = Lookup::Failed(message.into());
                cx.notify();
                return;
            }
        };
        let Some((account, entitlements, now, _)) = cloud else {
            panel.lookup = Lookup::Failed(AiError::NotEntitled.message().into());
            cx.notify();
            return;
        };
        panel.ticket += 1;
        let ticket = panel.ticket;
        panel.lookup = Lookup::Running;
        cx.notify();
        off_thread(
            cx,
            move || account.register_map(&entitlements, now, &request),
            move |model, answer, cx| {
                if matches!(answer, Err(AiError::Unavailable)) {
                    model.ai_available = Some(false);
                }
                let Some(panel) = model.register_map_mut() else {
                    return;
                };
                if panel.ticket != ticket {
                    return;
                }
                match answer {
                    Ok(answer) => {
                        if answer.quota.is_some() {
                            panel.quota = answer.quota;
                        }
                        panel.chosen = vec![true; answer.map.blocks.len()];
                        panel.lookup = Lookup::Answer(answer.map);
                    }
                    Err(error) => {
                        if let AiError::Unreachable(detail) = &error {
                            eprintln!("register map: {detail}");
                        }
                        panel.lookup = Lookup::Failed(error.message().into());
                    }
                }
                cx.notify();
            },
        );
    }

    /// Tick or untick answer block `index`; `None` ticks all, or unticks
    /// all when all are ticked.
    pub fn choose_mapped(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if let Some(panel) = self.register_map_mut() {
            match index {
                Some(index) => {
                    if let Some(chosen) = panel.chosen.get_mut(index) {
                        *chosen = !*chosen;
                    }
                }
                None => {
                    let all = panel.chosen.iter().all(|chosen| *chosen);
                    panel.chosen.iter_mut().for_each(|chosen| *chosen = !all);
                }
            }
            cx.notify();
        }
    }

    /// "Add as points": the chosen blocks become the editor's blocks to
    /// read, and the form shows again for the user to save.
    pub fn add_mapped_points(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Overlay::Editor(editor) = &mut self.overlay else {
            return;
        };
        let Some(panel) = editor.register_map.take() else {
            return;
        };
        let chosen = panel.chosen_blocks();
        let forms = block_forms(&chosen);
        if forms.is_empty() {
            editor.register_map = Some(panel);
            return;
        }
        let order = common_word_order(&chosen);
        let points: usize = chosen.iter().map(|block| usize::from(block.values())).sum();
        let blocks = forms.len();
        let replaced =
            editor.editing.is_none() && is_untouched_default(&editor.master_form(cx).blocks);
        if replaced {
            editor.blocks.clear();
        }
        let multi_before = editor
            .blocks
            .iter()
            .any(|row| !row.area.is_bit() && row.data_type.words() > 1);
        for form in forms {
            editor.push_mapped_block(form, window, cx);
        }
        let mut message = format!(
            "Added {blocks} {} ({points} {}). Save to keep them.",
            if blocks == 1 { "block" } else { "blocks" },
            if points == 1 { "point" } else { "points" },
        );
        if let Some(order) = order
            && order != editor.word_order
        {
            if multi_before {
                message.push_str(&format!(
                    " The map uses word order {}; this connection keeps {}.",
                    order.name(),
                    editor.word_order.name()
                ));
            } else {
                editor.word_order = order;
                message.push_str(&format!(" Word order set to {}.", order.name()));
            }
        }
        editor.error = None;
        editor.name.update(cx, |name, _| name.focus(window));
        drop(panel);
        self.show_toast(message, false, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use vt_store::ai::RegisterMapAnswer;
    use vt_store::{Licence as L, ProSource};

    use super::*;

    fn answer() -> RegisterMapAnswer {
        RegisterMapAnswer::parse(include_str!(
            "../../../vt-store/fixtures/ai-register-map.json"
        ))
        .unwrap()
    }

    #[test]
    fn mapped_blocks_become_points_with_address_type_scale_and_unit() {
        let answer = answer();
        let chosen: Vec<&AiBlock> = answer.map.blocks.iter().collect();
        let forms = block_forms(&chosen);
        assert_eq!(forms.len(), 4);
        let voltage = &forms[0];
        assert_eq!(voltage.name, "Voltage L1-N");
        assert_eq!(
            (voltage.area, voltage.start.as_str()),
            (Area::Holding, "3027")
        );
        assert_eq!(voltage.count, "3", "6 registers of Float32 are 3 values");
        assert_eq!(voltage.data_type, DataType::F32);
        assert_eq!(voltage.unit, "V");
        assert!((voltage.scale - 1.0).abs() < f64::EPSILON);
        let frequency = &forms[1];
        assert_eq!(frequency.data_type, DataType::U16);
        assert!((frequency.scale - 0.01).abs() < 1e-12);
        assert_eq!(frequency.unit, "Hz");
        let energy = &forms[2];
        assert_eq!(
            (energy.area, energy.data_type),
            (Area::Input, DataType::I32)
        );
        let relay = &forms[3];
        assert_eq!((relay.area, relay.count.as_str()), (Area::Coil, "4"));
        assert!(
            (relay.scale - 1.0).abs() < f64::EPSILON,
            "bits are never scaled"
        );

        // The editor builds them into a spec the engine polls.
        let mut form = MasterForm::from_spec("PM5560", &ModbusMasterSpec::default());
        form.blocks = forms;
        let (_, spec) = form.build().unwrap();
        assert_eq!(spec.point_count(), 3 + 1 + 1 + 4);
        assert_eq!(spec.blocks[0].address_of(2), Some(3031));
        assert!((spec.blocks[1].scale - 0.01).abs() < 1e-12);
    }

    #[test]
    fn a_connection_takes_the_word_order_the_blocks_agree_on() {
        let answer = answer();
        let blocks = &answer.map.blocks;
        // Voltage is big-endian, energy low word first: they disagree.
        assert_eq!(common_word_order(&[&blocks[0], &blocks[2]]), None);
        assert_eq!(common_word_order(&[&blocks[2]]), Some(WordOrder::Little));
        // Single registers and bits have no word order.
        assert_eq!(common_word_order(&[&blocks[1], &blocks[3]]), None);
    }

    #[test]
    fn a_new_connections_untouched_block_is_replaced() {
        let default = MasterForm::from_spec("", &ModbusMasterSpec::default());
        assert!(is_untouched_default(&default.blocks));
        let mut edited = default.blocks.clone();
        edited[0].count = "20".into();
        assert!(!is_untouched_default(&edited));
    }

    #[test]
    fn only_an_active_subscription_or_seat_runs_the_lookup() {
        let pro = L::Pro {
            expires_at: None,
            source: ProSource::Console,
            grace: false,
        };
        let trial = L::Trial {
            ends: 1,
            days_left: 3,
        };
        let fallback = L::Fallback { cutoff: 1 };
        assert_eq!(
            access_for(false, None, false, false, &L::Unrestricted),
            AiAccess::Hidden
        );
        assert_eq!(access_for(true, None, true, true, &pro), AiAccess::Ready);
        assert_eq!(
            access_for(true, Some(true), true, true, &pro),
            AiAccess::Ready
        );
        assert_eq!(access_for(true, None, true, false, &pro), AiAccess::SignIn);
        assert_eq!(
            access_for(true, None, false, true, &fallback),
            AiAccess::Renew
        );
        assert_eq!(
            access_for(true, None, false, false, &fallback),
            AiAccess::Renew
        );
        assert_eq!(
            access_for(true, None, false, true, &L::Expired),
            AiAccess::Renew
        );
        assert_eq!(
            access_for(true, None, false, false, &L::Expired),
            AiAccess::Upsell
        );
        assert_eq!(
            access_for(true, None, false, true, &trial),
            AiAccess::Upsell
        );
        assert_eq!(
            access_for(true, None, false, false, &L::NotStarted),
            AiAccess::Upsell
        );
        assert_eq!(
            access_for(true, None, false, false, &L::Unlocked),
            AiAccess::Upsell
        );
        assert_eq!(
            access_for(true, Some(false), true, true, &pro),
            AiAccess::Unavailable
        );
        assert_eq!(AiAccess::Renew.note(), Some("Renew to use"));
    }

    /// Every sold copy shows the entry points, each licence state with what
    /// it needs: Community and the trial "Pro" (the upsell), a lapsed
    /// subscription "Renew to use", Pro from the App Store signed out "Sign
    /// in to use". Only source builds leave them out.
    #[test]
    fn every_sold_licence_state_shows_the_entry_points() {
        let pro = L::Pro {
            expires_at: None,
            source: ProSource::AppStore,
            grace: false,
        };
        let trial = L::Trial {
            ends: 1,
            days_left: 3,
        };
        let licences = [
            L::NotStarted,
            trial,
            L::Expired,
            L::Unlocked,
            L::Fallback { cutoff: 1 },
            pro,
        ];
        for licence in &licences {
            for (cloud, signed_in) in [(false, false), (false, true), (true, false), (true, true)] {
                for available in [None, Some(true), Some(false)] {
                    let access = access_for(true, available, cloud, signed_in, licence);
                    assert!(
                        access.shown(),
                        "{licence:?} cloud {cloud} signed in {signed_in}"
                    );
                    assert_eq!(access.note().is_none(), access == AiAccess::Ready);
                }
            }
        }
        assert_eq!(
            access_for(true, None, false, false, &L::Expired).note(),
            Some("Pro")
        );
        assert_eq!(
            access_for(true, None, false, true, &trial).note(),
            Some("Pro")
        );
        assert_eq!(
            access_for(true, None, false, true, &L::Expired).note(),
            Some("Renew to use")
        );
        assert_eq!(
            access_for(true, None, true, false, &pro).note(),
            Some("Sign in to use")
        );
        assert!(!access_for(false, None, false, false, &L::Unrestricted).shown());
    }

    #[test]
    fn the_editor_suggests_the_map_until_the_connection_has_blocks() {
        let default = MasterForm::from_spec("", &ModbusMasterSpec::default()).blocks;
        assert!(AiAccess::Upsell.suggest_in_editor(&default));
        assert!(AiAccess::Ready.suggest_in_editor(&[]));
        let mut edited = default.clone();
        edited[0].count = "20".into();
        assert!(!AiAccess::Ready.suggest_in_editor(&edited));
        assert!(!AiAccess::Hidden.suggest_in_editor(&default));
    }
}
