//! Loads and validates the local daemon settings before startup.

use std::io;
use std::os::unix::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;

pub(crate) trait ConfigSource {
    async fn read(&self, path: &Path) -> io::Result<String>;
}

pub(crate) struct FileConfigSource;

impl ConfigSource for FileConfigSource {
    async fn read(&self, path: &Path) -> io::Result<String> {
        tokio::fs::read_to_string(path).await
    }
}

#[cfg(test)]
pub(crate) struct FailingConfigSource(pub(crate) io::ErrorKind);

#[cfg(test)]
impl ConfigSource for FailingConfigSource {
    async fn read(&self, _path: &Path) -> io::Result<String> {
        Err(self.0.into())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    state_dir: PathBuf,
    #[serde(default = "default_socket_path")]
    socket_path: PathBuf,
    #[serde(default = "default_pki_dir")]
    pki_dir: PathBuf,
}

fn default_socket_path() -> PathBuf {
    PathBuf::from("/run/strata/strata.sock")
}

fn default_pki_dir() -> PathBuf {
    PathBuf::from("/var/lib/strata/pki")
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
    #[error("invalid config {path:?}: {field} must be an absolute path")]
    RelativePath { path: PathBuf, field: &'static str },
    #[error("invalid config {path:?}: {field} must not contain NUL bytes")]
    PathContainsNul { path: PathBuf, field: &'static str },
    #[error("invalid config {0:?}: socket_path must end in a filename")]
    SocketPathMissingFilename(PathBuf),
    #[error("invalid config {path:?}: invalid Unix socket_path: {source}")]
    InvalidSocketPath { path: PathBuf, source: io::Error },
}

impl Config {
    pub(crate) async fn load(path: &Path, source: &impl ConfigSource) -> Result<Self, ConfigError> {
        let contents = source
            .read(path)
            .await
            .map_err(|source| ConfigError::Read {
                path: path.to_owned(),
                source,
            })?;
        let config: Self = toml::from_str(&contents).map_err(|source| ConfigError::Parse {
            path: path.to_owned(),
            source,
        })?;
        config.validate(path)?;
        Ok(config)
    }

    fn validate(&self, path: &Path) -> Result<(), ConfigError> {
        for (field, value) in [
            ("state_dir", &self.state_dir),
            ("socket_path", &self.socket_path),
            ("pki_dir", &self.pki_dir),
        ] {
            if !value.is_absolute() {
                return Err(ConfigError::RelativePath {
                    path: path.to_owned(),
                    field,
                });
            }
            if value.as_os_str().as_encoded_bytes().contains(&0) {
                return Err(ConfigError::PathContainsNul {
                    path: path.to_owned(),
                    field,
                });
            }
        }
        let filename = self
            .socket_path
            .as_os_str()
            .as_encoded_bytes()
            .rsplit(|&byte| byte == b'/')
            .next();
        if matches!(filename, Some(b"" | b"." | b"..")) {
            return Err(ConfigError::SocketPathMissingFilename(path.to_owned()));
        }
        SocketAddr::from_pathname(&self.socket_path).map_err(|source| {
            ConfigError::InvalidSocketPath {
                path: path.to_owned(),
                source,
            }
        })?;
        Ok(())
    }

    pub(crate) fn node_db_path(&self) -> PathBuf {
        self.state_dir.join("node.db")
    }

    pub(crate) fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub(crate) fn pki_dir(&self) -> &Path {
        &self.pki_dir
    }

    pub(crate) fn socket_path(&self) -> &Path {
        &self.socket_path
    }
}
