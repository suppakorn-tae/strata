//! Starts the Strata node daemon.

mod bootstrap_service;
mod bootstrap_transport;
mod cluster_pki;
mod config;
mod join_service;
mod join_token_service;
mod key_seal;
mod local_socket;
mod local_status;
#[cfg(test)]
mod membership_tests;
mod peer_tls;
#[cfg(test)]
mod proposal_tests;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use strata_store::{NodeStore, StoreError};
use stratad::store_service::LocalStoreService;
use thiserror::Error;

use crate::{
    bootstrap_service::LocalBootstrapService,
    cluster_pki::ClusterPki,
    config::{Config, ConfigSource, FileConfigSource},
    join_token_service::LocalJoinTokenService,
};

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
    Store(#[from] StoreError),
    #[error("local socket {path:?}: {source}")]
    LocalSocket {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("serve local RPCs: {0}")]
    ServeLocal(#[source] tonic::transport::Error),
    #[error("wait for shutdown: {0}")]
    WaitForShutdown(#[source] std::io::Error),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args = Args::parse();
    match run(
        &args.config,
        &FileConfigSource,
        LocalStoreService::for_local_node,
    )
    .await
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("stratad: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn prepare_local_services(
    config_path: &Path,
    config_source: &impl ConfigSource,
    proposals: impl AsyncFnOnce(&Path) -> Result<LocalStoreService, StoreError>,
) -> Result<(Config, NodeStore, LocalStoreService), StartupError> {
    let config = Config::load(config_path, config_source).await?;
    let node_db = NodeStore::open(&config.node_db_path()).await?;
    let proposals = proposals(config.state_dir()).await?;
    Ok((config, node_db, proposals))
}

async fn run(
    config_path: &Path,
    config_source: &impl ConfigSource,
    proposals: impl AsyncFnOnce(&Path) -> Result<LocalStoreService, StoreError>,
) -> Result<(), StartupError> {
    let (config, node_db, proposals) =
        prepare_local_services(config_path, config_source, proposals).await?;
    let bootstrap = LocalBootstrapService::for_local_node(config.state_dir());
    let pki = ClusterPki::for_local_node(config.pki_dir());
    let join_tokens = LocalJoinTokenService::for_local_node(config.state_dir(), pki.clone());
    let socket_path = config.socket_path();
    let socket_error = |source| StartupError::LocalSocket {
        path: socket_path.to_owned(),
        source,
    };
    let (listener, socket_file) = local_socket::bind(socket_path)
        .await
        .map_err(socket_error)?;
    let result = tokio::select! {
        result = local_status::serve(listener, node_db, proposals, bootstrap, join_tokens) => {
            result.map_err(StartupError::ServeLocal)
        },
        _ = bootstrap_transport::serve(config.state_dir(), pki) => Ok(()),
        result = tokio::signal::ctrl_c() => result.map_err(StartupError::WaitForShutdown),
    };
    let cleanup = socket_file.remove(socket_path).await.map_err(socket_error);
    result.and(cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::FailingConfigSource;
    use std::io::ErrorKind;

    #[tokio::test]
    async fn startup_propagates_injected_config_read_failure() {
        let config_path = Path::new("strata.toml");
        let config_source = FailingConfigSource(ErrorKind::PermissionDenied);

        let error = run(config_path, &config_source, async |_| {
            panic!("invalid config reached proposal setup")
        })
        .await
        .unwrap_err();

        assert!(matches!(
            error,
            StartupError::Config(config::ConfigError::Read { path, source })
                if path == config_path && source.kind() == ErrorKind::PermissionDenied
        ));
    }
}
