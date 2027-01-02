//! Persist bootstrap certificate records and enforce current member and revocation state.

use super::{RaftStore, bootstrap::bootstrap_voter};
use crate::StoreError;
use sqlx::{Connection, Row, SqliteConnection};

pub struct CaCertificate {
    pub id: String,
    pub cert_pem: String,
    pub sealed_key: Vec<u8>,
    pub nonce: [u8; 12],
    pub key_version: u32,
    pub not_before_ms: i64,
    pub not_after_ms: i64,
}

pub struct NodeCertificate {
    pub serial: String,
    pub ca_id: String,
    pub issued_at_ms: i64,
    pub not_after_ms: i64,
}

pub struct PeerCredential<'a> {
    pub node_id: &'a str,
    pub serial: &'a str,
    pub ca_id: &'a str,
}

pub enum BootstrapPeerAccess {
    Granted { voter_id: String },
    Unauthenticated,
    Unavailable,
}

impl RaftStore {
    pub async fn bootstrap_ca(&mut self) -> Result<Option<CaCertificate>, StoreError> {
        bootstrap_ca(&mut self.0).await
    }

    /// Make one CA and first voter certificate visible together. A concurrent issuer
    /// must use the winning CA, even when it prepared a different signing key.
    pub async fn install_bootstrap_ca(
        &mut self,
        voter_id: &str,
        ca: &CaCertificate,
        voter_certificate: &NodeCertificate,
    ) -> Result<Option<CaCertificate>, StoreError> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let Some(voter) = bootstrap_voter(&mut tx).await? else {
            return Ok(None);
        };
        if voter.node_id != voter_id || voter.cluster_id != ca.id {
            return Ok(None);
        }
        if let Some(existing) = bootstrap_ca(&mut tx).await? {
            return Ok(Some(existing));
        }

        sqlx::query(
            "INSERT INTO ca_certificate (id, cert_pem, sealed_key, nonce, key_version, not_before, not_after)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&ca.id)
        .bind(&ca.cert_pem)
        .bind(&ca.sealed_key)
        .bind(ca.nonce.as_slice())
        .bind(ca.key_version)
        .bind(ca.not_before_ms)
        .bind(ca.not_after_ms)
        .execute(&mut *tx)
        .await?;
        insert_node_certificate(&mut tx, voter_id, voter_certificate).await?;
        let persisted = bootstrap_ca(&mut tx).await?;
        tx.commit().await?;
        Ok(persisted)
    }

    pub async fn bootstrap_node_certificate(
        &mut self,
        node_id: &str,
        serial: &str,
        ca_id: &str,
    ) -> Result<Option<NodeCertificate>, StoreError> {
        let validity: Option<(i64, i64)> = sqlx::query_as(
            "SELECT issued_at, not_after FROM node_certificate
              WHERE node_id = ? AND serial = ? AND ca_id = ?",
        )
        .bind(node_id)
        .bind(serial)
        .bind(ca_id)
        .fetch_optional(&mut self.0)
        .await?;
        Ok(
            validity.map(|(issued_at_ms, not_after_ms)| NodeCertificate {
                serial: serial.to_owned(),
                ca_id: ca_id.to_owned(),
                issued_at_ms,
                not_after_ms,
            }),
        )
    }

    /// Before elections start the sole voter is the quorum. Check both identities
    /// against one snapshot under the same bootstrap fence as token redemption.
    pub async fn check_bootstrap_peer_access(
        &mut self,
        caller: PeerCredential<'_>,
        target: PeerCredential<'_>,
        now_ms: i64,
    ) -> Result<BootstrapPeerAccess, StoreError> {
        let mut tx = self.0.begin().await?;
        let Some(voter) = bootstrap_voter(&mut tx).await? else {
            return Ok(BootstrapPeerAccess::Unavailable);
        };
        if !active_peer(&mut tx, &caller, now_ms).await?
            || !active_peer(&mut tx, &target, now_ms).await?
        {
            return Ok(BootstrapPeerAccess::Unauthenticated);
        }
        tx.commit().await?;
        Ok(BootstrapPeerAccess::Granted {
            voter_id: voter.node_id,
        })
    }
}

async fn bootstrap_ca(db: &mut SqliteConnection) -> Result<Option<CaCertificate>, StoreError> {
    let row = sqlx::query(
        "SELECT ca_certificate.* FROM ca_certificate
           JOIN cluster ON cluster.cluster_id = ca_certificate.id WHERE cluster.id = 1",
    )
    .fetch_optional(db)
    .await?;
    row.map(|row| {
        let nonce = row.try_get::<Vec<u8>, _>("nonce")?;
        Ok(CaCertificate {
            id: row.try_get("id")?,
            cert_pem: row.try_get("cert_pem")?,
            sealed_key: row.try_get("sealed_key")?,
            nonce: nonce
                .try_into()
                .map_err(|_| sqlx::Error::decode("invalid CA nonce"))?,
            key_version: row.try_get("key_version")?,
            not_before_ms: row.try_get("not_before")?,
            not_after_ms: row.try_get("not_after")?,
        })
    })
    .transpose()
}

pub(super) async fn insert_node_certificate(
    db: &mut SqliteConnection,
    node_id: &str,
    certificate: &NodeCertificate,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO node_certificate (serial, node_id, ca_id, issued_at, not_after)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&certificate.serial)
    .bind(node_id)
    .bind(&certificate.ca_id)
    .bind(certificate.issued_at_ms)
    .bind(certificate.not_after_ms)
    .execute(db)
    .await?;
    Ok(())
}

pub(super) async fn active_peer(
    db: &mut SqliteConnection,
    peer: &PeerCredential<'_>,
    now_ms: i64,
) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM node_certificate JOIN member USING (node_id)
               JOIN ca_certificate ON ca_certificate.id = node_certificate.ca_id
              WHERE node_certificate.node_id = ? AND node_certificate.serial = ?
                AND ca_id = ? AND member.removed_at IS NULL AND revoked_at IS NULL
                AND issued_at <= ? AND node_certificate.not_after > ?
                AND ca_certificate.not_before <= ? AND ca_certificate.not_after > ?
                AND NOT EXISTS (
                    SELECT 1 FROM revoked_certificate WHERE serial = node_certificate.serial
                )
         )",
    )
    .bind(peer.node_id)
    .bind(peer.serial)
    .bind(peer.ca_id)
    .bind(now_ms)
    .bind(now_ms)
    .bind(now_ms)
    .bind(now_ms)
    .fetch_one(db)
    .await?)
}

#[cfg(feature = "test-fixtures")]
impl RaftStore {
    #[doc(hidden)]
    pub async fn revoke_certificate_for_test(
        &mut self,
        serial: &str,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        Ok(sqlx::query(
            "INSERT INTO revoked_certificate (serial, node_id, revoked_at, not_after)
             SELECT serial, node_id, ?, not_after FROM node_certificate WHERE serial = ?",
        )
        .bind(now_ms)
        .bind(serial)
        .execute(&mut self.0)
        .await?
        .rows_affected()
            == 1)
    }
}
