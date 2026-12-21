use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use crate::auth::{AuthRole, TokenRecord, MAX_ACTIVE_TRIAL_TOKENS};
use crate::{Digest, Error, Result, TenantId};

pub(super) struct TrialTokens(PathBuf);

impl TrialTokens {
    pub(super) fn new(root: &Path) -> Self {
        Self(root.to_owned())
    }

    fn directory(&self, shop: &TenantId) -> PathBuf {
        self.0.join(shop.as_str()).join("trial-tokens")
    }

    fn lock(directory: &Path) -> Result<File> {
        fs::create_dir_all(directory)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("write.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    fn read(directory: &Path, hash: &Digest) -> Result<Option<TokenRecord>> {
        let file = match File::open(directory.join(hash.as_str())) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let mut bytes = Vec::new();
        file.take(4097).read_to_end(&mut bytes)?;
        if bytes.len() > 4096 {
            return Err(Error::invalid("trial token store", "oversized record"));
        }
        let record: TokenRecord = serde_json::from_slice(&bytes)?;
        if &record.token_hash != hash
            || !record.trial
            || record.role != AuthRole::Customer
            || !record.tenant.as_str().starts_with("trial-")
            || record.expires_at_ms.is_none()
        {
            return Err(Error::invalid("trial token store", "invalid record"));
        }
        Ok(Some(record))
    }

    fn records(directory: &Path) -> Result<Vec<TokenRecord>> {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let mut records = Vec::new();
        for entry in entries {
            let entry = entry?;
            if let Some(hash) = entry
                .file_name()
                .to_str()
                .and_then(|name| Digest::parse(name).ok())
            {
                if let Some(record) = Self::read(directory, &hash)? {
                    records.push(record);
                }
            }
        }
        Ok(records)
    }

    pub(super) fn find(
        &self,
        shop: &TenantId,
        hash: &Digest,
        now_ms: u64,
    ) -> Result<Option<TokenRecord>> {
        Ok(Self::read(&self.directory(shop), hash)?
            .filter(|record| &record.tenant != shop && record.is_active(now_ms)))
    }

    pub(super) fn list(&self, shop: &TenantId, now_ms: u64) -> Result<Vec<TokenRecord>> {
        let mut records = Self::records(&self.directory(shop))?;
        records.retain(|record| record.is_active(now_ms));
        records.sort_by(|a, b| a.token_id.cmp(&b.token_id));
        Ok(records)
    }

    pub(super) fn insert(&self, shop: &TenantId, record: &TokenRecord, now_ms: u64) -> Result<()> {
        let directory = self.directory(shop);
        let _lock = Self::lock(&directory)?;
        let mut active = 0;
        for token in Self::records(&directory)? {
            if token.is_active(now_ms) {
                active += 1;
                if token.tenant == record.tenant || token.token_hash == record.token_hash {
                    return Err(Error::invalid("trial token store", "duplicate identity"));
                }
            } else {
                fs::remove_file(directory.join(token.token_hash.as_str()))?;
            }
        }
        if active >= MAX_ACTIVE_TRIAL_TOKENS {
            return Err(Error::invalid(
                "trial token store",
                "active token limit reached",
            ));
        }
        let pending = directory.join("pending.json");
        let mut file = File::create(&pending)?;
        file.write_all(&serde_json::to_vec(record)?)?;
        file.sync_all()?;
        fs::rename(pending, directory.join(record.token_hash.as_str()))?;
        File::open(directory)?.sync_all()?;
        Ok(())
    }

    pub(super) fn revoke(&self, shop: &TenantId, id: &Digest) -> Result<bool> {
        let directory = self.directory(shop);
        let _lock = Self::lock(&directory)?;
        if let Some(record) = Self::records(&directory)?
            .into_iter()
            .find(|r| &r.token_id == id)
        {
            fs::remove_file(directory.join(record.token_hash.as_str()))?;
            File::open(directory)?.sync_all()?;
            return Ok(true);
        }
        Ok(false)
    }
}
