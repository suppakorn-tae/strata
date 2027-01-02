//! Atomically install the cluster schema and record its first voter.

use super::RaftStore;
use crate::StoreError;
use sqlx::{
    ConnectOptions, Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteSynchronous},
};
use std::{
    net::{IpAddr, Ipv4Addr},
    path::Path,
};

pub struct BootstrapCluster<'a> {
    pub cluster_id: &'a str,
    pub cluster_name: &'a str,
    pub vip_address: &'a str,
    pub vip_prefix_len: u32,
    pub node_id: &'a str,
    pub node_name: &'a str,
    pub node_address: &'a str,
    pub grpc_port: u32,
    pub now_ms: i64,
}

pub enum BootstrapOutcome {
    Initialized { preferred: bool, leader_rank: u32 },
    AlreadyInitialized { cluster_id: String },
}

pub struct BootstrapVoter {
    pub cluster_id: String,
    pub cluster_name: String,
    pub vip_address: Ipv4Addr,
    pub node_id: String,
    pub address: IpAddr,
    pub grpc_port: u16,
}

pub(super) async fn bootstrap_voter(
    db: &mut SqliteConnection,
) -> Result<Option<BootstrapVoter>, StoreError> {
    // Compute admissions do not change the single bootstrap voter or its quorum.
    let row: Option<(String, String, String, String, String, u32)> = sqlx::query_as(
        "SELECT cluster.cluster_id, cluster.name, cluster.vip_address,
                member.node_id, member.address, member.grpc_port
           FROM cluster CROSS JOIN raft_vote CROSS JOIN sm_applied CROSS JOIN member
          WHERE cluster.id = 1 AND cluster.management_mode = 'standalone'
            AND raft_vote.term = 0 AND raft_vote.voted_for IS NULL
            AND raft_vote.commit_index = 0 AND sm_applied.last_index = 0
            AND NOT EXISTS (SELECT 1 FROM raft_log)
            AND (SELECT count(*) FROM member WHERE role <> 'compute') = 1
            AND member.role = 'voter' AND member.removed_at IS NULL",
    )
    .fetch_optional(db)
    .await?;
    row.map(
        |(cluster_id, cluster_name, vip, node_id, address, grpc_port)| {
            Ok(BootstrapVoter {
                cluster_id,
                cluster_name,
                vip_address: vip.parse().map_err(sqlx::Error::decode)?,
                node_id,
                address: address.parse().map_err(sqlx::Error::decode)?,
                grpc_port: grpc_port.try_into().map_err(sqlx::Error::decode)?,
            })
        },
    )
    .transpose()
}

impl RaftStore {
    pub async fn bootstrap_voter(&mut self) -> Result<Option<BootstrapVoter>, StoreError> {
        bootstrap_voter(&mut self.0).await
    }

    /// Seed the standalone cluster before Raft can accept membership changes.
    pub async fn initialize_cluster(
        path: &Path,
        bootstrap: BootstrapCluster<'_>,
    ) -> Result<BootstrapOutcome, StoreError> {
        let mut db = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .synchronous(SqliteSynchronous::Extra)
            .connect()
            .await
            .map_err(|source| StoreError::Open {
                database: "raft",
                path: path.to_owned(),
                source: Box::new(source),
            })?;

        // Hold the same write lock across schema initialization and both inserts.
        // Competing callers observe either a fresh store or the committed identity.
        let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
        let has_schema: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'cluster')",
        )
        .fetch_one(&mut *tx)
        .await?;
        if has_schema {
            let cluster_id = sqlx::query_scalar("SELECT cluster_id FROM cluster WHERE id = 1")
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(cluster_id) = cluster_id {
                tx.rollback().await?;
                return Ok(BootstrapOutcome::AlreadyInitialized { cluster_id });
            }
        } else {
            sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
                .execute(&mut *tx)
                .await?;
        }

        sqlx::query(
            "INSERT INTO cluster (id, cluster_id, name, vip_address, vip_prefix_len, updated_at)
             VALUES (1, ?, ?, ?, ?, ?)",
        )
        .bind(bootstrap.cluster_id)
        .bind(bootstrap.cluster_name)
        .bind(bootstrap.vip_address)
        .bind(bootstrap.vip_prefix_len)
        .bind(bootstrap.now_ms)
        .execute(&mut *tx)
        .await?;

        let (preferred, leader_rank) = sqlx::query_as(
            "INSERT INTO member (node_id, name, address, grpc_port, role, joined_at)
             VALUES (?, ?, ?, ?, 'voter', ?) RETURNING preferred, leader_rank",
        )
        .bind(bootstrap.node_id)
        .bind(bootstrap.node_name)
        .bind(bootstrap.node_address)
        .bind(bootstrap.grpc_port)
        .bind(bootstrap.now_ms)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(BootstrapOutcome::Initialized {
            preferred,
            leader_rank,
        })
    }
}

#[cfg(feature = "test-fixtures")]
impl super::ClusterStore {
    #[doc(hidden)]
    pub async fn bootstrap_voter_ids(&mut self) -> Result<Vec<(String, String)>, StoreError> {
        Ok(sqlx::query_as(
            "SELECT cluster.cluster_id, member.node_id FROM cluster CROSS JOIN member
             WHERE cluster.id = 1 AND member.role = 'voter' AND member.removed_at IS NULL",
        )
        .fetch_all(&mut self.0)
        .await?)
    }
}
