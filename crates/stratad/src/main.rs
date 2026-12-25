//! Starts the Strata node daemon.

mod config;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use thiserror::Error;

use crate::config::Config;

#[derive(Parser)]
#[command(version, about = "Run the Strata node daemon")]
struct Args {
    /// TOML config with absolute state_dir and optional socket_path and pki_dir
    #[arg(long, value_name = "PATH", default_value = "/etc/strata/strata.toml")]
    config: PathBuf,
}

#[derive(Debug, Error)]
enum StartupError {
    #[error(transparent)]
    Config(#[from] config::ConfigError),
    #[error(transparent)]
    NodeDb(#[from] strata_store::StoreError),
    #[error("wait for shutdown: {0}")]
    WaitForShutdown(#[source] std::io::Error),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args = Args::parse();
    match run(&args.config).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("stratad: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(config_path: &Path) -> Result<(), StartupError> {
    let config = Config::load(config_path).await?;
    let _node_db = strata_store::NodeStore::open(&config.node_db_path()).await?;
    tokio::signal::ctrl_c()
        .await
        .map_err(StartupError::WaitForShutdown)
}
