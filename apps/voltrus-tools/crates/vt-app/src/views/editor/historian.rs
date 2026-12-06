//! The historian sheet of the connection editor: which historian, its database, the sign-in, the
//! Timescale / PostgreSQL column mapping, and "Test connection".

use gpui::prelude::*;
use gpui::{AnyElement, Context, div, px};
use vt_app_core::forms::{HistorianKind, IGNITION_DATABASES, TLS_MODES, tls_name};
use vt_ui::Icon;
use vt_ui::components::{Button, Segment, checkbox, field, section_label, segmented};
use vt_ui::theme::*;

use super::{on_edit, row};
use crate::model::AppModel;
use crate::model::editor::Editor;

fn hint(text: impl Into<gpui::SharedString>, cx: &Context<AppModel>) -> impl IntoElement {
    div()
        .text_size(FONT_SMALL)
        .text_color(theme(cx).fg_dim)
        .child(text.into())
}

fn group(label: &'static str, cx: &Context<AppModel>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(SPACE_5)
        .child(section_label(label, cx))
}

pub(super) fn client(editor: &Editor, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let fields = &editor.historian;
    let kind = fields.kind;

    let kinds = segmented(
        "historian-kind",
        HistorianKind::ALL
            .into_iter()
            .map(|option| {
                Segment::new(
                    option.name(),
                    kind == option,
                    on_edit(cx, move |editor| {
                        editor.historian.kind = option;
                        editor.historian.tested = None;
                    }),
                )
            })
            .collect(),
        cx,
    );

    let mut body = div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .child(field("Name", editor.name.clone(), cx))
        .child(group("Historian", cx).child(kinds).child(hint(
            match kind {
                HistorianKind::Ignition => {
                    "The Ignition SQL historian (8.1 and 8.3) on PostgreSQL, SQL Server or MySQL / MariaDB: its sqlth_* tables and monthly partitions."
                }
                HistorianKind::TimeSeries => {
                    "A TimescaleDB hypertable or a plain PostgreSQL table: one row per sample (narrow) or one column per tag (wide)."
                }
                HistorianKind::Demo => {
                    "A built-in Ignition historian with 30 days of a pump, a tank and a motor, generated on this computer. It goes on storing while connected."
                }
            },
            cx,
        )));

    if kind != HistorianKind::Demo {
        let databases = segmented(
            "historian-db",
            IGNITION_DATABASES
                .into_iter()
                .map(|db| {
                    Segment::new(
                        db.label(),
                        fields.db == db,
                        cx.listener(move |model, _, _, cx| {
                            if let Some(editor) = model.editor_mut() {
                                editor.historian.set_db(db, cx);
                                editor.error = None;
                                cx.notify();
                            }
                        }),
                    )
                })
                .collect(),
            cx,
        );
        let tls = segmented(
            "historian-tls",
            TLS_MODES
                .into_iter()
                .map(|mode| {
                    Segment::new(
                        tls_name(mode),
                        fields.tls == mode,
                        on_edit(cx, move |editor| editor.historian.tls = mode),
                    )
                })
                .collect(),
            cx,
        );
        let mut database = group("Database", cx);
        if kind == HistorianKind::Ignition {
            database = database.child(databases);
        }
        database = database
            .child(
                row()
                    .child(div().flex_1().child(field("Host", fields.host.clone(), cx)))
                    .child(
                        div()
                            .w(px(90.0))
                            .child(field("Port", fields.port.clone(), cx)),
                    )
                    .child(
                        div()
                            .w(px(170.0))
                            .child(field("Database", fields.database.clone(), cx)),
                    ),
            )
            .child(
                row()
                    .child(div().flex_1().child(field("User", fields.user.clone(), cx)))
                    .child(
                        div()
                            .flex_1()
                            .child(field("Password", fields.password.clone(), cx)),
                    ),
            )
            .child(hint(
                "SQL logins only for now. A login with read access alone is best; Tools never writes, and sessions run read-only where the database allows. The password is kept in this computer's keychain.",
                cx,
            ))
            .child(field("TLS", tls, cx))
            .child(checkbox(
                "historian-trust",
                fields.trust_server_certificate,
                "Trust the server's certificate (self-signed SQL Server)",
                on_edit(cx, |editor| {
                    editor.historian.trust_server_certificate =
                        !editor.historian.trust_server_certificate;
                }),
                cx,
            ));
        body = body.child(database);
    }

    match kind {
        HistorianKind::Ignition => {
            body = body.child(
                group("Ignition", cx)
                    .child(field("Tag provider", fields.provider.clone(), cx))
                    .child(hint(
                        "Empty reads every gateway and provider; Test lists the ones stored here.",
                        cx,
                    )),
            );
        }
        HistorianKind::TimeSeries => {
            let shape = segmented(
                "historian-shape",
                [
                    (false, "Narrow: one row per sample"),
                    (true, "Wide: a column per tag"),
                ]
                .into_iter()
                .map(|(wide, label)| {
                    Segment::new(
                        label,
                        fields.wide == wide,
                        on_edit(cx, move |editor| editor.historian.wide = wide),
                    )
                })
                .collect(),
                cx,
            );
            let mut mapping = group("Table", cx)
                .child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .child(field("Table", fields.table.clone(), cx)),
                        )
                        .child(div().w(px(130.0)).child(field(
                            "Time column",
                            fields.time.clone(),
                            cx,
                        )))
                        .child(
                            div()
                                .w(px(110.0))
                                .child(field("Zone", fields.zone.clone(), cx)),
                        ),
                )
                .child(checkbox(
                    "historian-epoch",
                    fields.epoch_seconds,
                    "An integer time column holds seconds (else milliseconds)",
                    on_edit(cx, |editor| {
                        editor.historian.epoch_seconds = !editor.historian.epoch_seconds;
                    }),
                    cx,
                ))
                .child(shape);
            if fields.wide {
                mapping = mapping.child(field("Tag columns", fields.columns.clone(), cx));
            } else {
                mapping = mapping
                    .child(
                        row()
                            .child(div().flex_1().child(field("Tag", fields.tag.clone(), cx)))
                            .child(
                                div()
                                    .flex_1()
                                    .child(field("Value", fields.value.clone(), cx)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .child(field("Quality", fields.quality.clone(), cx)),
                            )
                            .child(
                                div()
                                    .w(px(110.0))
                                    .child(field("Good =", fields.good.clone(), cx)),
                            ),
                    )
                    .child(
                        row()
                            .child(
                                div()
                                    .flex_1()
                                    .child(field("Tag table", fields.tag_table.clone(), cx)),
                            )
                            .child(
                                div()
                                    .w(px(110.0))
                                    .child(field("Id column", fields.tag_id.clone(), cx)),
                            )
                            .child(
                                div()
                                    .w(px(130.0))
                                    .child(field("Name column", fields.tag_name.clone(), cx)),
                            ),
                    )
                    .child(hint(
                        "Without a tag table, tags are found in the last 7 days of samples: an index on the tag column keeps that quick.",
                        cx,
                    ));
            }
            body = body.child(mapping);
        }
        HistorianKind::Demo => {}
    }

    body = body.child(
        group("Reading", cx).child(
            row()
                .child(div().w(px(150.0)).child(field(
                    "Query timeout (s)",
                    fields.timeout.clone(),
                    cx,
                )))
                .child(div().w(px(170.0)).child(field(
                    "Latest values every (s)",
                    fields.poll.clone(),
                    cx,
                ))),
        ),
    );

    // "Test connection" and what it found.
    let testing = fields.probe.is_some();
    let result: AnyElement = match &fields.tested {
        _ if testing => hint("Connecting…", cx).into_any_element(),
        None => hint(
            "Test connects once, checks the schema and counts the tags.",
            cx,
        )
        .into_any_element(),
        Some(Ok(info)) => {
            let mut lines = vec![format!(
                "{} · {} · {} tags",
                info.server, info.schema, info.tag_count
            )];
            if let Some((from, to)) = info.span_ms {
                lines.push(format!(
                    "Stored {} → {}",
                    crate::model::historian::local_time(from, false),
                    crate::model::historian::local_time(to, false)
                ));
            }
            lines.extend(
                info.details
                    .iter()
                    .filter(|(_, value)| !value.is_empty())
                    .map(|(label, value)| format!("{label}: {value}")),
            );
            div()
                .flex()
                .items_start()
                .gap(SPACE_3)
                .child(vt_ui::icon(Icon::CircleCheck, ICON_MD, theme.success))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .text_size(FONT_SMALL)
                        .children(lines.into_iter().map(|line| div().child(line))),
                )
                .into_any_element()
        }
        Some(Err(error)) => div()
            .flex()
            .items_start()
            .gap(SPACE_3)
            .child(vt_ui::icon(Icon::CircleAlert, ICON_MD, theme.danger))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(FONT_SMALL)
                    .text_color(theme.danger)
                    .child(error.clone()),
            )
            .into_any_element(),
    };
    body.child(
        div()
            .flex()
            .items_start()
            .gap(SPACE_6)
            .child(
                Button::new("historian-test", "Test connection")
                    .icon(Icon::Plug)
                    .compact()
                    .disabled(testing)
                    .on_click(cx.listener(|model, _, _, cx| model.test_historian(cx))),
            )
            .child(div().flex_1().min_w_0().pt(px(3.0)).child(result)),
    )
    .into_any_element()
}
