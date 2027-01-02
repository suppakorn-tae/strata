//! Seal the cluster signing key using bootstrap control-node secrets.

use std::{
    fs::{DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use zeroize::Zeroizing;

pub(crate) const KEY_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub(crate) enum SecretError {
    #[error("read or write bootstrap secret: {0}")]
    Io(#[from] io::Error),
    #[error("invalid bootstrap secret file")]
    InvalidFile,
    #[error("bootstrap key sealing or authentication failed")]
    Crypto,
}

pub(crate) trait KeySealer: Send + Sync {
    fn seal(&self, aad: &[u8], key: &[u8]) -> Result<(Vec<u8>, [u8; 12]), SecretError>;
    fn open(
        &self,
        aad: &[u8],
        ciphertext: &[u8],
        nonce: [u8; 12],
    ) -> Result<Zeroizing<Vec<u8>>, SecretError>;
}

pub(crate) struct LocalSealer(std::path::PathBuf);

impl LocalSealer {
    pub(crate) fn new(state_dir: &Path) -> Self {
        Self(state_dir.join("bootstrap-ca.seal"))
    }
}

impl KeySealer for LocalSealer {
    fn seal(&self, aad: &[u8], key: &[u8]) -> Result<(Vec<u8>, [u8; 12]), SecretError> {
        let secret = read_or_create(&self.0, || {
            let mut bytes = Zeroizing::new(vec![0; 32]);
            getrandom::fill(&mut bytes).map_err(|_| SecretError::Crypto)?;
            Ok(bytes)
        })?;
        let mut nonce = [0; 12];
        getrandom::fill(&mut nonce).map_err(|_| SecretError::Crypto)?;
        Ok((seal(&secret, aad, key, nonce)?, nonce))
    }

    fn open(
        &self,
        aad: &[u8],
        ciphertext: &[u8],
        nonce: [u8; 12],
    ) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        open(&read(&self.0)?, aad, ciphertext, nonce)
    }
}

pub(crate) fn seal(
    secret: &[u8],
    aad: &[u8],
    plaintext: &[u8],
    nonce: [u8; 12],
) -> Result<Vec<u8>, SecretError> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(plaintext.len() + AES_256_GCM.tag_len()));
    bytes.extend_from_slice(plaintext);
    aead_key(secret)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut *bytes,
        )
        .map_err(|_| SecretError::Crypto)?;
    Ok(std::mem::take(&mut *bytes))
}

pub(crate) fn open(
    secret: &[u8],
    aad: &[u8],
    ciphertext: &[u8],
    nonce: [u8; 12],
) -> Result<Zeroizing<Vec<u8>>, SecretError> {
    let mut bytes = Zeroizing::new(ciphertext.to_vec());
    let len = aead_key(secret)?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut bytes,
        )
        .map_err(|_| SecretError::Crypto)?
        .len();
    bytes.truncate(len);
    Ok(bytes)
}

fn aead_key(secret: &[u8]) -> Result<LessSafeKey, SecretError> {
    UnboundKey::new(&AES_256_GCM, secret)
        .map(LessSafeKey::new)
        .map_err(|_| SecretError::Crypto)
}

pub(crate) fn prepare_directory(path: &Path) -> Result<(), SecretError> {
    let parents = path
        .ancestors()
        .take_while(|dir| !dir.is_dir())
        .filter_map(Path::parent)
        .collect::<Vec<_>>();
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    for parent in parents.into_iter().rev() {
        File::open(parent)?.sync_all()?;
    }
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

pub(crate) fn read(path: &Path) -> Result<Zeroizing<Vec<u8>>, SecretError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let mode = file.metadata()?.mode();
    if mode & libc::S_IFMT != libc::S_IFREG || mode & 0o777 != 0o600 {
        return Err(SecretError::InvalidFile);
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(4097));
    file.take(4097).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > 4096 {
        return Err(SecretError::InvalidFile);
    }
    Ok(bytes)
}

pub(crate) fn read_or_create(
    path: &Path,
    generate: impl FnOnce() -> Result<Zeroizing<Vec<u8>>, SecretError>,
) -> Result<Zeroizing<Vec<u8>>, SecretError> {
    let dir = path.parent().ok_or(SecretError::InvalidFile)?;
    let bytes = match read(path) {
        Err(SecretError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            let bytes = generate()?;
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600))?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            match file.persist_noclobber(path) {
                Ok(_) => bytes,
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => read(path)?,
                Err(error) => return Err(error.error.into()),
            }
        }
        result => result?,
    };
    // A racing initializer may have published the file without syncing the directory yet.
    File::open(dir)?.sync_all()?;
    Ok(bytes)
}
