//! Loads and validates the local daemon settings before startup.

use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    state_dir: PathBuf,
}

#[derive(Debug, Error)]
pub(crate) enum ConfigError {
    #[error("read config {path:?}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("parse config {path:?}: {source}")]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("invalid config {0:?}: state_dir must be an absolute path")]
    RelativeStateDir(PathBuf),
}

impl Config {
    pub(crate) async fn load(path: &Path) -> Result<Self, ConfigError> {
        let contents =
            tokio::fs::read_to_string(path)
                .await
                .map_err(|source| ConfigError::Read {
                    path: path.to_owned(),
                    source,
                })?;
        let config: Self = toml::from_str(&contents).map_err(|source| ConfigError::Parse {
            path: path.to_owned(),
            source,
        })?;
        if !config.state_dir.is_absolute() {
            return Err(ConfigError::RelativeStateDir(path.to_owned()));
        }
        Ok(config)
    }

    pub(crate) fn node_db_path(&self) -> PathBuf {
        self.state_dir.join("node.db")
    }
}
