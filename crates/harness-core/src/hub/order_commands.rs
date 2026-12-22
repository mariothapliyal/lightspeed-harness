use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::ops::Bound;

use serde_json::json;

use super::person_keys::{Given, Try};
use super::requirement_check::Verdict;
use super::shop_commands::{quote_standing, slipped};
use super::shop_index::{KeptCustomer, ShopQueueCache};
use super::{Context, Hub, InspectionReport, Plan, Role};
use crate::error::{Error, Result};
use crate::event::{EventKind, TenantLock};
use crate::geometry::Feature;
use crate::ids::{ActorId, Digest, JobId, PartId, TenantId};
use crate::job::editor::{Draft, DraftItem, DRAFT_FORMAT, NEW_JOB_VALUES};
use crate::job::StockShape;
use crate::order::{
    nzd, validate_idempotency_key, EvidenceLevel, MandateAsk, OrderCommand, OrderConfirmation,
    OrderEvent, OrderIntentContent, OrderMandateContent, OrderRecord, OrderStatus, OrderedAnswer,
    OrderedRequirement, Overrun, ShopJobBrief, ShopQueueEntry,
};
use crate::requirement::{RequirementContent, RequirementKind, Source};
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::shop::{
    ends_along, required_reach, LeadTimeEstimate, LeadTimeSchedule, MachineProfile, PartShape,
    PriceBook, ServiceTier,
};
use crate::state::{statement, TenantState};

type ShopRef<'a> = Option<(&'a TenantId, &'a TenantState)>;

pub(super) struct ReconciledShopQueue {
    pub(super) state: TenantState,
    /// Customers whose log could not be read.
    unread: BTreeSet<TenantId>,
    /// Customers with an open request or an order to confirm. All of them
    /// after a sweep, which a staff read of the shop makes.
    needs_person: Vec<TenantId>,
}

#[derive(Clone, Copy)]
pub(crate) enum QueueCamImport {
    Open,
    Skip,
    Requested,
}

impl QueueCamImport {
    pub(super) fn includes(self, status: OrderStatus) -> bool {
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

/// What the tenant's mandate is asked about a recorded order.
fn ask<'a>(actor: &'a ActorId, record: &'a OrderRecord) -> MandateAsk<'a> {
    MandateAsk {
        actor,
        total: record.content.price.total,
        quantity: record.content.quantity,
        material: &record.content.material,
        evidence_level: record.content.evidence_level,
        order: Some(&record.order),
    }
}

fn already_ordered(quote: &Digest, ordered: &OrderRecord) -> Plan {
    let result = ToolResult::refusal(
        format!(
            "Quote {quote} is already ordered: order {} is {}.",
            ordered.order,
            ordered.status.as_str()
        ),
        if ordered.confirmation.is_some() {
            "Run order.get to follow that order. To buy the same parts again on purpose, send repeat: true with a new idempotency key."
        } else {
            "Confirm or cancel that order. To buy the same parts twice on purpose, send repeat: true with a new idempotency key."
        },
    )
    .meta("order", ordered.order.as_str())
    .meta("status", ordered.status.as_str());
    Plan::new(result)
}

/// Said of a mandate that limits each order and nothing else.
fn no_total(content: &OrderMandateContent, limit: &str) -> Option<String> {
    content.max_total_ex_gst_cents.is_none().then(|| {
        let open = match content.max_open_orders {
            Some(open) => format!("with at most {open} open at once"),
            None => "any number of them".to_owned(),
        };
        format!("This mandate has no total: an agent may confirm orders of up to {limit} each, {open}. Staff can limit the total with max_total_ex_gst_cents and total_period_days.")
    })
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
        "without_evidence": record.without_evidence(),
    }))
}

/// What a customer who asked for evidence is told was sent with the parts, and
/// what was not. Nothing before they are dispatched.
fn evidence_sent(state: &TenantState, record: &OrderRecord) -> Vec<String> {
    let sent = matches!(
        record.status,
        OrderStatus::Dispatched | OrderStatus::Delivered
    );
    if !sent || record.content.evidence_level == EvidenceLevel::FinishedPartOnly {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let files: Vec<String> = record
        .evidence_files()
        .map(|(update, file)| {
            let name = state
                .artifacts
                .get(file)
                .and_then(|info| info.name.as_deref())
                .unwrap_or("a file with no name");
            format!("{name} ({file}, at {})", update.status.as_str())
        })
        .collect();
    if !files.is_empty() {
        lines.push(format!(
            "Evidence sent: {}. Read a file with artifact.get.",
            super::bounded_list(&files, "; ", "file(s)")
        ));
    }
    if record.content.evidence_level == EvidenceLevel::FullTraceability {
        if let Some(result) = record.release_result() {
            lines.push(format!("Made with released job result {result}."));
        }
    }
    let missing = record.missing_evidence();
    if !missing.is_empty() {
        lines.push(format!(
            "Dispatched without the {} evidence it was ordered with. Missing: {}.{}",
            record.content.evidence_level.as_str(),
            missing.join(", and "),
            record
                .without_evidence()
                .map(|reason| format!(" The shop's reason: {reason}"))
                .unwrap_or_default()
        ));
    }
    lines
}

fn order_detail_result(
    state: &TenantState,
    summary: String,
    record: &OrderRecord,
) -> Result<ToolResult> {
    let mut result = ToolResult::success(summary)
        .meta("order", record.order.as_str())
        .meta("status", record.status.as_str())
        .meta("updated_at_ms", record.updated_at_ms)
        .meta("record", serde_json::to_value(record)?);
    result.findings.extend(evidence_sent(state, record));
    if record.status == OrderStatus::OnHold {
        if let Some(action) = record
            .fulfillment
            .last()
            .and_then(|u| u.action_required.as_deref())
        {
            result.findings.push(format!("Order is on hold: {action}"));
            result = result.next(
                "Answer the shop's hold note with handoff.request. Only shop staff can cancel an order on hold; ask for that the same way.",
            );
        }
    }
    Ok(result)
}

/// Adds the orders that are past their promised date to an answer, if any are.
fn name_overruns(
    result: &mut ToolResult,
    schedule: Option<&LeadTimeSchedule>,
    overruns: Vec<Overrun>,
) {
    let Some(schedule) = schedule.filter(|_| !overruns.is_empty()) else {
        return;
    };
    let late: Vec<String> = overruns
        .iter()
        .map(|late| {
            format!(
                "{} of {} (promised {}, now {})",
                late.order,
                late.customer,
                schedule.day(late.promised_ship_at_ms),
                schedule.day(late.expected_ship_at_ms)
            )
        })
        .collect();
    result.findings.push(format!(
        "{} standard order(s) no longer fit the date they were promised, because expedite orders went ahead of them: {}. No promise was changed: tell the customer, or make room.",
        late.len(),
        super::bounded_list(&late, "; ", "order(s)")
    ));
    result
        .metadata
        .insert("overruns".to_owned(), json!(overruns));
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

/// A length as the job editor takes it, to a micrometre.
fn draft_mm(mm: f64) -> String {
    // Adding zero turns a negative zero into a plain one.
    format!("{:.3}", (mm * 1000.0).round() / 1000.0 + 0.0)
}

fn hole_words(hole: &Feature) -> String {
    let [x, y, z] = hole.axis_origin_mm;
    format!(
        "Hole {} ({:.3} mm across, {:.3} mm deep, at X {}, Y {}, Z {})",
        hole.id,
        hole.diameter_mm,
        hole.length_mm,
        draft_mm(x),
        draft_mm(y),
        draft_mm(z)
    )
}

/// Why a hole cannot be drilled from above in the drafted setup, if it cannot.
fn not_drilled_from_above(hole: &Feature) -> Option<&'static str> {
    if hole.axis_direction[2].abs() < 0.99 {
        return Some("does not run along Z, so it needs another setup.");
    }
    match ends_along(hole, [0.0, 0.0, 1.0]) {
        Some([_, true]) => None,
        Some([_, false]) => Some("opens on the underside, so it needs another setup."),
        None => Some("was inspected before the side it opens on was recorded; inspect the part again and draw it by hand."),
    }
}

/// The shop's own part for an ordered revision. Orders of it with other
/// requirements get other parts, so neither order's stand in for the other's.
fn shop_part_id(
    customer: &TenantId,
    source: &Digest,
    requirements: Option<&Digest>,
) -> Result<PartId> {
    let set = requirements
        .map(|set| format!("/{set}"))
        .unwrap_or_default();
    PartId::parse(
        Digest::of(format!("order-cam-part/{customer}/{source}{set}").as_bytes()).as_str(),
    )
}

fn shop_revision(
    customer: &TenantId,
    source: &Digest,
    requirements: Option<&Digest>,
    state: &TenantState,
) -> Result<RevisionContent> {
    let mut content = state
        .revisions
        .get(source)
        .ok_or_else(|| Error::not_found("ordered revision", source))?
        .clone();
    content.part = shop_part_id(customer, source, requirements)?;
    content.parent = None;
    Ok(content)
}

/// The revision that the part of a confirmed order became in the shop.
fn revision_in_shop(
    customer: &TenantId,
    record: &OrderRecord,
    state: &TenantState,
) -> Result<Digest> {
    let requirements = state
        .orders
        .queue_intents
        .get(&record.order)
        .and_then(|intent| intent.job_brief.as_ref())
        .map(ShopJobBrief::requirement_set)
        .transpose()?
        .flatten();
    shop_revision(
        customer,
        &record.content.revision,
        requirements.as_ref(),
        state,
    )?
    .id()
}

impl Hub {
    fn plan_order_cam_import(
        &self,
        shop_state: &TenantState,
        plan: &mut Plan,
        customer: &TenantId,
        source: &Digest,
        ordered: &ShopJobBrief,
        customer_state: &TenantState,
    ) -> Result<()> {
        let set = ordered.requirement_set()?;
        let content = shop_revision(customer, source, set.as_ref(), customer_state)?;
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
        let part = content.part.clone();
        plan.kinds
            .push(EventKind::RevisionCreated { revision, content });
        // The customer's staff confirmed these for the customer. In the shop they
        // start unconfirmed, so the release gate waits for a person here to
        // take each one on.
        for ordered in &ordered.requirements {
            let content = RequirementContent {
                part: part.clone(),
                feature: ordered.feature.clone(),
                requirement: ordered.kind.clone(),
                source: Source::Stated {
                    by: ordered.confirmed_by.clone(),
                    text: format!(
                        "Requirement {} of {customer}/{source_part}, confirmed by {}: {}",
                        ordered.requirement, ordered.confirmed_by, ordered.said
                    ),
                },
            };
            plan.kinds.push(EventKind::RequirementAdded {
                requirement: content.id()?,
                content,
            });
        }
        Ok(())
    }

    /// The part's requirements and answered questions, for the shop.
    fn ordered_requirements(
        &self,
        context: &Context,
        state: &TenantState,
        record: &OrderRecord,
    ) -> Result<(Vec<OrderedRequirement>, Vec<OrderedAnswer>)> {
        let part = &record.content.part;
        let mut requirements = Vec::new();
        if state.requirements_of(part).next().is_some() {
            let check = self.requirements_check(context, state, &record.content.revision)?;
            for outcome in check.outcomes {
                let Some(confirmed_by) = outcome.record.confirmed_by else {
                    continue;
                };
                requirements.push(OrderedRequirement {
                    requirement: outcome.requirement,
                    checked: outcome.met == Verdict::Met,
                    said: match &outcome.record.content.source {
                        Source::Artifact { excerpt, .. } => excerpt.clone(),
                        Source::Stated { text, .. } => text.clone(),
                    },
                    kind: outcome.record.content.requirement,
                    feature: outcome.record.feature,
                    confirmed_by,
                });
            }
        }
        let answers = state
            .questions
            .values()
            .filter(|question| &question.content.part == part)
            .filter_map(|question| {
                Some(OrderedAnswer {
                    question: question.content.text.clone(),
                    answer: question.answer.as_ref()?.text.clone(),
                })
            })
            .collect();
        Ok((requirements, answers))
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
        let Ok(inspect_ev) = state.passed_inspection(&record.content.revision) else {
            return Ok((None, None));
        };
        // Mesh inspections omit holes and thin sections; never auto-draft CAM from a mesh.
        if inspect_ev
            .inputs
            .first()
            .and_then(|d| state.artifacts.get(d))
            .is_some_and(|a| super::shop_commands::is_mesh_media_type(&a.media_type))
        {
            return Ok((None, None));
        }
        // A report that cannot be read stops the confirmation: without it the
        // order would reach the shop with none of the part's requirements.
        let report: InspectionReport = self.read_record(&context.tenant, &inspect_ev.report)?;
        let shape = PartShape::from_report(&report.primary)?;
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
        let (requirements, answers) = self.ordered_requirements(context, state, record)?;
        let job_key = Digest::of(format!("{}/{order}", context.tenant).as_bytes());
        let suggested_job_id = JobId::parse(&format!("order-{}", job_key.short()))?;

        let mut values: BTreeMap<String, String> = NEW_JOB_VALUES
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        values.insert("job_id".to_owned(), suggested_job_id.as_str().to_owned());
        values.insert("machine".to_owned(), record.content.profile_name.clone());
        // The draft's holes are where the model has them, so the stock is
        // placed round the model: its lower corner less the allowance.
        if let Some(measured) = &report.primary.measurements {
            for (key, low) in ["corner_x", "corner_y", "corner_z"]
                .into_iter()
                .zip(measured.bbox_min_mm)
            {
                values.insert(key.to_owned(), draft_mm(low - allowance));
            }
        }
        let blank = shop_state.jobs.stock.iter().find(|(_, blank)| {
            blank.spec.material == record.content.material
                && matches!(&blank.spec.shape, StockShape::Box { size_mm }
                    if size_mm.iter().zip(stock_mm).all(|(have, want)| (have.get() - want).abs() <= 0.01))
        });
        if let Some((id, _)) = blank {
            values.insert("stock".to_owned(), id.as_str().to_owned());
        }
        let mut brief = ShopJobBrief {
            suggested_job_id: suggested_job_id.clone(),
            part: record.content.part.clone(),
            revision: record.content.revision.clone(),
            material: record.content.material.clone(),
            quantity: record.content.quantity,
            setup_id: setup_id.clone(),
            stock_um: stock_mm.map(mm_to_um),
            part_bbox_um: shape.bbox_mm.map(mm_to_um),
            hole_count: shape.holes.len() as u32,
            min_hole_diameter_um: shape.holes.iter().map(|h| mm_to_um(h.diameter_mm)).min(),
            max_hole_reach_um: shape
                .holes
                .iter()
                .map(|h| mm_to_um(required_reach(h, &shape.holes)))
                .max(),
            thin_section_count: shape.thin_sections.len() as u32,
            draft_artifact: None,
            another_setup: Vec::new(),
            requirements,
            answers,
        };
        let (part, revision) = if shop_tenant == &context.tenant {
            (record.content.part.clone(), record.content.revision.clone())
        } else {
            let snapshot = shop_revision(
                &context.tenant,
                &record.content.revision,
                brief.requirement_set()?.as_ref(),
                state,
            )?;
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

        // Group the holes a tool can drill from above by (diameter_0.01mm,
        // bottom_z_0.01mm) into native `job::editor` 2-column `["X", "Y"]` drill
        // operations, bounded by MAX_DRAFT_ROWS. The rest are named, not drafted.
        type HoleGroupMap = BTreeMap<(i64, i64), (f64, Vec<Vec<String>>)>;
        let mut hole_groups: HoleGroupMap = BTreeMap::new();
        for hole in &shape.holes {
            if let Some(why) = not_drilled_from_above(hole) {
                brief
                    .another_setup
                    .push(format!("{} {why}", hole_words(hole)));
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
                    draft_mm(hole.axis_origin_mm[0]),
                    draft_mm(hole.axis_origin_mm[1]),
                ]);
            } else {
                brief.another_setup.push(format!(
                    "{} is past the {} holes one operation holds; add it by hand.",
                    hole_words(hole),
                    crate::job::editor::MAX_DRAFT_ROWS
                ));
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
            op_values.insert("bottom_z".to_owned(), draft_mm(z_bottom));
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

        brief.draft_artifact = Some(draft_digest);
        Ok((Some(brief), Some((file_name, draft_bytes))))
    }

    /// The draft of an order that is already confirmed. One customer's report
    /// that cannot be read any more must not stop the shop's queue, so its
    /// order is then queued without a draft.
    fn rebuilt_order_job_draft(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        record: &OrderRecord,
    ) -> Result<OrderJobDraft> {
        match self.build_order_job_draft(context, state, shop, &record.order, record) {
            Err(Error::Io(error)) => Err(Error::Io(error)),
            drafted => Ok(drafted.unwrap_or_default()),
        }
    }

    /// An amount ex GST with incl GST alongside, at the shop's rate. Without a
    /// shop's price book the rate is not known, and it says so.
    fn with_gst(&self, shop: ShopRef<'_>, ex_gst_cents: u64) -> Result<String> {
        Ok(match self.gst_basis_points(shop)? {
            Some(rate) => crate::sourcing::ex_incl_text(ex_gst_cents, rate),
            None => format!(
                "{} ex GST (GST rate not declared)",
                crate::sourcing::dollars_text(ex_gst_cents)
            ),
        })
    }

    fn gst_basis_points(&self, shop: ShopRef<'_>) -> Result<Option<u32>> {
        let Some((tenant, state)) = shop else {
            return Ok(None);
        };
        state
            .price_book
            .as_ref()
            .map(|digest| Ok(self.price_book(tenant, digest)?.gst_basis_points))
            .transpose()
    }

    /// What has been spent under the tenant's mandates and what is left.
    fn spending(
        &self,
        state: &TenantState,
        shop: ShopRef<'_>,
        content: &OrderMandateContent,
        now_ms: u64,
    ) -> Result<serde_json::Value> {
        let spent = state.orders.mandate_spend(None, now_ms);
        let rate = self.gst_basis_points(shop)?;
        let remaining = content.max_total_ex_gst_cents.map(|limit| {
            let left = limit.saturating_sub(u64::try_from(spent.ex_gst_cents).unwrap_or(0));
            json!({
                "ex_gst_cents": left,
                "incl_gst_cents": rate.and_then(|rate| crate::sourcing::incl_gst(left, rate)),
            })
        });
        Ok(json!({
            "period_days": content.total_period_days,
            "spent": spent,
            "remaining": remaining,
            "open_orders": spent.open_orders,
            "open_orders_left": content
                .max_open_orders
                .map(|limit| limit.saturating_sub(spent.open_orders)),
        }))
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
        let mut result = self.signing(|given| {
            self.try_order_command(context, command.clone(), via_gateway, given)
        })?;
        if result.ok {
            match &command {
                OrderCommand::ShopQueue | OrderCommand::ShopInbox => {
                    let shop = self.shop.as_ref().unwrap_or(&context.tenant);
                    if shop == &context.tenant {
                        let (schedule, overruns) = self.overruns(shop)?;
                        name_overruns(&mut result, schedule.as_ref(), overruns);
                    }
                }
                OrderCommand::Confirm { order } => {
                    let everyone = context.role == Role::Staff && !via_gateway;
                    self.name_overtaken(&context.tenant, order, everyone, &mut result);
                }
                _ => {}
            }
        }
        Ok(result)
    }

    /// The shop's standard orders that expedite orders have pushed past their
    /// promised dates, and the schedule they are counted by.
    fn overruns(&self, shop: &TenantId) -> Result<(Option<LeadTimeSchedule>, Vec<Overrun>)> {
        let state = self.state(shop)?;
        let Some(book) = &state.price_book else {
            return Ok((None, Vec::new()));
        };
        let Some(schedule) = self.price_book(shop, book)?.lead_time else {
            return Ok((None, Vec::new()));
        };
        let overruns = state.orders.overruns(&schedule, |entry| {
            entry.lead_time.clone().or_else(|| {
                let customer = self.state(&entry.customer).ok()?;
                let record = customer.orders.orders.get(&entry.order)?;
                record.confirmation.as_ref()?.lead_time.clone()
            })
        })?;
        Ok((Some(schedule), overruns))
    }

    /// Names, on the confirmation of an expedite order, the standard orders it
    /// leaves past their promised dates: every customer's for staff at the
    /// hub, and only its own for a customer. The order is confirmed by now, so
    /// nothing here may turn that into a failure.
    fn name_overtaken(
        &self,
        customer: &TenantId,
        order: &Digest,
        everyone: bool,
        result: &mut ToolResult,
    ) {
        if result.metadata.get("idempotent_replay") != Some(&json!(false)) {
            return;
        }
        let shop = self.shop.as_ref().unwrap_or(customer);
        let found = self.state(shop).and_then(|state| {
            let Some(confirmed) = state
                .orders
                .queue_entry(customer, order)
                .filter(|entry| entry.service_tier == ServiceTier::Expedite)
            else {
                return Ok((None, Vec::new()));
            };
            let (schedule, mut overruns) = self.overruns(shop)?;
            overruns.retain(|late| {
                late.profile_name == confirmed.profile_name
                    && late.queued_at_ms < confirmed.queued_at_ms
                    && (everyone || &late.customer == customer)
            });
            Ok((schedule, overruns))
        });
        match found {
            Ok((schedule, overruns)) => name_overruns(result, schedule.as_ref(), overruns),
            Err(_) => result.findings.push(
                "The order is confirmed, but whether the standard orders behind it still fit their dates could not be worked out. Read lsh order queue in the shop."
                    .to_owned(),
            ),
        }
    }

    fn try_order_command(
        &self,
        context: &Context,
        command: OrderCommand,
        via_gateway: bool,
        given: Option<&Given>,
    ) -> Result<Try> {
        let sync_order = match &command {
            OrderCommand::Confirm { order }
            | OrderCommand::Cancel { order, .. }
            | OrderCommand::Advance { order, .. } => Some(order.clone()),
            _ => None,
        };
        let confirms = matches!(command, OrderCommand::Confirm { .. });
        let local_shop_read = context.role == Role::Staff
            && !via_gateway
            && matches!(
                command,
                OrderCommand::ShopQueue | OrderCommand::ShopInbox | OrderCommand::JobDraft { .. }
            );
        let Some(shop) = self
            .shop
            .as_ref()
            .or(local_shop_read.then_some(&context.tenant))
        else {
            return self
                .run_planned(context, super::Command::Order(command), via_gateway)
                .map(Try::Done);
        };
        if !(sync_order.is_some() || local_shop_read && shop == &context.tenant) {
            return self
                .run_planned(context, super::Command::Order(command), via_gateway)
                .map(Try::Done);
        }

        let (customer_lock, shop_lock) = self.lock_pair(&context.tenant, shop)?;
        let shop_writer = shop_lock.as_ref().unwrap_or(&customer_lock);
        let at_ms = given.map_or_else(|| self.clock.now_ms(), |given| given.at_ms);
        let cam_import = if matches!(command, OrderCommand::JobDraft { .. }) {
            QueueCamImport::Skip
        } else {
            QueueCamImport::Open
        };
        let mut shop_snapshot = self.reconcile_shop_queue(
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
                        && !shop_snapshot.state.parts.contains_key(&shop_part_id(
                            &entry.customer,
                            &brief.revision,
                            brief.requirement_set()?.as_ref(),
                        )?)
                    {
                        shop_snapshot = self.reconcile_shop_queue(
                            shop,
                            Some((&entry.customer, order)),
                            Some((shop_writer, at_ms, QueueCamImport::Requested)),
                        )?;
                    }
                }
            }
        }
        if matches!(command, OrderCommand::ShopInbox) {
            return self.shop_inbox(shop, &shop_snapshot, at_ms).map(Try::Done);
        }
        let customer_slot = self.slot(&context.tenant)?;
        let result = {
            let mut cached = Self::lock(&customer_slot)?;
            let state = self.loaded(&mut cached, &context.tenant)?;
            if !shop_snapshot.unread.is_empty()
                && matches!(&command, OrderCommand::Confirm { order }
                    if state.orders.orders.get(order).is_some_and(|record|
                        record.status == OrderStatus::IntentRecorded))
            {
                return Ok(Try::Done(ToolResult::refusal(
                    "Order cannot be confirmed because the shop backlog could not be verified.",
                    "Have shop staff restore access to the order records, then retry order.confirm.",
                )));
            }
            if shop == &context.tenant {
                let plan = self.plan(
                    context,
                    state,
                    Some((shop, &shop_snapshot.state)),
                    super::Command::Order(command),
                    at_ms,
                    via_gateway,
                )?;
                return if plan.kinds.is_empty() {
                    Ok(Try::Done(plan.result))
                } else {
                    self.commit_plan(&mut cached, context, &customer_lock, at_ms, plan, given)
                };
            }
            if via_gateway
                && context.role == Role::Staff
                && state.products.sourcing.is_declared(&context.actor)
            {
                return Ok(Try::Done(Self::gateway_approver_refusal(
                    &context.tenant,
                    &context.actor,
                )));
            }
            let (plan, queue_sync) = self.plan_order_with_sync(
                context,
                state,
                Some((shop, &shop_snapshot.state)),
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
                // Noted even if a person must sign first: one note too many costs one visit.
                if confirms {
                    ShopQueueCache::expect(self.log.root(), shop, &context.tenant)?;
                }
                match self.commit_plan(&mut cached, context, &customer_lock, at_ms, plan, given)? {
                    Try::Done(result) => result,
                    ask @ Try::Ask(_) => return Ok(ask),
                }
            }
        };
        if let Some(order) = sync_order.as_ref().filter(|_| result.ok) {
            self.reconcile_shop_queue(
                shop,
                Some((&context.tenant, order)),
                Some((shop_writer, at_ms, QueueCamImport::Open)),
            )
            .map_err(|error| Error::ShopQueueProjection(Box::new(error)))?;
        }
        Ok(Try::Done(result))
    }

    /// What waits for a person, across every customer, oldest first. Called
    /// after a sweep, holding the shop's lock.
    fn shop_inbox(
        &self,
        shop: &TenantId,
        swept: &ReconciledShopQueue,
        now_ms: u64,
    ) -> Result<ToolResult> {
        let shop_state = &swept.state;
        let mut requests = Vec::new();
        let mut orders = Vec::new();
        let mut stale = 0_u32;
        let mut unread = swept.unread.clone();
        for customer in &swept.needs_person {
            // The sweep does not read a log whose newest entry is unchanged, so
            // damage in one can show up only here. The others still wait.
            let Ok(state) = self.state(customer) else {
                unread.insert(customer.clone());
                continue;
            };
            for request in state.orders.handoffs.values() {
                if request.resolved_by.is_none() {
                    requests.push((
                        request.created_at_ms,
                        json!({
                            "customer": customer,
                            "handoff": request.handoff,
                            "topic": request.content.topic,
                            "summary": request.content.summary,
                            "part": request.content.part,
                            "order": request.content.order,
                            "created_by": request.created_by,
                            "created_at_ms": request.created_at_ms,
                        }),
                    ));
                }
            }
            for order in state.orders.orders.values() {
                if order.status != OrderStatus::IntentRecorded || &order.content.shop != shop {
                    continue;
                }
                let shop_ref = Some((shop, shop_state));
                let Some(quote) = state.quotes.get(&order.content.quote) else {
                    continue;
                };
                if !quote_standing(&state, shop_ref, quote, now_ms)?.is_valid() {
                    stale += 1;
                    continue;
                }
                let behind = self
                    .lead_time_now(&state, shop_ref, quote, now_ms)?
                    .and_then(|now| slipped(quote, &now));
                orders.push((
                    order.created_at_ms,
                    json!({
                        "customer": customer,
                        "order": order.order,
                        "part": order.content.part,
                        "quantity": order.content.quantity,
                        "total": order.content.price.total,
                        "evidence_level": order.content.evidence_level,
                        "quote_expires_at_ms": quote.expires_at_ms,
                        "orderable": behind.is_none(),
                        "created_by": order.created_by,
                        "created_at_ms": order.created_at_ms,
                    }),
                ));
            }
        }
        let in_order = |mut rows: Vec<(u64, serde_json::Value)>| {
            rows.sort_by_key(|(at_ms, _)| *at_ms);
            rows.into_iter().map(|(_, row)| row).collect::<Vec<_>>()
        };
        let mut result = ToolResult::success(format!(
            "{} request(s) and {} order(s) wait for a person.",
            requests.len(),
            orders.len()
        ));
        if !unread.is_empty() {
            let names: Vec<String> = unread.iter().map(TenantId::to_string).collect();
            result.findings.push(format!(
                "The log of {} could not be read, so what waits there is missing here. Run lsh verify in each tenant named.",
                super::bounded_list(&names, ", ", "customer(s)")
            ));
        }
        if stale > 0 {
            result.findings.push(format!(
                "{stale} more order(s) wait on a quote that is void or expired. They cannot be confirmed; the customer needs a fresh quote."
            ));
        }
        if !requests.is_empty() || !orders.is_empty() {
            result = result.next(
                "In the customer's tenant, confirm an order with order.confirm and close a request with handoff.resolve.",
            );
        }
        Ok(result
            .meta("requests", in_order(requests))
            .meta("orders", in_order(orders))
            .meta("as_of_ms", now_ms))
    }

    /// Project the latest customer order states while holding the shop lock,
    /// which also serializes customer order changes against this shop.
    ///
    /// A customer whose log has not changed since its orders were last kept
    /// (see [`ShopQueueCache`]), and whose orders the queue already shows, is
    /// not read again. Between sweeps, one with nothing for the queue is not
    /// visited at all.
    pub(super) fn reconcile_shop_queue(
        &self,
        shop: &TenantId,
        target: Option<(&TenantId, &Digest)>,
        publish: Option<(&TenantLock, u64, QueueCamImport)>,
    ) -> Result<ReconciledShopQueue> {
        let mut state = self.state(shop)?;
        let mut unread = BTreeSet::new();
        let mut plan = Plan::new(ToolResult::success(""));
        let actor = ActorId::parse("shop-queue-reconciler")?;
        let mut kept = ShopQueueCache::load(self.log.root(), shop);
        let customers = match target {
            Some((tenant, _)) => vec![tenant.clone()],
            None if publish.is_some() || kept.needs_sweep() => {
                let tenants = self.log.tenants()?;
                kept.sweep(self.log.root(), shop, &tenants);
                tenants
            }
            None => kept.to_visit(shop, &state.orders),
        };
        for tenant in &customers {
            if target.is_none() {
                let unchanged = kept.customer(tenant).is_some_and(|customer| {
                    self.log
                        .committed_head(tenant)
                        .is_ok_and(|head| customer.is_at(head.as_ref()))
                        && customer.is_shown_in(tenant, &state.orders)
                        && customer.has_nothing_to_import(
                            tenant,
                            &state,
                            publish.map(|(_, _, import)| import),
                        )
                });
                if unchanged {
                    continue;
                }
            }
            let context = Context {
                tenant: tenant.clone(),
                actor: actor.clone(),
                role: Role::Staff,
                run: None,
            };
            let slot = self.slot(tenant)?;
            let mut cached = Self::lock(&slot)?;
            let loaded = self.loaded(&mut cached, tenant).map(|_| ());
            let customer = match loaded.and_then(|()| {
                cached
                    .as_ref()
                    .ok_or_else(|| Error::not_found("tenant", tenant))
            }) {
                Ok(entry) => {
                    let read = KeptCustomer::of(
                        shop,
                        entry.state.seq,
                        entry.head_digest.clone(),
                        &entry.state,
                        |record| revision_in_shop(tenant, record, &entry.state).ok(),
                    );
                    kept.keep(tenant, read);
                    &entry.state
                }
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
                    kept.could_not_read(tenant);
                    unread.insert(tenant.clone());
                    continue;
                }
                Err(error) => return Err(error),
            };
            let bound = target.map_or(Bound::Unbounded, |(_, order)| Bound::Included(order));
            for (_, record) in customer.orders.orders.range::<Digest, _>((bound, bound)) {
                let Some(confirmation) = record
                    .confirmation
                    .as_ref()
                    .filter(|_| &record.content.shop == shop)
                else {
                    continue;
                };
                if let Some(entry) = state.orders.queue_entry(tenant, &record.order) {
                    let imports = tenant != shop
                        && publish.is_some_and(|(_, _, import)| import.includes(record.status));
                    if let Some(brief) = entry
                        .job_brief
                        .as_ref()
                        .filter(|brief| imports && brief.draft_artifact.is_some())
                    {
                        self.plan_order_cam_import(
                            &state,
                            &mut plan,
                            tenant,
                            &record.content.revision,
                            brief,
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
                                    let (_, draft) = self.rebuilt_order_job_draft(
                                        &context,
                                        customer,
                                        Some((shop, &state)),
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
                                    &state,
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
                        self.rebuilt_order_job_draft(
                            &context,
                            customer,
                            Some((shop, &state)),
                            record,
                        )?
                    } else {
                        (None, None)
                    };
                    if let Some((name, bytes)) = draft {
                        plan.add_artifact(&state, bytes, "application/json", &name);
                    }
                    Self::queue_entry(
                        tenant,
                        record,
                        confirmation.confirmed_at_ms,
                        confirmation.committed_ship_at_ms,
                        confirmation.lead_time.clone(),
                        brief,
                    )
                };
                entry.status = record.status;
                entry.updated_at_ms = record.updated_at_ms;
                let imports = tenant != shop
                    && publish.is_some_and(|(_, _, import)| import.includes(record.status));
                if let Some(brief) = entry
                    .job_brief
                    .as_ref()
                    .filter(|brief| imports && brief.draft_artifact.is_some())
                {
                    self.plan_order_cam_import(
                        &state,
                        &mut plan,
                        tenant,
                        &record.content.revision,
                        brief,
                        customer,
                    )?;
                }
                plan.kinds.push(EventKind::Order {
                    record: OrderEvent::ShopQueueAdded {
                        entry: Box::new(entry),
                    },
                });
            }
        }
        let needs_person = kept.need_a_person();
        if plan.kinds.is_empty() {
            kept.arrived(&customers, &state.orders);
            kept.store(self.log.root(), shop);
            return Ok(ReconciledShopQueue {
                state,
                unread,
                needs_person,
            });
        }
        let Some((writer, at_ms, _)) = publish else {
            for kind in &plan.kinds {
                if let EventKind::Order { record } = kind {
                    state.orders.apply(record, &actor, 0, state.seq)?;
                }
            }
            kept.store(self.log.root(), shop);
            return Ok(ReconciledShopQueue {
                state,
                unread,
                needs_person,
            });
        };
        let slot = self.slot(shop)?;
        let mut cached = Self::lock(&slot)?;
        let context = Context {
            tenant: shop.clone(),
            actor,
            role: Role::Staff,
            run: None,
        };
        if let Try::Ask(_) = self.commit_plan(&mut cached, &context, writer, at_ms, plan, None)? {
            // The queue is kept under the hub's own name, which signs nothing.
            return Err(Error::invalid(
                "shop queue",
                format!(
                    "cannot be written as {}, which is a person who signs",
                    context.actor
                ),
            ));
        }
        let state = self.loaded(&mut cached, shop)?.clone();
        kept.arrived(&customers, &state.orders);
        kept.store(self.log.root(), shop);
        Ok(ReconciledShopQueue {
            state,
            unread,
            needs_person,
        })
    }

    fn queue_entry(
        tenant: &TenantId,
        record: &OrderRecord,
        now_ms: u64,
        committed_ship_at_ms: Option<u64>,
        lead_time: Option<LeadTimeEstimate>,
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
            lead_time,
            evidence_level: Some(record.content.evidence_level),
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
                                record: OrderEvent::ShopQueueAdded { entry },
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
                let limit = self.with_gst(shop, content.max_order_ex_gst_cents)?;
                let autonomous = content.active && content.max_order_ex_gst_cents > 0;
                let summary = if autonomous {
                    format!(
                        "Declared spending mandate {mandate}: autonomous confirmation up to {limit} an order."
                    )
                } else {
                    format!(
                        "Declared spending mandate {mandate}: manual person confirmation required for every order."
                    )
                };
                let mut result = ToolResult::success(summary)
                    .meta("mandate", mandate.as_str())
                    .meta("record", serde_json::to_value(&content)?);
                if autonomous {
                    result.findings.extend(no_total(&content, &limit));
                }
                let plan = Plan::new(result).event(EventKind::Order {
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
                        let limit =
                            self.with_gst(shop, record.content.max_order_ex_gst_cents)?;
                        let summary = if active_now {
                            format!(
                                "Active spending mandate {} allows autonomous confirmation up to {limit} an order.",
                                record.mandate.short(),
                            )
                        } else {
                            "Manual confirmation required: autonomous confirmation is disabled, expired, or set to 0 cents ex GST.".to_owned()
                        };
                        let mut result = ToolResult::success(summary)
                            .meta("autonomous_enabled", active_now)
                            .meta("expired", expired)
                            .meta("mandate", record.mandate.as_str())
                            .meta("record", serde_json::to_value(record)?)
                            .meta("spending", self.spending(state, shop, &record.content, now_ms)?);
                        if active_now {
                            result.findings.extend(no_total(&record.content, &limit));
                        }
                        result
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
                repeat,
            } => {
                validate_idempotency_key(&idempotency_key)?;
                delivery.validate()?;
                // Idempotent retry check first!
                if let Some(existing_id) = state.orders.idempotency_keys.get(&idempotency_key) {
                    if let Some(existing) = state.orders.orders.get(existing_id) {
                        if existing.content.quote == quote
                            && existing.content.delivery == delivery
                            && existing.content.evidence_level == evidence_level
                            && existing.content.repeat == repeat
                        {
                            let eval = state
                                .orders
                                .evaluate_mandate(&ask(&context.actor, existing), now_ms);
                            let mut result = order_detail_result(
                                state,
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
                // A placed order is named first: its quote may be void by now, and a
                // client told only that would buy the same parts on a fresh one.
                let ordered = state
                    .orders
                    .order_of_quote(&quote, None)
                    .filter(|_| !repeat);
                if let Some(placed) = ordered.filter(|order| order.confirmation.is_some()) {
                    return Ok((already_ordered(&quote, placed), None));
                }
                let standing = quote_standing(state, shop, quote_content, now_ms)?;
                if !standing.is_valid() {
                    return Ok((
                        refused(
                            format!(
                                "Quote {quote} cannot be ordered. It is {}.",
                                standing.text()
                            ),
                            "Run quote.request on the part's latest checked revision to obtain a fresh valid quote.",
                        ),
                        None,
                    ));
                }
                if let Some(now) = self.lead_time_now(state, shop, quote_content, now_ms)? {
                    if let Some(slipped) = slipped(quote_content, &now) {
                        let result = ToolResult::refusal(
                            format!("Quote {quote} cannot be ordered. {slipped}"),
                            "Run quote.request for a fresh quote with today's working days, and order that.",
                        )
                        .meta("current_lead_time", serde_json::to_value(now)?);
                        return Ok((Plan::new(result), None));
                    }
                }
                if let Some(waiting) = ordered {
                    return Ok((already_ordered(&quote, waiting), None));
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
                    repeat,
                };
                content.validate()?;
                let order = content.id()?;
                let eval = state.orders.evaluate_mandate(
                    &MandateAsk {
                        actor: &context.actor,
                        total: content.price.total,
                        quantity: content.quantity,
                        material: &material,
                        evidence_level,
                        order: None,
                    },
                    now_ms,
                );
                let price_text = nzd(
                    content.price.total.ex_gst_cents,
                    content.price.total.incl_gst_cents,
                );
                let lead_text = content.lead_time.as_ref().map_or_else(
                    || "lead time not declared".to_owned(),
                    |lt| {
                        format!(
                            "{} working day(s) from confirmation",
                            lt.total_business_days
                        )
                    },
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
                        state,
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
                let standing = quote_standing(state, shop, quote_content, now_ms)?;
                if !standing.is_valid() {
                    return Ok((
                        refused(
                            format!(
                                "Cannot confirm order {order}. Its quote {} is now {}.",
                                record.content.quote,
                                standing.text()
                            ),
                            "Run quote.request on the latest revision and submit a new order.intent.",
                        ),
                        None,
                    ));
                }
                // Two intents on one quote can be older than the rule on repeats.
                if let Some(ordered) = state
                    .orders
                    .order_of_quote(&record.content.quote, Some(&order))
                    .filter(|other| other.confirmation.is_some() && !record.content.repeat)
                {
                    return Ok((already_ordered(&record.content.quote, ordered), None));
                }
                // Through the gateway (or as a customer), autonomous confirmation MUST be covered by a valid mandate.
                let via_mandate = if via_gateway || context.role != Role::Staff {
                    let eval = state
                        .orders
                        .evaluate_mandate(&ask(&context.actor, record), now_ms);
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
                let lead_time = self.lead_time_now(state, shop, quote_content, now_ms)?;
                if let Some(now) = &lead_time {
                    if let Some(slipped) = slipped(quote_content, now) {
                        let result = ToolResult::refusal(
                            format!("Cannot confirm order {order}. {slipped}"),
                            "Request a fresh quote and record a new order.intent with a new idempotency key before confirming.",
                        )
                        .meta("order", order.as_str())
                        .meta(
                            "quoted_business_days",
                            quote_content
                                .lead_time
                                .as_ref()
                                .map(|quoted| quoted.total_business_days),
                        )
                        .meta("current_lead_time", serde_json::to_value(now)?);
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
                let price_text = nzd(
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
                    lead_time.clone(),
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
                        state,
                        format!("Order {order} is already cancelled."),
                        record,
                    )?
                    .meta("idempotent_replay", true);
                    return Ok((Plan::new(result), None));
                }
                if (via_gateway || context.role != Role::Staff)
                    && (!record.status.customer_cancellable() || record.production_started())
                {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} is {}{} and cannot be cancelled by a customer.",
                                record.status.as_str(),
                                if record.production_started() {
                                    ", its production has started,"
                                } else {
                                    ""
                                }
                            ),
                            "Run handoff.request to ask shop staff about stopping or changing an order in production.",
                        ),
                        None,
                    ));
                }
                if matches!(
                    record.status,
                    OrderStatus::InProduction | OrderStatus::QualityCheck
                ) {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} is {} and cannot be cancelled while the shop works on it.",
                                record.status.as_str()
                            ),
                            "Put it on hold with lsh order advance --status on_hold first, then cancel it.",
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
                let price_text = nzd(
                    record.content.price.total.ex_gst_cents,
                    record.content.price.total.incl_gst_cents,
                );
                let result = order_detail_result(
                    state,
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
                let after_seq = match &cursor {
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
                // Orders that changed since the cursor and do not have the status
                // asked for now: a caller that polls one status learns they left it.
                let mut elsewhere = Vec::new();
                let since_cursor = cursor.is_some();
                for record in state.orders.orders.values() {
                    if let Some(p) = &part {
                        if &record.content.part != p {
                            continue;
                        }
                    }
                    if record.updated_seq <= after_seq {
                        continue;
                    }
                    if status.is_none_or(|wanted| record.status == wanted) {
                        rows.push(order_summary_json(record)?);
                    } else if since_cursor {
                        elsewhere.push(order_summary_json(record)?);
                    }
                }
                let mut result = ToolResult::success(format!("Found {} order(s).", rows.len()));
                if !elsewhere.is_empty() {
                    result.findings.push(format!(
                        "{} other order(s) changed since the cursor and do not have this status now; see changed_elsewhere.",
                        elsewhere.len()
                    ));
                }
                let result = result
                    .meta("orders", rows)
                    .meta("changed_elsewhere", elsewhere)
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
                without_evidence,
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
                            && last.without_evidence == without_evidence
                    })
                {
                    let result = order_detail_result(
                        state,
                        format!("Order {order} is already {}.", status.as_str()),
                        record,
                    )?
                    .meta("idempotent_replay", true);
                    return Ok((Plan::new(result), None));
                }
                if status == OrderStatus::Cancelled {
                    return Ok((
                        refused(
                            format!("Order {order} is not cancelled by advancing it."),
                            "Run lsh order cancel with a --reason, so the customer sees who cancelled it and why.",
                        ),
                        None,
                    ));
                }
                if status == OrderStatus::Scheduled && record.production_started() {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} was held after its production started, so it cannot go back to scheduled."
                            ),
                            "Send it on to in_production or quality_check, or cancel it with a reason.",
                        ),
                        None,
                    ));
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
                let made = record
                    .fulfillment
                    .iter()
                    .any(|update| update.status == OrderStatus::InProduction);
                if status == OrderStatus::QualityCheck && !made {
                    return Ok((
                        refused(
                            format!("Order {order} was never in production, so there is nothing to check."),
                            "Advance it to in_production when its parts are being made.",
                        ),
                        None,
                    ));
                }
                let ordered = state.revisions.get(&record.content.revision);
                for digest in &evidence_artifacts {
                    if !state.artifacts.contains_key(digest) {
                        return Err(Error::not_found("evidence artifact", digest));
                    }
                    if let Some((role, _)) = ordered.and_then(|revision| {
                        revision.artifacts.iter().find(|(_, file)| *file == digest)
                    }) {
                        return Ok((
                            refused(
                                format!(
                                    "File {digest} is the {role} file the customer ordered from. It says nothing about the parts that were made."
                                ),
                                "Record the report of the finished parts with lsh add-artifact, and name that file with --evidence.",
                            ),
                            None,
                        ));
                    }
                }
                if let Some(result) = &release_result {
                    let made = shop
                        .map(|(tenant, shop)| {
                            let revision = if tenant == &context.tenant {
                                record.content.revision.clone()
                            } else {
                                revision_in_shop(&context.tenant, record, state)?
                            };
                            Ok::<_, Error>(
                                shop.jobs.releases_of(result).next().is_some()
                                    && shop
                                        .jobs
                                        .results
                                        .get(result)
                                        .is_some_and(|found| found.content.revision == revision),
                            )
                        })
                        .transpose()?;
                    if made != Some(true) {
                        return Ok((
                            refused(
                                format!(
                                    "Result {result} is not a released result, in the shop, of a job for the part that order {order} is for."
                                ),
                                "Name the result whose program made these parts. lsh order job-draft gives the shop's part and revision, and lsh job export releases a result.",
                            ),
                            None,
                        ));
                    }
                }
                let level = record.content.evidence_level;
                let missing = if status == OrderStatus::Dispatched {
                    level.missing(
                        !evidence_artifacts.is_empty()
                            || record.evidence_files().next().is_some(),
                        release_result.is_some() || record.release_result().is_some(),
                    )
                } else {
                    Vec::new()
                };
                if !missing.is_empty() && without_evidence.is_none() {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} was ordered with {} evidence. It still needs {}.",
                                level.as_str(),
                                missing.join(", and ")
                            ),
                            "Record it with --evidence or --release-result, or say why it is missing with --without-evidence. The customer sees the reason.",
                        ),
                        None,
                    ));
                }
                if missing.is_empty() && without_evidence.is_some() {
                    return Ok((
                        refused(
                            format!("Order {order} owes no evidence at this step, so there is nothing to explain."),
                            "Leave out --without-evidence. It is for dispatching an order without the evidence it asked for.",
                        ),
                        None,
                    ));
                }
                let left_out = without_evidence.is_some();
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
                    without_evidence,
                };
                crate::order::OrderState::check_limits(&event)?;
                let mut result = ToolResult::success(format!(
                    "Advanced order {order} from {} to {}{}.",
                    record.status.as_str(),
                    status.as_str(),
                    if left_out {
                        ", without the evidence the customer asked for"
                    } else {
                        ""
                    }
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
            // Answered in `run_order_command` for staff at the hub, who alone may.
            OrderCommand::ShopInbox => Ok((
                refused(
                    "Reading what waits for a person across customers is for shop staff on the hub.",
                    "Ask shop staff to run lsh order inbox on the shop tenant.",
                ),
                None,
            )),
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
                            let part = shop_part_id(
                                &entry.customer,
                                &brief.revision,
                                brief.requirement_set()?.as_ref(),
                            )?;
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
                let mut result = ToolResult::success(format!(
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
                .meta("evidence_level", serde_json::to_value(entry.evidence_level)?)
                .meta("job_brief", serde_json::to_value(brief)?)
                .meta("draft", draft_json);
                result.findings = brief.another_setup.clone();
                result
                    .findings
                    .extend(brief.requirements.iter().map(|ordered| {
                        format!(
                            "The customer requires {}{}{}.",
                            ordered.kind.describe(),
                            ordered
                                .feature
                                .as_deref()
                                .map(|feature| format!(" on {feature}"))
                                .unwrap_or_default(),
                            match (ordered.checked, &ordered.kind) {
                                (false, _) => ", which was not checked and not priced",
                                (true, RequirementKind::Dimension { .. }) => {
                                    ". The model is drawn inside it; holding the tolerance was not priced"
                                }
                                (true, _) => "",
                            }
                        )
                    }));
                if !brief.requirements.is_empty() && entry.customer != context.tenant {
                    result = result.next(
                        "Confirm each requirement on the shop's part with confirm_requirement when the job meets it; the release gate waits for them.",
                    );
                }
                Ok((Plan::new(result), None))
            }
            OrderCommand::RequestHandoff { mut content } => {
                content.again = None;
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
                // A request asked before and since resolved is asked again, as a
                // new one; one still open is not asked twice.
                let mut handoff = content.id()?;
                while state
                    .orders
                    .handoffs
                    .get(&handoff)
                    .is_some_and(|earlier| earlier.resolved_by.is_some())
                {
                    content.again = Some(content.again.unwrap_or(1).saturating_add(1));
                    handoff = content.id()?;
                }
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
