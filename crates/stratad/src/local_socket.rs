//! Bind the local socket and reclaim a socket left behind by a stopped daemon.

use std::fs::{File, Metadata, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::Path;

use tokio::{
    fs,
    net::{UnixListener, UnixStream},
};

pub(crate) struct SocketFile(Metadata);

pub(crate) async fn bind(path: &Path) -> io::Result<(UnixListener, SocketFile)> {
    let parent = path.parent().expect("validated absolute socket path");
    fs::create_dir_all(parent).await?;
    let _lock = lock_parent(parent).await?;

    match fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.file_type().is_socket() => match UnixStream::connect(path).await {
            Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                SocketFile(metadata).remove_if_current(path).await?;
            }
            Err(error) => return Err(error),
            Ok(_) => return Err(ErrorKind::AddrInUse.into()),
        },
        Ok(_) => return Err(ErrorKind::AddrInUse.into()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let listener = UnixListener::bind(path)?;
    let socket_file = SocketFile(fs::symlink_metadata(path).await?);
    if let Err(error) = fs::set_permissions(path, Permissions::from_mode(0o600)).await {
        let _ = socket_file.remove_if_current(path).await;
        return Err(error);
    }
    Ok((listener, socket_file))
}

impl SocketFile {
    pub(crate) async fn remove(self, path: &Path) -> io::Result<()> {
        let parent = path.parent().expect("validated absolute socket path");
        let _lock = lock_parent(parent).await?;
        self.remove_if_current(path).await
    }

    async fn remove_if_current(self, path: &Path) -> io::Result<()> {
        match fs::symlink_metadata(path).await {
            Ok(current)
                if current.file_type().is_socket()
                    && current.dev() == self.0.dev()
                    && current.ino() == self.0.ino() =>
            {
                fs::remove_file(path).await
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

async fn lock_parent(parent: &Path) -> io::Result<File> {
    // Serialize stale-socket removal and bind across competing daemon starts.
    // Lock the directory so there is no lock file to reclaim after a crash.
    let dir = fs::File::open(parent).await?.into_std().await;
    dir.try_lock()?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bind_preserves_regular_files_symlinks_and_live_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("strata.sock");
        fs::write(&path, "keep").await.unwrap();
        assert!(matches!(bind(&path).await, Err(error) if error.kind() == ErrorKind::AddrInUse));
        assert_eq!(fs::read_to_string(&path).await.unwrap(), "keep");
        fs::remove_file(&path).await.unwrap();

        let live_path = dir.path().join("live.sock");
        let (_live, live_file) = bind(&live_path).await.unwrap();
        fs::symlink(&live_path, &path).await.unwrap();
        assert!(matches!(bind(&path).await, Err(error) if error.kind() == ErrorKind::AddrInUse));
        assert_eq!(fs::read_link(&path).await.unwrap(), live_path);
        assert!(
            matches!(bind(&live_path).await, Err(error) if error.kind() == ErrorKind::AddrInUse)
        );
        assert!(UnixStream::connect(&live_path).await.is_ok());
        live_file.remove(&live_path).await.unwrap();
        assert!(!live_path.exists());
    }
}
