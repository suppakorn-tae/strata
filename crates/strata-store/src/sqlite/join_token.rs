//! Persist bootstrap join token fingerprints and check their enrollment constraints.

use super::{ClusterStore, RaftStore};
use crate::StoreError;
use sqlx::{Connection, Row, SqliteConnection};
use std::net::Ipv4Addr;

pub struct JoinTokenBinding<'a> {
    pub node_name: &'a str,
    pub disk_device: &'a str,
    pub additional_disk_devices: &'a [String],
}

pub struct BootstrapJoinToken<'a> {
    pub id: &'a str,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub binding: JoinTokenBinding<'a>,
}

pub enum JoinTokenIssue<T> {
    Issued {
        cluster_name: String,
        vip_address: Ipv4Addr,
        response: T,
    },
    NotBootstrap,
    NameTaken,
}

#[derive(Debug, PartialEq, Eq)]
pub enum JoinTokenValidation {
    /// The joining host must confirm discovered devices locally.
    ConfirmLocally,
    /// The supplied devices match the bound selection in order.
    Bound,
    /// Unknown, used, or expired. Map to UNAUTHENTICATED.
    Unauthenticated,
    /// The requested name or the ordered device selection differs from the binding.
    BindingMismatch,
    /// A member already owns the name. Map to FAILED_PRECONDITION.
    NameTaken,
}

pub struct BootstrapJoin<'a> {
    pub token_hash: &'a str,
    pub vip_address: Ipv4Addr,
    pub binding: JoinTokenBinding<'a>,
    pub node_id: &'a str,
    pub address: &'a str,
    pub grpc_port: u32,
}

pub enum JoinRedemption<T, E> {
    Granted {
        cluster: JoinCluster,
        members: Vec<JoinMember>,
        certificate: T,
    },
    Unauthenticated,
    Unavailable,
    BindingMismatch,
    NameTaken,
    AddressTaken,
    Rejected(E),
}

pub struct JoinCluster {
    pub cluster_id: String,
    pub name: String,
    pub vip_address: String,
    pub vip_prefix_len: u32,
    pub voter_target: u32,
    pub promotion_wait_ms: u64,
    pub lease_ms: u64,
    pub election_timeout_ms: u64,
    pub drift_margin_ms: u64,
    pub underlay_mtu: u32,
    pub updated_at_ms: i64,
}

pub struct JoinMember {
    pub node_id: String,
    pub name: String,
    pub address: String,
    pub grpc_port: u32,
    pub role: JoinMemberRole,
    pub preferred: bool,
    pub leader_rank: u32,
    pub joined_at_ms: i64,
    pub removed_at_ms: Option<i64>,
}

pub enum JoinMemberRole {
    Voter,
    Learner,
    Compute,
}

async fn bootstrap_cluster(
    db: &mut SqliteConnection,
    node_name: &str,
) -> Result<Option<(String, String, bool)>, StoreError> {
    // Compute admissions do not change the single bootstrap voter or its quorum.
    Ok(sqlx::query_as(
        "SELECT cluster.name, cluster.vip_address,
                EXISTS (SELECT 1 FROM member WHERE member.name = ?)
           FROM cluster CROSS JOIN raft_vote CROSS JOIN sm_applied
          WHERE cluster.id = 1 AND cluster.management_mode = 'standalone'
            AND raft_vote.term = 0 AND raft_vote.voted_for IS NULL
            AND raft_vote.commit_index = 0 AND sm_applied.last_index = 0
            AND NOT EXISTS (SELECT 1 FROM raft_log)
            AND (SELECT count(*) FROM member WHERE role <> 'compute') = 1
            AND EXISTS (SELECT 1 FROM member WHERE role = 'voter' AND removed_at IS NULL)",
    )
    .bind(node_name)
    .fetch_optional(db)
    .await?)
}

impl RaftStore {
    /// Issue on the first standalone voter before Raft starts. Later writes require Raft apply.
    /// The callback derives a fingerprint from the same VIP snapshot returned to the caller.
    pub async fn issue_bootstrap_join_token<T>(
        &mut self,
        token: BootstrapJoinToken<'_>,
        fingerprint: impl FnOnce(Ipv4Addr) -> (String, T),
    ) -> Result<JoinTokenIssue<T>, StoreError> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let cluster = bootstrap_cluster(&mut tx, token.binding.node_name).await?;
        let Some((cluster_name, vip_address, name_taken)) = cluster else {
            tx.rollback().await?;
            return Ok(JoinTokenIssue::NotBootstrap);
        };
        if name_taken {
            tx.rollback().await?;
            return Ok(JoinTokenIssue::NameTaken);
        }

        let vip_address = vip_address.parse().map_err(sqlx::Error::decode)?;
        let devices = serde_json::to_string(token.binding.additional_disk_devices)
            .map_err(|error| StoreError::Database(Box::new(error)))?;
        let (token_hash, response) = fingerprint(vip_address);
        sqlx::query(
            "INSERT INTO join_token (
                 id, token_hash, created_by, created_at, expires_at,
                 node_name, disk_device, additional_disk_devices
             ) VALUES (?, ?, 'local root', ?, ?, ?, ?, ?)",
        )
        .bind(token.id)
        .bind(token_hash)
        .bind(token.created_at_ms)
        .bind(token.expires_at_ms)
        .bind(token.binding.node_name)
        .bind(token.binding.disk_device)
        .bind(devices)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(JoinTokenIssue::Issued {
            cluster_name,
            vip_address,
            response,
        })
    }

    /// Redeem on the bootstrap voter only. Once Raft starts, admission belongs to Raft apply.
    pub async fn redeem_bootstrap_join_token<T, E>(
        &mut self,
        join: BootstrapJoin<'_>,
        now: impl FnOnce() -> Result<i64, E>,
        validate: impl FnOnce() -> Result<(), E>,
        certificate: impl FnOnce() -> Result<T, E>,
    ) -> Result<JoinRedemption<T, E>, StoreError> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now_ms = match now() {
            Ok(now_ms) => now_ms,
            Err(error) => return Ok(JoinRedemption::Rejected(error)),
        };
        let row = sqlx::query(
            "SELECT cluster_id, name, vip_address, vip_prefix_len, voter_target, promotion_wait_ms,
                    lease_ms, election_timeout_ms, drift_margin_ms, underlay_mtu, updated_at
               FROM cluster WHERE id = 1",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(JoinRedemption::Unavailable);
        };
        let vip: &str = row.try_get("vip_address")?;
        if vip.parse::<Ipv4Addr>().map_err(sqlx::Error::decode)? != join.vip_address {
            return Ok(JoinRedemption::Unauthenticated);
        }
        match validate_join_token(&mut tx, join.token_hash, now_ms, &join.binding).await? {
            JoinTokenValidation::Unauthenticated => return Ok(JoinRedemption::Unauthenticated),
            JoinTokenValidation::BindingMismatch => return Ok(JoinRedemption::BindingMismatch),
            JoinTokenValidation::NameTaken => return Ok(JoinRedemption::NameTaken),
            JoinTokenValidation::ConfirmLocally | JoinTokenValidation::Bound => {}
        }
        if bootstrap_cluster(&mut tx, join.binding.node_name)
            .await?
            .is_none()
        {
            return Ok(JoinRedemption::Unavailable);
        }

        if let Err(error) = validate() {
            return Ok(JoinRedemption::Rejected(error));
        }

        let cluster = JoinCluster {
            cluster_id: row.try_get("cluster_id")?,
            name: row.try_get("name")?,
            vip_address: vip.to_owned(),
            vip_prefix_len: row.try_get("vip_prefix_len")?,
            voter_target: row.try_get("voter_target")?,
            promotion_wait_ms: row
                .try_get::<i64, _>("promotion_wait_ms")?
                .try_into()
                .map_err(sqlx::Error::decode)?,
            lease_ms: row
                .try_get::<i64, _>("lease_ms")?
                .try_into()
                .map_err(sqlx::Error::decode)?,
            election_timeout_ms: row
                .try_get::<i64, _>("election_timeout_ms")?
                .try_into()
                .map_err(sqlx::Error::decode)?,
            drift_margin_ms: row
                .try_get::<i64, _>("drift_margin_ms")?
                .try_into()
                .map_err(sqlx::Error::decode)?,
            underlay_mtu: row.try_get("underlay_mtu")?,
            updated_at_ms: row.try_get("updated_at")?,
        };
        let inserted = sqlx::query(
            "INSERT INTO member (node_id, name, address, grpc_port, role, joined_at)
             VALUES (?, ?, ?, ?, 'compute', ?) ON CONFLICT(address) DO NOTHING",
        )
        .bind(join.node_id)
        .bind(join.binding.node_name)
        .bind(join.address)
        .bind(join.grpc_port)
        .bind(now_ms)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            return Ok(JoinRedemption::AddressTaken);
        }

        // used_by_node_id references the new member, so update it after the insert.
        let consumed = sqlx::query(
            "UPDATE join_token SET used_at = ?, used_by_node_id = ?
              WHERE token_hash = ? AND used_at IS NULL AND expires_at > ?",
        )
        .bind(now_ms)
        .bind(join.node_id)
        .bind(join.token_hash)
        .bind(now_ms)
        .execute(&mut *tx)
        .await?;
        if consumed.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(JoinRedemption::Unauthenticated);
        }

        let members = join_members(&mut tx).await?;
        let certificate = match certificate() {
            Ok(certificate) => certificate,
            Err(error) => {
                tx.rollback().await?;
                return Ok(JoinRedemption::Rejected(error));
            }
        };
        tx.commit().await?;
        Ok(JoinRedemption::Granted {
            cluster,
            members,
            certificate,
        })
    }
}

async fn join_members(db: &mut SqliteConnection) -> Result<Vec<JoinMember>, StoreError> {
    sqlx::query(
        "SELECT node_id, name, address, grpc_port, role, preferred, leader_rank, joined_at, removed_at
           FROM member ORDER BY joined_at, node_id",
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|row| {
        let role = match row.try_get::<&str, _>("role")? {
            "voter" => JoinMemberRole::Voter,
            "learner" => JoinMemberRole::Learner,
            "compute" => JoinMemberRole::Compute,
            _ => return Err(sqlx::Error::decode("invalid member role").into()),
        };
        Ok(JoinMember {
            node_id: row.try_get("node_id")?,
            name: row.try_get("name")?,
            address: row.try_get("address")?,
            grpc_port: row.try_get("grpc_port")?,
            role,
            preferred: row.try_get("preferred")?,
            leader_rank: row.try_get("leader_rank")?,
            joined_at_ms: row.try_get("joined_at")?,
            removed_at_ms: row.try_get("removed_at")?,
        })
    })
    .collect()
}

impl ClusterStore {
    /// Check a token fingerprint and the proposed enrollment without consuming the token.
    /// Redemption must repeat these checks atomically with admission and marking the token used.
    pub async fn validate_join_token(
        &mut self,
        token_hash: &str,
        now_ms: i64,
        binding: JoinTokenBinding<'_>,
    ) -> Result<JoinTokenValidation, StoreError> {
        validate_join_token(&mut self.0, token_hash, now_ms, &binding).await
    }
}

async fn validate_join_token(
    db: &mut SqliteConnection,
    token_hash: &str,
    now_ms: i64,
    binding: &JoinTokenBinding<'_>,
) -> Result<JoinTokenValidation, StoreError> {
    let token: Option<(Option<String>, String, String, bool)> = sqlx::query_as(
        "SELECT node_name, disk_device, additional_disk_devices,
                    EXISTS (SELECT 1 FROM member WHERE member.name = ?)
               FROM join_token
              WHERE token_hash = ? AND used_at IS NULL AND expires_at > ?",
    )
    .bind(binding.node_name)
    .bind(token_hash)
    .bind(now_ms)
    .fetch_optional(db)
    .await?;
    let Some((node_name, disk_device, devices, name_taken)) = token else {
        return Ok(JoinTokenValidation::Unauthenticated);
    };
    if name_taken {
        return Ok(JoinTokenValidation::NameTaken);
    }
    if node_name
        .as_deref()
        .is_some_and(|name| name != binding.node_name)
    {
        return Ok(JoinTokenValidation::BindingMismatch);
    }

    let devices: Vec<String> =
        serde_json::from_str(&devices).map_err(|error| StoreError::Database(Box::new(error)))?;
    if disk_device.is_empty() && devices.is_empty() {
        return Ok(JoinTokenValidation::ConfirmLocally);
    }
    if disk_device != binding.disk_device || devices != binding.additional_disk_devices {
        return Ok(JoinTokenValidation::BindingMismatch);
    }
    Ok(JoinTokenValidation::Bound)
}
