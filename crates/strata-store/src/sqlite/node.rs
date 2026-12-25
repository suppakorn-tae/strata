//! Initialize node.db atomically and materialize diagnostics in a single read transaction.
use super::NodeStore;
use crate::{NodeSnapshot, StoreError};
use sqlx::{
    ConnectOptions, Connection,
    sqlite::{SqliteConnectOptions, SqliteConnection, SqliteSynchronous},
};
use std::path::Path;

const NODE_SCHEMA_VERSION: i64 = 1;
const NODE_ORDERS_AND_TASKS: &str =
    include_str!("../../../../database/migrations/001_node_orders_and_tasks.sql");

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
    if let Some(state_dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        tokio::fs::create_dir_all(state_dir).await?;
    }
    let mut connection = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true)
        .synchronous(SqliteSynchronous::Full)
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
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *transaction)
        .await?;
    let schema = match (initialized, version) {
        (false, 0) => strata_contracts::NODE_SCHEMA,
        (true, 0) => NODE_ORDERS_AND_TASKS,
        (true, NODE_SCHEMA_VERSION) => "",
        _ => {
            return Err(sqlx::Error::Protocol(format!(
                "unsupported node schema version {version}"
            )));
        }
    };
    if !schema.is_empty() {
        sqlx::raw_sql(schema).execute(&mut *transaction).await?;
    }
    transaction.commit().await?;
    Ok(connection)
}
