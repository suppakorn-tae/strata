//! Apply and recover committed Nephos proposals on the control node's local copy.
use super::raft::{RaftEntryOwner, RaftLogEntry, RaftStore, sqlite_log_index};
use crate::StoreError;
use rusqlite::{Connection, ErrorCode, OpenFlags};
use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};
use tokio::sync::Notify;

mod changeset;
#[cfg(any(test, feature = "test-fixtures"))]
mod fixtures;
mod proposal;
#[cfg(feature = "test-fixtures")]
pub use fixtures::create_nephos_fixture;
pub use proposal::{NephosProposal, NephosProposalError, NephosProposalRuntime};

const APPLIED_INDEX_QUERY: &str = "SELECT raft_index FROM store_applied WHERE id = 1";

/// The transaction borrowed by the Nephos changeset applier in the SQLite adapter.
pub struct NephosApplyTransaction<'a> {
    connection: &'a mut Option<Connection>,
}

impl NephosApplyTransaction<'_> {
    /// Apply a SQLite session changeset inside the transaction that advances
    /// `store_applied`. Conflicts abort apply and leave the position unchanged.
    pub async fn apply_changeset(&mut self, changeset: &[u8]) -> Result<(), StoreError> {
        let changeset = changeset.to_vec();
        self.run(move |connection| changeset::apply(connection, &changeset))
            .await
    }

    async fn run<T: Send + 'static>(
        &mut self,
        operation: impl FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let connection = self.connection.take().ok_or_else(|| {
            StoreError::Database(Box::new(io::Error::other("Nephos transaction interrupted")))
        })?;
        // Keep SQLite off the async executor. If the caller drops this future,
        // the worker's connection closes and rolls back any open transaction.
        let (connection, result) = tokio::task::spawn_blocking(move || {
            let result = operation(&connection);
            (connection, result)
        })
        .await
        .map_err(database_error)?;
        *self.connection = Some(connection);
        result
    }

    async fn begin(&mut self) -> Result<i64, StoreError> {
        self.run(|connection| {
            // Serialize the replay check with all changes to this copy.
            connection.execute_batch("BEGIN IMMEDIATE")?;
            Ok(connection.query_row(APPLIED_INDEX_QUERY, [], |row| row.get(0))?)
        })
        .await
    }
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
        let mut connection = Some(open_nephos(nephos_path).await?);
        let mut transaction = NephosApplyTransaction {
            connection: &mut connection,
        };
        let applied_index = transaction.begin().await?;
        let position = (entry.index, entry.term);
        if index <= applied_index {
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

        apply_nephos_entry(nephos_path, transaction, index, term, entry.payload, apply).await?;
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
        let mut connection = Some(open_nephos(nephos_path).await?);

        loop {
            // Another applier may have advanced this copy since the last transaction.
            let mut transaction = NephosApplyTransaction {
                connection: &mut connection,
            };
            let applied_index = transaction.begin().await?;
            let Some((index, term, payload)) = self
                .next_committed_nephos(applied_index, Some(commit_index))
                .await?
            else {
                return Ok(());
            };
            apply_nephos_entry(nephos_path, transaction, index, term, &payload, &mut apply).await?;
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

async fn open_nephos(path: &Path) -> Result<Connection, StoreError> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|source| StoreError::Open {
                database: "nephos",
                path,
                source: Box::new(source),
            })?;
        connection.execute_batch("PRAGMA synchronous = EXTRA; PRAGMA foreign_keys = ON;")?;
        Ok(connection)
    })
    .await
    .map_err(database_error)?
}

pub(super) async fn read_nephos_applied_index(path: &Path) -> Result<i64, StoreError> {
    let mut connection = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .connect()
        .await
        .map_err(|source| StoreError::Open {
            database: "nephos",
            path: path.to_owned(),
            source: Box::new(source),
        })?;
    Ok(sqlx::query_scalar(APPLIED_INDEX_QUERY)
        .fetch_one(&mut connection)
        .await?)
}

pub(super) async fn try_read_nephos_applied_index(path: &Path) -> Result<Option<i64>, StoreError> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|source| StoreError::Open {
                database: "nephos",
                path,
                source: Box::new(source),
            })?;
        // Waiting for a writer's lock would let its commit into the first snapshot.
        connection.busy_timeout(Duration::ZERO)?;
        match connection.query_row(APPLIED_INDEX_QUERY, [], |row| row.get(0)) {
            Ok(applied) => Ok(Some(applied)),
            Err(rusqlite::Error::SqliteFailure(error, _))
                if matches!(
                    error.code,
                    ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    })
    .await
    .map_err(database_error)?
}

async fn apply_nephos_entry(
    nephos_path: &Path,
    mut transaction: NephosApplyTransaction<'_>,
    index: i64,
    term: i64,
    payload: &[u8],
    apply: impl AsyncFnOnce(&mut NephosApplyTransaction<'_>, &[u8]) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    apply(&mut transaction, proposal::changeset(payload)?).await?;
    let nephos_path = nephos_path.to_owned();
    transaction
        .run(move |connection| {
            let updated = connection.execute(
                "UPDATE store_applied SET raft_index = ?, raft_term = ? WHERE id = 1",
                (index, term),
            )?;
            if updated != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows.into());
            }
            let path = nephos_path.canonicalize().unwrap_or(nephos_path);
            let applied = nephos_apply_notifier(path);
            connection.execute_batch("COMMIT")?;
            // Publish from the worker even if the caller dropped its apply future.
            applied.notify_waiters();
            Ok(())
        })
        .await
}

// Share notifications across independently opened handles to the same local copy.
pub(super) fn nephos_apply_notifier(path: PathBuf) -> Arc<Notify> {
    static NOTIFIERS: Mutex<BTreeMap<PathBuf, Weak<Notify>>> = Mutex::new(BTreeMap::new());
    let mut notifiers = NOTIFIERS.lock().unwrap_or_else(PoisonError::into_inner);
    notifiers.retain(|_, notifier| notifier.strong_count() > 0);
    if let Some(notifier) = notifiers.get(&path).and_then(Weak::upgrade) {
        return notifier;
    }
    let notifier = Arc::new(Notify::new());
    notifiers.insert(path, Arc::downgrade(&notifier));
    notifier
}

fn database_error(error: impl std::error::Error + Send + Sync + 'static) -> StoreError {
    StoreError::Database(Box::new(error))
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        database_error(error)
    }
}

#[cfg(test)]
mod tests;
