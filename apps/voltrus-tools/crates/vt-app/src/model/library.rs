//! The register library in the Modbus editor: search the checked device
//! maps from voltrus.id by manufacturer and model, preview one, and add it
//! as a new connection or as points of the one being edited. Nothing is
//! kept until the editor is saved, as with the AI register map.
//!
//! Browsing and previewing are free; adding needs an active Pro
//! subscription or the trial ([`vt_store::Feature::RegisterLibrary`]): the
//! pricing page sells it as a cloud feature, not part of the fallback
//! licence. The maps are public, so the gate is about the app's work
//! (filling the connection in), not the data.
//!
//! Also here: "Decode in all orders"' Use button, and the editor's point
//! list import and export (`modbus-point-list.csv`).

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, PathPromptOptions, Subscription, Window};
use vt_app_core::ConnectionId;
use vt_app_core::forms::MasterForm;
use vt_app_core::library::{DeviceMap, Index, Library};
use vt_app_core::point_list;
use vt_protocol::{ModbusMasterSpec, SessionSpec, WordOrder};
use vt_store::Feature;
use vt_ui::text_input::{InputEvent, InputKind, TextInput};

use super::editor::EditorKind;
use super::licence::{Sheet, Upsell, off_thread};
use super::{AppModel, Overlay};

/// The library this copy shows, and its refresh from voltrus.id.
#[derive(Default)]
pub struct LibraryState {
    data: Option<Arc<Library>>,
    /// A refresh is running.
    pub refreshing: bool,
    /// A refresh was tried this session (one per launch).
    refreshed: bool,
}

/// What the panel adds to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A new connection: the map's defaults and its points.
    NewConnection,
    /// The connection being edited: its points only.
    ThisConnection,
}

/// The register library panel, shown in place of the Modbus editor's form.
pub struct LibraryPanel {
    pub search: Entity<TextInput>,
    /// The map being previewed.
    pub selected: Option<String>,
    /// Per register of the selected map: chosen to add.
    pub chosen: Vec<bool>,
    pub target: Target,
    _subscriptions: Vec<Subscription>,
}

impl LibraryPanel {
    fn new(target: Target, window: &mut Window, cx: &mut Context<AppModel>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search manufacturer or model, e.g. Eastron SDM630")
                .kind(InputKind::Text)
        });
        let subscription = cx.subscribe_in(
            &search,
            window,
            |model, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submitted => model.library_open_first(cx),
                InputEvent::Cancelled => model.close_register_library(window, cx),
                InputEvent::Changed => cx.notify(),
                InputEvent::Blurred => {}
            },
        );
        search.update(cx, |input, _| input.focus(window));
        Self {
            search,
            selected: None,
            chosen: Vec::new(),
            target,
            _subscriptions: vec![subscription],
        }
    }

    pub fn query(&self, cx: &gpui::App) -> String {
        self.search.read(cx).value().to_owned()
    }

    /// Registers chosen in the previewed map.
    pub fn chosen_count(&self, map: &DeviceMap) -> usize {
        map.registers
            .iter()
            .zip(&self.chosen)
            .filter(|(register, chosen)| **chosen && register.readable())
            .count()
    }
}

impl AppModel {
    /// The library: the last download, else the snapshot built in.
    pub fn library(&mut self) -> Arc<Library> {
        if let Some(data) = &self.library.data {
            return data.clone();
        }
        let data = Arc::new(
            self.library_cache_dir()
                .and_then(|dir| Library::load_cache(&dir))
                .filter(|cached| !cached.maps.is_empty())
                .unwrap_or_else(|| Library::bundled().clone()),
        );
        self.library.data = Some(data.clone());
        data
    }

    /// The library as last loaded (for drawing), the snapshot before.
    pub fn library_view(&self) -> &Library {
        match self.library.data.as_deref() {
            Some(data) => data,
            None => Library::bundled(),
        }
    }

    fn library_cache_dir(&self) -> Option<PathBuf> {
        self.store
            .as_deref()
            .and_then(|path| path.parent())
            .map(PathBuf::from)
    }

    /// Whether this copy may add from the library.
    pub fn library_allowed(&self) -> bool {
        self.licensing.licence.allows(Feature::RegisterLibrary)
    }

    /// "Register library…" from the palette, the new-connection menu or the
    /// welcome screen: a new Modbus connection's editor on the library.
    pub fn open_register_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_editor(EditorKind::Master, None, window, cx);
        self.show_library_panel(Target::NewConnection, window, cx);
    }

    /// "Load from library…" in the Modbus editor: add to this connection,
    /// or set up the new one.
    pub fn open_library_in_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.editor_mut() {
            Some(editor) if editor.kind == EditorKind::Master && !editor.locked => {
                if editor.editing.is_none() && is_untouched(&editor.master_form(cx)) {
                    Target::NewConnection
                } else {
                    Target::ThisConnection
                }
            }
            _ => return,
        };
        self.show_library_panel(target, window, cx);
    }

    fn show_library_panel(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let panel = LibraryPanel::new(target, window, cx);
        let _ = self.library();
        let Some(editor) = self.editor_mut() else {
            return;
        };
        if editor.kind != EditorKind::Master || editor.locked {
            return;
        }
        editor.register_map = None;
        editor.library = Some(Box::new(panel));
        editor.error = None;
        self.refresh_library(cx);
        cx.notify();
    }

    pub fn library_panel_mut(&mut self) -> Option<&mut LibraryPanel> {
        match &mut self.overlay {
            Overlay::Editor(editor) => editor.library.as_deref_mut(),
            _ => None,
        }
    }

    /// Back to the connection's form.
    pub fn close_register_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor_mut() {
            editor.library = None;
            editor.name.update(cx, |name, _| name.focus(window));
            cx.notify();
        }
    }

    /// Preview map `id`, every register it can read chosen.
    pub fn library_select(&mut self, id: &str, cx: &mut Context<Self>) {
        let library = self.library();
        let Some(map) = library.map(id) else {
            return;
        };
        let chosen = map.registers.iter().map(|r| r.readable()).collect();
        if let Some(panel) = self.library_panel_mut() {
            panel.selected = Some(id.to_owned());
            panel.chosen = chosen;
            cx.notify();
        }
    }

    /// Enter in the search field: preview the best match.
    fn library_open_first(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.library_panel_mut().map(|panel| panel.query(cx)) else {
            return;
        };
        let first = self
            .library()
            .search(&query)
            .first()
            .map(|entry| entry.id.clone());
        if let Some(id) = first {
            self.library_select(&id, cx);
        }
    }

    /// From the preview back to the results.
    pub fn library_back_to_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.library_panel_mut() {
            panel.selected = None;
            panel.chosen.clear();
            let search = panel.search.clone();
            search.update(cx, |input, _| input.focus(window));
            cx.notify();
        }
    }

    /// Tick or untick register `index`; `None` ticks all, or unticks all
    /// when all are ticked.
    pub fn library_choose(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if let Some(panel) = self.library_panel_mut() {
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

    fn selected_map(&mut self) -> Option<(Arc<Library>, String, Vec<bool>)> {
        let (id, chosen) = match &self.overlay {
            Overlay::Editor(editor) => {
                let panel = editor.library.as_deref()?;
                (panel.selected.clone()?, panel.chosen.clone())
            }
            _ => return None,
        };
        Some((self.library(), id, chosen))
    }

    /// "Add as connection": the map's defaults and chosen points fill a new
    /// connection's form, for the user to check and save. From an existing
    /// connection's editor it opens a new one.
    pub fn add_library_as_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.library_allowed() {
            self.open_licence_sheet(Sheet::Upsell(Upsell::RegisterLibrary), cx);
            return;
        }
        let Some((library, id, chosen)) = self.selected_map() else {
            return;
        };
        let Some(map) = library.map(&id) else {
            return;
        };
        let blocks = map.block_forms(&chosen);
        if blocks.is_empty() {
            return;
        }
        let editing = matches!(&self.overlay, Overlay::Editor(editor) if editor.editing.is_some());
        if editing {
            self.open_editor(EditorKind::Master, None, window, cx);
        }
        let points = blocks.len();
        let form = map.master_form(blocks);
        let message = added_message(map, points, true);
        let Some(editor) = self.editor_mut() else {
            return;
        };
        editor.library = None;
        editor.apply_master_form(form, window, cx);
        editor.error = None;
        editor.name.update(cx, |name, _| name.focus(window));
        self.show_toast(message, false, cx);
        cx.notify();
    }

    /// "Add N points": the chosen registers join this connection's blocks
    /// (a new connection's untouched default block is replaced), and the
    /// form shows again for the user to save.
    pub fn add_library_points(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.library_allowed() {
            self.open_licence_sheet(Sheet::Upsell(Upsell::RegisterLibrary), cx);
            return;
        }
        let Some((library, id, chosen)) = self.selected_map() else {
            return;
        };
        let Some(map) = library.map(&id) else {
            return;
        };
        let blocks = map.block_forms(&chosen);
        if blocks.is_empty() {
            return;
        }
        let points = blocks.len();
        let Some(editor) = self.editor_mut() else {
            return;
        };
        let current = editor.master_form(cx);
        if editor.editing.is_none() && is_untouched(&current) {
            editor.blocks.clear();
        }
        let multi_before = current
            .blocks
            .iter()
            .any(|block| !block.area.is_bit() && block.data_type.words() > 1)
            && !(editor.editing.is_none() && is_untouched(&current));
        for block in blocks {
            editor.push_mapped_block(block, window, cx);
        }
        let mut message = added_message(map, points, false);
        if let Some(order) = map.word_order().filter(|_| map.has_multi_word())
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
        editor.library = None;
        editor.error = None;
        editor.name.update(cx, |name, _| name.focus(window));
        self.show_toast(message, false, cx);
        cx.notify();
    }

    /// Once per launch, in builds that download: fetch the index and the
    /// maps that changed, keep them beside the workspace and show them.
    /// Offline the library stays as it was.
    fn refresh_library(&mut self, cx: &mut Context<Self>) {
        if self.library.refreshed || self.library.refreshing || !vt_store::library::fetches() {
            return;
        }
        let current = self.library();
        let dir = self.library_cache_dir();
        self.library.refreshed = true;
        self.library.refreshing = true;
        off_thread(
            cx,
            move || refresh(&current, dir.as_deref()),
            |model, result, cx| {
                model.library.refreshing = false;
                match result {
                    Ok(Some(library)) => model.library.data = Some(Arc::new(library)),
                    Ok(None) => {}
                    Err(error) => eprintln!("register library: {error}"),
                }
                cx.notify();
            },
        );
    }

    /// "Use" in Decode in all orders: the connection reads its values in
    /// `order` from now on (and reconnects if running).
    pub fn set_modbus_word_order(
        &mut self,
        connection: ConnectionId,
        order: WordOrder,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self.workspace.connection(connection) else {
            return;
        };
        if self.connection_locked(saved) {
            return;
        }
        let SessionSpec::ModbusMaster(spec) = &saved.spec else {
            return;
        };
        if spec.word_order == order {
            return;
        }
        let name = saved.name.clone();
        let spec = ModbusMasterSpec {
            word_order: order,
            ..spec.clone()
        };
        self.workspace
            .update_connection(connection, name, SessionSpec::ModbusMaster(spec));
        self.save(cx);
        if self.is_running(connection) {
            self.connect(connection, cx);
        }
        self.show_toast(format!("Word order set to {}.", order.name()), false, cx);
        cx.notify();
    }

    /// "Import point list…": read a `modbus-point-list.csv` into the
    /// editor's blocks (a new connection's untouched default block is
    /// replaced), with its unit ID, poll interval and word order.
    pub fn import_point_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = std::fs::read(&path)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .map_err(|error| format!("Cannot read {}: {error}", path.display()));
            let _ = this.update_in(cx, |model, window, cx| match read {
                Ok(text) => model.apply_point_list(&text, window, cx),
                Err(message) => model.show_toast(message, true, cx),
            });
        })
        .detach();
    }

    /// A point list's text into the open Modbus editor.
    pub fn apply_point_list(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let imported = match point_list::import(text) {
            Ok(imported) => imported,
            Err(message) => {
                self.show_toast(message, true, cx);
                return;
            }
        };
        let Some(editor) = self.editor_mut() else {
            return;
        };
        if editor.kind != EditorKind::Master || editor.locked {
            return;
        }
        let current = editor.master_form(cx);
        if editor.editing.is_none() && is_untouched(&current) {
            editor.blocks.clear();
        }
        let points = imported.blocks.len();
        for block in imported.blocks {
            editor.push_mapped_block(block, window, cx);
        }
        if let Some(order) = imported.word_order {
            editor.word_order = order;
        }
        if let Some(unit) = imported.unit_id {
            editor
                .unit
                .update(cx, |input, cx| input.set_text(unit.to_string(), cx));
        }
        if let Some(poll) = imported
            .poll_ms
            .filter(|poll| (20..=3_600_000).contains(poll))
        {
            editor
                .poll
                .update(cx, |input, cx| input.set_text(poll.to_string(), cx));
        }
        editor.error = None;
        let mut message = format!(
            "Imported {points} {} for {}. Save to keep them.",
            if points == 1 { "point" } else { "points" },
            if imported.device.is_empty() {
                "the device"
            } else {
                imported.device.as_str()
            }
        );
        if let Some(first) = imported.warnings.first() {
            message.push(' ');
            message.push_str(first);
            if imported.warnings.len() > 1 {
                message.push_str(&format!(" (+{} more)", imported.warnings.len() - 1));
            }
        }
        let warn = !imported.warnings.is_empty();
        self.show_toast(message, warn, cx);
        cx.notify();
    }

    /// "Export point list…": the editor's connection as it would be saved,
    /// as `modbus-point-list.csv`.
    pub fn export_point_list(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor_mut() else {
            return;
        };
        let form = editor.master_form(cx);
        let (name, spec) = match form.build() {
            Ok(built) => built,
            // The link isn't needed for the list: export what the blocks give.
            Err(error) if !matches!(error.field, vt_app_core::forms::Field::Block(..)) => {
                let mut form = form;
                form.host = "127.0.0.1".into();
                form.serial.port = "-".into();
                match form.build() {
                    Ok(built) => built,
                    Err(error) => {
                        editor.error = Some(error);
                        cx.notify();
                        return;
                    }
                }
            }
            Err(error) => {
                editor.error = Some(error);
                cx.notify();
                return;
            }
        };
        let csv = point_list::export(&name, &spec);
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let directory = home
            .as_ref()
            .map(|home| home.join("Documents"))
            .filter(|documents| documents.is_dir())
            .or(home)
            .unwrap_or_else(std::env::temp_dir);
        let suggested = format!(
            "{} {}",
            super::serial::file_stem(&name),
            point_list::FILE_NAME
        );
        let answer = cx.prompt_for_new_path(&directory, Some(suggested.as_str()));
        cx.spawn(async move |this, cx| {
            let picked = answer.await;
            let _ = this.update(cx, |model, cx| match picked {
                Ok(Ok(Some(path))) => match std::fs::write(&path, csv) {
                    Ok(()) => model.show_toast(
                        format!("Saved the point list to {}.", path.display()),
                        false,
                        cx,
                    ),
                    Err(error) => model.show_toast(
                        format!("Cannot save {}: {error}", path.display()),
                        true,
                        cx,
                    ),
                },
                Ok(Err(error)) => {
                    model.show_toast(format!("The save panel failed: {error}"), true, cx);
                }
                Ok(Ok(None)) | Err(_) => {}
            });
        })
        .detach();
    }
}

/// "Added 81 points from Eastron SDM630-Modbus V2 (checked against the
/// manufacturer's document). Save to keep them."
fn added_message(map: &DeviceMap, points: usize, connection: bool) -> String {
    let mut message = format!(
        "{} {points} {} from {}. ",
        if connection { "Set up with" } else { "Added" },
        if points == 1 { "point" } else { "points" },
        map.title()
    );
    if map.word_order().is_none() && map.has_multi_word() {
        message.push_str(
            "The manual doesn't state the word order: check a 32-bit value with Decode in all \
             orders in the inspector. ",
        );
    }
    message.push_str("Save to keep it.");
    message
}

/// A new connection's form as it opens: nothing typed, the one default
/// block. The library replaces it rather than adding beside it.
pub fn is_untouched(form: &MasterForm) -> bool {
    let default = MasterForm::from_spec("", &ModbusMasterSpec::default());
    form.blocks == default.blocks
}

/// Bring `current` up to date with voltrus.id: `None` when nothing changed.
fn refresh(current: &Library, dir: Option<&std::path::Path>) -> Result<Option<Library>, String> {
    let answers = vt_store::library::fetch_all(&[vt_app_core::library::INDEX_URL.to_owned()]);
    let text = answers
        .into_iter()
        .next()
        .unwrap_or_else(|| Err("no answer".into()))?;
    let index = Index::parse(&text)?;
    let stale = current.stale(&index);
    let removed = current
        .index
        .devices
        .iter()
        .any(|known| index.devices.iter().all(|entry| entry.id != known.id));
    if stale.is_empty() && !removed {
        return Ok(None);
    }
    let site = if index.site.is_empty() {
        vt_app_core::library::SITE.to_owned()
    } else {
        index.site.trim_end_matches('/').to_owned()
    };
    let urls: Vec<String> = stale
        .iter()
        .map(|entry| format!("{site}{}", entry.map))
        .collect();
    let fetched: Vec<DeviceMap> = vt_store::library::fetch_all(&urls)
        .into_iter()
        .filter_map(|answer| answer.ok().and_then(|text| DeviceMap::parse(&text).ok()))
        .collect();
    let updated = current.updated(index, fetched);
    if let Some(dir) = dir
        && let Err(error) = updated.save_cache(dir)
    {
        eprintln!("register library: {error}");
    }
    Ok(Some(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_connections_default_block_counts_as_untouched() {
        let form = MasterForm::from_spec("Modbus device", &ModbusMasterSpec::default());
        assert!(is_untouched(&form));
        let map = Library::bundled().map("eastron/sdm630").unwrap();
        assert!(!is_untouched(&map.master_form(map.block_forms(&[]))));
    }

    #[test]
    fn the_message_says_what_was_added_and_when_the_order_is_unconfirmed() {
        let library = Library::bundled();
        let checked = library.map("eastron/sdm630").unwrap();
        assert_eq!(
            added_message(checked, 81, false),
            "Added 81 points from Eastron SDM630-Modbus V2. Save to keep it."
        );
        let unconfirmed = library
            .maps
            .values()
            .find(|map| map.word_order().is_none() && map.has_multi_word())
            .unwrap();
        assert!(added_message(unconfirmed, 2, true).contains("Decode in all orders"));
    }

    #[test]
    fn a_map_added_as_points_keeps_the_names_and_types_in_the_spec() {
        let map = Library::bundled().map("schneider-electric/pm5560").unwrap();
        let blocks: Vec<vt_app_core::forms::BlockForm> = map.block_forms(&[]);
        let mut form = map.master_form(blocks);
        form.host = "10.0.0.5".into();
        let (name, spec) = form.build().unwrap();
        assert_eq!(name, "Schneider Electric PM5560");
        assert_eq!(spec.point_count(), map.registers.len() - map.skipped());
    }
}
