//! Keep connections and SQL private to the SQLite implementation.
mod cluster;
mod identity;
mod networking;
mod node;
mod storage;
mod tasks;
#[cfg(test)]
mod tests;
mod workloads;

use crate::StoreError;
use sqlx::SqliteConnection;
pub use storage::PoolSample;

pub struct NodeStore(SqliteConnection);
pub struct ClusterStore(SqliteConnection);

impl From<sqlx::Error> for StoreError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(Box::new(error))
    }
}
