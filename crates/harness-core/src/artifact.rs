//! Immutable files stored once under the SHA-256 of their bytes.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{Error, Result};
use crate::ids::{Digest, TenantId};

pub trait ArtifactStore: Send + Sync {
    /// Stores bytes and returns their digest. Storing the same bytes twice is a no-op.
    fn put(&self, tenant: &TenantId, bytes: &[u8]) -> Result<Digest>;
    /// Returns the bytes, after checking they still hash to `digest`.
    fn get(&self, tenant: &TenantId, digest: &Digest) -> Result<Vec<u8>>;
    fn contains(&self, tenant: &TenantId, digest: &Digest) -> Result<bool>;
}

/// Stores artifacts as files under `<root>/<tenant>/artifacts/<first two hex>/<digest>`.
pub struct FsArtifactStore {
    root: PathBuf,
    counter: AtomicU64,
}

impl FsArtifactStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            counter: AtomicU64::new(0),
        }
    }

    fn dir(&self, tenant: &TenantId) -> PathBuf {
        self.root.join(tenant.as_str()).join("artifacts")
    }

    fn path(&self, tenant: &TenantId, digest: &Digest) -> PathBuf {
        let text = digest.as_str();
        self.dir(tenant).join(&text[..2]).join(text)
    }
}

fn write_then_rename(temp: &Path, dest: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = fs::File::create(temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(temp, dest)?;
    Ok(())
}

impl ArtifactStore for FsArtifactStore {
    fn put(&self, tenant: &TenantId, bytes: &[u8]) -> Result<Digest> {
        let digest = Digest::of(bytes);
        let dest = self.path(tenant, &digest);
        // An existing copy counts only if it is intact; a damaged one is replaced.
        if fs::read(&dest).is_ok_and(|stored| Digest::of(&stored) == digest) {
            return Ok(digest);
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let unique = self.counter.fetch_add(1, Ordering::Relaxed);
        let temp = dest.with_extension(format!("tmp-{}-{unique}", std::process::id()));
        if let Err(error) = write_then_rename(&temp, &dest, bytes) {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        Ok(digest)
    }

    fn get(&self, tenant: &TenantId, digest: &Digest) -> Result<Vec<u8>> {
        let path = self.path(tenant, digest);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::not_found("artifact", digest));
            }
            Err(error) => return Err(error.into()),
        };
        let actual = Digest::of(&bytes);
        if &actual != digest {
            return Err(Error::DamagedArtifact {
                expected: digest.clone(),
                actual,
            });
        }
        Ok(bytes)
    }

    fn contains(&self, tenant: &TenantId, digest: &Digest) -> Result<bool> {
        Ok(self.path(tenant, digest).is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tenant(name: &str) -> TenantId {
        TenantId::parse(name).unwrap()
    }

    #[test]
    fn stores_under_the_sha256_of_the_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsArtifactStore::new(dir.path());
        let digest = store.put(&tenant("acme"), b"abc").unwrap();
        assert_eq!(
            digest.as_str(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(store.get(&tenant("acme"), &digest).unwrap(), b"abc");
        assert_eq!(store.put(&tenant("acme"), b"abc").unwrap(), digest);
    }

    #[test]
    fn one_tenant_cannot_read_another_tenants_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsArtifactStore::new(dir.path());
        let digest = store.put(&tenant("acme"), b"secret").unwrap();
        assert!(!store.contains(&tenant("other"), &digest).unwrap());
        assert!(matches!(
            store.get(&tenant("other"), &digest),
            Err(Error::NotFound { .. })
        ));
    }

    #[test]
    fn a_changed_file_is_reported_as_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsArtifactStore::new(dir.path());
        let digest = store.put(&tenant("acme"), b"abc").unwrap();
        fs::write(store.path(&tenant("acme"), &digest), b"abd").unwrap();
        assert!(matches!(
            store.get(&tenant("acme"), &digest),
            Err(Error::DamagedArtifact { .. })
        ));
    }

    #[test]
    fn storing_the_original_bytes_again_repairs_a_damaged_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsArtifactStore::new(dir.path());
        let digest = store.put(&tenant("acme"), b"abc").unwrap();
        fs::write(store.path(&tenant("acme"), &digest), b"abd").unwrap();
        assert_eq!(store.put(&tenant("acme"), b"abc").unwrap(), digest);
        assert_eq!(store.get(&tenant("acme"), &digest).unwrap(), b"abc");
    }
}
