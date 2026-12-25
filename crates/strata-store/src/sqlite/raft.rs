//! Persist the current term and vote in an existing control-node raft.db.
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
        .execute(&mut self.0)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Record an eligible candidate's vote before acknowledging the grant.
    /// A retry for the same candidate and term returns true.
    pub async fn grant_vote(&mut self, term: u64, candidate: &str) -> Result<bool, StoreError> {
        self.save_vote(term, Some(candidate)).await
    }
}
