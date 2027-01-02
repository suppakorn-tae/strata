//! Persist Raft votes and log entries and read local replication progress.
use super::nephos::{
    nephos_apply_notifier, read_nephos_applied_index, try_read_nephos_applied_index,
};
use crate::StoreError;
use sqlx::{
    ConnectOptions, Connection, Row, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteSynchronous},
};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};
#[cfg(feature = "test-fixtures")]
use {std::sync::Arc, tokio::sync::Notify};

const STATE_READ_ATTEMPTS: usize = 4;
const APPLIED_POLL_INTERVAL: Duration = Duration::from_millis(20);

pub struct RaftStore(pub(super) SqliteConnection, PathBuf);

pub struct RaftStateReader {
    raft_path: PathBuf,
    nephos_path: PathBuf,
    #[cfg(feature = "test-fixtures")]
    applied_snapshot_gate: Option<(Arc<Notify>, Arc<Notify>)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RaftStoreState {
    pub commit_index: u64,
    pub nephos_applied_index: u64,
    pub strata_applied_index: u64,
    pub nephos_snapshot_index: u64,
    pub strata_snapshot_index: u64,
    pub purged_index: u64,
    pub term: u64,
}

impl RaftStateReader {
    /// Read an existing pair of databases without opening a writer.
    pub fn new(raft_path: &Path, nephos_path: &Path) -> Self {
        Self {
            raft_path: raft_path.to_owned(),
            nephos_path: nephos_path.to_owned(),
            #[cfg(feature = "test-fixtures")]
            applied_snapshot_gate: None,
        }
    }

    /// Let service tests pause the check after the first applied index has been read.
    #[cfg(feature = "test-fixtures")]
    #[doc(hidden)]
    pub fn with_applied_snapshot_gate(
        mut self,
        captured: Arc<Notify>,
        resume: Arc<Notify>,
    ) -> Self {
        self.applied_snapshot_gate = Some((captured, resume));
        self
    }

    /// Read the durable local positions. This does not establish leadership.
    pub async fn read(&self) -> Result<RaftStoreState, StoreError> {
        self.read_consistent(async || Ok(())).await
    }

    /// Read consistent state only if the first applied snapshot already meets the target.
    pub async fn read_if_applied(
        &self,
        min_index: u64,
    ) -> Result<Option<RaftStoreState>, StoreError> {
        // A commit between request receipt and acquiring the first SQLite snapshot can
        // still be visible. Once captured, this index decides whether the target was met.
        let Some(applied) = try_read_nephos_applied_index(&self.nephos_path).await? else {
            return Ok(None);
        };
        #[cfg(feature = "test-fixtures")]
        if let Some((captured, resume)) = &self.applied_snapshot_gate {
            captured.notify_one();
            resume.notified().await;
        }
        if u64::try_from(applied).map_err(sqlx::Error::decode)? < min_index {
            return Ok(None);
        }
        self.read_consistent_from(applied, async || Ok(()))
            .await
            .map(Some)
    }

    pub(super) async fn read_consistent(
        &self,
        before_raft_read: impl AsyncFnMut() -> Result<(), StoreError>,
    ) -> Result<RaftStoreState, StoreError> {
        let applied = read_nephos_applied_index(&self.nephos_path).await?;
        self.read_consistent_from(applied, before_raft_read).await
    }

    async fn read_consistent_from(
        &self,
        mut applied: i64,
        mut before_raft_read: impl AsyncFnMut() -> Result<(), StoreError>,
    ) -> Result<RaftStoreState, StoreError> {
        let mut raft = SqliteConnectOptions::new()
            .filename(&self.raft_path)
            .read_only(true)
            .connect()
            .await
            .map_err(|source| StoreError::Open {
                database: "raft",
                path: self.raft_path.clone(),
                source: Box::new(source),
            })?;
        for _ in 0..STATE_READ_ATTEMPTS {
            before_raft_read().await?;
            // Read all Raft metadata from one SQLite snapshot, even during compaction.
            let row = sqlx::query(
                "SELECT vote.commit_index, vote.term, applied.last_index AS strata_applied_index,
                    purged.last_index AS purged_index,
                    coalesce(nephos.last_index, 0) AS nephos_snapshot_index,
                    coalesce(strata.last_index, 0) AS strata_snapshot_index
             FROM raft_vote AS vote
             CROSS JOIN sm_applied AS applied
             CROSS JOIN raft_purged AS purged
             LEFT JOIN raft_snapshot AS nephos ON nephos.owner = 'nephos'
             LEFT JOIN raft_snapshot AS strata ON strata.owner = 'strata'
             WHERE vote.id = 1 AND applied.id = 1 AND purged.id = 1",
            )
            .fetch_one(&mut raft)
            .await?;
            // The applied index only advances. Equal reads bracket the Raft snapshot.
            let current = read_nephos_applied_index(&self.nephos_path).await?;
            if applied == current {
                return Ok(RaftStoreState {
                    commit_index: row.try_get("commit_index")?,
                    nephos_applied_index: u64::try_from(applied).map_err(sqlx::Error::decode)?,
                    strata_applied_index: row.try_get("strata_applied_index")?,
                    nephos_snapshot_index: row.try_get("nephos_snapshot_index")?,
                    strata_snapshot_index: row.try_get("strata_snapshot_index")?,
                    purged_index: row.try_get("purged_index")?,
                    term: row.try_get("term")?,
                });
            }
            applied = current;
        }
        Err(StoreError::Database(Box::new(io::Error::other(
            "Nephos applied index kept changing while reading Raft state",
        ))))
    }

    /// Wait for a durable Nephos position. The caller supplies the deadline.
    pub async fn wait_applied(&self, min_index: u64) -> Result<RaftStoreState, StoreError> {
        self.wait_for_apply(min_index, async || {
            tokio::time::sleep(APPLIED_POLL_INTERVAL).await;
        })
        .await
    }

    /// Let service tests synchronize with the fallback poll after a missed read.
    #[cfg(feature = "test-fixtures")]
    #[doc(hidden)]
    pub async fn wait_applied_with_poll(
        &self,
        min_index: u64,
        poll: impl AsyncFnMut(),
    ) -> Result<RaftStoreState, StoreError> {
        self.wait_for_apply(min_index, poll).await
    }

    pub(super) async fn wait_for_apply(
        &self,
        min_index: u64,
        mut poll: impl AsyncFnMut(),
    ) -> Result<RaftStoreState, StoreError> {
        let path = tokio::fs::canonicalize(&self.nephos_path)
            .await
            .unwrap_or_else(|_| self.nephos_path.clone());
        let applied = nephos_apply_notifier(path);
        loop {
            // Register before reading so a commit racing the read cannot be missed.
            let advanced = applied.notified();
            let state = self.read().await?;
            if state.nephos_applied_index >= min_index {
                return Ok(state);
            }
            // Poll as a fallback for changes published outside this process.
            tokio::select! {
                _ = advanced => {},
                _ = poll() => {},
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RaftVote {
    pub term: u64,
    pub voted_for: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct RaftLogEntry<'a> {
    pub term: u64,
    pub index: u64,
    pub owner: RaftEntryOwner,
    pub payload: &'a [u8],
}

#[derive(Clone, Copy, Debug)]
pub enum RaftEntryOwner {
    Strata,
    Nephos,
    Membership,
    Blank,
}

impl RaftEntryOwner {
    fn as_str(self) -> &'static str {
        match self {
            Self::Strata => "strata",
            Self::Nephos => "nephos",
            Self::Membership => "membership",
            Self::Blank => "blank",
        }
    }
}

impl RaftStore {
    /// Open a control node's already bootstrapped raft.db.
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        SqliteConnectOptions::new()
            .filename(path)
            // Make rollback-journal deletion durable before acknowledging a write.
            .synchronous(SqliteSynchronous::Extra)
            .connect()
            .await
            .map(|connection| Self(connection, path.to_owned()))
            .map_err(|source| StoreError::Open {
                database: "raft",
                path: path.to_owned(),
                source: Box::new(source),
            })
    }

    pub async fn close(self) -> Result<(), StoreError> {
        Ok(self.0.close().await?)
    }

    /// Read state independently of the connection used to append and apply proposals.
    pub fn state_reader(&self, nephos_path: &Path) -> RaftStateReader {
        RaftStateReader::new(&self.1, nephos_path)
    }

    /// Persist a batch in log index order. Matching terms retain the existing
    /// entries. A conflict truncates the suffix at the conflicting index.
    /// Return false if any entry would replace committed or compacted history.
    pub async fn append(&mut self, entries: &[RaftLogEntry<'_>]) -> Result<bool, StoreError> {
        // Hold the write lock from reading the commit boundary through committing the batch.
        let mut transaction = self.0.begin_with("BEGIN IMMEDIATE").await?;
        if !Self::append_in_transaction(&mut transaction, entries).await? {
            transaction.rollback().await?;
            return Ok(false);
        }
        transaction.commit().await?;
        Ok(true)
    }

    /// Persist a follower append from a leader whose vote has already been checked.
    /// Pass zero for both previous log fields when there is no previous entry.
    /// Return false if the prefix or batch cannot be accepted.
    pub async fn append_entries(
        &mut self,
        prev_log_term: u64,
        prev_log_index: u64,
        entries: &[RaftLogEntry<'_>],
        leader_commit_index: u64,
    ) -> Result<bool, StoreError> {
        let (Ok(previous_index), Ok(previous_term)) =
            (i64::try_from(prev_log_index), i64::try_from(prev_log_term))
        else {
            return Ok(false);
        };
        let mut last_index = prev_log_index;
        for entry in entries {
            if last_index.checked_add(1) != Some(entry.index) {
                return Ok(false);
            }
            last_index = entry.index;
        }

        // Match the prefix, write the batch and persist the commit watermark atomically.
        let mut transaction = self.0.begin_with("BEGIN IMMEDIATE").await?;
        if Self::log_term_at(&mut transaction, previous_index).await? != Some(previous_term)
            || !Self::append_in_transaction(&mut transaction, entries).await?
        {
            transaction.rollback().await?;
            return Ok(false);
        }

        // A heartbeat confirms only its previous entry, even if the local log is longer.
        let commit_index = sqlite_log_index(leader_commit_index.min(last_index))?;
        let current_commit_index: i64 =
            sqlx::query_scalar("SELECT commit_index FROM raft_vote WHERE id = 1")
                .fetch_one(&mut *transaction)
                .await?;
        if commit_index > current_commit_index {
            let Some(commit_term) = Self::log_term_at(&mut transaction, commit_index).await? else {
                transaction.rollback().await?;
                return Ok(false);
            };
            sqlx::query("UPDATE raft_vote SET commit_index = ?, commit_term = ? WHERE id = 1")
                .bind(commit_index)
                .bind(commit_term)
                .execute(&mut *transaction)
                .await?;
        }

        transaction.commit().await?;
        Ok(true)
    }

    /// Advance the current leader's commit index and return whether it changed.
    /// The caller supplies one match index per other voter in the committed
    /// configuration for this leadership term, using zero when no match is known.
    /// The leader's own match index comes from its durable log.
    pub async fn advance_commit_by_majority(
        &mut self,
        leader_term: u64,
        follower_match_indexes: &[u64],
    ) -> Result<bool, StoreError> {
        let leader_term = i64::try_from(leader_term).map_err(|_| {
            sqlx::Error::InvalidArgument(format!(
                "Raft term {leader_term} exceeds SQLite INTEGER range"
            ))
        })?;
        let mut matches = follower_match_indexes.to_vec();
        let quorum_position = matches.len() / 2;
        // The local log supplies one vote, so a standalone leader has no peer limit.
        let quorum_index = if matches.is_empty() {
            i64::MAX
        } else {
            let (_, index, _) = matches.select_nth_unstable(quorum_position);
            i64::try_from(*index).unwrap_or(i64::MAX)
        };

        // Pick the highest local entry within the quorum bound and advance atomically.
        // Raft only advances directly on an entry from the current leadership term.
        let result = sqlx::query(
            "UPDATE raft_vote
             SET commit_index = candidate.log_index, commit_term = candidate.term
             FROM (
                 SELECT log_index, term FROM raft_log
                 WHERE log_index <= ?1
                   AND log_index > (SELECT last_index FROM raft_purged WHERE id = 1)
                 ORDER BY log_index DESC LIMIT 1
             ) AS candidate
             WHERE raft_vote.id = 1 AND raft_vote.term = ?2 AND candidate.term = ?2
               AND candidate.log_index > raft_vote.commit_index",
        )
        .bind(quorum_index)
        .bind(leader_term)
        .execute(&mut self.0)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn log_term_at(
        connection: &mut SqliteConnection,
        index: i64,
    ) -> Result<Option<i64>, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT term FROM raft_log WHERE log_index = ?1
                 AND log_index > (SELECT last_index FROM raft_purged WHERE id = 1)
             UNION ALL SELECT last_term FROM raft_purged WHERE id = 1 AND last_index = ?1",
        )
        .bind(index)
        .fetch_optional(connection)
        .await?)
    }

    async fn append_in_transaction(
        transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        entries: &[RaftLogEntry<'_>],
    ) -> Result<bool, StoreError> {
        let protected_index: i64 = sqlx::query_scalar(
            "SELECT max(raft_vote.commit_index, raft_purged.last_index)
             FROM raft_vote CROSS JOIN raft_purged
             WHERE raft_vote.id = 1 AND raft_purged.id = 1",
        )
        .fetch_one(&mut **transaction)
        .await?;

        for entry in entries {
            let index = sqlite_log_index(entry.index)?;
            let term = i64::try_from(entry.term).map_err(|_| {
                sqlx::Error::InvalidArgument(format!(
                    "Raft term {} exceeds SQLite INTEGER range",
                    entry.term
                ))
            })?;
            let existing_term: Option<i64> =
                sqlx::query_scalar("SELECT term FROM raft_log WHERE log_index = ?")
                    .bind(index)
                    .fetch_optional(&mut **transaction)
                    .await?;

            if existing_term == Some(term) {
                continue;
            }
            if index <= protected_index {
                return Ok(false);
            }
            if existing_term.is_some() {
                sqlx::query("DELETE FROM raft_log WHERE log_index >= ?")
                    .bind(index)
                    .execute(&mut **transaction)
                    .await?;
            }

            sqlx::query(
                "INSERT INTO raft_log (log_index, term, owner, payload) VALUES (?, ?, ?, ?)",
            )
            .bind(index)
            .bind(term)
            .bind(entry.owner.as_str())
            .bind(entry.payload)
            .execute(&mut **transaction)
            .await?;
        }

        Ok(true)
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

pub(super) fn sqlite_log_index(index: u64) -> Result<i64, sqlx::Error> {
    i64::try_from(index).map_err(|_| {
        sqlx::Error::InvalidArgument(format!(
            "Raft log index {index} exceeds SQLite INTEGER range"
        ))
    })
}

fn log_is_up_to_date(candidate: (u64, u64), local: (u64, u64)) -> bool {
    // Log entries compare by term first, then by index within the same term.
    candidate >= local
}
