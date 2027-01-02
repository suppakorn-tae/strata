//! Persist bootstrap join token fingerprints and check their enrollment constraints.

use super::{ClusterStore, RaftStore};
use crate::StoreError;
use sqlx::Connection;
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

impl RaftStore {
    /// Issue on the first standalone voter before Raft starts. Later writes require Raft apply.
    /// The callback derives a fingerprint from the same VIP snapshot returned to the caller.
    pub async fn issue_bootstrap_join_token<T>(
        &mut self,
        token: BootstrapJoinToken<'_>,
        fingerprint: impl FnOnce(Ipv4Addr) -> (String, T),
    ) -> Result<JoinTokenIssue<T>, StoreError> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let cluster: Option<(String, String, bool)> = sqlx::query_as(
            "SELECT cluster.name, cluster.vip_address,
                    EXISTS (SELECT 1 FROM member WHERE member.name = ?)
               FROM cluster CROSS JOIN raft_vote CROSS JOIN sm_applied
              WHERE cluster.id = 1 AND cluster.management_mode = 'standalone'
                AND raft_vote.term = 0 AND raft_vote.voted_for IS NULL
                AND raft_vote.commit_index = 0 AND sm_applied.last_index = 0
                AND NOT EXISTS (SELECT 1 FROM raft_log)
                AND (SELECT count(*) FROM member) = 1
                AND EXISTS (SELECT 1 FROM member WHERE role = 'voter' AND removed_at IS NULL)",
        )
        .bind(token.binding.node_name)
        .fetch_optional(&mut *tx)
        .await?;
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
        let token: Option<(Option<String>, String, String, bool)> = sqlx::query_as(
            "SELECT node_name, disk_device, additional_disk_devices,
                    EXISTS (SELECT 1 FROM member WHERE member.name = ?)
               FROM join_token
              WHERE token_hash = ? AND used_at IS NULL AND expires_at > ?",
        )
        .bind(binding.node_name)
        .bind(token_hash)
        .bind(now_ms)
        .fetch_optional(&mut self.0)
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

        let devices: Vec<String> = serde_json::from_str(&devices)
            .map_err(|error| StoreError::Database(Box::new(error)))?;
        if disk_device.is_empty() && devices.is_empty() {
            return Ok(JoinTokenValidation::ConfirmLocally);
        }
        if disk_device != binding.disk_device || devices != binding.additional_disk_devices {
            return Ok(JoinTokenValidation::BindingMismatch);
        }
        Ok(JoinTokenValidation::Bound)
    }
}
