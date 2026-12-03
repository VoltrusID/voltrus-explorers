//! oee-edge — PLC signals to Voltrus OEE Line.
//!
//! Usage: oee-edge --config /etc/oee-edge.yaml [--check]

use clap::Parser;
use oee_edge::config::Config;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    version,
    about = "Reads run, shot, reject and fault signals from PLCs and sends them to Voltrus OEE Line"
)]
struct Args {
    /// Configuration file (YAML).
    #[arg(short, long, default_value = "oee-edge.yaml")]
    config: PathBuf,
    /// Read every machine once, print the values and exit (to check addresses).
    #[arg(long)]
    check: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();
    let cfg = Config::load(&args.config)?;
    if args.check {
        return oee_edge::run::check(cfg).await;
    }
    let (stop_tx, stop) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = stop_tx.send(true);
    });
    oee_edge::run::run(cfg, stop).await
}
