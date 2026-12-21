use std::fs::{self, File};
use std::io::{BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::auth::{AuthRole, TokenRecord, MAX_ACTIVE_TRIAL_TOKENS};
use crate::{ActorId, Digest, Error, Result, TenantId};

const AUDIT_FILE: &str = "audit.json";
const MAX_AUDIT_ENTRIES: usize = 1_000;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum AuditAction {
    Issued,
    Revoked,
}

#[derive(Debug, Deserialize, Serialize)]
struct AuditEntry {
    action: AuditAction,
    at_ms: u64,
    token_id: Digest,
    tenant: TenantId,
    actor: ActorId,
    reason: String,
}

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

    fn append_audit(directory: &Path, entry: AuditEntry) -> Result<()> {
        let path = directory.join(AUDIT_FILE);
        let mut entries: Vec<AuditEntry> = match File::open(&path) {
            Ok(file) => serde_json::from_reader(BufReader::new(file))?,
            Err(err) if err.kind() == ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(err.into()),
        };
        entries.push(entry);
        entries.drain(..entries.len().saturating_sub(MAX_AUDIT_ENTRIES));
        let pending = directory.join("audit.pending.json");
        let mut file = File::create(&pending)?;
        file.write_all(&serde_json::to_vec(&entries)?)?;
        file.sync_all()?;
        fs::rename(pending, path)?;
        for path in directory.ancestors().take(3) {
            File::open(if path.as_os_str().is_empty() {
                Path::new(".")
            } else {
                path
            })?
            .sync_all()?;
        }
        Ok(())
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
        Self::append_audit(
            &directory,
            AuditEntry {
                action: AuditAction::Issued,
                at_ms: record.issued_at_ms,
                token_id: record.token_id.clone(),
                tenant: record.tenant.clone(),
                actor: record.issued_by.clone(),
                reason: "Proprietary trial self-registration".to_owned(),
            },
        )?;
        fs::rename(pending, directory.join(record.token_hash.as_str()))?;
        File::open(directory)?.sync_all()?;
        Ok(())
    }

    pub(super) fn revoke(
        &self,
        shop: &TenantId,
        id: &Digest,
        actor: &ActorId,
        reason: &str,
        at_ms: u64,
    ) -> Result<bool> {
        let directory = self.directory(shop);
        let _lock = Self::lock(&directory)?;
        if let Some(record) = Self::records(&directory)?
            .into_iter()
            .find(|r| &r.token_id == id)
        {
            Self::append_audit(
                &directory,
                AuditEntry {
                    action: AuditAction::Revoked,
                    at_ms,
                    token_id: record.token_id,
                    tenant: record.tenant,
                    actor: actor.clone(),
                    reason: reason.to_owned(),
                },
            )?;
            fs::remove_file(directory.join(record.token_hash.as_str()))?;
            File::open(directory)?.sync_all()?;
            return Ok(true);
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_retains_only_the_latest_thousand_entries() {
        let directory = tempfile::tempdir().unwrap();
        let token_id = Digest::of(b"trial identity");
        let tenant = TenantId::parse("trial-customer").unwrap();
        let actor = ActorId::parse("operator").unwrap();
        // Seed the oldest part of the file, then exercise real writes across the cap.
        let entries: Vec<_> = (0..998)
            .map(|at_ms| AuditEntry {
                action: AuditAction::Issued,
                at_ms,
                token_id: token_id.clone(),
                tenant: tenant.clone(),
                actor: actor.clone(),
                reason: "fixture".to_owned(),
            })
            .collect();
        let path = directory.path().join(AUDIT_FILE);
        fs::write(&path, serde_json::to_vec(&entries).unwrap()).unwrap();
        for at_ms in 998..1003 {
            TrialTokens::append_audit(
                directory.path(),
                AuditEntry {
                    action: AuditAction::Revoked,
                    at_ms,
                    token_id: token_id.clone(),
                    tenant: tenant.clone(),
                    actor: actor.clone(),
                    reason: "revocation".to_owned(),
                },
            )
            .unwrap();
        }
        let audit: Vec<AuditEntry> = serde_json::from_reader(File::open(path).unwrap()).unwrap();
        assert_eq!(audit.len(), 1_000);
        assert!(audit.iter().map(|entry| entry.at_ms).eq(3..1003));
        assert!(matches!(audit[999].action, AuditAction::Revoked));
    }
}
