//! Apply committed Nephos proposals to the control node's local copy.
use super::raft::{RaftEntryOwner, RaftLogEntry, RaftStore, sqlite_log_index};
use crate::StoreError;
use sqlx::{
    ConnectOptions, Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteSynchronous},
};
use std::path::Path;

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
        let mut connection = SqliteConnectOptions::new()
            .filename(nephos_path)
            .synchronous(SqliteSynchronous::Extra)
            .connect()
            .await
            .map_err(|source| StoreError::Open {
                database: "nephos",
                path: nephos_path.to_owned(),
                source: Box::new(source),
            })?;

        // Serialize the replay check with all changes to this copy.
        let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
        let applied_index: i64 =
            sqlx::query_scalar("SELECT raft_index FROM store_applied WHERE id = 1")
                .fetch_one(&mut *transaction)
                .await?;
        let position = (entry.index, entry.term);
        if index <= applied_index {
            transaction.rollback().await?;
            return Ok(position);
        }

        // The two owners share log indexes. Find the next Nephos entry without
        // requiring indexes to be consecutive in store_applied.
        let next: Option<(i64, i64, Vec<u8>)> = sqlx::query_as(
            "SELECT log_index, term, payload FROM raft_log
             WHERE owner = 'nephos' AND log_index > ?
               AND log_index <= (SELECT commit_index FROM raft_vote WHERE id = 1)
             ORDER BY log_index LIMIT 1",
        )
        .bind(applied_index)
        .fetch_optional(&mut self.0)
        .await?;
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

        let mut target = NephosApplyTransaction {
            connection: &mut transaction,
        };
        apply(&mut target, entry.payload).await?;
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
        Ok(position)
    }
}

#[cfg(test)]
mod tests;
