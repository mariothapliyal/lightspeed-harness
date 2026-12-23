use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::auth::{AuthRole, TokenRecord, MAX_ACTIVE_TRIAL_TOKENS};
use crate::{ActorId, Digest, Error, Result, TenantId};

const AUDIT_FILE: &str = "audit.json";
const RECOVERY_MARKER: &str = "pending.json";
const STAGED_CREDENTIAL: &str = "credential.pending.json";
const MAX_AUDIT_ENTRIES: usize = 1_000;
/// Whose each credential is and when it ends, so that a sign-up need not open
/// them all. A credential never changes, so an entry is right for as long as
/// its file is there; the file may be deleted at any time.
const INDEX_FILE: &str = "index.json";

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Indexed {
    tenant: TenantId,
    expires_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum AuditAction {
    Issued,
    Revoked,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum AuditStatus {
    Pending,
    #[default]
    Committed,
    Aborted,
}

#[derive(Debug, Deserialize, Serialize)]
struct AuditEntry {
    action: AuditAction,
    #[serde(default)]
    status: AuditStatus,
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

    /// The hash of every credential in the store, which is its file's name.
    fn hashes(directory: &Path) -> Result<Vec<Digest>> {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let mut hashes = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            hashes.extend(name.to_str().and_then(|name| Digest::parse(name).ok()));
        }
        Ok(hashes)
    }

    fn records(directory: &Path) -> Result<Vec<TokenRecord>> {
        let mut records = Vec::new();
        for hash in Self::hashes(directory)? {
            records.extend(Self::read(directory, &hash)?);
        }
        Ok(records)
    }

    /// Every credential in the store by hash, opening only those the kept
    /// index does not have.
    fn index(directory: &Path) -> Result<BTreeMap<Digest, Indexed>> {
        let mut kept: BTreeMap<Digest, Indexed> = fs::read(directory.join(INDEX_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut index = BTreeMap::new();
        for hash in Self::hashes(directory)? {
            let known = match kept.remove(&hash) {
                Some(known) => Some(known),
                None => Self::read(directory, &hash)?.map(|record| Indexed {
                    tenant: record.tenant,
                    expires_at_ms: record.expires_at_ms.unwrap_or_default(),
                }),
            };
            if let Some(known) = known {
                index.insert(hash, known);
            }
        }
        Ok(index)
    }

    /// Keeps the index for the next sign-up. Without it that one opens every
    /// credential, so a failure is not an error.
    fn keep_index(directory: &Path, index: &BTreeMap<Digest, Indexed>) {
        let pending = directory.join("index.pending.json");
        let kept = serde_json::to_vec(index)
            .map_err(std::io::Error::from)
            .and_then(|bytes| fs::write(&pending, bytes))
            .and_then(|()| fs::rename(&pending, directory.join(INDEX_FILE)));
        if kept.is_err() {
            let _ = fs::remove_file(&pending);
        }
    }

    fn read_audit(directory: &Path) -> Result<Vec<AuditEntry>> {
        match File::open(directory.join(AUDIT_FILE)) {
            Ok(file) => Ok(serde_json::from_reader(BufReader::new(file))?),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(err.into()),
        }
    }

    fn write_audit(directory: &Path, entries: &mut Vec<AuditEntry>) -> Result<()> {
        while entries.len() > MAX_AUDIT_ENTRIES {
            let oldest = |status| entries.iter().position(|entry| entry.status == status);
            let index = oldest(AuditStatus::Aborted)
                .or_else(|| oldest(AuditStatus::Committed))
                .ok_or_else(|| Error::invalid("trial audit", "too many pending entries"))?;
            entries.remove(index);
        }
        let pending = directory.join("audit.pending.json");
        let mut file = File::create(&pending)?;
        file.write_all(&serde_json::to_vec(entries)?)?;
        file.sync_all()?;
        fs::rename(pending, directory.join(AUDIT_FILE))?;
        Self::sync_audit_directory(directory)
    }

    fn sync_audit_directory(directory: &Path) -> Result<()> {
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

    fn remove_if_present(path: PathBuf) -> Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.into()),
        }
    }

    fn begin_change(
        directory: &Path,
        entries: &mut Vec<AuditEntry>,
        entry: AuditEntry,
    ) -> Result<()> {
        // The marker keeps ordinary token reads off the audit log. Only the audit
        // entry carries the intent; a marker alone does not authorize changes.
        File::create(directory.join(RECOVERY_MARKER))?.sync_all()?;
        File::open(directory)?.sync_all()?;
        entries.push(entry);
        Self::write_audit(directory, entries)
    }

    fn clear_change(directory: &Path) -> Result<()> {
        Self::remove_if_present(directory.join(STAGED_CREDENTIAL))?;
        Self::remove_if_present(directory.join(RECOVERY_MARKER))?;
        Ok(())
    }

    fn finish_change(directory: &Path, entries: &mut Vec<AuditEntry>) -> Result<()> {
        File::open(directory)?.sync_all()?;
        if let Some(entry) = entries.last_mut() {
            entry.status = AuditStatus::Committed;
        }
        Self::write_audit(directory, entries)?;
        Self::clear_change(directory)
    }

    fn recover(directory: &Path) -> Result<Vec<AuditEntry>> {
        Self::recover_audit(directory, Self::read_audit(directory)?)
    }

    fn recover_audit(directory: &Path, mut entries: Vec<AuditEntry>) -> Result<Vec<AuditEntry>> {
        if entries
            .iter()
            .any(|entry| entry.status == AuditStatus::Pending)
        {
            let records = Self::records(directory)?;
            for entry in entries
                .iter_mut()
                .filter(|entry| entry.status == AuditStatus::Pending)
            {
                let record = records
                    .iter()
                    .find(|r| r.token_id == entry.token_id && r.tenant == entry.tenant);
                entry.status = match entry.action {
                    AuditAction::Issued if record.is_none() => AuditStatus::Aborted,
                    AuditAction::Issued => AuditStatus::Committed,
                    AuditAction::Revoked => {
                        if let Some(record) = record {
                            Self::remove_if_present(directory.join(record.token_hash.as_str()))?;
                        }
                        AuditStatus::Committed
                    }
                };
            }
            File::open(directory)?.sync_all()?;
            Self::write_audit(directory, &mut entries)?;
        } else if directory.join(RECOVERY_MARKER).try_exists()? {
            Self::sync_audit_directory(directory)?;
        }
        Self::clear_change(directory)?;
        Ok(entries)
    }

    fn read_recovered<T: Default>(
        directory: &Path,
        read: impl Fn(&Path, &[Digest]) -> Result<T>,
    ) -> Result<T> {
        let lock = match File::open(directory.join("write.lock")) {
            Ok(lock) => lock,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(T::default()),
            Err(err) => return Err(err.into()),
        };
        lock.lock_shared()?;
        if !directory.join(RECOVERY_MARKER).try_exists()? {
            return read(directory, &[]);
        }
        drop(lock);
        let _lock = Self::lock(directory)?;
        let audit = Self::read_audit(directory)?;
        let pending: Vec<_> = audit
            .iter()
            .filter(|entry| entry.status == AuditStatus::Pending)
            .map(|entry| entry.token_id.clone())
            .collect();
        match Self::recover_audit(directory, audit) {
            Ok(_) => read(directory, &[]),
            Err(_) => read(directory, &pending),
        }
    }

    pub(super) fn find(
        &self,
        shop: &TenantId,
        hash: &Digest,
        now_ms: u64,
    ) -> Result<Option<TokenRecord>> {
        Ok(
            Self::read_recovered(&self.directory(shop), |directory, pending| {
                Ok(Self::read(directory, hash)?
                    .filter(|record| !pending.contains(&record.token_id)))
            })?
            .filter(|record| &record.tenant != shop && record.is_active(now_ms)),
        )
    }

    pub(super) fn list(&self, shop: &TenantId, now_ms: u64) -> Result<Vec<TokenRecord>> {
        let mut records = Self::read_recovered(&self.directory(shop), |directory, pending| {
            let mut records = Self::records(directory)?;
            records.retain(|record| !pending.contains(&record.token_id));
            Ok(records)
        })?;
        records.retain(|record| record.is_active(now_ms));
        records.sort_by(|a, b| a.token_id.cmp(&b.token_id));
        Ok(records)
    }

    pub(super) fn insert(&self, shop: &TenantId, record: &TokenRecord, now_ms: u64) -> Result<()> {
        let directory = self.directory(shop);
        let _lock = Self::lock(&directory)?;
        let mut audit = Self::recover(&directory)?;
        let mut index = BTreeMap::new();
        for (hash, token) in Self::index(&directory)? {
            if now_ms >= token.expires_at_ms {
                fs::remove_file(directory.join(hash.as_str()))?;
                continue;
            }
            if token.tenant == record.tenant || hash == record.token_hash {
                return Err(Error::invalid("trial token store", "duplicate identity"));
            }
            index.insert(hash, token);
        }
        if index.len() >= MAX_ACTIVE_TRIAL_TOKENS {
            return Err(Error::invalid(
                "trial token store",
                "active token limit reached",
            ));
        }
        Self::begin_change(
            &directory,
            &mut audit,
            AuditEntry {
                action: AuditAction::Issued,
                status: AuditStatus::Pending,
                at_ms: record.issued_at_ms,
                token_id: record.token_id.clone(),
                tenant: record.tenant.clone(),
                actor: record.issued_by.clone(),
                reason: "Proprietary trial self-registration".to_owned(),
            },
        )?;
        let pending = directory.join(STAGED_CREDENTIAL);
        let mut file = File::create(&pending)?;
        file.write_all(&serde_json::to_vec(record)?)?;
        file.sync_all()?;
        fs::rename(pending, directory.join(record.token_hash.as_str()))?;
        Self::finish_change(&directory, &mut audit)?;
        let issued = Indexed {
            tenant: record.tenant.clone(),
            expires_at_ms: record.expires_at_ms.unwrap_or_default(),
        };
        index.insert(record.token_hash.clone(), issued);
        Self::keep_index(&directory, &index);
        Ok(())
    }

    /// Whether `id` is a trial token of this shop, revoked or not.
    pub(super) fn holds(&self, shop: &TenantId, id: &Digest) -> Result<bool> {
        Ok(Self::records(&self.directory(shop))?
            .iter()
            .any(|record| &record.token_id == id))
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
        let Some(record) = Self::records(&directory)?
            .into_iter()
            .find(|r| &r.token_id == id)
        else {
            return Ok(false);
        };
        let mut audit = Self::recover(&directory)?;
        if !directory.join(record.token_hash.as_str()).try_exists()? {
            return Ok(true);
        }
        Self::begin_change(
            &directory,
            &mut audit,
            AuditEntry {
                action: AuditAction::Revoked,
                status: AuditStatus::Pending,
                at_ms,
                token_id: record.token_id,
                tenant: record.tenant,
                actor: actor.clone(),
                reason: reason.to_owned(),
            },
        )?;
        fs::remove_file(directory.join(record.token_hash.as_str()))?;
        Self::finish_change(&directory, &mut audit)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_read_holds_the_trial_store_lock() {
        let directory = tempfile::tempdir().unwrap();
        drop(TrialTokens::lock(directory.path()).unwrap());
        TrialTokens::read_recovered(directory.path(), |path, _| {
            let writer = File::options().write(true).open(path.join("write.lock"))?;
            assert!(matches!(
                writer.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            Ok(())
        })
        .unwrap();
    }

    /// A sign-up opens no credential the index knows, and its own once it does not.
    #[test]
    fn a_sign_up_does_not_open_every_other_credential() {
        let root = tempfile::tempdir().unwrap();
        let shop = TenantId::parse("shop").unwrap();
        let tokens = TrialTokens::new(root.path());
        let directory = tokens.directory(&shop);
        let entry = audit_entry(AuditAction::Issued, AuditStatus::Committed, 1);
        let trial = |name: &str| TokenRecord {
            token_id: Digest::of(name.as_bytes()),
            tenant: TenantId::parse(name).unwrap(),
            ..token_record(&entry, Digest::of(format!("{name} hash").as_bytes()))
        };
        tokens.insert(&shop, &trial("trial-a"), 1).unwrap();
        tokens.insert(&shop, &trial("trial-b"), 1).unwrap();
        let file = |name: &str| directory.join(trial(name).token_hash.as_str());
        let good = fs::read(file("trial-a")).unwrap();
        fs::write(file("trial-a"), "unreadable").unwrap();
        tokens.insert(&shop, &trial("trial-c"), 1).unwrap();
        // One tenant has one trial, by the index or by the credentials.
        let again = TokenRecord {
            token_hash: Digest::of(b"another"),
            ..trial("trial-a")
        };
        assert!(tokens.insert(&shop, &again, 1).is_err());
        fs::remove_file(directory.join(INDEX_FILE)).unwrap();
        assert!(tokens.insert(&shop, &trial("trial-d"), 1).is_err());
        fs::write(file("trial-a"), good).unwrap();
        assert!(tokens.insert(&shop, &again, 1).is_err());
        tokens.insert(&shop, &trial("trial-d"), 1).unwrap();
        // A revoked trial leaves the index, and ended ones leave the store.
        let sam = ActorId::parse("sam").unwrap();
        let revoked = tokens.revoke(&shop, &trial("trial-b").token_id, &sam, "test", 2);
        assert!(revoked.unwrap());
        tokens.insert(&shop, &trial("trial-b"), 3).unwrap();
        assert_eq!(tokens.list(&shop, 3).unwrap().len(), 4);
        let late = TokenRecord {
            expires_at_ms: Some(1_000),
            ..trial("trial-e")
        };
        tokens.insert(&shop, &late, 100).unwrap();
        assert_eq!(TrialTokens::hashes(&directory).unwrap(), [late.token_hash]);
    }

    fn audit_entry(action: AuditAction, status: AuditStatus, at_ms: u64) -> AuditEntry {
        AuditEntry {
            action,
            status,
            at_ms,
            token_id: Digest::of(b"trial identity"),
            tenant: TenantId::parse("trial-customer").unwrap(),
            actor: ActorId::parse("operator").unwrap(),
            reason: "fixture".to_owned(),
        }
    }

    fn token_record(entry: &AuditEntry, hash: Digest) -> TokenRecord {
        TokenRecord {
            token_id: entry.token_id.clone(),
            token_hash: hash,
            tenant: entry.tenant.clone(),
            actor: ActorId::parse("agent").unwrap(),
            role: AuthRole::Customer,
            trial: true,
            client_name: None,
            issued_by: entry.actor.clone(),
            issued_at_ms: 1,
            expires_at_ms: Some(100),
            revoked_at_ms: None,
            revoked_by: None,
            revoked_reason: None,
        }
    }

    #[test]
    fn failed_revocation_finalization_does_not_hide_untouched_credentials() {
        let root = tempfile::tempdir().unwrap();
        let shop = TenantId::parse("shop").unwrap();
        let tokens = TrialTokens::new(root.path());
        let directory = tokens.directory(&shop);
        let entry = audit_entry(AuditAction::Revoked, AuditStatus::Pending, 2);
        let revoked = token_record(&entry, Digest::of(b"revoked trial fixture"));
        let live = TokenRecord {
            token_id: Digest::of(b"live trial identity"),
            tenant: TenantId::parse("trial-live").unwrap(),
            ..token_record(&entry, Digest::of(b"live trial fixture"))
        };
        tokens.insert(&shop, &revoked, 1).unwrap();
        tokens.insert(&shop, &live, 1).unwrap();
        let obstruction = directory.join("audit.pending.json");
        {
            let _lock = TrialTokens::lock(&directory).unwrap();
            let mut audit = TrialTokens::read_audit(&directory).unwrap();
            TrialTokens::begin_change(&directory, &mut audit, entry).unwrap();
            fs::create_dir(&obstruction).unwrap();
        }
        assert!(tokens.find(&shop, &live.token_hash, 3).unwrap().is_some());
        assert!(tokens
            .find(&shop, &revoked.token_hash, 3)
            .unwrap()
            .is_none());
        let listed = tokens.list(&shop, 3).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].token_id, live.token_id);
        let audit = TrialTokens::read_audit(&directory).unwrap();
        assert_eq!(audit.last().unwrap().status, AuditStatus::Pending);
        fs::remove_dir(obstruction).unwrap();
        assert!(tokens
            .find(&shop, &revoked.token_hash, 3)
            .unwrap()
            .is_none());
        let audit = TrialTokens::read_audit(&directory).unwrap();
        assert_eq!(audit.last().unwrap().status, AuditStatus::Committed);
    }

    #[test]
    fn audit_retains_only_the_latest_thousand_entries() {
        let directory = tempfile::tempdir().unwrap();
        // Seed the oldest part of the file, then exercise real writes across the cap.
        let mut entries: Vec<_> = (0..998)
            .map(|at_ms| audit_entry(AuditAction::Issued, AuditStatus::Committed, at_ms))
            .collect();
        entries[0].status = AuditStatus::Pending;
        entries[997].status = AuditStatus::Aborted;
        TrialTokens::write_audit(directory.path(), &mut entries).unwrap();
        for at_ms in 998..1003 {
            entries.push(audit_entry(
                AuditAction::Revoked,
                AuditStatus::Committed,
                at_ms,
            ));
            TrialTokens::write_audit(directory.path(), &mut entries).unwrap();
        }
        let audit = TrialTokens::read_audit(directory.path()).unwrap();
        assert_eq!(audit.len(), 1_000);
        assert_eq!(audit[0].status, AuditStatus::Pending);
        assert!(audit
            .iter()
            .map(|entry| entry.at_ms)
            .eq(std::iter::once(0).chain(3..997).chain(998..1003)));
        assert!(matches!(audit[999].action, AuditAction::Revoked));
    }

    #[test]
    fn recovery_reconciles_each_interrupted_issue_and_revoke_step() {
        for action in [AuditAction::Issued, AuditAction::Revoked] {
            for step in 0..=5 {
                let root = tempfile::tempdir().unwrap();
                let shop = TenantId::parse("shop").unwrap();
                let tokens = TrialTokens::new(root.path());
                let directory = tokens.directory(&shop);
                let entry = audit_entry(action, AuditStatus::Pending, 2);
                let record = token_record(&entry, Digest::of(b"trial credential hash fixture"));
                if matches!(action, AuditAction::Revoked) {
                    tokens.insert(&shop, &record, 1).unwrap();
                }
                let credential = directory.join(record.token_hash.as_str());
                let mut audit = TrialTokens::read_audit(&directory).unwrap();
                {
                    let _lock = TrialTokens::lock(&directory).unwrap();
                    if step == 0 {
                        File::create(directory.join(RECOVERY_MARKER))
                            .unwrap()
                            .sync_all()
                            .unwrap();
                    } else {
                        TrialTokens::begin_change(&directory, &mut audit, entry).unwrap();
                    }
                    if step >= 2 {
                        let staged = directory.join(STAGED_CREDENTIAL);
                        if matches!(action, AuditAction::Issued) {
                            fs::write(&staged, serde_json::to_vec(&record).unwrap()).unwrap();
                            if step >= 3 {
                                fs::rename(staged, &credential).unwrap();
                            }
                        } else if step >= 3 {
                            fs::remove_file(&credential).unwrap();
                        }
                    }
                    if step == 4 {
                        let obstruction = directory.join("audit.pending.json");
                        fs::create_dir(&obstruction).unwrap();
                        assert!(TrialTokens::finish_change(&directory, &mut audit).is_err());
                        assert_eq!(
                            TrialTokens::read_audit(&directory)
                                .unwrap()
                                .last()
                                .unwrap()
                                .status,
                            AuditStatus::Pending
                        );
                        fs::remove_dir(obstruction).unwrap();
                    }
                    if step == 5 {
                        TrialTokens::finish_change(&directory, &mut audit).unwrap();
                        // A crash may leave the marker after the committed audit write.
                        File::create(directory.join(RECOVERY_MARKER))
                            .unwrap()
                            .sync_all()
                            .unwrap();
                    }
                }

                let reopened = TrialTokens::new(root.path());
                let active = reopened
                    .find(&shop, &record.token_hash, 3)
                    .unwrap()
                    .is_some();
                let expected_active = match action {
                    AuditAction::Issued => step >= 3,
                    AuditAction::Revoked => step == 0,
                };
                assert_eq!(active, expected_active, "{action:?} step {step}");
                let audit = TrialTokens::read_audit(&directory).unwrap();
                let recovered = audit.iter().find(|entry| entry.at_ms == 2);
                let expected = match (action, step) {
                    (_, 0) => None,
                    (AuditAction::Issued, 1 | 2) => Some(AuditStatus::Aborted),
                    _ => Some(AuditStatus::Committed),
                };
                assert_eq!(
                    recovered.map(|entry| entry.status),
                    expected,
                    "{action:?} step {step}"
                );
                assert!(!directory.join(RECOVERY_MARKER).exists());
                assert!(!directory.join(STAGED_CREDENTIAL).exists());
                assert_eq!(reopened.list(&shop, 3).unwrap().len(), usize::from(active));
            }
        }
    }
}
