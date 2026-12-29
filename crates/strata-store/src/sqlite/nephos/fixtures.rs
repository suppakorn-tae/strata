//! Build file-backed Raft and Nephos fixtures for proposal tests.

use std::path::Path;

use sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};

const CHANGES_TABLE: &str =
    "CREATE TABLE applied_changes (id INTEGER PRIMARY KEY, payload BLOB NOT NULL) STRICT;";

pub(super) async fn create_databases(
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
         INSERT INTO store_applied (id, raft_index, raft_term) VALUES (1, 0, 0);",
    )
    .execute(&mut nephos_db)
    .await?;
    sqlx::raw_sql(CHANGES_TABLE).execute(&mut nephos_db).await?;
    Ok(nephos_db)
}

pub(super) fn insert_changeset(id: i64, value: &[u8]) -> Result<Vec<u8>, rusqlite::Error> {
    let copy = rusqlite::Connection::open_in_memory()?;
    copy.execute_batch(CHANGES_TABLE)?;
    let mut session = rusqlite::session::Session::new(&copy)?;
    session.attach(Some("applied_changes"))?;
    copy.execute("INSERT INTO applied_changes VALUES (?, ?)", (id, value))?;
    let mut changeset = Vec::new();
    session.changeset_strm(&mut changeset)?;
    Ok(changeset)
}

/// Create the two databases and a real session changeset for an RPC test.
#[cfg(feature = "test-fixtures")]
pub async fn create_nephos_fixture(dir: &Path) -> Result<Vec<u8>, crate::StoreError> {
    let raft_path = dir.join("raft.db");
    let nephos_path = dir.join("nephos.db");
    create_databases(&raft_path, &nephos_path)
        .await?
        .close()
        .await?;
    Ok(insert_changeset(1, b"proposal")?)
}
