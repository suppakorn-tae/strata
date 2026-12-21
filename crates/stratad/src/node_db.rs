//! Opens the local SQLite store and initializes it from the shipped schema.

use std::path::{Path, PathBuf};

use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{ConnectOptions, Connection};
use thiserror::Error;

const SCHEMA: &str = include_str!("../../../database/strata-node.sql");

#[derive(Debug, Error)]
#[error("open node database {path:?}: {source}")]
pub(crate) struct OpenError {
    path: PathBuf,
    source: sqlx::Error,
}

pub(crate) async fn open(path: &Path) -> Result<SqliteConnection, OpenError> {
    open_or_initialize(path).await.map_err(|source| OpenError {
        path: path.to_owned(),
        source,
    })
}

async fn open_or_initialize(path: &Path) -> Result<SqliteConnection, sqlx::Error> {
    let mut connection = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true)
        .connect()
        .await?;

    // Serialize the schema check and creation so interrupted or competing
    // startups cannot leave a partially installed schema.
    let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
    let initialized: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'node_identity')",
    )
    .fetch_one(&mut *transaction)
    .await?;
    if !initialized {
        sqlx::raw_sql(SCHEMA).execute(&mut *transaction).await?;
    }
    transaction.commit().await?;
    Ok(connection)
}

#[cfg(test)]
mod tests {
    use super::open;
    use sqlx::Connection;

    #[tokio::test]
    async fn reopening_node_db_preserves_enrolled_identity() {
        let state_dir = tempfile::tempdir().expect("create temporary state directory");
        let path = state_dir.path().join("node.db");
        let mut db = open(&path).await.expect("initialize node.db");
        let node_id = "00000000-0000-0000-0000-000000000001";

        // Enrollment owns identity creation. Seed an enrolled node in this fixture.
        sqlx::query(
            "INSERT INTO node_identity (id, node_id, name, cluster_id, ca_sha256,
                                        cert_serial, cert_not_after, strata_version, joined_at)
             VALUES (1, ?, 'test-node', '00000000-0000-0000-0000-000000000002',
                     ?, 'test-cert', 1000, '0.1.0', 0)",
        )
        .bind(node_id)
        .bind("0".repeat(64))
        .execute(&mut db)
        .await
        .expect("seed node identity");
        db.close().await.expect("close node.db");

        for _ in 0..2 {
            let mut db = open(&path).await.expect("reopen node.db");
            let persisted: String = sqlx::query_scalar("SELECT node_id FROM node_identity")
                .fetch_one(&mut db)
                .await
                .expect("read node identity");
            assert_eq!(persisted, node_id);
            db.close().await.expect("close reopened node.db");
        }
    }
}
