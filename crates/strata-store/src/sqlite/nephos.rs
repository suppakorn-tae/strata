//! Apply and recover committed Nephos proposals on the control node's local copy.
use super::raft::{RaftEntryOwner, RaftLogEntry, RaftStore, sqlite_log_index};
use crate::StoreError;
use sqlx::{
    ConnectOptions, Connection, Sqlite, SqliteConnection, Transaction,
    sqlite::{SqliteConnectOptions, SqliteSynchronous},
};
use std::path::Path;

mod proposal;
pub use proposal::{NephosProposal, NephosProposalError, NephosProposalRuntime};

/// The transaction borrowed by the Nephos changeset applier in the SQLite adapter.
pub struct NephosApplyTransaction<'a> {
    connection: &'a mut SqliteConnection,
}

impl RaftStore {
    /// Apply the next committed Nephos entry to an existing local nephos.db.
    /// Return the entry's `(index, term)` on success and on replay.
    /// The applier writes through the borrowed transaction. The store owns
    /// commit, rollback, and the `store_applied` row.
    pub async fn apply_committed_nephos(
        &mut self,
        nephos_path: &Path,
        entry: RaftLogEntry<'_>,
        apply: impl AsyncFnOnce(&mut NephosApplyTransaction<'_>, &[u8]) -> Result<(), StoreError>,
    ) -> Result<(u64, u64), StoreError> {
        if entry.index == 0 || !matches!(entry.owner, RaftEntryOwner::Nephos) {
            return Err(sqlx::Error::InvalidArgument("expected a Nephos log entry".into()).into());
        }
        let index = sqlite_log_index(entry.index)?;
        let mut connection = open_nephos(nephos_path).await?;

        // Serialize the replay check with all changes to this copy.
        let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
        let applied_index = nephos_applied_index(&mut transaction).await?;
        let position = (entry.index, entry.term);
        if index <= applied_index {
            transaction.rollback().await?;
            return Ok(position);
        }

        let next = self.next_committed_nephos(applied_index, None).await?;
        let Some((_, term, _)) = next.filter(|(next_index, term, payload)| {
            *next_index == index
                && u64::try_from(*term) == Ok(entry.term)
                && payload == entry.payload
        }) else {
            return Err(sqlx::Error::InvalidArgument(
                "entry does not match the next committed Nephos proposal".into(),
            )
            .into());
        };

        apply_nephos_entry(transaction, index, term, entry.payload, apply).await?;
        Ok(position)
    }

    /// Replay pending Nephos proposals through the commit index read at entry.
    /// Each proposal and its applied position commit together. After an error,
    /// a retry resumes at the first proposal whose transaction did not commit.
    pub async fn recover_committed_nephos(
        &mut self,
        nephos_path: &Path,
        mut apply: impl AsyncFnMut(&mut NephosApplyTransaction<'_>, &[u8]) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let commit_index: i64 =
            sqlx::query_scalar("SELECT commit_index FROM raft_vote WHERE id = 1")
                .fetch_one(&mut self.0)
                .await?;
        let mut connection = open_nephos(nephos_path).await?;

        loop {
            // Another applier may have advanced this copy since the last transaction.
            let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
            let applied_index = nephos_applied_index(&mut transaction).await?;
            let Some((index, term, payload)) = self
                .next_committed_nephos(applied_index, Some(commit_index))
                .await?
            else {
                transaction.rollback().await?;
                return Ok(());
            };
            apply_nephos_entry(transaction, index, term, &payload, &mut apply).await?;
        }
    }

    async fn next_committed_nephos(
        &mut self,
        applied_index: i64,
        commit_index: Option<i64>,
    ) -> Result<Option<(i64, i64, Vec<u8>)>, StoreError> {
        // Other owners share the log, so Nephos indexes need not be consecutive.
        Ok(sqlx::query_as(
            "SELECT log_index, term, payload FROM raft_log
             WHERE owner = 'nephos' AND log_index > ?
               AND log_index <= coalesce(?, (SELECT commit_index FROM raft_vote WHERE id = 1))
             ORDER BY log_index LIMIT 1",
        )
        .bind(applied_index)
        .bind(commit_index)
        .fetch_optional(&mut self.0)
        .await?)
    }
}

async fn open_nephos(path: &Path) -> Result<SqliteConnection, StoreError> {
    SqliteConnectOptions::new()
        .filename(path)
        .synchronous(SqliteSynchronous::Extra)
        .connect()
        .await
        .map_err(|source| StoreError::Open {
            database: "nephos",
            path: path.to_owned(),
            source: Box::new(source),
        })
}

async fn nephos_applied_index(connection: &mut SqliteConnection) -> Result<i64, StoreError> {
    Ok(
        sqlx::query_scalar("SELECT raft_index FROM store_applied WHERE id = 1")
            .fetch_one(connection)
            .await?,
    )
}

async fn apply_nephos_entry(
    mut transaction: Transaction<'_, Sqlite>,
    index: i64,
    term: i64,
    payload: &[u8],
    apply: impl AsyncFnOnce(&mut NephosApplyTransaction<'_>, &[u8]) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let mut target = NephosApplyTransaction {
        connection: &mut transaction,
    };
    apply(&mut target, proposal::changeset(payload)?).await?;
    let updated =
        sqlx::query("UPDATE store_applied SET raft_index = ?, raft_term = ? WHERE id = 1")
            .bind(index)
            .bind(term)
            .execute(target.connection)
            .await?;
    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::RowNotFound.into());
    }
    transaction.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests;
