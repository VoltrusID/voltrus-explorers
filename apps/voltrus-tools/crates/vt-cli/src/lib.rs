//! `voltrus`: Voltrus Tools from the command line, and a local MCP server
//! that lets AI agents read (never write) industrial devices. See
//! `docs/cli.md`.
//!
//! It runs the app's engine (`vt-engine`) without a window, reads the
//! connections saved in the app (never writing them) and follows the app's
//! licence ([`gate`]). The MCP server applies the assistant's safety rules
//! (`docs/ai-assistant.md`): no device writes, no network scans unless the
//! person allowed them, and no address the person hasn't saved or allowed.

pub mod args;
pub mod audit;
pub mod commands;
pub mod demo;
pub mod driver;
pub mod gate;
pub mod mcp;
pub mod output;
pub mod specs;
pub mod target;
pub mod time;
pub mod workspace;

use std::io::IsTerminal as _;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser as _;

use crate::args::Cli;
use crate::audit::Audit;
use crate::commands::{Context, Failure};
use crate::output::Format;

/// Parse the command line, read the licence, run the command.
pub fn main() -> ExitCode {
    let cli = Cli::parse_from(args::with_inventory_output(std::env::args_os().collect()));
    let data_dir = workspace::data_dir();
    // Before any runtime starts: the account and key clients block on their own.
    let local = match &data_dir {
        Some(dir) => vt_store::local::licence_at(dir, time::now_seconds()),
        None => vt_store::local::LocalLicence {
            licence: if vt_store::sells() {
                vt_store::Licence::NotStarted
            } else {
                vt_store::Licence::Unrestricted
            },
            cloud: false,
            signed_in: false,
        },
    };
    let format = cli.format.unwrap_or(if std::io::stdout().is_terminal() {
        Format::Table
    } else {
        Format::Json
    });
    let cx = Context {
        licence: local.licence,
        cloud: local.cloud,
        format,
        timeout: Duration::from_millis(cli.timeout.clamp(100, 600_000)),
        audit: Audit::new(data_dir.as_deref()),
        workspace: vt_app_core::store::default_path().ok(),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("voltrus: could not start: {error}");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(commands::run(cli, &cx)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure { code, message }) => {
            if !message.is_empty() {
                eprintln!("voltrus: {message}");
            }
            ExitCode::from(code)
        }
    }
}
