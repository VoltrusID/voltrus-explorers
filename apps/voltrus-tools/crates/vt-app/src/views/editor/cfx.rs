//! The IPC-CFX editors: a client of a broker or an endpoint, and the SMT line simulator.

use gpui::prelude::*;
use gpui::{AnyElement, Context, div, px};
use vt_ui::Icon;
use vt_ui::components::{Button, checkbox, field, truncated};
use vt_ui::theme::*;

use super::cnc::{group, hint};
use super::{on_edit, row};
use crate::model::AppModel;
use crate::model::editor::Editor;

pub fn client(editor: &Editor, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let fields = &editor.cfx;
    let tls = fields
        .url
        .read(cx)
        .value()
        .trim()
        .to_ascii_lowercase()
        .starts_with("amqps://");
    let chosen = !fields.ca_pem.is_empty();
    let accept_any = fields.accept_invalid_certs;
    div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .child(field("Name", editor.name.clone(), cx))
        .child(
            group("Broker or endpoint", cx)
                .child(field("Address", fields.url.clone(), cx))
                .child(hint(
                    "amqp:// on port 5672, amqps:// (TLS) on 5671. A broker (RabbitMQ, ActiveMQ Artemis, Azure Service Bus, Solace…) or one endpoint's own AMQP listener.",
                    cx,
                ))
                .child(
                    row()
                        .child(div().flex_1().child(field("User name", fields.username.clone(), cx)))
                        .child(div().flex_1().child(field("Password", fields.password.clone(), cx)))
                        .child(div().w(px(150.0)).child(field("Virtual host", fields.virtual_host.clone(), cx))),
                )
                .child(hint(
                    "SASL PLAIN with a user name, anonymous without. RabbitMQ picks its virtual host from vhost:<name>.",
                    cx,
                )),
        )
        .when(tls, |this| {
            this.child(
                group("TLS", cx)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACE_5)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(FONT_SMALL)
                                    .text_color(if chosen { theme.fg } else { theme.fg_dim })
                                    .child(truncated(if chosen {
                                        format!("CA certificate: {}", fields.ca_file)
                                    } else {
                                        "The server's certificate is checked against the built-in web roots".to_owned()
                                    })),
                            )
                            .when(chosen, |this| {
                                this.child(
                                    Button::new("cfx-ca-clear", "Remove")
                                        .compact()
                                        .ghost()
                                        .on_click(on_edit(cx, |editor| {
                                            editor.cfx.ca_pem.clear();
                                            editor.cfx.ca_file.clear();
                                        })),
                                )
                            })
                            .child(
                                Button::new("cfx-ca", if chosen { "Change…" } else { "Add CA certificate…" })
                                    .icon(Icon::Lock)
                                    .compact()
                                    .on_click(cx.listener(|model, _, _, cx| model.choose_cfx_ca(cx))),
                            ),
                    )
                    .child(checkbox(
                        "cfx-accept-any",
                        accept_any,
                        "Accept any certificate (a lab broker with a self-signed one; never on a plant network)",
                        on_edit(cx, |editor| editor.cfx.accept_invalid_certs = !editor.cfx.accept_invalid_certs),
                        cx,
                    )),
            )
        })
        .child(
            group("Receive", cx)
                .child(field("Addresses", fields.addresses.clone(), cx))
                .child(hint(
                    "Comma-separated. A queue bound to the CFX exchange (RabbitMQ: /queues/<name>), a topic address, or any address of an endpoint that publishes itself. Empty: requests only.",
                    cx,
                )),
        )
        .child(
            group("Requests and OEE", cx)
                .child(
                    row()
                        .child(div().w(px(200.0)).child(field("This side's CFX handle", fields.handle.clone(), cx)))
                        .child(div().flex_1().child(field("Ideal cycle (s)", fields.ideal_cycles.clone(), cx))),
                )
                .child(hint(
                    "Requests go point to point to an endpoint's request address, as the CFX SDK sends them, from this handle. OEE performance compares each station with its ideal cycle; a station without one is compared with its fastest cycle.",
                    cx,
                )),
        )
        .into_any_element()
}

pub fn simulator(editor: &Editor, cx: &mut Context<AppModel>) -> AnyElement {
    let fields = &editor.cfx;
    let new = editor.editing.is_none();
    let add_client = editor.add_client;
    div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .child(field("Name", editor.name.clone(), cx))
        .child(
            row()
                .child(div().flex_1().child(field("Listen on", fields.sim_bind.clone(), cx)))
                .child(div().w(px(120.0)).child(field("TCP port", fields.sim_port.clone(), cx))),
        )
        .child(hint(
            "An AMQP 1.0 endpoint, as a CFX machine's own listener: 0.0.0.0 opens it to the network. 5672 is usually a local broker's, so the simulator takes 5673.",
            cx,
        ))
        .child(
            group("Line", cx)
                .child(
                    row()
                        .child(div().flex_1().child(field("Handle prefix", fields.sim_prefix.clone(), cx)))
                        .child(div().w(px(120.0)).child(field("Takt (s)", fields.sim_takt.clone(), cx))),
                )
                .child(hint(
                    "A placer, a reflow oven and an AOI with a barcode reader: <prefix>.PLACER01, .REFLOW01 and .AOI01. Each publishes its state, faults, work, materials, reads and results, and answers GetEndpointInformation, AreYouThere and IdentifyUnits.",
                    cx,
                )),
        )
        .child(
            group("Sign-in", cx)
                .child(
                    row()
                        .child(div().flex_1().child(field("User name", fields.sim_username.clone(), cx)))
                        .child(div().flex_1().child(field("Password", fields.sim_password.clone(), cx))),
                )
                .child(hint("Empty: clients connect anonymously.", cx)),
        )
        .when(new, |this| {
            this.child(checkbox(
                "cfx-add-client",
                add_client,
                "Also add a client that watches it, side by side",
                on_edit(cx, |editor| editor.add_client = !editor.add_client),
                cx,
            ))
        })
        .into_any_element()
}
