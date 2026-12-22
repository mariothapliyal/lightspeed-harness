//! What each customer's log says about its orders with a shop, kept so a
//! shop read need not replay every customer.
//!
//! The shop queue is a projection of customer order records, so a shop read
//! checks every customer. Each customer's confirmed orders with the shop are
//! a function of its log, and its newest entry's digest names the whole log,
//! so they are kept here under that digest. While a customer's head still
//! has that digest and the queue already shows each of its orders as kept
//! here, the hub does not read that customer's log. Otherwise it reads the
//! log as before, and every queue event it writes comes from the log itself,
//! never from this file.
//!
//! The file is derived and holds no record. It lives at
//! `<root>/<shop>/shop-queue.cache.json` and may be deleted at any time; a
//! missing, unreadable or older file is rebuilt from the logs.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ids::{Digest, TenantId};
use crate::order::{OrderRecord, OrderState, OrderStatus};
use crate::state::TenantState;

use super::order_commands::QueueCamImport;

/// Raise when what is kept, or how it is used, changes: an older file is then
/// ignored and rebuilt.
const CACHE_FORMAT: u32 = 3;

const FILE_NAME: &str = "shop-queue.cache.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct KeptOrder {
    order: Digest,
    status: OrderStatus,
    updated_at_ms: u64,
    /// The revision the order's part becomes in the shop when its CAM job
    /// is imported, or `None` when it could not be worked out.
    shop_revision: Option<Digest>,
}

/// A customer's confirmed orders with the shop, as of its entry `seq`
/// whose digest is `head`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct KeptCustomer {
    seq: u64,
    head: Digest,
    orders: Vec<KeptOrder>,
    /// Whether a handoff request is open or an order waits to be confirmed,
    /// so the shop's inbox reads this customer's log.
    needs_person: bool,
}

impl KeptCustomer {
    /// What `customer`, read up to entry `seq` with digest `head`, says about
    /// its orders with `shop`. Only confirmed orders reach the queue.
    pub(super) fn of(
        shop: &TenantId,
        seq: u64,
        head: Digest,
        customer: &TenantState,
        shop_revision: impl Fn(&OrderRecord) -> Option<Digest>,
    ) -> Self {
        let orders = customer
            .orders
            .orders
            .values()
            .filter(|record| record.confirmation.is_some() && &record.content.shop == shop)
            .map(|record| KeptOrder {
                order: record.order.clone(),
                status: record.status,
                updated_at_ms: record.updated_at_ms,
                shop_revision: shop_revision(record),
            })
            .collect();
        Self {
            seq,
            head,
            orders,
            needs_person: customer.orders.needs_person(),
        }
    }

    pub(super) fn needs_person(&self) -> bool {
        self.needs_person
    }

    /// Whether the customer's head is still the one these orders were read at.
    pub(super) fn is_at(&self, head: Option<&(u64, Digest)>) -> bool {
        match head {
            Some((seq, digest)) => *seq == self.seq && digest == &self.head,
            None => self.seq == 0 && self.orders.is_empty(),
        }
    }

    /// Whether the queue already shows each of these orders as kept here, so
    /// reading the customer's log would add nothing to it.
    pub(super) fn is_shown_in(&self, customer: &TenantId, shop: &OrderState) -> bool {
        self.orders.iter().all(|kept| {
            shop.queue_entry(customer, &kept.order)
                .is_some_and(|shown| {
                    shown.status == kept.status && shown.updated_at_ms == kept.updated_at_ms
                })
        })
    }

    /// Whether a queue read that imports CAM jobs as `import` would find
    /// nothing to import for this customer: every order it would import,
    /// one shown with a job draft, already has its revision in the shop.
    pub(super) fn has_nothing_to_import(
        &self,
        customer: &TenantId,
        shop: &TenantState,
        import: Option<QueueCamImport>,
    ) -> bool {
        let Some(import) = import else {
            return true;
        };
        self.orders.iter().all(|kept| {
            let drafted = shop
                .orders
                .queue_entry(customer, &kept.order)
                .is_some_and(|shown| {
                    shown
                        .job_brief
                        .as_ref()
                        .is_some_and(|brief| brief.draft_artifact.is_some())
                });
            !(import.includes(kept.status) && drafted)
                || kept
                    .shop_revision
                    .as_ref()
                    .is_some_and(|revision| shop.revisions.contains_key(revision))
        })
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct ShopQueueCache {
    format: u32,
    customers: BTreeMap<TenantId, KeptCustomer>,
}

impl ShopQueueCache {
    fn path(root: &Path, shop: &TenantId) -> PathBuf {
        root.join(shop.as_str()).join(FILE_NAME)
    }

    /// The kept file, or an empty cache when it is missing, unreadable or of
    /// another format.
    pub(super) fn load(root: &Path, shop: &TenantId) -> Self {
        fs::read(Self::path(root, shop))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|cache| cache.format == CACHE_FORMAT)
            .unwrap_or_default()
    }

    pub(super) fn customer(&self, tenant: &TenantId) -> Option<&KeptCustomer> {
        self.customers.get(tenant)
    }

    /// Keeps `kept` for `tenant`. Says whether anything changed.
    pub(super) fn keep(&mut self, tenant: &TenantId, kept: KeptCustomer) -> bool {
        if self.customers.get(tenant) == Some(&kept) {
            return false;
        }
        self.customers.insert(tenant.clone(), kept);
        true
    }

    /// Forgets customers that are no longer in the workspace.
    pub(super) fn retain(&mut self, tenants: &[TenantId]) -> bool {
        let before = self.customers.len();
        self.customers.retain(|tenant, _| tenants.contains(tenant));
        self.customers.len() != before
    }

    /// Writes the file whole, by renaming a finished copy over it. A failure
    /// is not an error: the next read rebuilds what it needs from the logs.
    pub(super) fn store(&mut self, root: &Path, shop: &TenantId) {
        self.format = CACHE_FORMAT;
        let path = Self::path(root, shop);
        let temp = path.with_extension("json.tmp");
        let Ok(bytes) = serde_json::to_vec(self) else {
            return;
        };
        if fs::write(&temp, bytes).is_err() || fs::rename(&temp, &path).is_err() {
            let _ = fs::remove_file(&temp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shop() -> TenantId {
        TenantId::parse("shop").unwrap()
    }

    #[test]
    fn a_missing_unreadable_or_older_file_is_an_empty_cache() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("shop")).unwrap();
        assert!(ShopQueueCache::load(dir.path(), &shop())
            .customers
            .is_empty());

        let customer = TenantId::parse("acme").unwrap();
        let mut cache = ShopQueueCache::default();
        let kept = KeptCustomer::of(&shop(), 0, Digest::zero(), &TenantState::default(), |_| {
            None
        });
        assert!(cache.keep(&customer, kept.clone()));
        assert!(!cache.keep(&customer, kept));
        cache.store(dir.path(), &shop());
        let read = ShopQueueCache::load(dir.path(), &shop());
        assert!(read
            .customer(&customer)
            .is_some_and(|kept| kept.is_at(None)));

        let path = ShopQueueCache::path(dir.path(), &shop());
        let mut older: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        older["format"] = serde_json::json!(CACHE_FORMAT + 1);
        fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        assert!(ShopQueueCache::load(dir.path(), &shop())
            .customers
            .is_empty());
        fs::write(&path, b"{not json").unwrap();
        assert!(ShopQueueCache::load(dir.path(), &shop())
            .customers
            .is_empty());
    }
}
