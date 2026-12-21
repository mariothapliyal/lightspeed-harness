//! Immutable files stored once under the SHA-256 of their bytes.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{Error, Result};
use crate::ids::{Digest, TenantId};

/// Default maximum size of a single stored artifact (64 MiB).
pub const MAX_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;

pub trait ArtifactStore: Send + Sync {
    /// Stores bytes and returns their digest. Storing the same bytes twice is a no-op.
    fn put(&self, tenant: &TenantId, bytes: &[u8]) -> Result<Digest>;
    /// Returns the bytes, after checking they still hash to `digest`.
    fn get(&self, tenant: &TenantId, digest: &Digest) -> Result<Vec<u8>>;
    /// Checks that the stored artifact still hashes to `digest` and returns its size in bytes.
    fn verify(&self, tenant: &TenantId, digest: &Digest) -> Result<u64>;
    fn contains(&self, tenant: &TenantId, digest: &Digest) -> Result<bool>;
}

/// Stores artifacts as files under `<root>/<tenant>/artifacts/<first two hex>/<digest>`.
pub struct FsArtifactStore {
    root: PathBuf,
    max_bytes: u64,
    counter: AtomicU64,
}

impl FsArtifactStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_max_bytes(root, MAX_ARTIFACT_BYTES)
    }

    pub fn with_max_bytes(root: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            root: root.into(),
            max_bytes,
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

    fn sync_directories(&self, dest: &Path) -> Result<()> {
        #[cfg(unix)]
        for directory in dest.ancestors().skip(1) {
            let path = if directory.as_os_str().is_empty() {
                Path::new(".")
            } else {
                directory
            };
            fs::File::open(path)?.sync_all()?;
            if directory == self.root {
                break;
            }
        }
        #[cfg(not(unix))]
        let _ = dest;
        Ok(())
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
        if bytes.len() as u64 > self.max_bytes {
            return Err(Error::invalid(
                "artifact",
                format!("exceeds maximum size of {} bytes", self.max_bytes),
            ));
        }
        let digest = Digest::of(bytes);
        let dest = self.path(tenant, &digest);
        // An existing copy counts only if it is intact; a damaged one is replaced.
        if self.verify(tenant, &digest).is_ok() {
            self.sync_directories(&dest)?;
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
        self.sync_directories(&dest)?;
        Ok(digest)
    }

    fn get(&self, tenant: &TenantId, digest: &Digest) -> Result<Vec<u8>> {
        let path = self.path(tenant, digest);
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::not_found("artifact", digest));
            }
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take(self.max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > self.max_bytes {
            return Err(Error::invalid(
                "artifact",
                format!("exceeds maximum size of {} bytes", self.max_bytes),
            ));
        }
        let actual = Digest::of(&bytes);
        if &actual != digest {
            return Err(Error::DamagedArtifact {
                expected: digest.clone(),
                actual,
            });
        }
        Ok(bytes)
    }

    fn verify(&self, tenant: &TenantId, digest: &Digest) -> Result<u64> {
        let path = self.path(tenant, digest);
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::not_found("artifact", digest));
            }
            Err(error) => return Err(error.into()),
        };
        let (actual, size) = Digest::of_reader(&mut file, self.max_bytes, "artifact")?;
        if &actual != digest {
            return Err(Error::DamagedArtifact {
                expected: digest.clone(),
                actual,
            });
        }
        Ok(size)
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

    #[test]
    fn oversized_artifacts_are_refused_on_put_get_and_verify() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsArtifactStore::with_max_bytes(dir.path(), 8);
        assert!(matches!(
            store.put(&tenant("acme"), b"123456789"),
            Err(Error::Invalid { .. })
        ));
        let digest = store.put(&tenant("acme"), b"12345678").unwrap();
        assert_eq!(store.verify(&tenant("acme"), &digest).unwrap(), 8);

        fs::write(store.path(&tenant("acme"), &digest), b"123456789").unwrap();
        assert!(matches!(
            store.get(&tenant("acme"), &digest),
            Err(Error::Invalid { .. })
        ));
        assert!(matches!(
            store.verify(&tenant("acme"), &digest),
            Err(Error::Invalid { .. })
        ));
    }
}
