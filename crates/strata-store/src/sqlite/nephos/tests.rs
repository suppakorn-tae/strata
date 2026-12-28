//! Verify proposal apply, rollback, and replay against a file-backed Nephos copy.
use crate::{RaftEntryOwner, RaftLogEntry, RaftStore};
use sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};
use std::{path::Path, process::Command};

async fn create_databases(
    raft_path: &Path,
    nephos_path: &Path,
) -> Result<sqlx::SqliteConnection, sqlx::Error> {
    let mut raft_db = SqliteConnectOptions::new()
        .filename(raft_path)
        .create_if_missing(true)
        .connect()
        .await?;
    sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
        .execute(&mut raft_db)
        .await?;
    raft_db.close().await?;

    let mut nephos_db = SqliteConnectOptions::new()
        .filename(nephos_path)
        .create_if_missing(true)
        .connect()
        .await?;
    // store_applied and its seed row come from nephos-platform/database/schema.sql.
    sqlx::raw_sql(
        "CREATE TABLE store_applied (
             id          INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
             raft_index  INTEGER NOT NULL CHECK (raft_index >= 0),
             raft_term   INTEGER NOT NULL CHECK (raft_term >= 0)
         ) STRICT;
         INSERT INTO store_applied (id, raft_index, raft_term) VALUES (1, 0, 0);
         CREATE TABLE applied_changes (payload BLOB NOT NULL) STRICT;",
    )
    .execute(&mut nephos_db)
    .await?;
    Ok(nephos_db)
}

async fn record_change(
    transaction: &mut super::NephosApplyTransaction<'_>,
    payload: &[u8],
) -> Result<(), crate::StoreError> {
    sqlx::query("INSERT INTO applied_changes (payload) VALUES (?)")
        .bind(payload)
        .execute(&mut *transaction.connection)
        .await?;
    Ok(())
}

#[tokio::test]
async fn committed_sqlite_proposal_applies_atomically_and_once()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    let mut nephos_db = create_databases(&raft_path, &nephos_path).await?;

    let mut store = RaftStore::open(&raft_path).await?;
    let entry = RaftLogEntry {
        term: 3,
        index: 2,
        owner: RaftEntryOwner::Nephos,
        payload: b"proposal",
    };
    let blank = RaftLogEntry {
        index: 1,
        owner: RaftEntryOwner::Blank,
        payload: b"",
        ..entry
    };
    assert!(store.append_entries(0, 0, &[blank, entry], 1).await?);
    assert!(
        store
            .apply_committed_nephos(&nephos_path, entry, async |_, _| {
                panic!("uncommitted proposal reached the applier")
            })
            .await
            .is_err()
    );
    assert!(store.append_entries(3, 2, &[], 2).await?);

    let applied_position = || {
        sqlx::query_as::<_, (u64, u64)>(
            "SELECT raft_index, raft_term FROM store_applied WHERE id = 1",
        )
    };
    let changes = || sqlx::query_scalar::<_, Vec<u8>>("SELECT payload FROM applied_changes");

    // Fail the watermark update after the applier has written its data.
    sqlx::raw_sql(
        "CREATE TRIGGER reject_watermark BEFORE UPDATE ON store_applied
         BEGIN SELECT RAISE(ABORT, 'injected watermark failure'); END;",
    )
    .execute(&mut nephos_db)
    .await?;
    let error = store
        .apply_committed_nephos(&nephos_path, entry, record_change)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("injected watermark failure"));
    assert_eq!(applied_position().fetch_one(&mut nephos_db).await?, (0, 0));
    assert!(changes().fetch_all(&mut nephos_db).await?.is_empty());
    sqlx::query("DROP TRIGGER reject_watermark")
        .execute(&mut nephos_db)
        .await?;

    let applied = store
        .apply_committed_nephos(&nephos_path, entry, record_change)
        .await?;
    assert_eq!(applied, (2, 3));
    store.close().await?;
    nephos_db.close().await?;

    let mut store = RaftStore::open(&raft_path).await?;
    let replayed = store
        .apply_committed_nephos(&nephos_path, entry, async |_, _| {
            panic!("already applied proposal reached the applier")
        })
        .await?;
    assert_eq!(replayed, applied);
    let mut nephos_db = SqliteConnectOptions::new()
        .filename(&nephos_path)
        .connect()
        .await?;
    assert_eq!(applied_position().fetch_one(&mut nephos_db).await?, applied);
    assert_eq!(changes().fetch_all(&mut nephos_db).await?, [entry.payload]);
    Ok(())
}

#[tokio::test]
async fn crash_before_apply_replays_committed_proposals_once()
-> Result<(), Box<dyn std::error::Error>> {
    const CRASH_RAFT_PATH: &str = "STRATA_TEST_CRASH_BEFORE_APPLY_RAFT_PATH";
    const COMMITTED_EXIT: i32 = 17;
    if let Some(path) = std::env::var_os(CRASH_RAFT_PATH) {
        let mut store = RaftStore::open(Path::new(&path)).await?;
        let first = RaftLogEntry {
            term: 3,
            index: 1,
            owner: RaftEntryOwner::Nephos,
            payload: b"first",
        };
        let entries = [
            first,
            RaftLogEntry {
                index: 2,
                owner: RaftEntryOwner::Blank,
                payload: b"",
                ..first
            },
            RaftLogEntry {
                index: 3,
                payload: b"second",
                ..first
            },
            RaftLogEntry {
                index: 4,
                payload: b"uncommitted",
                ..first
            },
        ];
        assert!(store.append_entries(0, 0, &entries, 3).await?);
        // Exit before applying or running any Rust or SQLite connection cleanup.
        std::process::exit(COMMITTED_EXIT);
    }

    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let nephos_path = dir.path().join("nephos.db");
    let mut nephos_db = create_databases(&raft_path, &nephos_path).await?;
    let status = Command::new(std::env::current_exe()?)
        .arg("crash_before_apply_replays_committed_proposals_once")
        .env(CRASH_RAFT_PATH, &raft_path)
        .status()?;
    assert_eq!(status.code(), Some(COMMITTED_EXIT));

    let mut store = RaftStore::open(&raft_path).await?;
    store
        .recover_committed_nephos(&nephos_path, record_change)
        .await?;
    store.close().await?;

    let mut store = RaftStore::open(&raft_path).await?;
    store
        .recover_committed_nephos(&nephos_path, async |_, _| {
            panic!("already applied or uncommitted proposal reached the applier")
        })
        .await?;

    let position: (u64, u64) =
        sqlx::query_as("SELECT raft_index, raft_term FROM store_applied WHERE id = 1")
            .fetch_one(&mut nephos_db)
            .await?;
    assert_eq!(position, (3, 3));
    let changes: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT payload FROM applied_changes ORDER BY rowid")
            .fetch_all(&mut nephos_db)
            .await?;
    assert_eq!(changes, [b"first".as_slice(), b"second".as_slice()]);
    Ok(())
}
