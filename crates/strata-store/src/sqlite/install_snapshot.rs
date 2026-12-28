//! Receive Raft snapshot parts into private files beside the active databases.
use crate::{RaftEntryOwner, StoreError};
use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::{fs::File, io::AsyncWriteExt};

const STRATA_FILE: &str = "strata.db";
const NEPHOS_FILE: &str = "nephos.db";

#[derive(Debug)]
pub struct InstallSnapshotMeta {
    pub snapshot_id: String,
    pub last_log_index: u64,
    pub last_log_term: u64,
    pub last_log_leader: String,
    pub last_membership: Vec<u8>,
    pub strata: SnapshotPartMeta,
    pub nephos: Option<SnapshotPartMeta>,
}

#[derive(Debug)]
pub struct SnapshotPartMeta {
    pub size_bytes: u64,
    pub sha256: String,
}

pub struct InstallSnapshotChunk {
    pub owner: RaftEntryOwner,
    pub offset: u64,
    pub data: Vec<u8>,
    pub done: bool,
}

pub trait InstallSnapshotSource: Send {
    fn next_chunk(
        &mut self,
    ) -> impl Future<Output = Result<Option<InstallSnapshotChunk>, StoreError>> + Send;
}

/// A complete transfer in temporary files. Dropping it removes the files.
#[derive(Debug)]
pub struct StagedSnapshot {
    metadata: InstallSnapshotMeta,
    directory: SnapshotDirectory,
}

impl StagedSnapshot {
    pub fn metadata(&self) -> &InstallSnapshotMeta {
        &self.metadata
    }

    pub fn strata_path(&self) -> PathBuf {
        self.directory.0.join(STRATA_FILE)
    }

    pub fn nephos_path(&self) -> Option<PathBuf> {
        self.metadata
            .nephos
            .as_ref()
            .map(|_| self.directory.0.join(NEPHOS_FILE))
    }
}

/// Stage the payload of an InstallSnapshot stream in an existing local directory.
/// The caller supplies metadata and handles the leader vote. Staging checks
/// framing, offsets and lengths. The returned metadata carries the advertised
/// digests and membership for validation before any future publication.
pub async fn stage_install_snapshot(
    staging_parent: &Path,
    metadata: InstallSnapshotMeta,
    mut source: impl InstallSnapshotSource,
) -> Result<StagedSnapshot, StoreError> {
    let parent = staging_parent.to_owned();
    let strata_size = metadata.strata.size_bytes;
    let nephos_size = metadata.nephos.as_ref().map(|part| part.size_bytes);
    // Return ownership from the blocking task so cancellation during file creation
    // still drops the directory guard after the task ends.
    let (directory, mut strata, mut nephos) = tokio::task::spawn_blocking(move || {
        let directory = SnapshotDirectory::create(&parent)?;
        let strata = PartWriter::create(&directory, STRATA_FILE, strata_size)?;
        let nephos = nephos_size
            .map(|size| PartWriter::create(&directory, NEPHOS_FILE, size))
            .transpose()?;
        Ok::<_, StoreError>((directory, strata, nephos))
    })
    .await
    .map_err(|source| StoreError::Database(Box::new(source)))??;

    while let Some(chunk) = source.next_chunk().await? {
        let part = match chunk.owner {
            RaftEntryOwner::Strata => Some(&mut strata),
            RaftEntryOwner::Nephos => nephos.as_mut(),
            RaftEntryOwner::Membership | RaftEntryOwner::Blank => None,
        }
        .ok_or_else(|| invalid_transfer("unexpected snapshot part owner"))?;
        part.write(chunk.offset, &chunk.data).await?;
        if chunk.done {
            strata.flush_complete().await?;
            if let Some(nephos) = &mut nephos {
                nephos.flush_complete().await?;
            }
            if source.next_chunk().await?.is_some() {
                return Err(invalid_transfer("snapshot has data after the final chunk"));
            }
            return Ok(StagedSnapshot {
                metadata,
                directory,
            });
        }
    }

    Err(invalid_transfer("snapshot ended before the final chunk"))
}

#[derive(Debug)]
struct SnapshotDirectory(PathBuf);

impl SnapshotDirectory {
    fn create(parent: &Path) -> Result<Self, StoreError> {
        static NEXT_TRANSFER: AtomicU64 = AtomicU64::new(0);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        loop {
            let sequence = NEXT_TRANSFER.fetch_add(1, Ordering::Relaxed);
            // Peer-supplied snapshot IDs never enter a filesystem path.
            let path = parent.join(format!(".snapshot-{}-{sequence}", std::process::id()));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(stage_io("create staging directory", &path, error)),
            }
        }
    }
}

impl Drop for SnapshotDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join(STRATA_FILE));
        let _ = fs::remove_file(self.0.join(NEPHOS_FILE));
        let _ = fs::remove_dir(&self.0);
    }
}

struct PartWriter {
    file: File,
    path: PathBuf,
    size_bytes: u64,
    written: u64,
}

impl PartWriter {
    fn create(
        directory: &SnapshotDirectory,
        name: &str,
        size_bytes: u64,
    ) -> Result<Self, StoreError> {
        let path = directory.0.join(name);
        let file = fs::File::create_new(&path)
            .map_err(|error| stage_io("create snapshot part", &path, error))?;
        Ok(Self {
            file: File::from_std(file),
            path,
            size_bytes,
            written: 0,
        })
    }

    async fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), StoreError> {
        if offset != self.written {
            return Err(invalid_transfer("noncontiguous snapshot offset"));
        }
        let end = offset
            .checked_add(data.len() as u64)
            .filter(|end| *end <= self.size_bytes)
            .ok_or_else(|| invalid_transfer("snapshot part exceeds its advertised size"))?;
        self.file
            .write_all(data)
            .await
            .map_err(|error| stage_io("write snapshot part", &self.path, error))?;
        self.written = end;
        Ok(())
    }

    async fn flush_complete(&mut self) -> Result<(), StoreError> {
        if self.written != self.size_bytes {
            return Err(invalid_transfer("snapshot part is shorter than advertised"));
        }
        self.file
            .flush()
            .await
            .map_err(|error| stage_io("flush snapshot part", &self.path, error))
    }
}

fn invalid_transfer(message: &'static str) -> StoreError {
    StoreError::Database(Box::new(io::Error::new(ErrorKind::InvalidData, message)))
}

fn stage_io(operation: &str, path: &Path, error: io::Error) -> StoreError {
    StoreError::Database(Box::new(io::Error::new(
        error.kind(),
        format!("{operation} {}: {error}", path.display()),
    )))
}

#[cfg(test)]
#[path = "raft/install_snapshot_tests.rs"]
mod tests;
