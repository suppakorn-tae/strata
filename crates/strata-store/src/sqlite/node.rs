//! Initialize node.db atomically and materialize diagnostics in a single read transaction.
use super::NodeStore;
use crate::{NodeSnapshot, StoreError};
use sqlx::{
    ConnectOptions, Connection,
    sqlite::{SqliteConnectOptions, SqliteConnection},
};
use std::path::Path;

impl NodeStore {
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        open_or_initialize(path)
            .await
            .map(Self)
            .map_err(|source| StoreError::Open {
                database: "node",
                path: path.to_owned(),
                source: Box::new(source),
            })
    }

    pub async fn close(self) -> Result<(), StoreError> {
        Ok(self.0.close().await?)
    }

    pub async fn snapshot(&mut self) -> Result<NodeSnapshot, StoreError> {
        let mut tx = self.0.begin().await?;
        let identity = super::identity::read(&mut tx).await?;
        let (live_workload_specs, runtime_units) = super::workloads::counts(&mut tx).await?;
        let snapshot = NodeSnapshot {
            identity,
            live_workload_specs,
            runtime_units,
            vpcs: super::networking::vpcs(&mut tx).await?,
            volumes: super::storage::volumes(&mut tx).await?,
            active_tasks: super::tasks::active(&mut tx).await?,
        };
        tx.commit().await?;
        Ok(snapshot)
    }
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
        sqlx::raw_sql(strata_contracts::NODE_SCHEMA)
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await?;
    Ok(connection)
}
