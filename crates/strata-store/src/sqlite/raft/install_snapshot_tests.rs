//! Verify interrupted snapshot reception against a populated Raft database.
use crate::{
    ClusterSnapshot, ClusterStore, InstallSnapshotChunk, InstallSnapshotMeta,
    InstallSnapshotSource, RaftEntryOwner, SnapshotPartMeta, StoreError, stage_install_snapshot,
};
use sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};
use std::path::Path;

struct InterruptedSource<'a> {
    reader: &'a mut ClusterStore,
    prior: &'a ClusterSnapshot,
    published: &'a Path,
    first_chunk: Option<InstallSnapshotChunk>,
    chunks_read: &'a mut usize,
}

impl InstallSnapshotSource for InterruptedSource<'_> {
    async fn next_chunk(&mut self) -> Result<Option<InstallSnapshotChunk>, StoreError> {
        *self.chunks_read += 1;
        assert_eq!(&self.reader.snapshot().await?, self.prior);
        assert_eq!(std::fs::read(self.published).unwrap(), b"previous snapshot");
        Ok(self.first_chunk.take())
    }
}

#[tokio::test]
async fn interrupted_transfer_leaves_prior_state_readable() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let raft_path = dir.path().join("raft.db");
    let mut database = SqliteConnectOptions::new()
        .filename(&raft_path)
        .create_if_missing(true)
        .connect()
        .await?;
    sqlx::raw_sql(strata_contracts::CLUSTER_SCHEMA)
        .execute(&mut database)
        .await?;
    sqlx::raw_sql(
        "UPDATE sm_applied SET last_index = 7, last_term = 2, membership_index = 6;
         INSERT INTO member (node_id, name, address, role, joined_at)
         VALUES ('00000000-0000-0000-0000-000000000001', 'control', '192.0.2.1', 'voter', 0);",
    )
    .execute(&mut database)
    .await?;
    database.close().await?;

    let mut reader = ClusterStore::open(&raft_path).await?;
    let prior = reader.snapshot().await?;
    assert_eq!((prior.last_index, prior.voters), (7, 1));
    let published = dir.path().join("strata.db");
    std::fs::write(&published, b"previous snapshot")?;
    let first_chunk = Some(InstallSnapshotChunk {
        owner: RaftEntryOwner::Strata,
        offset: 0,
        data: b"first".to_vec(),
        done: false,
    });
    let mut chunks_read = 0;
    let result = stage_install_snapshot(
        dir.path(),
        InstallSnapshotMeta {
            snapshot_id: "snapshot-9".into(),
            last_log_index: 9,
            last_log_term: 3,
            last_log_leader: "00000000-0000-0000-0000-000000000002".into(),
            last_membership: vec![1, 2],
            strata: SnapshotPartMeta {
                size_bytes: 16,
                sha256: "a".repeat(64),
            },
            nephos: None,
        },
        InterruptedSource {
            reader: &mut reader,
            prior: &prior,
            published: &published,
            first_chunk,
            chunks_read: &mut chunks_read,
        },
    )
    .await;

    assert!(result.is_err(), "an interrupted stream cannot be staged");
    assert_eq!(chunks_read, 2);
    drop(reader);
    assert_eq!(
        ClusterStore::open(&raft_path).await?.snapshot().await?,
        prior
    );
    assert_eq!(std::fs::read(&published)?, b"previous snapshot");
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}
