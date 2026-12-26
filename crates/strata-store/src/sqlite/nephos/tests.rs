//! Verify proposal apply, rollback, and replay against a file-backed Nephos copy.
use crate::{RaftEntryOwner, RaftLogEntry, RaftStore};
use sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};

#[tokio::test]
async fn committed_sqlite_proposal_applies_atomically_and_once()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(".")?;
    let raft_path = dir.path().join("raft.db");
    let mut raft_db = SqliteConnectOptions::new()
        .filename(&raft_path)
        .create_if_missing(true)
        .connect()
        .await?;
    sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
        .execute(&mut raft_db)
        .await?;
    raft_db.close().await?;

    let nephos_path = dir.path().join("nephos.db");
    let mut nephos_db = SqliteConnectOptions::new()
        .filename(&nephos_path)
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

    let apply = async |transaction: &mut super::NephosApplyTransaction<'_>, payload: &[u8]| {
        sqlx::query("INSERT INTO applied_changes (payload) VALUES (?)")
            .bind(payload)
            .execute(&mut *transaction.connection)
            .await?;
        Ok(())
    };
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
        .apply_committed_nephos(&nephos_path, entry, apply)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("injected watermark failure"));
    assert_eq!(applied_position().fetch_one(&mut nephos_db).await?, (0, 0));
    assert!(changes().fetch_all(&mut nephos_db).await?.is_empty());
    sqlx::query("DROP TRIGGER reject_watermark")
        .execute(&mut nephos_db)
        .await?;

    let applied = store
        .apply_committed_nephos(&nephos_path, entry, apply)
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
