//! The `splitway` program.

use std::process::ExitCode;

use clap::Parser;
use splitway::cli::{Cli, run};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let filter = EnvFilter::try_from_env("SPLITWAY_LOG").unwrap_or_else(|_| "info".into());
    // The journal adds the time by itself.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .without_time()
        .with_target(false)
        .with_ansi(false)
        .init();
    run(cli).await
}
