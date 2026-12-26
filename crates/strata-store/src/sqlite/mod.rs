//! Keep connections and SQL private to the SQLite implementation.
mod cluster;
mod identity;
mod nephos;
mod networking;
mod node;
mod raft;
mod storage;
mod tasks;
#[cfg(test)]
mod tests;
mod workloads;

use crate::StoreError;
pub use nephos::NephosApplyTransaction;
pub use raft::{RaftEntryOwner, RaftLogEntry, RaftStore, RaftVote};
use sqlx::SqliteConnection;
pub use storage::PoolSample;

pub struct NodeStore(SqliteConnection);
pub struct ClusterStore(SqliteConnection);

impl From<sqlx::Error> for StoreError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(Box::new(error))
    }
}
