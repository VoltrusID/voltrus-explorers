//! The IPC-CFX editors: a client of a broker or an endpoint, and the SMT line simulator.

use gpui::prelude::*;
use gpui::{AnyElement, ClickEvent, Context, SharedString, Window, div, px};
use vt_app_core::ConnectionId;
use vt_protocol::{CfxAuthMode, is_pkcs12_name};
use vt_ui::Icon;
use vt_ui::components::{Button, Segment, checkbox, field, segmented, truncated};
use vt_ui::theme::*;

use super::cnc::{group, hint};
use super::{on_edit, row};
use crate::model::AppModel;
use crate::model::cfx::CfxFile;
use crate::model::editor::Editor;

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static>;

/// A chosen file (or what happens without one), with Remove and Choose buttons.
fn file_row(
    id: &'static str,
    text: String,
    chosen: bool,
    choose_label: &'static str,
    file: CfxFile,
    clear: Option<OnClick>,
    cx: &mut Context<AppModel>,
) -> gpui::Div {
    let theme = theme(cx).clone();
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
                .child(truncated(text)),
        )
        .when_some(clear.filter(|_| chosen), |this, clear| {
            this.child(
                Button::new(SharedString::from(format!("{id}-clear")), "Remove")
                    .compact()
                    .ghost()
                    .on_click(clear),
            )
        })
        .child(
            Button::new(
                SharedString::from(id),
                if chosen { "Change…" } else { choose_label },
            )
            .icon(Icon::File)
            .compact()
            .on_click(cx.listener(move |model, _, _, cx| model.choose_cfx_file(file, cx))),
        )
}

fn described(file: &str, pem: &str) -> String {
    match vt_engine::cfx_tls::summary(pem) {
        Some(summary) => format!("{file} · {summary}"),
        None => file.to_owned(),
    }
}

/// The client's sign-in: none, a user name and password, or a client certificate.
fn sign_in(editor: &Editor, cx: &mut Context<AppModel>) -> gpui::Div {
    let fields = &editor.cfx;
    let mode = fields.auth;
    let modes = segmented(
        "cfx-auth",
        CfxAuthMode::ALL
            .into_iter()
            .map(|choice| {
                Segment::new(
                    choice.label(),
                    mode == choice,
                    on_edit(cx, move |editor| editor.cfx.auth = choice),
                )
            })
            .collect(),
        cx,
    );
    let virtual_host =
        div()
            .w(px(150.0))
            .child(field("Virtual host", fields.virtual_host.clone(), cx));
    let group = group("Sign-in", cx).child(div().flex().child(modes));
    match mode {
        CfxAuthMode::None => group
            .child(row().child(div().flex_1()).child(virtual_host))
            .child(hint(
                "SASL ANONYMOUS. RabbitMQ picks its virtual host from vhost:<name>.",
                cx,
            )),
        CfxAuthMode::Password => group
            .child(
                row()
                    .child(div().flex_1().child(field("User name", fields.username.clone(), cx)))
                    .child(div().flex_1().child(field("Password", fields.password.clone(), cx)))
                    .child(virtual_host),
            )
            .child(hint(
                "SASL PLAIN; use amqps:// so the password is not sent in the clear. RabbitMQ picks its virtual host from vhost:<name>.",
                cx,
            )),
        CfxAuthMode::Certificate => {
            let bundle = is_pkcs12_name(&fields.client_cert_file);
            let cert_chosen = !fields.client_cert_file.is_empty();
            let key_chosen = !fields.client_key_pem.is_empty();
            let cert_text = if !cert_chosen {
                "No client certificate chosen (PEM, or a .p12 / .pfx bundle with its key)".to_owned()
            } else if bundle {
                format!("Certificate and key: {}", fields.client_cert_file)
            } else {
                format!("Certificate: {}", described(&fields.client_cert_file, &fields.client_cert_pem))
            };
            group
                .child(file_row(
                    "cfx-client-cert",
                    cert_text,
                    cert_chosen,
                    "Choose certificate…",
                    CfxFile::ClientCert,
                    Some(Box::new(on_edit(cx, |editor| {
                        let fields = &mut editor.cfx;
                        fields.client_cert_file.clear();
                        fields.client_cert_pem.clear();
                        fields.client_pkcs12.clear();
                    }))),
                    cx,
                ))
                .when(!bundle, |this| {
                    this.child(file_row(
                        "cfx-client-key",
                        if key_chosen {
                            format!("Private key: {}", fields.client_key_file)
                        } else {
                            "No private key chosen (PEM: PKCS#8, RSA or EC; encrypted PKCS#8 takes its password)".to_owned()
                        },
                        key_chosen,
                        "Choose private key…",
                        CfxFile::ClientKey,
                        Some(Box::new(on_edit(cx, |editor| {
                            editor.cfx.client_key_file.clear();
                            editor.cfx.client_key_pem.clear();
                        }))),
                        cx,
                    ))
                })
                .child(
                    row()
                        .child(div().flex_1().child(field(
                            if bundle { "Bundle password" } else { "Key password" },
                            fields.client_key_password.clone(),
                            cx,
                        )))
                        .child(virtual_host),
                )
                .child(hint(
                    "Mutual TLS: the certificate goes in the TLS handshake and the server signs this client in as its subject (SASL EXTERNAL). Needs amqps://. The key and its password stay in this computer's password vault. On RabbitMQ: the rabbitmq_auth_mechanism_ssl plugin and a user named after the certificate's common name.",
                    cx,
                ))
        }
    }
}

pub fn client(
    editor: &Editor,
    simulators: &[(String, ConnectionId, String)],
    cx: &mut Context<AppModel>,
) -> AnyElement {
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
                )),
        )
        .child(sign_in(editor, cx))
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
                    .when(!simulators.is_empty(), |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(SPACE_4)
                                .child(
                                    div()
                                        .text_size(FONT_SMALL)
                                        .text_color(theme.fg_dim)
                                        .child("Trust a simulator here:"),
                                )
                                .children(simulators.iter().map(|(name, id, fingerprint)| {
                                    let id = *id;
                                    let short: String = fingerprint.chars().take(11).collect();
                                    Button::new(
                                        SharedString::from(format!("cfx-trust-{}", id.0)),
                                        format!("{name} ({short}…)"),
                                    )
                                    .icon(Icon::Lock)
                                    .compact()
                                    .ghost()
                                    .on_click(cx.listener(move |model, _, _, cx| {
                                        model.trust_cfx_simulator(id, cx)
                                    }))
                                })),
                        )
                    })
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
        .child(encryption(editor, cx))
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

/// The simulator's TLS: its certificate (from its own CA, or the user's), and client certificates.
fn encryption(editor: &Editor, cx: &mut Context<AppModel>) -> gpui::Div {
    let theme = theme(cx).clone();
    let fields = &editor.cfx;
    let tls = fields.sim_tls;
    let group = group("Encryption", cx).child(checkbox(
        "cfx-sim-tls",
        tls,
        "Listen with TLS (AMQPS): clients connect with amqps://",
        cx.listener(|model, _: &ClickEvent, _, cx| model.toggle_cfx_simulator_tls(cx)),
        cx,
    ));
    if !tls {
        return group.child(hint(
            "Plain AMQP: what clients send, passwords included, crosses the network readable.",
            cx,
        ));
    }
    let own = fields.sim_own_certificate;
    let sources = segmented(
        "cfx-sim-cert-source",
        vec![
            Segment::new(
                "From the simulator's own CA",
                !own,
                on_edit(cx, |editor| editor.cfx.sim_own_certificate = false),
            ),
            Segment::new(
                "My own certificate",
                own,
                on_edit(cx, |editor| editor.cfx.sim_own_certificate = true),
            ),
        ],
        cx,
    );
    let fingerprint = vt_engine::cfx_tls::fingerprint(&fields.sim_ca_pem);
    let ca_subject = vt_engine::cfx_tls::summary(&fields.sim_ca_pem).unwrap_or_default();
    let group = group.child(div().flex().child(sources));
    let group = if own {
        let bundle = is_pkcs12_name(&fields.sim_cert_file);
        let cert_chosen = !fields.sim_cert_file.is_empty();
        let key_chosen = !fields.sim_key_pem.is_empty();
        group
            .child(file_row(
                "cfx-sim-cert",
                if !cert_chosen {
                    "No certificate chosen: the simulator's (PEM with its chain, or a .p12 / .pfx bundle)".to_owned()
                } else if bundle {
                    format!("Certificate and key: {}", fields.sim_cert_file)
                } else {
                    format!("Certificate: {}", described(&fields.sim_cert_file, &fields.sim_cert_pem))
                },
                cert_chosen,
                "Choose certificate…",
                CfxFile::SimCert,
                None,
                cx,
            ))
            .when(!bundle, |this| {
                this.child(file_row(
                    "cfx-sim-key",
                    if key_chosen {
                        format!("Private key: {}", fields.sim_key_file)
                    } else {
                        "No private key chosen".to_owned()
                    },
                    key_chosen,
                    "Choose private key…",
                    CfxFile::SimKey,
                    None,
                    cx,
                ))
            })
            .child(row().child(div().w(px(260.0)).child(field(
                if bundle { "Bundle password" } else { "Key password" },
                fields.sim_key_password.clone(),
                cx,
            ))))
            .child(hint(
                "Clients check this certificate against their own trusted CAs; its names must include the address they connect to.",
                cx,
            ))
    } else {
        group
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_5)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(SPACE_2)
                            .child(
                                div()
                                    .text_size(FONT_SMALL)
                                    .text_color(theme.fg)
                                    .child(truncated(format!("CA: {ca_subject}"))),
                            )
                            .child(
                                div()
                                    .text_size(FONT_SMALL)
                                    .font_family(MONO)
                                    .text_color(theme.fg_dim)
                                    .child(truncated(format!("SHA-256 {fingerprint}"))),
                            ),
                    )
                    .child(
                        Button::new("cfx-sim-ca-new", "New CA")
                            .icon(Icon::RefreshCw)
                            .compact()
                            .ghost()
                            .on_click(cx.listener(|model, _, _, cx| {
                                model.regenerate_cfx_simulator_ca(cx)
                            })),
                    )
                    .child(
                        Button::new("cfx-sim-ca-save", "Save CA certificate…")
                            .icon(Icon::Download)
                            .compact()
                            .on_click(cx.listener(|model, _, _, cx| model.save_cfx_simulator_ca(cx))),
                    ),
            )
            .child(hint(
                "Made on this computer for this simulator. Its server certificate (localhost, this computer's name and addresses) is signed by it at each start. Clients trust the simulator by trusting this CA: the client added beside it does already, other connections here pick it under TLS › Trust a simulator, other programs take the saved file. Check the fingerprint they show.",
                cx,
            ))
    };
    let client_ca_chosen = !fields.sim_client_ca_pem.is_empty();
    group
        .child(checkbox(
            "cfx-sim-require-cert",
            fields.sim_require_client_cert,
            "Require client certificates (mutual TLS)",
            on_edit(cx, |editor| {
                editor.cfx.sim_require_client_cert = !editor.cfx.sim_require_client_cert
            }),
            cx,
        ))
        .child(file_row(
            "cfx-sim-client-ca",
            if client_ca_chosen {
                format!(
                    "Also accepted: certificates from {}",
                    described(&fields.sim_client_ca_file, &fields.sim_client_ca_pem)
                )
            } else {
                "Client certificates from the simulator's CA are accepted".to_owned()
            },
            client_ca_chosen,
            "Add a client CA…",
            CfxFile::SimClientCa,
            Some(Box::new(on_edit(cx, |editor| {
                editor.cfx.sim_client_ca_file.clear();
                editor.cfx.sim_client_ca_pem.clear();
            }))),
            cx,
        ))
        .child(hint(
            "A client with a certificate signs in as its subject (SASL EXTERNAL). Required: clients without one are refused in the TLS handshake; the client added beside a new simulator gets a certificate from its CA.",
            cx,
        ))
}
