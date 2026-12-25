//! Check vote eligibility and persist the current term and vote in raft.db.
use crate::StoreError;
use sqlx::{
    ConnectOptions, Connection, Row, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteSynchronous},
};
use std::path::Path;

pub struct RaftStore(SqliteConnection);

#[derive(Debug, PartialEq, Eq)]
pub struct RaftVote {
    pub term: u64,
    pub voted_for: Option<String>,
}

impl RaftStore {
    /// Open a control node's already bootstrapped raft.db for vote persistence.
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        SqliteConnectOptions::new()
            .filename(path)
            // Make rollback-journal deletion durable before acknowledging a vote.
            .synchronous(SqliteSynchronous::Extra)
            .connect()
            .await
            .map(Self)
            .map_err(|source| StoreError::Open {
                database: "raft",
                path: path.to_owned(),
                source: Box::new(source),
            })
    }

    pub async fn close(self) -> Result<(), StoreError> {
        Ok(self.0.close().await?)
    }

    pub async fn load_vote(&mut self) -> Result<RaftVote, StoreError> {
        let row = sqlx::query("SELECT term, voted_for FROM raft_vote WHERE id = 1")
            .fetch_one(&mut self.0)
            .await?;
        Ok(RaftVote {
            term: row.try_get("term")?,
            voted_for: row.try_get("voted_for")?,
        })
    }

    /// Persist a term and optional candidate. A stale term or a change to an
    /// existing candidate in the same term returns false.
    pub async fn save_vote(
        &mut self,
        term: u64,
        voted_for: Option<&str>,
    ) -> Result<bool, StoreError> {
        Self::persist_vote(&mut self.0, term, voted_for).await
    }

    async fn persist_vote(
        connection: &mut SqliteConnection,
        term: u64,
        voted_for: Option<&str>,
    ) -> Result<bool, StoreError> {
        let term = i64::try_from(term).map_err(|_| {
            sqlx::Error::InvalidArgument(format!("Raft term {term} exceeds SQLite INTEGER range"))
        })?;
        // Check and persist together so a concurrent writer cannot grant a second vote.
        let result = sqlx::query(
            "UPDATE raft_vote
             SET term = ?1, voted_for = ?2,
                 committed = CASE WHEN term < ?1 THEN 0 ELSE committed END
             WHERE id = 1 AND (term < ?1 OR (term = ?1 AND (voted_for IS NULL OR voted_for = ?2)))",
        )
        .bind(term)
        .bind(voted_for)
        .execute(connection)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Record an eligible candidate's vote before acknowledging the grant.
    /// A retry for the same candidate and term returns true.
    pub async fn grant_vote(&mut self, term: u64, candidate: &str) -> Result<bool, StoreError> {
        self.save_vote(term, Some(candidate)).await
    }

    /// Check the candidate's last log entry and persist any grant before returning.
    /// Pass zero for both log fields when the candidate's log is empty.
    pub async fn request_vote(
        &mut self,
        term: u64,
        candidate: &str,
        last_log_term: u64,
        last_log_index: u64,
    ) -> Result<bool, StoreError> {
        // Keep the local log tail stable until the vote decision is committed.
        let mut transaction = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let local_last_log: (u64, u64) = sqlx::query_as(
            "SELECT term, log_index FROM (
                 SELECT term, log_index FROM raft_log ORDER BY log_index DESC LIMIT 1
             )
             UNION ALL SELECT last_term, last_index FROM raft_purged WHERE id = 1
             ORDER BY log_index DESC LIMIT 1",
        )
        .fetch_one(&mut *transaction)
        .await?;

        let up_to_date = log_is_up_to_date((last_log_term, last_log_index), local_last_log);
        // A higher term is persisted even when the candidate's log is stale.
        let saved =
            Self::persist_vote(&mut transaction, term, up_to_date.then_some(candidate)).await?;
        transaction.commit().await?;
        Ok(up_to_date && saved)
    }
}

fn log_is_up_to_date(candidate: (u64, u64), local: (u64, u64)) -> bool {
    // Log entries compare by term first, then by index within the same term.
    candidate >= local
}
