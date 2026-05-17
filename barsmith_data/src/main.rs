use anyhow::{Context, Result};
use barsmith_data::{Cli, run};
use clap::Parser;
use tracing_subscriber::{EnvFilter, prelude::*};

fn init_tracing() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .try_init()
        .context("failed to initialize tracing")
}

fn main() -> Result<()> {
    init_tracing()?;
    run(Cli::parse())
}
