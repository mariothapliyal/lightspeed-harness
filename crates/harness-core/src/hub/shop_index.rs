//! What each customer's log says about its orders with a shop, kept so a
//! shop read need not replay every customer, nor even visit each one.
//!
//! The shop queue is a projection of customer order records. Each customer's
//! confirmed orders with the shop are a function of its log, and its newest
//! entry's digest names the whole log, so they are kept here under that
//! digest. While a customer's head still has that digest and the queue already
//! shows each of its orders as kept here, the hub does not read that
//! customer's log. Otherwise it reads the log as before, and every queue event
//! it writes comes from the log itself, never from this file.
//!
//! An order reaches the queue only by being confirmed. So most reads visit
//! only the customers with work in the queue, those with a confirmation under
//! way (`pending`, written before the customer's log is) and those whose log
//! could not be read last time. A sweep of every customer is made when
//! nothing is kept, when staff read the queue or the inbox, and otherwise once
//! every [`SWEEP_MS`].
//!
//! The files are derived and hold no record. `<root>/<shop>/shop-queue.cache.json`
//! has the customers a read may need; `shop-queue.quiet.json` has the head of
//! each other one, for the next sweep. Both may be deleted at any time: a
//! missing, unreadable or older file is rebuilt from the logs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::ids::{Digest, TenantId};
use crate::order::{OrderRecord, OrderState, OrderStatus};
use crate::state::TenantState;

use super::order_commands::QueueCamImport;

/// Raise when what is kept, or how it is used, changes: an older file is then
/// ignored and rebuilt.
const CACHE_FORMAT: u32 = 4;

const FILE_NAME: &str = "shop-queue.cache.json";
const QUIET_FILE_NAME: &str = "shop-queue.quiet.json";

/// How long a shop read may go without visiting every customer. A confirmation
/// made by a program that does not write `pending` shows up within this.
const SWEEP_MS: u64 = 10 * 60 * 1000;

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

    /// Whether only a sweep needs this customer, to see that it has not changed.
    fn is_quiet(&self) -> bool {
        self.orders.is_empty() && !self.needs_person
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
    /// When every customer was last visited. None when nothing is kept.
    swept_at_ms: Option<u64>,
    customers: BTreeMap<TenantId, KeptCustomer>,
    /// Customers with a confirmation that may not have reached the queue.
    pending: BTreeSet<TenantId>,
    /// Customers whose log could not be read when last visited.
    unread: BTreeSet<TenantId>,
    #[serde(skip)]
    changed: bool,
    #[serde(skip)]
    swept: bool,
}

/// The heads of the customers with nothing for the shop.
#[derive(Default, Serialize, Deserialize)]
struct QuietCustomers {
    format: u32,
    heads: BTreeMap<TenantId, (u64, Digest)>,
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

    /// Whether every customer must be visited now.
    pub(super) fn needs_sweep(&self) -> bool {
        let now_ms = machine_ms();
        self.swept_at_ms
            .is_none_or(|at_ms| now_ms < at_ms || now_ms - at_ms >= SWEEP_MS)
    }

    /// Prepares for a visit to all of `tenants`, which are in order: takes in
    /// the quiet ones' heads and forgets any that left the workspace.
    pub(super) fn sweep(&mut self, root: &Path, shop: &TenantId, tenants: &[TenantId]) {
        // Without the file it belongs with, a list of heads says nothing.
        if self.swept_at_ms.is_some() {
            let quiet = fs::read(Self::path(root, shop).with_file_name(QUIET_FILE_NAME))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<QuietCustomers>(&bytes).ok())
                .filter(|quiet| quiet.format == CACHE_FORMAT)
                .unwrap_or_default();
            for (tenant, (seq, head)) in quiet.heads {
                self.customers.entry(tenant).or_insert(KeptCustomer {
                    seq,
                    head,
                    orders: Vec::new(),
                    needs_person: false,
                });
            }
        }
        let here = |tenant: &TenantId| tenants.binary_search(tenant).is_ok();
        self.customers.retain(|tenant, _| here(tenant));
        self.pending.retain(here);
        self.unread.retain(here);
        self.swept_at_ms = Some(machine_ms());
        self.swept = true;
        self.changed = true;
    }

    /// The customers a read visits between sweeps.
    pub(super) fn to_visit(&self, shop: &TenantId, queue: &OrderState) -> Vec<TenantId> {
        queue
            .queue_entries()
            .filter(|entry| entry.status.occupies_queue())
            .map(|entry| &entry.customer)
            .chain(&self.pending)
            .chain(&self.unread)
            .chain([shop])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .cloned()
            .collect()
    }

    pub(super) fn customer(&self, tenant: &TenantId) -> Option<&KeptCustomer> {
        self.customers.get(tenant)
    }

    /// Keeps `kept` for `tenant`, whose log was just read.
    pub(super) fn keep(&mut self, tenant: &TenantId, kept: KeptCustomer) {
        self.changed |= self.unread.remove(tenant);
        if self.customers.get(tenant) != Some(&kept) {
            self.customers.insert(tenant.clone(), kept);
            self.changed = true;
        }
    }

    /// Notes that `tenant`'s log could not be read.
    pub(super) fn could_not_read(&mut self, tenant: &TenantId) {
        self.changed |= self.unread.insert(tenant.clone());
    }

    /// Notes, before `tenant`'s log is written, that a confirmation is on its
    /// way to the queue. Unlike the rest this must not be lost, so a failure
    /// to write it stops the confirmation.
    pub(super) fn expect(root: &Path, shop: &TenantId, tenant: &TenantId) -> Result<()> {
        let mut cache = Self::load(root, shop);
        // With nothing kept, the next read visits everyone.
        if cache.swept_at_ms.is_some() && cache.pending.insert(tenant.clone()) {
            cache.write(root, shop)?;
            File::open(Self::path(root, shop))?.sync_all()?;
            #[cfg(unix)]
            File::open(root.join(shop.as_str()))?.sync_all()?;
        }
        Ok(())
    }

    /// Notes which of these customers, just visited, have all their confirmed
    /// orders in `queue`, the queue as it is recorded.
    pub(super) fn arrived(&mut self, visited: &[TenantId], queue: &OrderState) {
        for tenant in visited {
            let shown = self
                .customers
                .get(tenant)
                .is_some_and(|kept| kept.is_shown_in(tenant, queue));
            if shown {
                self.changed |= self.pending.remove(tenant);
            }
        }
    }

    /// Customers with an open request or an order to confirm, as last read.
    pub(super) fn need_a_person(&self) -> Vec<TenantId> {
        self.customers
            .iter()
            .filter(|(_, kept)| kept.needs_person)
            .map(|(tenant, _)| tenant.clone())
            .collect()
    }

    /// Writes what changed. A failure is not an error: the files are left as
    /// they were, and the next read makes up what they lack from the logs.
    pub(super) fn store(&mut self, root: &Path, shop: &TenantId) {
        if !self.changed {
            return;
        }
        if self.swept {
            let mut quiet = QuietCustomers {
                format: CACHE_FORMAT,
                heads: BTreeMap::new(),
            };
            self.customers.retain(|tenant, kept| {
                if kept.is_quiet() {
                    let head = (kept.seq, kept.head.clone());
                    quiet.heads.insert(tenant.clone(), head);
                }
                !kept.is_quiet()
            });
            let path = Self::path(root, shop).with_file_name(QUIET_FILE_NAME);
            if replace(&path, &quiet).is_err() {
                return;
            }
        }
        if self.write(root, shop).is_ok() {
            self.changed = false;
            self.swept = false;
        }
    }

    fn write(&mut self, root: &Path, shop: &TenantId) -> Result<()> {
        self.format = CACHE_FORMAT;
        replace(&Self::path(root, shop), self)
    }
}

/// The machine's own time. It only paces sweeps, and no record holds it. The
/// hub's clock is not read here: the shop's lock is held, and a clock is the
/// caller's code.
fn machine_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Writes a file whole, by renaming a finished copy over it.
fn replace(path: &Path, content: &impl Serialize) -> Result<()> {
    let temp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(content)?;
    let written = File::create(&temp)
        .and_then(|mut file| file.write_all(&bytes))
        .and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    Ok(written?)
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
        cache.sweep(dir.path(), &shop(), std::slice::from_ref(&customer));
        cache.keep(&customer, kept);
        cache.store(dir.path(), &shop());
        // A customer with nothing for the shop is kept apart, for the next sweep.
        let mut read = ShopQueueCache::load(dir.path(), &shop());
        assert!(read.customer(&customer).is_none());
        read.sweep(dir.path(), &shop(), std::slice::from_ref(&customer));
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
