use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::ops::Bound;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::shop_commands::quote_status;
use super::{Context, Hub, InspectionReport, Plan, Role, INSPECT_CHECK};
use crate::error::{Error, Result};
use crate::event::{EventKind, TenantLock};
use crate::ids::{ActorId, Digest, JobId, PartId, TenantId};
use crate::job::editor::{Draft, DraftItem, DRAFT_FORMAT, NEW_JOB_VALUES};
use crate::order::{
    evaluate_mandate, validate_idempotency_key, OrderCommand, OrderConfirmation, OrderEvent,
    OrderIntentContent, OrderRecord, OrderStatus, ShopJobBrief, ShopQueueEntry,
};
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::shop::{
    estimate_lead_time, required_reach, MachineProfile, PartShape, PriceBook, DAY_MS,
};
use crate::state::{statement, TenantState};

type ShopRef<'a> = Option<(&'a TenantId, &'a TenantState)>;

const DIRTY_TENANTS_DIR: &str = "shop-queue-dirty";
const CHECKPOINT_FILE: &str = "shop-queue.checkpoint.json";
const CHECKPOINT_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RootDirSnapshot {
    modified_secs: Option<u64>,
    modified_nanos: Option<u32>,
    #[cfg(unix)]
    nlink: u64,
}

impl RootDirSnapshot {
    fn capture(root: &Path) -> Result<Option<Self>> {
        let meta = match fs::metadata(root) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let (modified_secs, modified_nanos) = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or((None, None), |duration| {
                (Some(duration.as_secs()), Some(duration.subsec_nanos()))
            });
        Ok(Some(Self {
            modified_secs,
            modified_nanos,
            #[cfg(unix)]
            nlink: meta.nlink(),
        }))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ShopQueueCheckpoint {
    version: u32,
    root: RootDirSnapshot,
}

fn load_checkpoint(path: &Path) -> Option<ShopQueueCheckpoint> {
    let bytes = fs::read(path).ok()?;
    let checkpoint: ShopQueueCheckpoint = serde_json::from_slice(&bytes).ok()?;
    (checkpoint.version == CHECKPOINT_VERSION).then_some(checkpoint)
}

fn write_checkpoint(path: &Path, root: &RootDirSnapshot) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let checkpoint = ShopQueueCheckpoint {
        version: CHECKPOINT_VERSION,
        root: root.clone(),
    };
    let bytes = serde_json::to_vec(&checkpoint)
        .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))?;
    let temp = path.with_extension("json.tmp");
    let mut file = fs::File::create(&temp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&temp, path)?;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

pub(super) struct ShopQueueIndex {
    initialized: bool,
    shop_head_digest: Digest,
    root_snapshot: Option<RootDirSnapshot>,
    dirty: BTreeSet<TenantId>,
}

impl Default for ShopQueueIndex {
    fn default() -> Self {
        Self {
            initialized: false,
            shop_head_digest: Digest::zero(),
            root_snapshot: None,
            dirty: BTreeSet::new(),
        }
    }
}

pub(super) struct ReconciledShopQueue {
    pub(super) state: Arc<TenantState>,
    pub(super) head_digest: Digest,
    complete: bool,
    pub(super) had_unprojected: bool,
}

#[derive(Clone, Copy)]
pub(super) enum QueueCamImport {
    Open,
    Skip,
    Requested,
}

impl QueueCamImport {
    fn includes(self, status: OrderStatus) -> bool {
        match self {
            Self::Open => status.occupies_queue(),
            Self::Skip => false,
            Self::Requested => true,
        }
    }
}

fn find_job_draft_entry<'a>(
    state: &'a TenantState,
    order: &Digest,
    customer: Option<&TenantId>,
) -> std::result::Result<Option<&'a ShopQueueEntry>, ()> {
    if let Some(customer) = customer {
        return Ok(state.orders.queue_entry(customer, order));
    }
    let mut matches = state
        .orders
        .queue_entries()
        .filter(|entry| &entry.order == order);
    let first = matches.next();
    if matches.next().is_some() {
        return Err(());
    }
    Ok(first)
}

fn refused(summary: impl Into<String>, hint: &str) -> Plan {
    Plan::new(ToolResult::refusal(summary, hint))
}

fn format_nzd(ex_gst_cents: i64, incl_gst_cents: i64) -> String {
    let fmt = |c: i64| {
        let sign = if c < 0 { "-" } else { "" };
        let abs = c.unsigned_abs();
        format!("{sign}${}.{:02}", abs / 100, abs % 100)
    };
    format!(
        "{} ex GST ({} incl GST)",
        fmt(ex_gst_cents),
        fmt(incl_gst_cents)
    )
}

fn order_summary_json(record: &OrderRecord) -> Result<serde_json::Value> {
    let latest = record.fulfillment.last();
    Ok(json!({
        "order": record.order,
        "idempotency_key": record.content.idempotency_key,
        "quote": record.content.quote,
        "part": record.content.part,
        "revision": record.content.revision,
        "profile_name": record.content.profile_name,
        "material": record.content.material,
        "quantity": record.content.quantity,
        "status": record.status,
        "evidence_level": record.content.evidence_level,
        "price": record.content.price,
        "lead_time": record.content.lead_time,
        "created_at_ms": record.created_at_ms,
        "updated_at_ms": record.updated_at_ms,
        "confirmed_at_ms": record.confirmation.as_ref().map(|c| c.confirmed_at_ms),
        "committed_ship_at_ms": record.confirmation.as_ref().and_then(|c| c.committed_ship_at_ms),
        "tracking": latest.and_then(|u| u.tracking_number.as_ref().map(|t| json!({
            "carrier": u.carrier,
            "tracking_number": t,
            "at_ms": u.at_ms,
        }))),
        "action_required": latest.and_then(|u| u.action_required.as_deref()),
    }))
}

fn order_detail_result(summary: String, record: &OrderRecord) -> Result<ToolResult> {
    let mut result = ToolResult::success(summary)
        .meta("order", record.order.as_str())
        .meta("status", record.status.as_str())
        .meta("updated_at_ms", record.updated_at_ms)
        .meta("record", serde_json::to_value(record)?);
    if record.status == OrderStatus::OnHold {
        if let Some(action) = record
            .fulfillment
            .last()
            .and_then(|u| u.action_required.as_deref())
        {
            result.findings.push(format!("Order is on hold: {action}"));
            result = result.next(
                "Review the shop hold note, call handoff.request if clarification is needed, or cancel with order.cancel.",
            );
        }
    }
    Ok(result)
}

type OrderJobDraft = (Option<ShopJobBrief>, Option<(String, Vec<u8>)>);

/// Optional shop-queue synchronization event to append to the shop tenant after
/// a customer order commits.
pub(super) enum ShopQueueSync {
    Add {
        entry: Box<ShopQueueEntry>,
        draft_bytes: Option<(String, Vec<u8>)>,
    },
    Update {
        order: Digest,
        status: OrderStatus,
    },
}

fn mm_to_um(mm: f64) -> u64 {
    if !mm.is_finite() || mm <= 0.0 {
        0
    } else {
        (mm * 1000.0).round() as u64
    }
}

fn shop_part_id(customer: &TenantId, source: &Digest) -> Result<PartId> {
    PartId::parse(Digest::of(format!("order-cam-part/{customer}/{source}").as_bytes()).as_str())
}

fn shop_revision(
    customer: &TenantId,
    source: &Digest,
    state: &TenantState,
) -> Result<RevisionContent> {
    let mut content = state
        .revisions
        .get(source)
        .ok_or_else(|| Error::not_found("ordered revision", source))?
        .clone();
    content.part = shop_part_id(customer, source)?;
    content.parent = None;
    Ok(content)
}

impl Hub {
    fn plan_order_cam_import(
        &self,
        shop_state: &TenantState,
        plan: &mut Plan,
        customer: &TenantId,
        source: &Digest,
        customer_state: &TenantState,
    ) -> Result<()> {
        let content = shop_revision(customer, source, customer_state)?;
        let revision = content.id()?;
        if shop_state.revisions.contains_key(&revision)
            || plan.kinds.iter().any(|kind| {
                matches!(kind, EventKind::RevisionCreated { revision: id, .. } if id == &revision)
            })
        {
            return Ok(());
        }
        let source_part = &customer_state.revisions[source].part;
        for digest in content.artifacts.values() {
            if shop_state.artifacts.contains_key(digest)
                || plan.kinds.iter().any(|kind| {
                    matches!(kind, EventKind::ArtifactAdded { artifact, .. } if artifact == digest)
                })
            {
                continue;
            }
            let info = customer_state
                .artifacts
                .get(digest)
                .ok_or_else(|| Error::not_found("ordered artifact", digest))?;
            plan.kinds.push(EventKind::ArtifactAdded {
                artifact: digest.clone(),
                size: info.size,
                media_type: info.media_type.clone(),
                name: Some(info.name.clone().unwrap_or_else(|| digest.to_string())),
            });
            plan.copy_artifacts.push((customer.clone(), digest.clone()));
        }
        plan.kinds.push(EventKind::PartCreated {
            part: content.part.clone(),
            name: format!("Order CAM: {customer}/{source_part}"),
        });
        plan.kinds
            .push(EventKind::RevisionCreated { revision, content });
        Ok(())
    }

    /// Builds a deterministic shop-floor CAM brief (`ShopJobBrief`) and a
    /// pre-populated `lightspeed-job-draft-1` JSON payload from the confirmed
    /// order's inspected geometry and the shop's selected machine profile.
    fn build_order_job_draft(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        order: &Digest,
        record: &OrderRecord,
    ) -> Result<OrderJobDraft> {
        let Some((shop_tenant, shop_state)) = shop else {
            return Ok((None, None));
        };
        let Some(inspect_ev) = state.latest_check(&record.content.revision, INSPECT_CHECK) else {
            return Ok((None, None));
        };
        if !inspect_ev.passed {
            return Ok((None, None));
        }
        // Mesh inspections omit holes and thin sections; never auto-draft CAM from a mesh.
        if inspect_ev
            .inputs
            .first()
            .and_then(|d| state.artifacts.get(d))
            .is_some_and(|a| super::shop_commands::is_mesh_media_type(&a.media_type))
        {
            return Ok((None, None));
        }
        let Ok(inspect_bytes) = self.artifacts.get(&context.tenant, &inspect_ev.report) else {
            return Ok((None, None));
        };
        let Ok(report) = serde_json::from_slice::<InspectionReport>(&inspect_bytes) else {
            return Ok((None, None));
        };
        let Ok(shape) = PartShape::from_report(&report.primary) else {
            return Ok((None, None));
        };
        let allowance = shop_state
            .price_book
            .as_ref()
            .and_then(|d| self.artifacts.get(shop_tenant, d).ok())
            .and_then(|b| serde_json::from_slice::<PriceBook>(&b).ok())
            .map_or(0.0, |book| book.stock_allowance_mm_per_side);
        let setup_id = shop_state
            .machine_profiles
            .get(&record.content.profile_name)
            .and_then(|d| self.artifacts.get(shop_tenant, d).ok())
            .and_then(|b| serde_json::from_slice::<MachineProfile>(&b).ok())
            .and_then(|profile| profile.setup_id);

        let stock_mm = shape.stock_mm(allowance);
        let job_key = Digest::of(format!("{}/{order}", context.tenant).as_bytes());
        let suggested_job_id = JobId::parse(&format!("order-{}", job_key.short()))?;

        let mut values: BTreeMap<String, String> = NEW_JOB_VALUES
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        values.insert("job_id".to_owned(), suggested_job_id.as_str().to_owned());
        let (part, revision) = if shop_tenant == &context.tenant {
            (record.content.part.clone(), record.content.revision.clone())
        } else {
            let snapshot = shop_revision(&context.tenant, &record.content.revision, state)?;
            let revision = snapshot.id()?;
            (snapshot.part, revision)
        };
        values.insert("part".to_owned(), part.as_str().to_owned());
        values.insert("revision".to_owned(), revision.as_str().to_owned());
        if let Some(sid) = &setup_id {
            values.insert("setup".to_owned(), format!("shop:{}", sid.as_str()));
        }
        let matched_material = shop_state
            .jobs
            .material_forces
            .iter()
            .find(|(_, rec)| rec.spec.material == record.content.material)
            .map(|(id, _)| format!("shop:{}", id.as_str()));
        values.insert(
            "material".to_owned(),
            matched_material.unwrap_or_else(|| "none".to_owned()),
        );

        // Group Z-aligned holes by (diameter_0.01mm, bottom_z_0.01mm) into native
        // `job::editor` 2-column `["X", "Y"]` drill operations, bounded by MAX_DRAFT_ROWS.
        type HoleGroupMap = BTreeMap<(i64, i64), (f64, Vec<Vec<String>>)>;
        let mut hole_groups: HoleGroupMap = BTreeMap::new();
        for hole in &shape.holes {
            if hole.axis_direction[2].abs() < 0.99 {
                continue;
            }
            let z_bottom = if hole.axis_direction[2] >= 0.0 {
                hole.axis_origin_mm[2]
            } else {
                hole.axis_origin_mm[2] - hole.length_mm
            };
            let key = (
                (hole.diameter_mm * 100.0).round() as i64,
                (z_bottom * 100.0).round() as i64,
            );
            let entry = hole_groups
                .entry(key)
                .or_insert_with(|| (z_bottom, Vec::new()));
            if entry.1.len() < crate::job::editor::MAX_DRAFT_ROWS {
                entry.1.push(vec![
                    format!("{:.3}", hole.axis_origin_mm[0]),
                    format!("{:.3}", hole.axis_origin_mm[1]),
                ]);
            }
        }
        let mut operations = Vec::new();
        for (idx, ((diam_hundredths, _), (z_bottom, rows))) in hole_groups.into_iter().enumerate() {
            let mut op_values = BTreeMap::new();
            op_values.insert(
                "id".to_owned(),
                format!("drill-{}-d{}", idx + 1, diam_hundredths),
            );
            op_values.insert("kind".to_owned(), "drill".to_owned());
            op_values.insert("bottom_z".to_owned(), format!("{z_bottom:.3}"));
            op_values.insert("retract".to_owned(), "rapid".to_owned());
            operations.push(DraftItem {
                values: op_values,
                rows,
            });
        }
        let draft = Draft {
            format: DRAFT_FORMAT.to_owned(),
            from: None,
            values,
            fixtures: Vec::new(),
            tools: Vec::new(),
            operations,
        };
        let draft_bytes = serde_json::to_vec_pretty(&draft)?;
        let draft_digest = Digest::of(&draft_bytes);
        let file_name = format!("{}.draft.json", suggested_job_id.as_str());

        let min_hole_diameter_um = shape.holes.iter().map(|h| mm_to_um(h.diameter_mm)).min();
        let max_hole_reach_um = shape
            .holes
            .iter()
            .map(|h| mm_to_um(required_reach(h, &shape.holes)))
            .max();
        let brief = ShopJobBrief {
            suggested_job_id,
            part: record.content.part.clone(),
            revision: record.content.revision.clone(),
            material: record.content.material.clone(),
            quantity: record.content.quantity,
            setup_id,
            stock_um: stock_mm.map(mm_to_um),
            part_bbox_um: shape.bbox_mm.map(mm_to_um),
            hole_count: shape.holes.len() as u32,
            min_hole_diameter_um,
            max_hole_reach_um,
            thin_section_count: shape.thin_sections.len() as u32,
            draft_artifact: Some(draft_digest),
        };
        Ok((Some(brief), Some((file_name, draft_bytes))))
    }

    /// Executes an ordering command that may synchronize the shop's live
    /// production queue under dual tenant locks (`lock_pair`), keeping
    /// cross-tenant locking deadlock-free and atomic with quoting.
    pub(super) fn run_order_command(
        &self,
        context: &Context,
        command: OrderCommand,
        via_gateway: bool,
    ) -> Result<ToolResult> {
        let sync_order = match &command {
            OrderCommand::Confirm { order }
            | OrderCommand::Cancel { order, .. }
            | OrderCommand::Advance { order, .. } => Some(order.clone()),
            _ => None,
        };
        let local_shop_read = context.role == Role::Staff
            && !via_gateway
            && matches!(
                command,
                OrderCommand::ShopQueue | OrderCommand::JobDraft { .. }
            );
        let Some(shop) = self
            .shop
            .as_ref()
            .or(local_shop_read.then_some(&context.tenant))
        else {
            return self.run_planned(context, super::Command::Order(command), via_gateway);
        };
        if !(sync_order.is_some() || local_shop_read && shop == &context.tenant) {
            return self.run_planned(context, super::Command::Order(command), via_gateway);
        }

        let (customer_lock, shop_lock) = self.lock_pair(&context.tenant, shop)?;
        let shop_writer = shop_lock.as_ref().unwrap_or(&customer_lock);
        let at_ms = self.clock.now_ms();
        let cam_import = if matches!(command, OrderCommand::JobDraft { .. }) {
            QueueCamImport::Skip
        } else {
            QueueCamImport::Open
        };
        let mut shop_snapshot = self.reconcile_shop_queue_locked(
            shop,
            None,
            local_shop_read.then_some((shop_writer, at_ms, cam_import)),
        )?;
        if let OrderCommand::JobDraft { order, customer } = &command {
            if let Ok(Some(entry)) =
                find_job_draft_entry(&shop_snapshot.state, order, customer.as_ref())
            {
                if let Some(brief) = &entry.job_brief {
                    if &entry.customer != shop
                        && brief.draft_artifact.is_some()
                        && !shop_snapshot
                            .state
                            .parts
                            .contains_key(&shop_part_id(&entry.customer, &brief.revision)?)
                    {
                        shop_snapshot = self.reconcile_shop_queue_locked(
                            shop,
                            Some((&entry.customer, order)),
                            Some((shop_writer, at_ms, QueueCamImport::Requested)),
                        )?;
                    }
                }
            }
        }
        let customer_slot = self.slot(&context.tenant)?;
        let result = {
            let mut cached = Self::lock(&customer_slot)?;
            let state = self.loaded(&mut cached, &context.tenant)?;
            if !shop_snapshot.complete
                && matches!(&command, OrderCommand::Confirm { order }
                    if state.orders.orders.get(order).is_some_and(|record|
                        record.status == OrderStatus::IntentRecorded))
            {
                return Ok(ToolResult::refusal(
                    "Order cannot be confirmed because the shop backlog could not be verified.",
                    "Have shop staff restore access to the order records, then retry order.confirm.",
                ));
            }
            if shop == &context.tenant {
                let plan = self.plan(
                    context,
                    state,
                    Some((shop, shop_snapshot.state.as_ref())),
                    super::Command::Order(command),
                    at_ms,
                    via_gateway,
                )?;
                return if plan.kinds.is_empty() {
                    Ok(plan.result)
                } else {
                    self.commit_plan(&mut cached, context, &customer_lock, at_ms, plan)
                };
            }
            if via_gateway
                && context.role == Role::Staff
                && state.products.sourcing.is_approver(&context.actor)
            {
                return Ok(Self::gateway_approver_refusal(
                    &context.tenant,
                    &context.actor,
                ));
            }
            let (plan, queue_sync) = self.plan_order_with_sync(
                context,
                state,
                Some((shop, shop_snapshot.state.as_ref())),
                command,
                at_ms,
                via_gateway,
            )?;
            if plan.kinds.is_empty() {
                plan.result
            } else {
                if let Some(ShopQueueSync::Add {
                    draft_bytes: Some((_, bytes)),
                    ..
                }) = queue_sync
                {
                    // Stage the draft in shop storage before publishing its reference.
                    // Only the later shop projection makes it a recorded artifact.
                    self.artifacts.put(shop, &bytes)?;
                }
                if sync_order.is_some() {
                    self.mark_customer_dirty(shop, &context.tenant)?;
                }
                self.commit_plan(&mut cached, context, &customer_lock, at_ms, plan)?
            }
        };
        if let Some(order) = sync_order.as_ref().filter(|_| result.ok) {
            self.reconcile_shop_queue_locked(
                shop,
                Some((&context.tenant, order)),
                Some((shop_writer, at_ms, QueueCamImport::Open)),
            )
            .map_err(|error| Error::ShopQueueProjection(Box::new(error)))?;
        }
        Ok(result)
    }

    fn dirty_tenants_dir(&self, shop: &TenantId) -> PathBuf {
        self.log.root().join(shop.as_str()).join(DIRTY_TENANTS_DIR)
    }

    fn checkpoint_path(&self, shop: &TenantId) -> PathBuf {
        self.log.root().join(shop.as_str()).join(CHECKPOINT_FILE)
    }

    fn mark_customer_dirty(&self, shop: &TenantId, customer: &TenantId) -> Result<()> {
        let dir = self.dirty_tenants_dir(shop);
        fs::create_dir_all(&dir)?;
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(dir.join(customer.as_str()))?;
        file.sync_all()?;
        #[cfg(unix)]
        if let Ok(dir_file) = fs::File::open(&dir) {
            let _ = dir_file.sync_all();
        }
        let mut indexes = Self::lock(&self.shop_queue_index)?;
        indexes
            .entry(shop.clone())
            .or_default()
            .dirty
            .insert(customer.clone());
        Ok(())
    }

    fn clear_customer_dirty(&self, shop: &TenantId, customer: &TenantId) -> Result<()> {
        let path = self.dirty_tenants_dir(shop).join(customer.as_str());
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        #[cfg(unix)]
        if let Ok(dir_file) = fs::File::open(self.dirty_tenants_dir(shop)) {
            let _ = dir_file.sync_all();
        }
        let mut indexes = Self::lock(&self.shop_queue_index)?;
        if let Some(index) = indexes.get_mut(shop) {
            index.dirty.remove(customer);
        }
        Ok(())
    }

    fn read_dirty_markers(&self, shop: &TenantId) -> Result<BTreeSet<TenantId>> {
        let dir = self.dirty_tenants_dir(shop);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(BTreeSet::new()),
            Err(error) => return Err(error.into()),
        };
        let mut dirty = BTreeSet::new();
        for entry in entries {
            let entry = entry?;
            if let Some(tenant) = entry
                .file_name()
                .to_str()
                .and_then(|name| TenantId::parse(name).ok())
            {
                dirty.insert(tenant);
            }
        }
        Ok(dirty)
    }

    fn customer_has_unprojected_orders(
        shop: &TenantId,
        shop_state: &TenantState,
        customer: &TenantId,
        customer_state: &TenantState,
    ) -> bool {
        customer_state.orders.orders.values().any(|record| {
            record.confirmation.is_some()
                && &record.content.shop == shop
                && match shop_state.orders.queue_entry(customer, &record.order) {
                    None => true,
                    Some(entry) => {
                        entry.status != record.status || entry.updated_at_ms != record.updated_at_ms
                    }
                }
        })
    }

    /// Fast O(1) check under `lock_pair` verifying whether the shop's declarations
    /// and queue projection could have changed since `prior` was read.
    pub(super) fn shop_queue_unchanged_fast(
        &self,
        shop: &TenantId,
        prior: &ReconciledShopQueue,
        ignore_root_change: bool,
    ) -> Result<bool> {
        if prior.had_unprojected || !prior.complete {
            return Ok(false);
        }
        let Some(current_head) = self.log.head_digest(shop)? else {
            return Ok(false);
        };
        if current_head != prior.head_digest {
            return Ok(false);
        }
        if !self.read_dirty_markers(shop)?.is_empty() {
            return Ok(false);
        }
        let root_snapshot = if ignore_root_change {
            None
        } else {
            Some(RootDirSnapshot::capture(self.log.root())?)
        };
        let indexes = Self::lock(&self.shop_queue_index)?;
        let Some(index) = indexes.get(shop) else {
            return Ok(false);
        };
        if !index.initialized || !index.dirty.is_empty() {
            return Ok(false);
        }
        if let Some(root_snapshot) = root_snapshot {
            if index.root_snapshot != root_snapshot {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Read the effective shop queue state in O(1) when clean, acquiring the
    /// shop file lock and reconciling only when dirty or uninitialized.
    pub(super) fn shop_queue_state(&self, shop: &TenantId) -> Result<ReconciledShopQueue> {
        let root_snapshot = RootDirSnapshot::capture(self.log.root())?;
        let disk_dirty = self.read_dirty_markers(shop)?;
        let needs_reconcile = {
            let mut indexes = Self::lock(&self.shop_queue_index)?;
            let index = indexes.entry(shop.clone()).or_default();
            if !index.initialized {
                if let Some(checkpoint) = load_checkpoint(&self.checkpoint_path(shop)) {
                    if root_snapshot.as_ref() == Some(&checkpoint.root) {
                        index.initialized = true;
                        index.root_snapshot = root_snapshot.clone();
                    }
                }
            }
            !index.initialized
                || index.root_snapshot != root_snapshot
                || !index.dirty.is_empty()
                || !disk_dirty.is_empty()
        };
        if !needs_reconcile {
            let (state, head_digest) = self.state_arc(shop)?;
            let mut indexes = Self::lock(&self.shop_queue_index)?;
            let index = indexes.entry(shop.clone()).or_default();
            index.shop_head_digest = head_digest.clone();
            return Ok(ReconciledShopQueue {
                state,
                head_digest,
                complete: true,
                had_unprojected: false,
            });
        }
        let _lock = self.log.lock_tenant(shop)?;
        self.reconcile_shop_queue_locked(shop, None, None)
    }

    /// Project the latest customer order states while holding the shop lock,
    /// which also serializes customer order changes against this shop.
    pub(super) fn reconcile_shop_queue_locked(
        &self,
        shop: &TenantId,
        target: Option<(&TenantId, &Digest)>,
        publish: Option<(&TenantLock, u64, QueueCamImport)>,
    ) -> Result<ReconciledShopQueue> {
        if let Some((tenant, _)) = target {
            let (reconciled, failed_tenants, _) = self.reconcile_shop_queue_for_tenants(
                shop,
                std::slice::from_ref(tenant),
                target,
                publish,
            )?;
            if publish.is_some() && !failed_tenants.contains(tenant) {
                let (customer_state, _) = self.state_arc(tenant)?;
                if !Self::customer_has_unprojected_orders(
                    shop,
                    &reconciled.state,
                    tenant,
                    &customer_state,
                ) {
                    self.clear_customer_dirty(shop, tenant)?;
                }
                let mut indexes = Self::lock(&self.shop_queue_index)?;
                indexes.entry(shop.clone()).or_default().shop_head_digest =
                    reconciled.head_digest.clone();
            }
            return Ok(reconciled);
        }

        let root_snapshot = RootDirSnapshot::capture(self.log.root())?;
        let disk_dirty = self.read_dirty_markers(shop)?;
        let (needs_full_scan, dirty_tenants) = {
            let mut indexes = Self::lock(&self.shop_queue_index)?;
            let index = indexes.entry(shop.clone()).or_default();
            if !index.initialized {
                if let Some(checkpoint) = load_checkpoint(&self.checkpoint_path(shop)) {
                    if root_snapshot.as_ref() == Some(&checkpoint.root) {
                        index.initialized = true;
                        index.root_snapshot = root_snapshot.clone();
                    }
                }
            }
            let needs_full = !index.initialized || index.root_snapshot != root_snapshot;
            let mut dirty = index.dirty.clone();
            dirty.extend(disk_dirty.iter().cloned());
            (needs_full, dirty)
        };

        if !needs_full_scan && dirty_tenants.is_empty() {
            let (state, head_digest) = self.state_arc(shop)?;
            let mut indexes = Self::lock(&self.shop_queue_index)?;
            indexes.entry(shop.clone()).or_default().shop_head_digest = head_digest.clone();
            return Ok(ReconciledShopQueue {
                state,
                head_digest,
                complete: true,
                had_unprojected: false,
            });
        }

        let customers: Vec<TenantId> = if needs_full_scan {
            self.log.tenants()?
        } else {
            dirty_tenants.into_iter().collect()
        };
        let (reconciled, failed_tenants, unprojected_tenants) =
            self.reconcile_shop_queue_for_tenants(shop, &customers, None, publish)?;

        if publish.is_some() {
            for tenant in &customers {
                if !failed_tenants.contains(tenant) {
                    self.clear_customer_dirty(shop, tenant)?;
                }
            }
            let mut indexes = Self::lock(&self.shop_queue_index)?;
            let index = indexes.entry(shop.clone()).or_default();
            index.initialized = true;
            index.root_snapshot = root_snapshot.clone();
            index.shop_head_digest = reconciled.head_digest.clone();
            for tenant in &failed_tenants {
                index.dirty.insert(tenant.clone());
            }
            drop(indexes);
            if failed_tenants.is_empty() {
                if let Some(root) = &root_snapshot {
                    let _ = write_checkpoint(&self.checkpoint_path(shop), root);
                }
            }
        } else {
            let mut indexes = Self::lock(&self.shop_queue_index)?;
            let index = indexes.entry(shop.clone()).or_default();
            index.initialized = true;
            index.root_snapshot = root_snapshot.clone();
            index.shop_head_digest = reconciled.head_digest.clone();
            for tenant in &customers {
                if !failed_tenants.contains(tenant)
                    && !unprojected_tenants.contains(tenant)
                    && !disk_dirty.contains(tenant)
                {
                    index.dirty.remove(tenant);
                }
            }
            for tenant in failed_tenants.iter().chain(unprojected_tenants.iter()) {
                index.dirty.insert(tenant.clone());
            }
            drop(indexes);
            if needs_full_scan
                && failed_tenants.is_empty()
                && unprojected_tenants.is_empty()
                && disk_dirty.is_empty()
            {
                if let Some(root) = &root_snapshot {
                    let _ = write_checkpoint(&self.checkpoint_path(shop), root);
                }
            }
        }

        Ok(reconciled)
    }

    fn reconcile_shop_queue_for_tenants(
        &self,
        shop: &TenantId,
        customers: &[TenantId],
        target: Option<(&TenantId, &Digest)>,
        publish: Option<(&TenantLock, u64, QueueCamImport)>,
    ) -> Result<(ReconciledShopQueue, BTreeSet<TenantId>, BTreeSet<TenantId>)> {
        let (shop_arc, shop_head_digest) = self.state_arc(shop)?;
        let mut complete = true;
        let mut failed_tenants = BTreeSet::new();
        let mut unprojected_tenants = BTreeSet::new();
        let mut plan = Plan::new(ToolResult::success(""));
        let actor = ActorId::parse("shop-queue-reconciler")?;
        for tenant in customers {
            let context = Context {
                tenant: tenant.clone(),
                actor: actor.clone(),
                role: Role::Staff,
                run: None,
            };
            let slot = self.slot(tenant)?;
            let mut cached = Self::lock(&slot)?;
            let customer = match self.loaded(&mut cached, tenant) {
                Ok(state) => state,
                Err(error) if target.is_none() && tenant != shop => {
                    let detail = match error {
                        Error::Io(error) => format!("storage failed: {}", error.kind()),
                        Error::DamagedLog { seq, .. } => {
                            format!("damaged event log at entry {seq}")
                        }
                        _ => "could not replay customer events".to_owned(),
                    };
                    let _ = writeln!(
                        io::stderr().lock(),
                        "{}",
                        json!({
                            "level": "warn",
                            "event": "shop_queue_customer_load_failed",
                            "shop": shop,
                            "customer": tenant,
                            "error": detail,
                        })
                    );
                    complete = false;
                    failed_tenants.insert(tenant.clone());
                    continue;
                }
                Err(error) => return Err(error),
            };
            let bound = target.map_or(Bound::Unbounded, |(_, order)| Bound::Included(order));
            let kinds_before = plan.kinds.len();
            for (_, record) in customer.orders.orders.range::<Digest, _>((bound, bound)) {
                let Some(confirmation) = record
                    .confirmation
                    .as_ref()
                    .filter(|_| &record.content.shop == shop)
                else {
                    continue;
                };
                if let Some(entry) = shop_arc.orders.queue_entry(tenant, &record.order) {
                    if tenant != shop
                        && publish.is_some_and(|(_, _, import)| import.includes(record.status))
                        && entry
                            .job_brief
                            .as_ref()
                            .is_some_and(|brief| brief.draft_artifact.is_some())
                    {
                        self.plan_order_cam_import(
                            &shop_arc,
                            &mut plan,
                            tenant,
                            &record.content.revision,
                            customer,
                        )?;
                    }
                    if entry.status != record.status || entry.updated_at_ms != record.updated_at_ms
                    {
                        plan.kinds.push(EventKind::Order {
                            record: OrderEvent::ShopQueueUpdated {
                                order: record.order.clone(),
                                status: record.status,
                                customer: Some(tenant.clone()),
                                updated_at_ms: Some(record.updated_at_ms),
                            },
                        });
                    }
                    continue;
                }
                let mut entry = if let Some(entry) =
                    customer.orders.queue_intents.get(&record.order)
                {
                    let mut entry = entry.clone();
                    if let Some(brief) = entry.job_brief.as_mut().filter(|_| publish.is_some()) {
                        if let Some(digest) = &brief.draft_artifact {
                            let bytes = match self.artifacts.get(shop, digest) {
                                Ok(bytes) => Some(bytes),
                                Err(Error::NotFound { .. } | Error::DamagedArtifact { .. }) => {
                                    let (_, draft) = self.build_order_job_draft(
                                        &context,
                                        customer,
                                        Some((shop, shop_arc.as_ref())),
                                        &record.order,
                                        record,
                                    )?;
                                    draft
                                        .map(|(_, bytes)| bytes)
                                        .filter(|bytes| &Digest::of(bytes) == digest)
                                }
                                Err(error) => return Err(error),
                            };
                            if let Some(bytes) = bytes {
                                plan.add_artifact(
                                    &shop_arc,
                                    bytes,
                                    "application/json",
                                    &format!("{}.draft.json", brief.suggested_job_id),
                                );
                            } else {
                                let _ = writeln!(
                                    io::stderr().lock(),
                                    "{}",
                                    json!({
                                        "level": "warn",
                                        "event": "shop_queue_draft_unrecoverable",
                                        "shop": shop,
                                        "customer": tenant,
                                        "order": record.order,
                                    })
                                );
                                brief.draft_artifact = None;
                            }
                        }
                    }
                    entry
                } else {
                    // Legacy confirms have enough data to restore missing queue entries.
                    let (brief, draft) = if publish.is_some() {
                        self.build_order_job_draft(
                            &context,
                            customer,
                            Some((shop, shop_arc.as_ref())),
                            &record.order,
                            record,
                        )?
                    } else {
                        (None, None)
                    };
                    if let Some((name, bytes)) = draft {
                        plan.add_artifact(&shop_arc, bytes, "application/json", &name);
                    }
                    Self::queue_entry(
                        tenant,
                        record,
                        confirmation.confirmed_at_ms,
                        confirmation.committed_ship_at_ms,
                        brief,
                    )
                };
                entry.status = record.status;
                entry.updated_at_ms = record.updated_at_ms;
                if tenant != shop
                    && publish.is_some_and(|(_, _, import)| import.includes(record.status))
                    && entry
                        .job_brief
                        .as_ref()
                        .is_some_and(|brief| brief.draft_artifact.is_some())
                {
                    self.plan_order_cam_import(
                        &shop_arc,
                        &mut plan,
                        tenant,
                        &record.content.revision,
                        customer,
                    )?;
                }
                plan.kinds.push(EventKind::Order {
                    record: OrderEvent::ShopQueueAdded { entry },
                });
            }
            if plan.kinds.len() > kinds_before {
                unprojected_tenants.insert(tenant.clone());
            }
        }
        if plan.kinds.is_empty() {
            return Ok((
                ReconciledShopQueue {
                    state: shop_arc,
                    head_digest: shop_head_digest,
                    complete,
                    had_unprojected: false,
                },
                failed_tenants,
                unprojected_tenants,
            ));
        }
        let Some((writer, at_ms, _)) = publish else {
            let mut overlay = (*shop_arc).clone();
            for kind in &plan.kinds {
                if let EventKind::Order { record } = kind {
                    overlay.orders.apply(record, &actor, 0, overlay.seq)?;
                }
            }
            return Ok((
                ReconciledShopQueue {
                    state: Arc::new(overlay),
                    head_digest: shop_head_digest,
                    complete,
                    had_unprojected: true,
                },
                failed_tenants,
                unprojected_tenants,
            ));
        };
        let slot = self.slot(shop)?;
        let mut cached = Self::lock(&slot)?;
        let context = Context {
            tenant: shop.clone(),
            actor,
            role: Role::Staff,
            run: None,
        };
        self.commit_plan(&mut cached, &context, writer, at_ms, plan)?;
        let (state, head_digest) = self.loaded_arc(&mut cached, shop)?;
        Ok((
            ReconciledShopQueue {
                state,
                head_digest,
                complete,
                had_unprojected: false,
            },
            failed_tenants,
            BTreeSet::new(),
        ))
    }

    fn queue_entry(
        tenant: &TenantId,
        record: &OrderRecord,
        now_ms: u64,
        committed_ship_at_ms: Option<u64>,
        job_brief: Option<ShopJobBrief>,
    ) -> ShopQueueEntry {
        ShopQueueEntry {
            order: record.order.clone(),
            customer: tenant.clone(),
            profile_name: record.content.profile_name.clone(),
            service_tier: record.service_tier(),
            machining_micro_minutes_total: record.total_machining_micro_minutes(),
            promised_ship_at_ms: committed_ship_at_ms,
            status: OrderStatus::Confirmed,
            queued_at_ms: now_ms,
            updated_at_ms: now_ms,
            job_brief,
        }
    }

    pub(super) fn plan_order(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        command: OrderCommand,
        now_ms: u64,
        via_gateway: bool,
    ) -> Result<Plan> {
        let (mut plan, queue_sync) =
            self.plan_order_with_sync(context, state, shop, command, now_ms, via_gateway)?;
        // When the shop is the same tenant (single-tenant setup), record queue sync inline.
        if let Some(sync) = queue_sync {
            if shop.is_some_and(|(shop_id, _)| shop_id == &context.tenant) {
                match sync {
                    ShopQueueSync::Add { entry, draft_bytes } => {
                        if state
                            .orders
                            .queue_entry(&entry.customer, &entry.order)
                            .is_none()
                        {
                            if let Some((file_name, bytes)) = draft_bytes {
                                let _ =
                                    plan.add_artifact(state, bytes, "application/json", &file_name);
                            }
                            plan = plan.event(EventKind::Order {
                                record: OrderEvent::ShopQueueAdded { entry: *entry },
                            });
                        }
                    }
                    ShopQueueSync::Update { order, status } => {
                        if state.orders.queue_entry(&context.tenant, &order).is_some() {
                            plan = plan.event(EventKind::Order {
                                record: OrderEvent::ShopQueueUpdated {
                                    order,
                                    status,
                                    customer: Some(context.tenant.clone()),
                                    updated_at_ms: None,
                                },
                            });
                        }
                    }
                }
            }
        }
        Ok(plan)
    }

    fn plan_order_with_sync(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        command: OrderCommand,
        now_ms: u64,
        via_gateway: bool,
    ) -> Result<(Plan, Option<ShopQueueSync>)> {
        match command {
            OrderCommand::DeclareMandate { content } => {
                if context.role != Role::Staff || via_gateway {
                    return Ok((
                        refused(
                            "Declaring a spending mandate is restricted to authorised staff on the hub.",
                            "Ask an authorised staff member to declare the mandate with lsh order declare-mandate.",
                        ),
                        None,
                    ));
                }
                content.validate()?;
                let mandate = content.id()?;
                let summary = if content.active && content.max_order_ex_gst_cents > 0 {
                    format!(
                        "Declared spending mandate {mandate}: autonomous confirmation up to {} cents ex GST.",
                        content.max_order_ex_gst_cents
                    )
                } else {
                    format!(
                        "Declared spending mandate {mandate}: manual person confirmation required for every order."
                    )
                };
                let plan = Plan::new(
                    ToolResult::success(summary)
                        .meta("mandate", mandate.as_str())
                        .meta("record", serde_json::to_value(&content)?),
                )
                .event(EventKind::Order {
                    record: OrderEvent::MandateDeclared { mandate, content },
                });
                Ok((plan, None))
            }
            OrderCommand::GetMandate => {
                let result = match &state.orders.mandate {
                    Some(record) => {
                        let expired = record
                            .content
                            .expires_at_ms
                            .is_some_and(|exp| now_ms >= exp);
                        let active_now = record.content.active
                            && !expired
                            && record.content.max_order_ex_gst_cents > 0;
                        let summary = if active_now {
                            format!(
                                "Active spending mandate {} allows autonomous confirmation up to {} cents ex GST.",
                                record.mandate.short(),
                                record.content.max_order_ex_gst_cents
                            )
                        } else {
                            "Manual confirmation required: autonomous confirmation is disabled, expired, or set to 0 cents ex GST.".to_owned()
                        };
                        ToolResult::success(summary)
                            .meta("autonomous_enabled", active_now)
                            .meta("expired", expired)
                            .meta("mandate", record.mandate.as_str())
                            .meta("record", serde_json::to_value(record)?)
                    }
                    None => ToolResult::success(
                        "No spending mandate is declared for this tenant (default limit: 0 cents ex GST; manual person confirmation required for every order).",
                    )
                    .meta("autonomous_enabled", false)
                    .meta("expired", false)
                    .meta("max_order_ex_gst_cents", 0_u64),
                };
                Ok((Plan::new(result), None))
            }
            OrderCommand::RecordIntent {
                quote,
                idempotency_key,
                delivery,
                evidence_level,
            } => {
                validate_idempotency_key(&idempotency_key)?;
                delivery.validate()?;
                // Idempotent retry check first!
                if let Some(existing_id) = state.orders.idempotency_keys.get(&idempotency_key) {
                    if let Some(existing) = state.orders.orders.get(existing_id) {
                        if existing.content.quote == quote
                            && existing.content.delivery == delivery
                            && existing.content.evidence_level == evidence_level
                        {
                            let eval = evaluate_mandate(
                                state.orders.mandate.as_ref(),
                                &context.actor,
                                existing.content.price.total.ex_gst_cents,
                                existing.content.quantity,
                                &existing.content.material,
                                existing.content.evidence_level,
                                now_ms,
                            );
                            let mut result = order_detail_result(
                                format!(
                                    "Idempotent replay: order {} already recorded for key {:?} (status: {}).",
                                    existing.order,
                                    idempotency_key,
                                    existing.status.as_str()
                                ),
                                existing,
                            )?
                            .meta("idempotent_replay", true)
                            .meta("mandate_evaluation", serde_json::to_value(&eval)?);
                            if existing.status == OrderStatus::IntentRecorded {
                                if eval.covered {
                                    result = result.next(
                                        "Covered by active spending mandate. Run order.confirm to place this order.",
                                    );
                                } else {
                                    result = result.next(
                                        "Not covered by an autonomous spending mandate. Run handoff.request to ask an authorised person to confirm this order.",
                                    );
                                }
                            }
                            return Ok((Plan::new(result), None));
                        }
                        return Ok((
                            refused(
                                format!(
                                    "Idempotency key {idempotency_key:?} is already bound to order {existing_id} with different quote, delivery or evidence details."
                                ),
                                "Use a new unique idempotency key for a different order, or call order.get to inspect the existing order.",
                            ),
                            None,
                        ));
                    }
                }
                let Some(quote_content) = state.quotes.get(&quote) else {
                    return Err(Error::not_found("quote", &quote));
                };
                let status = quote_status(state, shop, quote_content, now_ms)?;
                if status != "valid" {
                    return Ok((
                        refused(
                            format!("Quote {quote} is {status} and cannot be ordered."),
                            "Run quote.request on the part's latest checked revision to obtain a fresh valid quote.",
                        ),
                        None,
                    ));
                }
                let revision = state
                    .revisions
                    .get(&quote_content.revision)
                    .ok_or_else(|| Error::not_found("revision", &quote_content.revision))?;
                let material = revision
                    .material
                    .clone()
                    .ok_or_else(|| Error::invalid("revision", "it does not declare a material"))?;
                let content = OrderIntentContent {
                    idempotency_key,
                    quote: quote.clone(),
                    part: revision.part.clone(),
                    revision: quote_content.revision.clone(),
                    shop: quote_content.shop.clone(),
                    profile_name: quote_content.profile_name.clone(),
                    material: material.clone(),
                    quantity: quote_content.price.quantity,
                    price: quote_content.price.clone(),
                    lead_time: quote_content.lead_time.clone(),
                    delivery,
                    evidence_level,
                };
                content.validate()?;
                let order = content.id()?;
                let eval = evaluate_mandate(
                    state.orders.mandate.as_ref(),
                    &context.actor,
                    content.price.total.ex_gst_cents,
                    content.quantity,
                    &material,
                    evidence_level,
                    now_ms,
                );
                let price_text = format_nzd(
                    content.price.total.ex_gst_cents,
                    content.price.total.incl_gst_cents,
                );
                let lead_text = content.lead_time.as_ref().map_or_else(
                    || "lead time not declared".to_owned(),
                    |lt| format!("{} business day(s)", lt.total_business_days),
                );
                let mut result = ToolResult::success(format!(
                    "Recorded order intent {order} for quote {quote}: {price_text}, {lead_text}."
                ))
                .meta("order", order.as_str())
                .meta("status", OrderStatus::IntentRecorded.as_str())
                .meta("idempotent_replay", false)
                .meta("mandate_evaluation", serde_json::to_value(&eval)?)
                .meta("record", serde_json::to_value(&content)?);
                if eval.covered {
                    result = result.next(
                        "Covered by active spending mandate. Run order.confirm to place this order.",
                    );
                } else {
                    result.findings.extend(eval.reasons.clone());
                    result = result.next(
                        "Manual confirmation required. Run handoff.request so an authorised person can review and confirm this order.",
                    );
                }
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::IntentRecorded {
                        order,
                        content: Box::new(content),
                    },
                });
                Ok((plan, None))
            }
            OrderCommand::Confirm { order } => {
                let record = state
                    .orders
                    .orders
                    .get(&order)
                    .ok_or_else(|| Error::not_found("order", &order))?;
                if let Some(confirmation) = &record.confirmation {
                    let result = order_detail_result(
                        format!("Order {order} is already confirmed."),
                        record,
                    )?
                    .meta("idempotent_replay", true)
                    .meta("confirmation", serde_json::to_value(confirmation)?)
                    .meta(
                        "via_mandate",
                        confirmation.via_mandate.as_ref().map(Digest::as_str),
                    )
                    .meta("committed_ship_at_ms", confirmation.committed_ship_at_ms)
                    .meta("price", serde_json::to_value(&record.content.price)?)
                    .meta(
                        "lead_time",
                        serde_json::to_value(
                            confirmation
                                .lead_time
                                .as_ref()
                                .or(record.content.lead_time.as_ref()),
                        )?,
                    );
                    return Ok((Plan::new(result), None));
                }
                if record.status != OrderStatus::IntentRecorded {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} is in status {} and cannot be confirmed.",
                                record.status.as_str()
                            ),
                            "Run order.get to inspect the current status of this order.",
                        ),
                        None,
                    ));
                }
                let Some(quote_content) = state.quotes.get(&record.content.quote) else {
                    return Err(Error::not_found("quote", &record.content.quote));
                };
                let qstatus = quote_status(state, shop, quote_content, now_ms)?;
                if qstatus != "valid" {
                    return Ok((
                        refused(
                            format!(
                                "Cannot confirm order {order}: bound quote {} is now {qstatus}.",
                                record.content.quote
                            ),
                            "Run quote.request on the latest revision and submit a new order.intent.",
                        ),
                        None,
                    ));
                }
                // Through the gateway (or as a customer), autonomous confirmation MUST be covered by a valid mandate.
                let via_mandate = if via_gateway || context.role != Role::Staff {
                    let eval = evaluate_mandate(
                        state.orders.mandate.as_ref(),
                        &context.actor,
                        record.content.price.total.ex_gst_cents,
                        record.content.quantity,
                        &record.content.material,
                        record.content.evidence_level,
                        now_ms,
                    );
                    if !eval.covered {
                        let mut refusal = ToolResult::refusal(
                            format!(
                                "Order {order} cannot be confirmed autonomously without a covering spending mandate."
                            ),
                            "Run handoff.request so an authorised person can review and confirm this order, or check mandate.get.",
                        )
                        .meta("order", order.as_str())
                        .meta("mandate_evaluation", serde_json::to_value(&eval)?);
                        refusal.findings = eval.reasons;
                        return Ok((Plan::new(refusal), None));
                    }
                    eval.mandate
                } else {
                    // Direct named-person confirmation via `lsh order confirm`.
                    None
                };
                let Some((shop_tenant, shop_state)) = shop else {
                    return Err(Error::invalid(
                        "shop",
                        "a valid quote must have a current shop",
                    ));
                };
                let book = self.price_book(shop_tenant, &quote_content.price_book)?;
                let lead_time = book
                    .lead_time
                    .as_ref()
                    .map(|schedule| {
                        // Lead-time promises are UTC ship dates, not sub-day deadlines.
                        // Compare days with the quote's original time of day so ordinary
                        // network latency does not invalidate a same-day confirmation.
                        let day_start = now_ms.max(quote_content.created_at_ms) / DAY_MS * DAY_MS;
                        let date_basis = day_start
                            .checked_add(quote_content.created_at_ms % DAY_MS)
                            .ok_or_else(|| Error::invalid("lead time", "date is out of range"))?;
                        estimate_lead_time(
                            schedule,
                            &record.content.material,
                            shop_state
                                .orders
                                .active_queue_micro_minutes(&record.content.profile_name),
                            record.content.price.machining_micro_minutes_per_part,
                            record.content.quantity,
                            record.service_tier(),
                            date_basis,
                        )
                    })
                    .transpose()?;
                if let (Some(original), Some(current)) = (&record.content.lead_time, &lead_time) {
                    if current.estimated_ship_at_ms > original.estimated_ship_at_ms {
                        let result = ToolResult::refusal(
                            format!("Cannot confirm order {order}: the estimated ship date is now later than the date accepted in the intent."),
                            "Request a fresh quote and record a new order.intent with a new idempotency key before confirming.",
                        )
                        .meta("order", order.as_str())
                        .meta("quoted_ship_at_ms", original.estimated_ship_at_ms)
                        .meta("current_lead_time", serde_json::to_value(current)?);
                        return Ok((Plan::new(result), None));
                    }
                }
                let committed_ship_at_ms = lead_time.as_ref().map(|lt| lt.estimated_ship_at_ms);
                let confirmation = OrderConfirmation {
                    confirmed_by: context.actor.clone(),
                    confirmed_at_ms: now_ms,
                    via_mandate: via_mandate.clone(),
                    committed_ship_at_ms,
                    lead_time: lead_time.clone(),
                };
                let price_text = format_nzd(
                    record.content.price.total.ex_gst_cents,
                    record.content.price.total.incl_gst_cents,
                );
                let result = ToolResult::success(format!(
                    "Confirmed order {order}: {price_text}, queued for {}.",
                    record.content.profile_name
                ))
                .meta("order", order.as_str())
                .meta("status", OrderStatus::Confirmed.as_str())
                .meta("idempotent_replay", false)
                .meta("confirmation", serde_json::to_value(&confirmation)?)
                .meta("via_mandate", via_mandate.as_ref().map(Digest::as_str))
                .meta("committed_ship_at_ms", committed_ship_at_ms)
                .meta("price", serde_json::to_value(&record.content.price)?)
                .meta("lead_time", serde_json::to_value(&lead_time)?)
                .next("Run order.get to track production milestones and dispatch tracking.");
                let (job_brief, draft_bytes) =
                    self.build_order_job_draft(context, state, shop, &order, record)?;
                let queue_entry = Self::queue_entry(
                    &context.tenant,
                    record,
                    now_ms,
                    committed_ship_at_ms,
                    job_brief,
                );
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::OrderConfirmed {
                        order,
                        via_mandate,
                        committed_ship_at_ms,
                        lead_time,
                        queue_entry: Some(Box::new(queue_entry.clone())),
                    },
                });
                Ok((
                    plan,
                    Some(ShopQueueSync::Add {
                        entry: Box::new(queue_entry),
                        draft_bytes,
                    }),
                ))
            }
            OrderCommand::Cancel { order, reason } => {
                statement("cancellation reason", &reason)?;
                let record = state
                    .orders
                    .orders
                    .get(&order)
                    .ok_or_else(|| Error::not_found("order", &order))?;
                if record.status == OrderStatus::Cancelled {
                    let result = order_detail_result(
                        format!("Order {order} is already cancelled."),
                        record,
                    )?
                    .meta("idempotent_replay", true);
                    return Ok((Plan::new(result), None));
                }
                if (via_gateway || context.role != Role::Staff)
                    && !record.status.customer_cancellable()
                {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} is already in status {} and cannot be cancelled by a customer.",
                                record.status.as_str()
                            ),
                            "Run handoff.request to ask shop staff about stopping or changing an order in production.",
                        ),
                        None,
                    ));
                }
                if matches!(
                    record.status,
                    OrderStatus::Dispatched | OrderStatus::Delivered
                ) {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} is {} and cannot be cancelled.",
                                record.status.as_str()
                            ),
                            "Run order.get to inspect shipment details.",
                        ),
                        None,
                    ));
                }
                let result = ToolResult::success(format!("Cancelled order {order}."))
                    .meta("order", order.as_str())
                    .meta("status", OrderStatus::Cancelled.as_str())
                    .meta("reason", reason.as_str());
                let sync = record
                    .status
                    .occupies_queue()
                    .then(|| ShopQueueSync::Update {
                        order: order.clone(),
                        status: OrderStatus::Cancelled,
                    });
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::OrderCancelled { order, reason },
                });
                Ok((plan, sync))
            }
            OrderCommand::Get { order } => {
                let record = state
                    .orders
                    .orders
                    .get(&order)
                    .ok_or_else(|| Error::not_found("order", &order))?;
                let price_text = format_nzd(
                    record.content.price.total.ex_gst_cents,
                    record.content.price.total.incl_gst_cents,
                );
                let result = order_detail_result(
                    format!(
                        "Order {order} is {}: {} x {} ({price_text}).",
                        record.status.as_str(),
                        record.content.quantity,
                        record.content.part
                    ),
                    record,
                )?;
                Ok((Plan::new(result), None))
            }
            OrderCommand::List {
                part,
                status,
                cursor,
            } => {
                let prefix = format!("order-v1:{}:", context.tenant);
                let after_seq = match cursor {
                    Some(cursor) => {
                        let Some(seq) = cursor
                            .strip_prefix(&prefix)
                            .and_then(|s| s.parse::<u64>().ok())
                            .filter(|&n| n <= state.seq)
                        else {
                            return Ok((refused(
                                "Invalid order list cursor for this tenant.",
                                "Use the cursor returned by order.list or omit it to fetch a fresh snapshot.",
                            ), None));
                        };
                        seq
                    }
                    None => 0,
                };
                let mut rows = Vec::new();
                for record in state.orders.orders.values() {
                    if let Some(p) = &part {
                        if &record.content.part != p {
                            continue;
                        }
                    }
                    if let Some(s) = status {
                        if record.status != s {
                            continue;
                        }
                    }
                    if record.updated_seq <= after_seq {
                        continue;
                    }
                    rows.push(order_summary_json(record)?);
                }
                let result = ToolResult::success(format!("Found {} order(s).", rows.len()))
                    .meta("orders", rows)
                    .meta("cursor", format!("{prefix}{}", state.seq))
                    .meta("as_of_ms", now_ms);
                Ok((Plan::new(result), None))
            }
            OrderCommand::Advance {
                order,
                status,
                note,
                job,
                release_result,
                carrier,
                tracking_number,
                evidence_artifacts,
                action_required,
            } => {
                if context.role != Role::Staff || via_gateway {
                    return Ok((
                        refused(
                            "Advancing order fulfillment is staff-only on the hub.",
                            "Ask shop staff to update fulfillment with lsh order advance.",
                        ),
                        None,
                    ));
                }
                let record = state
                    .orders
                    .orders
                    .get(&order)
                    .ok_or_else(|| Error::not_found("order", &order))?;
                if record.status == status
                    && record.fulfillment.last().is_some_and(|last| {
                        last.status == status
                            && last.note == note
                            && last.job == job
                            && last.release_result == release_result
                            && last.carrier == carrier
                            && last.tracking_number == tracking_number
                            && last.evidence_artifacts == evidence_artifacts
                            && last.action_required == action_required
                    })
                {
                    let result = order_detail_result(
                        format!("Order {order} is already {}.", status.as_str()),
                        record,
                    )?
                    .meta("idempotent_replay", true);
                    return Ok((Plan::new(result), None));
                }
                if !record.status.can_advance_to(status) {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} cannot transition from {} to {}.",
                                record.status.as_str(),
                                status.as_str()
                            ),
                            "Check the order's current status with lsh order show before advancing.",
                        ),
                        None,
                    ));
                }
                for digest in &evidence_artifacts {
                    if !state.artifacts.contains_key(digest) {
                        return Err(Error::not_found("evidence artifact", digest));
                    }
                }
                let event = OrderEvent::FulfillmentAdvanced {
                    order: order.clone(),
                    status,
                    note,
                    job,
                    release_result,
                    carrier: carrier.clone(),
                    tracking_number: tracking_number.clone(),
                    evidence_artifacts,
                    action_required,
                };
                crate::order::OrderState::check_limits(&event)?;
                let mut result = ToolResult::success(format!(
                    "Advanced order {order} from {} to {}.",
                    record.status.as_str(),
                    status.as_str()
                ))
                .meta("order", order.as_str())
                .meta("previous_status", record.status.as_str())
                .meta("status", status.as_str());
                if let Some(tracking) = tracking_number {
                    result = result.meta("tracking_number", tracking);
                }
                if let Some(carrier) = carrier {
                    result = result.meta("carrier", carrier);
                }
                let sync = Some(ShopQueueSync::Update { order, status });
                let plan = Plan::new(result).event(EventKind::Order { record: event });
                Ok((plan, sync))
            }
            OrderCommand::ShopQueue => {
                if context.role != Role::Staff {
                    return Ok((
                        refused(
                            "Reading the shop production queue is staff-only.",
                            "Ask shop staff to inspect the queue.",
                        ),
                        None,
                    ));
                }
                let active_entries: Vec<&ShopQueueEntry> = state
                    .orders
                    .queue_entries()
                    .filter(|e| e.status.occupies_queue())
                    .collect();
                let by_profile = state.orders.active_queue_by_profile();
                let result = ToolResult::success(format!(
                    "Shop queue has {} active order(s) across {} machine profile(s).",
                    active_entries.len(),
                    by_profile.len()
                ))
                .meta("active_count", active_entries.len())
                .meta(
                    "active_micro_minutes_by_profile",
                    serde_json::to_value(&by_profile)?,
                )
                .meta("entries", serde_json::to_value(&active_entries)?);
                Ok((Plan::new(result), None))
            }
            OrderCommand::JobDraft { order, customer } => {
                if context.role != Role::Staff || via_gateway {
                    return Ok((
                        refused(
                            "Reading a shop CAM job draft is restricted to authorised staff on the hub.",
                            "Ask shop staff to run lsh order job-draft <order> --customer <tenant> on the shop tenant.",
                        ),
                        None,
                    ));
                }
                let entry = match find_job_draft_entry(state, &order, customer.as_ref()) {
                    Ok(entry) => entry.ok_or_else(|| Error::not_found("queued order", &order))?,
                    Err(()) => {
                        return Ok((
                            refused(
                                format!(
                                    "Order {order} is queued for more than one customer tenant."
                                ),
                                "Supply --customer with the tenant shown by lsh order queue.",
                            ),
                            None,
                        ))
                    }
                };
                let Some(brief) = &entry.job_brief else {
                    return Ok((
                        refused(
                            format!("Order {order} has no auto-drafted CAM job brief."),
                            "Inspect the order in lsh order queue or create a job manually with lsh job draft.",
                        ),
                        None,
                    ));
                };
                let draft_json = match &brief.draft_artifact {
                    Some(digest) => {
                        let bytes = self.artifacts.get(&context.tenant, digest)?;
                        let mut draft: Draft = serde_json::from_slice(&bytes)?;
                        if entry.customer != context.tenant
                            && draft
                                .values
                                .get("revision")
                                .is_some_and(|rev| rev == brief.revision.as_str())
                        {
                            let part = shop_part_id(&entry.customer, &brief.revision)?;
                            let revision = state
                                .parts
                                .get(&part)
                                .and_then(|part| part.revisions.first())
                                .ok_or_else(|| Error::not_found("shop CAM snapshot", &part))?;
                            draft.values.insert("part".to_owned(), part.to_string());
                            draft
                                .values
                                .insert("revision".to_owned(), revision.to_string());
                        }
                        Some(serde_json::to_value(draft)?)
                    }
                    None => None,
                };
                let result = ToolResult::success(format!(
                    "Loaded auto-drafted CAM job brief {} for order {order} ({} x {} in {}, {} hole(s)).",
                    brief.suggested_job_id,
                    brief.quantity,
                    brief.part,
                    brief.material,
                    brief.hole_count
                ))
                .meta("order", order.as_str())
                .meta("customer", entry.customer.as_str())
                .meta("profile_name", entry.profile_name.as_str())
                .meta("job_brief", serde_json::to_value(brief)?)
                .meta("draft", draft_json);
                Ok((Plan::new(result), None))
            }
            OrderCommand::RequestHandoff { content } => {
                content.validate()?;
                if let Some(part) = &content.part {
                    if !state.parts.contains_key(part) {
                        return Err(Error::not_found("part", part));
                    }
                }
                if let Some(rev) = &content.revision {
                    if !state.revisions.contains_key(rev) {
                        return Err(Error::not_found("revision", rev));
                    }
                }
                if let Some(quote) = &content.quote {
                    if !state.quotes.contains_key(quote) {
                        return Err(Error::not_found("quote", quote));
                    }
                }
                if let Some(order) = &content.order {
                    if !state.orders.orders.contains_key(order) {
                        return Err(Error::not_found("order", order));
                    }
                }
                let handoff = content.id()?;
                if let Some(existing) = state.orders.handoffs.get(&handoff) {
                    let result =
                        ToolResult::success(format!("Handoff {handoff} is already recorded."))
                            .meta("handoff", handoff.as_str())
                            .meta("idempotent_replay", true)
                            .meta("record", serde_json::to_value(existing)?);
                    return Ok((Plan::new(result), None));
                }
                let result = ToolResult::success(format!(
                    "Recorded human handoff request {handoff} (topic: {}).",
                    content.topic
                ))
                .meta("handoff", handoff.as_str())
                .meta("idempotent_replay", false)
                .meta("record", serde_json::to_value(&content)?)
                .next("Wait for an authorised person to respond, or check handoff.list for resolution.");
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::HandoffRequested { handoff, content },
                });
                Ok((plan, None))
            }
            OrderCommand::ListHandoffs { open_only } => {
                let rows: Vec<_> = state
                    .orders
                    .handoffs
                    .values()
                    .filter(|h| !open_only || h.resolved_by.is_none())
                    .collect();
                let result = ToolResult::success(format!("Found {} handoff(s).", rows.len()))
                    .meta("handoffs", serde_json::to_value(&rows)?);
                Ok((Plan::new(result), None))
            }
            OrderCommand::ResolveHandoff {
                handoff,
                resolution,
            } => {
                if context.role != Role::Staff || via_gateway {
                    return Ok((
                        refused(
                            "Resolving a handoff is restricted to authorised staff on the hub.",
                            "Ask staff to resolve it with lsh order resolve-handoff.",
                        ),
                        None,
                    ));
                }
                statement("handoff resolution", &resolution)?;
                let record = state
                    .orders
                    .handoffs
                    .get(&handoff)
                    .ok_or_else(|| Error::not_found("handoff", &handoff))?;
                if record.resolved_by.is_some() {
                    return Ok((
                        refused(
                            format!("Handoff {handoff} is already resolved."),
                            "List open handoffs with lsh order handoffs --open-only.",
                        ),
                        None,
                    ));
                }
                let result = ToolResult::success(format!("Resolved handoff {handoff}."))
                    .meta("handoff", handoff.as_str())
                    .meta("resolution", resolution.as_str());
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::HandoffResolved {
                        handoff,
                        resolution,
                    },
                });
                Ok((plan, None))
            }
        }
    }
}
