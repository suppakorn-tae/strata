//! Read existing raft.db diagnostics without creating or mutating Raft state.
use super::ClusterStore;
use crate::{ClusterSnapshot, StoreError};
use sqlx::{ConnectOptions, Row, sqlite::SqliteConnectOptions};
use std::path::Path;

impl ClusterStore {
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .connect()
            .await
            .map(Self)
            .map_err(|source| StoreError::Open {
                database: "cluster",
                path: path.to_owned(),
                source: Box::new(source),
            })
    }

    pub async fn snapshot(&mut self) -> Result<ClusterSnapshot, StoreError> {
        let row = sqlx::query(
            "SELECT last_index,last_term,membership_index,voters,majority
            FROM sm_applied CROSS JOIN v_quorum WHERE id=1",
        )
        .fetch_one(&mut self.0)
        .await?;
        Ok(ClusterSnapshot {
            last_index: row.try_get("last_index")?,
            last_term: row.try_get("last_term")?,
            membership_index: row.try_get("membership_index")?,
            voters: row.try_get("voters")?,
            majority: row.try_get("majority")?,
        })
    }
}
