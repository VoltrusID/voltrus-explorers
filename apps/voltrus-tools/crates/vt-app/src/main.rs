//! Voltrus Tools: industrial protocol tools in one native window.

// Release builds on Windows are GUI programs: no console window beside the
// app. (`--version` still prints when its output is redirected.)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod cli_install;
mod deep_link;
mod demo;
mod feedback;
mod help_links;
#[cfg(target_os = "linux")]
mod linux_desktop;
mod model;
// The sold builds' licensing talks to StoreKit, the Keychain and the network: the interaction
// tests run in source builds.
#[cfg(all(test, not(any(feature = "store", feature = "license"))))]
mod ui_tests;
mod views;

use std::process::ExitCode;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point,
    px, size,
};
use std::path::Path;

use vt_app_core::{Workspace, store};
use vt_ui::theme::ThemeCatalog;

use model::{AppModel, Boot};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    // `--version`: print it and exit, before any window (install checks).
    if args.iter().skip(1).any(|arg| arg == "--version") {
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stdout(),
            "Voltrus Tools {}",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::SUCCESS;
    }
    let demo = match args.iter().position(|arg| arg == "--demo") {
        Some(index) => match args
            .get(index + 1)
            .and_then(|name| demo::Scenario::parse(name))
        {
            Some(scenario) => Some(scenario),
            None => {
                eprintln!(
                    "voltrus-tools: --demo takes one of {}",
                    demo::Scenario::NAMES.join(", ")
                );
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    // Source builds only: a fixed licence to see the store's sheets. A sold
    // build's licence comes from the App Store or its licence key alone.
    let preview = match args.iter().position(|arg| arg == "--licence-preview") {
        Some(index) if !vt_store::sells() => match args
            .get(index + 1)
            .and_then(|name| model::licence::Preview::parse(name))
        {
            Some(preview) => Some(preview),
            None => {
                eprintln!(
                    "voltrus-tools: --licence-preview takes one of {}",
                    model::licence::Preview::NAMES.join(", ")
                );
                return ExitCode::FAILURE;
            }
        },
        _ => None,
    };

    // Windows runs one instance per user: a second launch (a deep link, or
    // the app started again) goes to the running one. Demo and
    // licence-preview runs stand apart.
    let deep_links = deep_link::urls_in(args.get(1..).unwrap_or_default());
    if demo.is_none() && preview.is_none() {
        if deep_link::single_instance(&deep_links) == deep_link::Instance::Forwarded {
            return ExitCode::SUCCESS;
        }
        if !deep_links.is_empty() {
            deep_link::deliver(deep_links);
        }
        // The AppImage: in the application list and the link schemes' handler.
        #[cfg(target_os = "linux")]
        linux_desktop::register_appimage();
    }

    // Demo and licence-preview runs never touch the user's saved workspace.
    let boot = if demo.is_some() || preview.is_some() {
        Boot {
            workspace: Workspace::default(),
            store: None,
            secrets: None,
            migrate: false,
            notice: None,
        }
    } else {
        load_workspace()
    };

    let app = Application::new().with_assets(vt_ui::Assets);
    // Deep links: the Voltrus sign-in redirect (voltrus-voltrus-tools://connect,
    // the browser fallback of the sign-in sheet), "Open in Voltrus Tools"
    // from the Explorers (voltrus-voltrus-tools://open?…) and from Voltrus
    // Commissioning (voltrus-tools://open?…).
    app.on_open_urls(model::handoff::deliver_urls);
    app.run(move |cx: &mut App| {
        let catalog = Rc::new(ThemeCatalog::bundled());
        let initial = catalog.resolve(&boot.workspace.ui.dark_theme, true);
        vt_ui::init(initial, cx);
        cx.bind_keys(actions::key_bindings());
        cx.bind_keys(model::opcua::key_bindings());
        cx.bind_keys(model::licence::key_bindings());
        // The app menu starts with About (and, in sold builds, Unlock).
        let mut menus = actions::menus();
        if let Some(app_menu) = menus.first_mut() {
            let mut items = vec![gpui::MenuItem::action(
                "About Voltrus Tools",
                model::licence::ShowAbout,
            )];
            if vt_store::sells() {
                items.push(gpui::MenuItem::action(
                    "Voltrus Tools Pro…",
                    model::licence::ShowUnlock,
                ));
            }
            if cli_install::offered() {
                items.push(gpui::MenuItem::action(
                    "Install Command-Line Tool…",
                    actions::InstallCommandLineTool,
                ));
            }
            items.push(gpui::MenuItem::separator());
            items.append(&mut app_menu.items);
            app_menu.items = items;
        }
        cx.set_menus(menus);
        // The model saves on the way out (`AppModel::new` hooks app quit).
        cx.on_action(|_: &actions::Quit, cx| cx.quit());
        // An email in the user's own mail app; nothing is sent from here.
        cx.on_action(|_: &actions::ReportProblem, cx| cx.open_url(&feedback::mailto_here()));
        cx.on_action(|_: &actions::OpenForum, cx| cx.open_url(actions::FORUM_URL));
        cx.on_action(|_: &actions::InstallCommandLineTool, _| cli_install::install());

        // Startup failures exit straight away with a failing status: on
        // macOS `cx.quit()` ends the process with status 0.
        let (engine, events) = match vt_engine::start() {
            Ok(started) => started,
            Err(error) => {
                eprintln!("voltrus-tools: could not start the session engine: {error}");
                std::process::exit(1);
            }
        };

        let (width, height) = demo
            .and_then(demo::Scenario::window_size)
            .unwrap_or((1440.0, 900.0));
        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Voltrus Tools".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(13.0))),
            }),
            window_min_size: Some(size(px(960.0), px(600.0))),
            app_id: Some("id.voltrus.tools".into()),
            ..WindowOptions::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            let model = cx.new(|cx| {
                let mut model = AppModel::new(boot, engine, events, catalog, window, cx);
                model.apply_theme(window, cx);
                if let Some(scenario) = demo {
                    demo::apply(&mut model, scenario, window, cx);
                }
                if let Some(preview) = preview {
                    model.preview_licence(preview, window, cx);
                }
                // The direct download's daily update check, in the
                // background; never in demo or preview launches.
                #[cfg(not(feature = "store"))]
                if demo.is_none() && preview.is_none() {
                    model.start_update_check(window, cx);
                }
                // The usage ping's first-launch notice (every build that
                // pings), never in demo or preview launches.
                if demo.is_none() && preview.is_none() {
                    model.start_ping_notice(cx);
                }
                model
            });
            // Closing the window ends the app: save and stop the sessions
            // here as well, since quit hooks don't run on every path. A
            // second save from the quit hook is harmless.
            let weak = model.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                let _ = weak.update(cx, |model, _| model.shutdown());
                cx.quit();
                true
            });
            let about = model.downgrade();
            cx.on_action(move |_: &model::licence::ShowAbout, cx| {
                let _ = about.update(cx, |model, cx| {
                    model.open_licence_sheet(model::licence::Sheet::About, cx);
                });
            });
            let unlock = model.downgrade();
            cx.on_action(move |_: &model::licence::ShowUnlock, cx| {
                let _ = unlock.update(cx, |model, cx| {
                    model.open_licence_sheet(model::licence::Sheet::Unlock, cx);
                });
            });
            model
        });
        let window = match opened {
            Ok(window) => window,
            Err(error) => {
                eprintln!("voltrus-tools: could not open the window: {error}");
                std::process::exit(1);
            }
        };
        // Screenshot runs on a computer someone is using stay behind their windows.
        if std::env::var_os("VOLTRUS_TOOLS_BACKGROUND").is_none() {
            cx.activate(true);
        } else {
            keep_drawing(window.into(), cx);
        }

        // Launches handed over by later instances (Windows), and the
        // deep links this one started with: bring the window forward and
        // hand the URLs on (gpui calls `on_open_urls` on macOS only).
        let launches = deep_link::receiver();
        cx.spawn(async move |cx| {
            while let Ok(urls) = launches.recv().await {
                model::handoff::deliver_urls(urls);
                let _ = window.update(cx, |_, window, _| window.activate_window());
            }
        })
        .detach();
    });
    ExitCode::SUCCESS
}

/// macOS stops drawing a window other windows cover, so a screenshot of one would show its first
/// frame. A change of size draws it: a point more and a point less, in turn.
fn keep_drawing(window: gpui::AnyWindowHandle, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut wider = false;
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(500))
                .await;
            wider = !wider;
            let step = px(if wider { 1.0 } else { -1.0 });
            let drawn = window.update(cx, |_, window, _| {
                let mut size = window.viewport_size();
                size.height += step;
                window.resize(size);
            });
            if drawn.is_err() {
                return;
            }
        }
    })
    .detach();
}

/// The system's vault for connection secrets, as the workspace store
/// takes it.
struct Vault(vt_store::connection_vault::ConnectionVault);

impl store::SecretVault for Vault {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        self.0.get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.0.set(key, value)
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        self.0.delete(key)
    }
}

/// The saved workspace, its secrets from the system's vault, or a fresh
/// one with a note about why.
fn load_workspace() -> Boot {
    let path = match store::default_path() {
        Ok(path) => path,
        Err(error) => {
            return Boot {
                workspace: Workspace::default(),
                store: None,
                secrets: None,
                migrate: false,
                notice: Some(format!("Changes won't be saved: {error}")),
            };
        }
    };
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let secrets = store::Secrets::new(Box::new(Vault(
        vt_store::connection_vault::ConnectionVault::open(&dir),
    )));
    match store::load_with(&path, &secrets) {
        Ok((workspace, loaded)) => {
            for unreadable in &loaded.unreadable {
                eprintln!("vault: {unreadable}");
            }
            let notice = (!loaded.unreadable.is_empty()).then(|| {
                "Saved passwords could not be read from the system's vault. Connections that \
                 need one ask for it again."
                    .to_owned()
            });
            Boot {
                workspace,
                store: Some(path),
                secrets: Some(secrets),
                migrate: loaded.inline_secrets,
                notice,
            }
        }
        Err(error @ store::StoreError::Corrupt { .. }) => Boot {
            workspace: Workspace::default(),
            store: Some(path),
            secrets: Some(secrets),
            migrate: false,
            notice: Some(error.to_string()),
        },
        // Unreadable but present: work in memory rather than overwrite it.
        Err(error) => Boot {
            workspace: Workspace::default(),
            store: None,
            secrets: None,
            migrate: false,
            notice: Some(format!("{error}. Changes won't be saved this session.")),
        },
    }
}
