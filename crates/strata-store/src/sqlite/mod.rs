//! Keep connections and SQL private to the SQLite implementation.
mod bootstrap;
mod certificates;
mod cluster;
mod identity;
mod install_snapshot;
mod join_token;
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
pub use bootstrap::{BootstrapCluster, BootstrapOutcome, BootstrapVoter};
pub use certificates::{BootstrapPeerAccess, CaCertificate, NodeCertificate, PeerCredential};
pub use install_snapshot::{
    InstallSnapshotChunk, InstallSnapshotMeta, InstallSnapshotSource, SnapshotPartMeta,
    StagedSnapshot, stage_install_snapshot,
};
pub use join_token::{
    BootstrapJoin, BootstrapJoinToken, JoinCluster, JoinMember, JoinMemberRole, JoinRedemption,
    JoinTokenBinding, JoinTokenIssue, JoinTokenValidation,
};
#[cfg(feature = "test-fixtures")]
pub use nephos::create_nephos_fixture;
pub use nephos::{
    NephosApplyTransaction, NephosProposal, NephosProposalError, NephosProposalRuntime,
};
pub use raft::{
    RaftEntryOwner, RaftLogEntry, RaftStateReader, RaftStore, RaftStoreState, RaftVote,
};
use sqlx::SqliteConnection;
pub use storage::PoolSample;

pub struct NodeStore(SqliteConnection);
pub struct ClusterStore(SqliteConnection);

impl From<sqlx::Error> for StoreError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(Box::new(error))
    }
}
