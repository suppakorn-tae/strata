//! Exercise the public snapshot staging API with complete and invalid streams.
use strata_store::{
    InstallSnapshotChunk, InstallSnapshotMeta, InstallSnapshotSource, RaftEntryOwner,
    SnapshotPartMeta, StoreError, stage_install_snapshot,
};

struct Chunks {
    chunks: std::vec::IntoIter<InstallSnapshotChunk>,
    wait_at_end: Option<tokio::sync::oneshot::Sender<()>>,
}

impl From<Vec<InstallSnapshotChunk>> for Chunks {
    fn from(chunks: Vec<InstallSnapshotChunk>) -> Self {
        Self {
            chunks: chunks.into_iter(),
            wait_at_end: None,
        }
    }
}

impl InstallSnapshotSource for Chunks {
    async fn next_chunk(&mut self) -> Result<Option<InstallSnapshotChunk>, StoreError> {
        let chunk = self.chunks.next();
        if chunk.is_none()
            && let Some(started) = self.wait_at_end.take()
        {
            started.send(()).unwrap();
            return std::future::pending().await;
        }
        Ok(chunk)
    }
}

fn metadata(managed: bool) -> InstallSnapshotMeta {
    InstallSnapshotMeta {
        snapshot_id: "snapshot-9".into(),
        last_log_index: 9,
        last_log_term: 3,
        last_log_leader: "00000000-0000-0000-0000-000000000002".into(),
        last_membership: vec![1, 2],
        strata: SnapshotPartMeta {
            size_bytes: 6,
            sha256: "a".repeat(64),
        },
        nephos: managed.then(|| SnapshotPartMeta {
            size_bytes: 6,
            sha256: "b".repeat(64),
        }),
    }
}

fn strata(offset: u64, data: &[u8], done: bool) -> InstallSnapshotChunk {
    InstallSnapshotChunk {
        owner: RaftEntryOwner::Strata,
        offset,
        data: data.to_vec(),
        done,
    }
}

#[tokio::test]
async fn stages_complete_standalone_and_managed_transfers() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    for managed in [false, true] {
        let mut chunks = vec![strata(0, b"str", false)];
        if managed {
            chunks.push(InstallSnapshotChunk {
                owner: RaftEntryOwner::Nephos,
                ..strata(0, b"nephos", false)
            });
        }
        chunks.push(strata(3, b"ata", true));
        let staged =
            stage_install_snapshot(dir.path(), metadata(managed), Chunks::from(chunks)).await?;

        assert_eq!(staged.metadata().last_membership, [1, 2]);
        assert_eq!(staged.metadata().strata.sha256, "a".repeat(64));
        assert_eq!(std::fs::read(staged.strata_path())?, b"strata");
        if managed {
            assert_eq!(std::fs::read(staged.nephos_path().unwrap())?, b"nephos");
        } else {
            assert!(staged.nephos_path().is_none());
        }
        drop(staged);
        assert!(std::fs::read_dir(dir.path())?.next().is_none());
    }
    Ok(())
}

#[tokio::test]
async fn rejects_invalid_transfers_and_cleans_up() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let cases = [
        (
            false,
            vec![strata(0, b"str", false), strata(4, b"ta", true)],
            "noncontiguous snapshot offset",
        ),
        (
            false,
            vec![strata(0, b"too big", true)],
            "snapshot part exceeds its advertised size",
        ),
        (
            true,
            vec![strata(0, b"strata", true)],
            "snapshot part is shorter than advertised",
        ),
        (
            false,
            vec![strata(0, b"strata", true), strata(6, b"", false)],
            "snapshot has data after the final chunk",
        ),
        (
            false,
            vec![InstallSnapshotChunk {
                owner: RaftEntryOwner::Nephos,
                ..strata(0, b"nephos", true)
            }],
            "unexpected snapshot part owner",
        ),
    ];
    for (managed, chunks, expected) in cases {
        let error = stage_install_snapshot(dir.path(), metadata(managed), Chunks::from(chunks))
            .await
            .unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert!(std::fs::read_dir(dir.path())?.next().is_none());
    }
    Ok(())
}

#[tokio::test]
async fn cancelling_a_transfer_discards_its_staging_files() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let parent = dir.path().to_owned();
    let (started, receiving) = tokio::sync::oneshot::channel();
    let transfer = tokio::spawn(async move {
        let source = Chunks {
            wait_at_end: Some(started),
            ..Chunks::from(vec![strata(0, b"str", false)])
        };
        stage_install_snapshot(&parent, metadata(false), source).await
    });

    receiving.await?;
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
    transfer.abort();
    assert!(transfer.await.unwrap_err().is_cancelled());
    assert!(std::fs::read_dir(dir.path())?.next().is_none());
    Ok(())
}
