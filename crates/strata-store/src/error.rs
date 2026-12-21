//! Report failed operations without exposing driver types in the public API.
use std::{error::Error, path::PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("open {database} database {path:?}: {source}")]
    Open {
        database: &'static str,
        path: PathBuf,
        source: Box<dyn Error + Send + Sync>,
    },
    #[error("Strata database operation failed: {0}")]
    Database(#[source] Box<dyn Error + Send + Sync>),
}
