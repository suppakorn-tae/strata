//! Admit Nephos proposals at their exact base and verify the durable commit before applying.
use super::{
    NephosApplyTransaction, RaftEntryOwner, RaftLogEntry, RaftStore, read_nephos_applied_index,
};
use crate::StoreError;
use sqlx::Connection;
use std::{future::Future, path::Path};

// Metadata travels with the entry so a retry can find the result after a restart
// or a leadership change. Compaction must retain the retry window. Native
// changesets start with a table header or are empty.
const HEADER: &[u8] = b"\0Nephos\x01";
const RETRY_WINDOW_MS: u64 = 600_000;

pub struct NephosProposal<'a> {
    pub leader_term: u64,
    pub base_applied_index: u64,
    pub changeset: &'a [u8],
    pub request_id: &'a str,
    pub now_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum NephosProposalError {
    #[error("NOT_LEADER: the proposal term is no longer the local leadership term")]
    NotLeader,
    #[error("Raft quorum is unavailable")]
    NoQuorum,
    #[error("an earlier Nephos proposal is pending")]
    Pending,
    #[error("the Nephos proposal base is stale")]
    StaleBase,
    #[error("Raft has not committed this Nephos proposal")]
    NotCommitted,
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Connects the proposal path to the node's live Raft coordinator and changeset applier.
pub trait NephosProposalRuntime: Sync {
    /// Verify local leadership and quorum for this term before admitting a write.
    /// The coordinator resolves prior pending entries and recovers committed
    /// entries independently of any one RPC.
    fn check_leader(
        &self,
        term: u64,
    ) -> impl Future<Output = Result<(), NephosProposalError>> + Send;

    /// Replicate the exact entry and persist its majority commit in the local
    /// Raft database. This call may outlive the client request in the coordinator.
    fn commit(
        &self,
        leader_term: u64,
        entry: RaftLogEntry<'_>,
    ) -> impl Future<Output = Result<(), NephosProposalError>> + Send;

    /// Apply through the borrowed transaction and propagate any changeset error.
    fn apply(
        &self,
        transaction: &mut NephosApplyTransaction<'_>,
        changeset: &[u8],
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
}

#[derive(Debug)]
pub(super) struct ProposalEntry {
    index: u64,
    term: u64,
    payload: Vec<u8>,
    committed: bool,
}

impl RaftStore {
    /// Return the committed and locally applied (index, term) for a proposal.
    pub async fn propose_nephos(
        &mut self,
        nephos_path: &Path,
        proposal: NephosProposal<'_>,
        runtime: &impl NephosProposalRuntime,
    ) -> Result<(u64, u64), NephosProposalError> {
        runtime.check_leader(proposal.leader_term).await?;
        let leader_term = proposal.leader_term;
        let stored = self.append_nephos_proposal(nephos_path, proposal).await?;
        let entry = RaftLogEntry {
            index: stored.index,
            term: stored.term,
            owner: RaftEntryOwner::Nephos,
            payload: &stored.payload,
        };
        if !stored.committed {
            runtime.commit(leader_term, entry).await?;
        }
        let committed: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM raft_log
                 WHERE log_index = ? AND term = ? AND owner = 'nephos' AND payload = ?
                   AND log_index <= (SELECT commit_index FROM raft_vote WHERE id = 1)
             )",
        )
        .bind(super::sqlite_log_index(entry.index)?)
        .bind(super::sqlite_log_index(entry.term)?)
        .bind(entry.payload)
        .fetch_one(&mut self.0)
        .await?;
        if !committed {
            return Err(NephosProposalError::NotCommitted);
        }
        Ok(self
            .apply_committed_nephos(nephos_path, entry, async |transaction, changeset| {
                runtime.apply(transaction, changeset).await
            })
            .await?)
    }

    pub(super) async fn append_nephos_proposal(
        &mut self,
        nephos_path: &Path,
        proposal: NephosProposal<'_>,
    ) -> Result<ProposalEntry, NephosProposalError> {
        let prefix = request_prefix(proposal.request_id)?;
        // Serialize with other proposals, votes and follower appends, even
        // when a separate connection is used. Any later apply must already be
        // represented by a Nephos entry in this transaction's view of the log.
        let mut raft = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let (term, commit): (u64, u64) =
            sqlx::query_as("SELECT term, commit_index FROM raft_vote WHERE id = 1")
                .fetch_one(&mut *raft)
                .await?;
        if term != proposal.leader_term {
            return Err(NephosProposalError::NotLeader);
        }
        if !proposal.request_id.is_empty()
            && let Some((index, term, payload)) =
                recent_entry(&mut raft, &prefix, &proposal).await?
        {
            return Ok(ProposalEntry {
                index,
                term,
                payload,
                committed: index <= commit,
            });
        }

        let applied =
            read_nephos_applied_index(nephos_path)
                .await
                .map_err(|error| match error {
                    // Proposal admission has historically reported this as a database error.
                    StoreError::Open { source, .. } => StoreError::Database(source),
                    error => error,
                })?;
        let pending: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM raft_log WHERE owner = 'nephos' AND log_index > ?)",
        )
        .bind(applied)
        .fetch_one(&mut *raft)
        .await?;
        if pending {
            return Err(NephosProposalError::Pending);
        }
        if u64::try_from(applied) != Ok(proposal.base_applied_index) {
            return Err(NephosProposalError::StaleBase);
        }
        let mut payload = prefix;
        payload.extend_from_slice(&proposal.now_ms.to_be_bytes());
        payload.extend_from_slice(proposal.changeset);
        let index: u64 = sqlx::query_scalar(
            "INSERT INTO raft_log (log_index, term, owner, payload)
             SELECT max(last_index, coalesce((SELECT max(log_index) FROM raft_log), 0)) + 1,
                    ?, 'nephos', ?
             FROM raft_purged WHERE id = 1
             RETURNING log_index",
        )
        .bind(super::sqlite_log_index(term)?)
        .bind(&payload)
        .fetch_one(&mut *raft)
        .await?;
        raft.commit().await?;
        Ok(ProposalEntry {
            index,
            term,
            payload,
            committed: false,
        })
    }
}

fn request_prefix(request_id: &str) -> Result<Vec<u8>, StoreError> {
    let size = u32::try_from(request_id.len()).map_err(|_| invalid_payload())?;
    let mut prefix = HEADER.to_vec();
    prefix.extend_from_slice(&size.to_be_bytes());
    prefix.extend_from_slice(request_id.as_bytes());
    Ok(prefix)
}

async fn recent_entry(
    raft: &mut sqlx::SqliteConnection,
    prefix: &[u8],
    proposal: &NephosProposal<'_>,
) -> Result<Option<(u64, u64, Vec<u8>)>, StoreError> {
    // Big-endian timestamps have the same ordering as the stored byte strings.
    Ok(sqlx::query_as(
        "SELECT log_index, term, payload FROM raft_log
         WHERE owner = 'nephos' AND substr(payload, 1, length(?1)) = ?1
           AND substr(payload, length(?1) + 1, 8) >= ?2
         ORDER BY log_index DESC LIMIT 1",
    )
    .bind(prefix)
    .bind(
        proposal
            .now_ms
            .saturating_sub(RETRY_WINDOW_MS)
            .to_be_bytes()
            .as_slice(),
    )
    .fetch_optional(raft)
    .await?)
}

pub(super) fn changeset(payload: &[u8]) -> Result<&[u8], StoreError> {
    let Some(body) = payload.strip_prefix(HEADER) else {
        return Ok(payload);
    };
    let (size, body) = body.split_first_chunk::<4>().ok_or_else(invalid_payload)?;
    let offset = u32::from_be_bytes(*size) as usize;
    body.get(offset..)
        .and_then(|body| body.get(8..))
        .ok_or_else(invalid_payload)
}

fn invalid_payload() -> StoreError {
    sqlx::Error::InvalidArgument("invalid Nephos proposal log payload".into()).into()
}

impl From<sqlx::Error> for NephosProposalError {
    fn from(error: sqlx::Error) -> Self {
        Self::Store(error.into())
    }
}
