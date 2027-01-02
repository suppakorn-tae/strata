//! Typed access to Strata node and cluster databases.

mod error;
mod snapshot;
mod sqlite;

pub use self::sqlite::{
    BootstrapCluster, BootstrapJoinToken, BootstrapOutcome, ClusterStore, InstallSnapshotChunk,
    InstallSnapshotMeta, InstallSnapshotSource, JoinTokenBinding, JoinTokenIssue,
    JoinTokenValidation, NephosApplyTransaction, NephosProposal, NephosProposalError,
    NephosProposalRuntime, NodeStore, PoolSample, RaftEntryOwner, RaftLogEntry, RaftStateReader,
    RaftStore, RaftStoreState, RaftVote, SnapshotPartMeta, StagedSnapshot, stage_install_snapshot,
};
pub use error::StoreError;
pub use snapshot::{ClusterSnapshot, NodeIdentity, NodeSnapshot};

#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub use self::sqlite::create_nephos_fixture;
