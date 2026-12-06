//! The historian fields of the connection editor, and "Test connection".

use gpui::{App, AppContext as _, Context, Entity};
use vt_app_core::forms::{HistorianForm, HistorianKind};
use vt_protocol::{
    Command as EngineCommand, HistorianDbKind, HistorianInfo, HistorianRequest, HistorianTagSet,
    HistorianTls, SessionId, SessionSpec,
};
use vt_ui::text_input::{InputKind, TextInput};

use super::{AppModel, EditorKind, input};

pub const NEW_HISTORIAN_NAME: &str = "Historian";

pub struct HistorianFields {
    pub kind: HistorianKind,
    pub db: HistorianDbKind,
    pub host: Entity<TextInput>,
    pub port: Entity<TextInput>,
    pub database: Entity<TextInput>,
    pub user: Entity<TextInput>,
    pub password: Entity<TextInput>,
    pub tls: HistorianTls,
    pub trust_server_certificate: bool,
    pub provider: Entity<TextInput>,
    pub table: Entity<TextInput>,
    pub time: Entity<TextInput>,
    pub wide: bool,
    pub tag: Entity<TextInput>,
    pub value: Entity<TextInput>,
    pub quality: Entity<TextInput>,
    pub good: Entity<TextInput>,
    pub tag_table: Entity<TextInput>,
    pub tag_id: Entity<TextInput>,
    pub tag_name: Entity<TextInput>,
    pub columns: Entity<TextInput>,
    pub zone: Entity<TextInput>,
    pub epoch_seconds: bool,
    pub timeout: Entity<TextInput>,
    pub poll: Entity<TextInput>,
    tag_sets: Vec<HistorianTagSet>,
    demo_end_ms: Option<i64>,
    /// "Test connection" is waiting for this request.
    pub probe: Option<SessionId>,
    /// What the last test found.
    pub tested: Option<Result<HistorianInfo, String>>,
}

impl HistorianFields {
    pub(super) fn new(spec: Option<&SessionSpec>, cx: &mut Context<AppModel>) -> Self {
        let form = match spec {
            Some(SessionSpec::HistorianClient(spec)) => HistorianForm::from_spec("", spec),
            _ => HistorianForm::blank(""),
        };
        let mono = |text: String, placeholder: &'static str, cx: &mut Context<AppModel>| {
            input(text, placeholder, InputKind::Text, true, cx)
        };
        Self {
            kind: form.kind,
            db: form.db,
            host: mono(form.host, "10.0.4.20", cx),
            port: input(form.port, "5432", InputKind::Unsigned, true, cx),
            database: mono(form.database, "ignition", cx),
            user: input(form.user, "historian_ro", InputKind::Text, false, cx),
            password: cx.new(|cx| {
                TextInput::new(cx)
                    .text(form.password)
                    .placeholder("none")
                    .secure()
            }),
            tls: form.tls,
            trust_server_certificate: form.trust_server_certificate,
            provider: mono(form.provider, "all providers", cx),
            table: mono(form.table, "plant.readings", cx),
            time: mono(form.time, "time", cx),
            wide: form.wide,
            tag: mono(form.tag, "tag", cx),
            value: mono(form.value, "value", cx),
            quality: mono(form.quality, "none", cx),
            good: mono(form.good, "192", cx),
            tag_table: mono(form.tag_table, "none", cx),
            tag_id: mono(form.tag_id, "id", cx),
            tag_name: mono(form.tag_name, "name", cx),
            columns: mono(form.columns, "every numeric column", cx),
            zone: mono(form.zone, "UTC", cx),
            epoch_seconds: form.epoch_seconds,
            timeout: input(form.timeout_s, "30", InputKind::Unsigned, true, cx),
            poll: input(form.poll_s, "never", InputKind::Unsigned, true, cx),
            tag_sets: form.tag_sets,
            demo_end_ms: form.demo_end_ms,
            probe: None,
            tested: None,
        }
    }

    pub(super) fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![
            self.host.clone(),
            self.port.clone(),
            self.database.clone(),
            self.user.clone(),
            self.password.clone(),
            self.provider.clone(),
            self.table.clone(),
            self.time.clone(),
            self.tag.clone(),
            self.value.clone(),
            self.quality.clone(),
            self.good.clone(),
            self.tag_table.clone(),
            self.tag_id.clone(),
            self.tag_name.clone(),
            self.columns.clone(),
            self.zone.clone(),
            self.timeout.clone(),
            self.poll.clone(),
        ]
    }

    fn text(field: &Entity<TextInput>, cx: &App) -> String {
        field.read(cx).value().to_owned()
    }

    pub fn form(&self, name: String, cx: &App) -> HistorianForm {
        let t = |field: &Entity<TextInput>| Self::text(field, cx);
        HistorianForm {
            name,
            kind: self.kind,
            db: self.db,
            host: t(&self.host),
            port: t(&self.port),
            database: t(&self.database),
            user: t(&self.user),
            password: t(&self.password),
            tls: self.tls,
            trust_server_certificate: self.trust_server_certificate,
            provider: t(&self.provider),
            table: t(&self.table),
            time: t(&self.time),
            wide: self.wide,
            tag: t(&self.tag),
            value: t(&self.value),
            quality: t(&self.quality),
            good: t(&self.good),
            tag_table: t(&self.tag_table),
            tag_id: t(&self.tag_id),
            tag_name: t(&self.tag_name),
            columns: t(&self.columns),
            zone: t(&self.zone),
            epoch_seconds: self.epoch_seconds,
            timeout_s: t(&self.timeout),
            poll_s: t(&self.poll),
            tag_sets: self.tag_sets.clone(),
            demo_end_ms: self.demo_end_ms,
        }
    }

    /// Picks the database: its default port replaces the old one's.
    pub fn set_db(&mut self, db: HistorianDbKind, cx: &mut App) {
        let old = self.db.default_port().to_string();
        self.db = db;
        let port = db.default_port().to_string();
        self.port.update(cx, |input, cx| {
            if input.value().trim().is_empty() || input.value().trim() == old {
                input.set_text(port, cx);
            }
        });
        self.tested = None;
    }
}

impl AppModel {
    /// "Test connection": connects with the form's settings and shows what it found.
    pub fn test_historian(&mut self, cx: &mut Context<Self>) {
        self.next_session += 1;
        let id = SessionId(self.next_session);
        let Some(editor) = self.editor_mut() else {
            return;
        };
        if editor.kind != EditorKind::HistorianClient {
            return;
        }
        let name = editor.name.read(cx).value().to_owned();
        match editor.historian.form(name, cx).build() {
            Ok((_, spec)) => {
                editor.error = None;
                editor.historian.probe = Some(id);
                editor.historian.tested = None;
                self.engine.send(EngineCommand::Historian {
                    session: id,
                    request: HistorianRequest::Probe {
                        spec: Box::new(spec),
                    },
                });
            }
            Err(error) => editor.error = Some(error),
        }
        cx.notify();
    }
}
