//! Typed access to Strata node and cluster databases.

mod error;
mod snapshot;
mod sqlite;

pub use self::sqlite::{
    BootstrapCluster, BootstrapJoin, BootstrapJoinToken, BootstrapOutcome, BootstrapPeerAccess,
    BootstrapVoter, CaCertificate, ClusterStore, InstallSnapshotChunk, InstallSnapshotMeta,
    InstallSnapshotSource, JoinCluster, JoinMember, JoinMemberRole, JoinRedemption,
    JoinTokenBinding, JoinTokenIssue, JoinTokenValidation, NephosApplyTransaction, NephosProposal,
    NephosProposalError, NephosProposalRuntime, NodeCertificate, NodeStore, PeerCredential,
    PoolSample, RaftEntryOwner, RaftLogEntry, RaftStateReader, RaftStore, RaftStoreState, RaftVote,
    SnapshotPartMeta, StagedSnapshot, stage_install_snapshot,
};
pub use error::StoreError;
pub use snapshot::{ClusterSnapshot, NodeIdentity, NodeSnapshot};

#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub use self::sqlite::create_nephos_fixture;
