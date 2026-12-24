use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use super::design_commands::ShopRef;
use super::{Context, Hub, Plan, STEP_MEDIA_TYPE};
use crate::canonical;
use crate::design::{
    DesignRequestDecision, DesignRequestStatus, PreflightInput, ProposalContent, ProposalInput,
    ProposalRecord, SourceTree,
};
use crate::error::{Error, Result};
use crate::event::{Event, EventKind};
use crate::ids::{ActorId, Digest, PartId, TenantId};
use crate::order::{HandoffContent, OrderEvent};
use crate::product::{Item, ProductEvent};
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::state::{statement, TenantState};
use crate::verification::VerificationEvent;

const PAGE_SIZE: usize = 100;

fn stale(part: &PartId, base: &Digest, current: Option<&Digest>) -> Plan {
    let label = current.map_or_else(|| "none".to_owned(), ToString::to_string);
    Plan::new(
        ToolResult::refusal(
            format!("Refused: stale base revision for part {part}: expected {base}, current revision is {label}."),
            "Open the current revision and reconcile the proposed edits. Nothing was changed.",
        )
        .meta("committed", false)
        .meta("stale", true)
        .meta("part", part.as_str())
        .meta("base_revision", base.as_str())
        .meta("current_revision", json!(current)),
    )
}

fn quote_delta(base: &Map<String, Value>, proposed: &Value) -> Map<String, Value> {
    base.iter()
        .filter_map(|(tier, estimate)| {
            let before = &estimate["price"]["total"];
            let after = &proposed[tier]["price"]["total"];
            let difference = |key: &str| after[key].as_i64()?.checked_sub(before[key].as_i64()?);
            Some((
                tier.clone(),
                json!({
                    "currency": "NZD",
                    "ex_gst_cents": difference("ex_gst_cents")?,
                    "incl_gst_cents": difference("incl_gst_cents")?,
                }),
            ))
        })
        .collect()
}

impl Hub {
    pub(super) fn plan_design_propose(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        input: ProposalInput,
        now_ms: u64,
    ) -> Result<Plan> {
        let ProposalInput {
            part,
            source,
            base,
            rationale,
            predictions,
            request_id,
        } = input;
        let current = state
            .parts
            .get(&part)
            .and_then(|part| part.revisions.last());
        if current != Some(&base) {
            return Ok(stale(&part, &base, current));
        }
        statement("proposal rationale", &rationale)?;
        if let Some(request_id) = &request_id {
            state.check_request_base(request_id, &part, Some(&base))?;
        }
        let base_revision = state
            .revisions
            .get(&base)
            .ok_or_else(|| Error::not_found("base revision", &base))?;
        let mut rebuilt = None;
        let check = self.plan_design_preflight(
            state,
            shop,
            PreflightInput {
                files: source.files,
                entry: source.entry,
                base: base.clone(),
                parameters: BTreeMap::new(),
                output: None,
                material: None,
                quantity: None,
                predictions: predictions.clone(),
            },
            now_ms,
            Some(&mut rebuilt),
        )?;
        let Some(rebuilt) = rebuilt else {
            return Ok(check);
        };
        let mut checked = check.result;
        let outputs = checked
            .metadata
            .get("outputs")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                Error::invalid("design proposal", "the hub did not report rebuilt outputs")
            })?;
        let valid = outputs.values().all(|body| body["geometry_valid"] == true);
        let predictions_verified = outputs.values().all(|body| {
            body["prediction_findings"]
                .as_array()
                .is_some_and(Vec::is_empty)
        });
        if !valid || !predictions_verified {
            let mut refusal = ToolResult::refusal(
                if !valid {
                    "Refused: the proposed design has invalid or unmeasured geometry."
                } else {
                    "Refused: proposed design predictions disagree with the hub's measurements or could not be verified."
                },
                "Review the hub findings and correct the design or predictions. Nothing was changed.",
            );
            refusal.findings = checked.findings;
            refusal.metadata = checked.metadata;
            return Ok(Plan::new(
                refusal.meta("predictions_verified", predictions_verified),
            ));
        }

        let mut base_estimates = Map::new();
        let mut base_measurements = Value::Null;
        let mut base_dfm_findings = Value::Null;
        if let (Some((shop_tenant, shop_state)), Some(geometry)) =
            (shop, base_revision.artifacts.get("geometry"))
        {
            let bytes = self.stored_report(context, state, geometry)?;
            let info = state
                .artifacts
                .get(geometry)
                .ok_or_else(|| Error::not_found("base geometry", geometry))?;
            let outcome = self.preflight_step_geometry(
                shop_tenant,
                shop_state,
                &bytes,
                &info.media_type,
                base_revision.material.as_deref(),
                base_revision.quantity.unwrap_or(1),
                base_revision.units.get("geometry").copied(),
                now_ms,
            )?;
            base_measurements = json!(outcome.report.measurements);
            if outcome.geometry_valid && !outcome.profile_checks.is_empty() {
                base_dfm_findings = json!(outcome.findings);
            }
            base_estimates = outcome.estimates;
        }
        let primary = outputs
            .get(&rebuilt.primary)
            .ok_or_else(|| Error::not_found("rebuilt design output", &rebuilt.primary))?;
        let delta = quote_delta(&base_estimates, &primary["estimates"]);
        checked = checked
            .meta("quote_delta", json!(delta))
            .meta("base_estimates", json!(base_estimates))
            .meta("base_measurements", base_measurements)
            .meta("base_dfm_findings", base_dfm_findings)
            .meta("predictions_verified", true);
        if delta.is_empty() {
            checked.findings.push(
                "No comparable quote estimate is available for the base and proposal.".to_owned(),
            );
        }

        let mut plan = Plan::new(checked);
        let files = rebuilt
            .files
            .into_iter()
            .map(|(name, bytes)| {
                let digest = plan.add_artifact(state, bytes, "text/plain", &name);
                (name, digest)
            })
            .collect();
        let tree = canonical::to_bytes(&SourceTree {
            entry: rebuilt.entry,
            files,
        })?;
        let source = plan.add_artifact(state, tree, "application/json", "design-source.json");
        let geometry = plan.add_artifact(
            state,
            rebuilt.geometry,
            STEP_MEDIA_TYPE,
            &format!("{}.step", rebuilt.primary),
        );
        let mut report = json!({
            "part": part,
            "base": base,
            "rationale": rationale,
            "source": source,
            "geometry": geometry,
            "predictions": predictions,
            "verification": plan.result.metadata,
            "findings": plan.result.findings,
        });
        if let Some(request_id) = &request_id {
            report["request_id"] = json!(request_id);
        }
        let report = canonical::to_bytes(&report)?;
        let report = plan.add_artifact(
            state,
            report,
            "application/json",
            "design-verification.json",
        );
        let revision = RevisionContent {
            part: part.clone(),
            parent: Some(base.clone()),
            artifacts: BTreeMap::from([
                ("geometry".to_owned(), geometry),
                ("design_source".to_owned(), source),
                ("design_verification".to_owned(), report.clone()),
            ]),
            material: base_revision.material.clone(),
            quantity: base_revision.quantity,
            units: BTreeMap::new(),
        };
        let proposal = revision.id()?;
        plan.result.summary = format!("Recorded design proposal {proposal} for part {part}. The current revision is unchanged.");
        plan.result.next_actions = vec![
            "Ask a named person to review the findings and adopt or decline the proposal."
                .to_owned(),
        ];
        plan.result.artifacts.push(report.clone());
        plan.result = plan
            .result
            .meta("committed", true)
            .meta("proposal", proposal.as_str())
            .meta("revision", proposal.as_str())
            .meta("current_revision", base.as_str())
            .meta("verification", report.as_str());
        if let Some(request_id) = &request_id {
            plan.result = plan.result.meta("request_id", request_id.as_str());
        }
        Ok(plan.event(EventKind::DesignProposed {
            proposal,
            content: ProposalContent {
                revision,
                output: rebuilt.primary,
                rationale,
                request_id,
            },
        }))
    }

    pub(super) fn plan_design_adopt(
        &self,
        context: &Context,
        state: &TenantState,
        proposal: Digest,
    ) -> Result<Plan> {
        state
            .products
            .sourcing
            .require_approver(&context.actor, "adopt a design proposal")?;
        let record = state.pending_proposal(&proposal)?;
        let revision = &record.content.revision;
        let base = revision
            .parent
            .as_ref()
            .ok_or_else(|| Error::invalid("design proposal", "missing base revision"))?;
        let current = state
            .parts
            .get(&revision.part)
            .and_then(|part| part.revisions.last());
        if current != Some(base) {
            return Ok(stale(&revision.part, base, current));
        }
        for artifact in revision.artifacts.values() {
            self.artifacts.verify(&context.tenant, artifact)?;
        }
        let plan = Plan::new(
            ToolResult::success(format!(
                "Adopted design proposal {proposal} as the current revision of {}.",
                revision.part
            ))
            .meta("proposal", proposal.as_str())
            .meta("part", revision.part.as_str())
            .meta("current_revision", proposal.as_str()),
        )
        .event(EventKind::DesignAdopted {
            proposal: proposal.clone(),
        });
        Ok(close_linked_request(
            plan,
            state,
            record,
            proposal,
            DesignRequestDecision::Resolved,
            None,
        ))
    }

    pub(super) fn plan_design_decline(
        &self,
        state: &TenantState,
        proposal: Digest,
        reason: Option<String>,
    ) -> Result<Plan> {
        let record = state.pending_proposal(&proposal)?;
        let plan = Plan::new(
            ToolResult::success(format!(
                "Declined design proposal {proposal}. The current revision is unchanged."
            ))
            .meta("proposal", proposal.as_str())
            .meta("part", record.content.revision.part.as_str()),
        )
        .event(EventKind::DesignDeclined {
            proposal: proposal.clone(),
            reason: reason.clone(),
        });
        Ok(close_linked_request(
            plan,
            state,
            record,
            proposal,
            DesignRequestDecision::Dismissed,
            reason,
        ))
    }

    pub(super) fn plan_design_changes_cursor(
        &self,
        context: &Context,
        state: &TenantState,
        design_changes: &DesignChangeIndex,
        part: Option<&PartId>,
        cursor: Option<&str>,
    ) -> Result<Plan> {
        let prefix = format!(
            "design-v1:{}:{}:",
            context.tenant,
            part.map_or("", PartId::as_str)
        );
        let after_seq = match cursor {
            None => 0,
            Some(cursor) => cursor
                .strip_prefix(&prefix)
                .and_then(|seq| seq.parse().ok())
                .ok_or_else(|| Error::invalid(
                    "design change cursor",
                    "it does not match this tenant and part filter; use the returned next_cursor with the same filter, or start at after_seq 0",
                ))?,
        };
        let mut page = self.plan_design_changes(state, design_changes, part, after_seq)?;
        if let Some(seq) = page.result.metadata.get("next_seq").and_then(Value::as_u64) {
            page.result = page.result.meta("next_cursor", format!("{prefix}{seq}"));
        }
        Ok(page)
    }

    pub(super) fn plan_design_changes(
        &self,
        state: &TenantState,
        design_changes: &DesignChangeIndex,
        part: Option<&PartId>,
        after_seq: u64,
    ) -> Result<Plan> {
        if after_seq > state.seq {
            return Err(Error::invalid(
                "design changes cursor",
                "it is ahead of the tenant log",
            ));
        }
        let (changes, next_seq, has_more) = design_changes.page(state.seq, part, after_seq);
        Ok(Plan::new(
            ToolResult::success(format!("Read {} design change(s).", changes.len()))
                .meta("changes", json!(changes))
                .meta("next_seq", next_seq)
                .meta("has_more", has_more),
        ))
    }
}

fn close_linked_request(
    mut plan: Plan,
    state: &TenantState,
    record: &ProposalRecord,
    proposal: Digest,
    status: DesignRequestDecision,
    note: Option<String>,
) -> Plan {
    if let Some(request_id) = &record.content.request_id {
        if state
            .design_requests
            .get(request_id)
            .is_some_and(|request| request.status == DesignRequestStatus::Open)
        {
            plan.result = plan.result.meta("request_id", request_id.as_str());
            return plan.event(EventKind::DesignRequestClosed {
                request_id: request_id.clone(),
                status,
                note,
                proposal: Some(proposal),
            });
        }
    }
    plan
}

#[derive(Clone, Debug)]
pub(super) struct DesignChangeEntry {
    seq: u64,
    at_ms: u64,
    tenant: TenantId,
    actor: ActorId,
    kind: &'static str,
    event: EventKind,
}

impl DesignChangeEntry {
    fn to_json(&self) -> Value {
        json!({
            "seq": self.seq,
            "at_ms": self.at_ms,
            "tenant": self.tenant,
            "actor": self.actor,
            "kind": self.kind,
            "event": self.event,
        })
    }
}

/// Incremental in-memory index of design-relevant events in ascending `seq` order.
#[derive(Default)]
pub(super) struct DesignChangeIndex {
    entries: Vec<DesignChangeEntry>,
    by_part: BTreeMap<PartId, Vec<usize>>,
    parts: RevisionParts,
}

/// Pending design change entries staged during `Hub::commit_plan` before
/// `append_all_locked` succeeds.
#[derive(Default)]
pub(super) struct StagedDesignChanges {
    entries: Vec<(DesignChangeEntry, BTreeSet<PartId>)>,
    parts: BTreeMap<Digest, BTreeSet<PartId>>,
}

impl DesignChangeIndex {
    /// Classifies `event` against the point-in-time `state` right after `state.apply(event)`
    /// and appends it to the index if design-relevant.
    pub(super) fn record(&mut self, state: &TenantState, event: &Event) {
        let mut lookup = PartsLookup::Mutable(&mut self.parts);
        if let Some((kind, affected_parts)) =
            classify_design_change(state, &event.body.kind, &mut lookup)
        {
            let entry = DesignChangeEntry {
                seq: event.body.seq,
                at_ms: event.body.at_ms,
                tenant: event.body.tenant.clone(),
                actor: event.body.actor.clone(),
                kind,
                event: event.body.kind.clone(),
            };
            self.push_entry(entry, affected_parts);
        }
    }

    /// Classifies a trial event against `state` right after `trial.apply_entry` without
    /// mutating `self`, staging any resulting entry and cached revision parts for commit.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage_entry(
        &self,
        state: &TenantState,
        tenant: &TenantId,
        actor: &ActorId,
        at_ms: u64,
        seq: u64,
        event_kind: &EventKind,
        staged: &mut StagedDesignChanges,
    ) {
        let mut lookup = PartsLookup::Staged {
            base: &self.parts,
            pending: &mut staged.parts,
        };
        if let Some((kind, affected_parts)) = classify_design_change(state, event_kind, &mut lookup)
        {
            let entry = DesignChangeEntry {
                seq,
                at_ms,
                tenant: tenant.clone(),
                actor: actor.clone(),
                kind,
                event: event_kind.clone(),
            };
            staged.entries.push((entry, affected_parts));
        }
    }

    /// Appends previously staged entries after the log write succeeds.
    pub(super) fn commit_staged(&mut self, staged: StagedDesignChanges) {
        self.parts.0.extend(staged.parts);
        for (entry, affected_parts) in staged.entries {
            self.push_entry(entry, affected_parts);
        }
    }

    fn push_entry(&mut self, entry: DesignChangeEntry, affected_parts: BTreeSet<PartId>) {
        let idx = self.entries.len();
        self.entries.push(entry);
        for part in affected_parts {
            self.by_part.entry(part).or_default().push(idx);
        }
    }

    pub(super) fn page(
        &self,
        state_seq: u64,
        part: Option<&PartId>,
        after_seq: u64,
    ) -> (Vec<Value>, u64, bool) {
        if after_seq >= state_seq {
            return (Vec::new(), after_seq, false);
        }
        let mut changes = Vec::new();
        let mut last_seq = after_seq;
        match part {
            None => {
                let start = self.entries.partition_point(|e| e.seq <= after_seq);
                for entry in self.entries.get(start..).into_iter().flatten() {
                    if entry.seq > state_seq {
                        break;
                    }
                    last_seq = entry.seq;
                    changes.push(entry.to_json());
                    if changes.len() == PAGE_SIZE {
                        break;
                    }
                }
            }
            Some(part) => {
                if let Some(indices) = self.by_part.get(part) {
                    let start = indices.partition_point(|&idx| {
                        self.entries.get(idx).is_some_and(|e| e.seq <= after_seq)
                    });
                    for &idx in indices.get(start..).into_iter().flatten() {
                        let Some(entry) = self.entries.get(idx) else {
                            continue;
                        };
                        if entry.seq > state_seq {
                            break;
                        }
                        last_seq = entry.seq;
                        changes.push(entry.to_json());
                        if changes.len() == PAGE_SIZE {
                            break;
                        }
                    }
                }
            }
        }
        let next_seq = if changes.len() == PAGE_SIZE {
            last_seq
        } else {
            state_seq
        };
        (changes, next_seq, next_seq < state_seq)
    }
}

fn classify_design_change(
    state: &TenantState,
    event: &EventKind,
    parts: &mut PartsLookup<'_>,
) -> Option<(&'static str, BTreeSet<PartId>)> {
    match event {
        EventKind::RevisionCreated { content, .. } => {
            Some(("revision", BTreeSet::from([content.part.clone()])))
        }
        EventKind::DesignProposed { content, .. } => {
            Some(("proposal", BTreeSet::from([content.revision.part.clone()])))
        }
        EventKind::DesignRequestCreated { content, .. } => {
            Some(("design_request", BTreeSet::from([content.part.clone()])))
        }
        EventKind::DesignRequestClosed { request_id, .. } => {
            state.design_requests.get(request_id).map(|request| {
                (
                    "design_request_resolved",
                    BTreeSet::from([request.content.part.clone()]),
                )
            })
        }
        EventKind::DesignAdopted { proposal } | EventKind::DesignDeclined { proposal, .. } => {
            state.design_proposals.get(proposal).map(|p| {
                let kind = if matches!(event, EventKind::DesignAdopted { .. }) {
                    "adoption"
                } else {
                    "decline"
                };
                (kind, BTreeSet::from([p.content.revision.part.clone()]))
            })
        }
        EventKind::Order {
            record: OrderEvent::HandoffRequested { content, .. },
        } => Some(("design_request", handoff_parts(state, content))),
        EventKind::Order {
            record: OrderEvent::HandoffResolved { handoff, .. },
        } => state
            .orders
            .handoffs
            .get(handoff)
            .map(|h| ("design_request_resolved", handoff_parts(state, &h.content))),
        EventKind::Product {
            record: ProductEvent::RevisionCreated { revision, .. },
        } => {
            let affected = inherited_request_parts(state, revision, parts);
            (!affected.is_empty()).then_some(("design_request", affected))
        }
        EventKind::Product {
            record:
                ProductEvent::Verification {
                    record:
                        VerificationEvent::AssumptionRestedOn {
                            assumption,
                            revision,
                        },
                },
        } => Some((
            "design_request",
            assumption_parts(state, assumption, Some(revision), parts),
        )),
        EventKind::Product {
            record: ProductEvent::Verification { record },
        } => {
            let (assumption, kind) = match record {
                VerificationEvent::AssumptionRecorded { assumption, .. } => {
                    (assumption, "design_request")
                }
                VerificationEvent::AssumptionAnswered { assumption, .. } => {
                    (assumption, "design_request_resolved")
                }
                _ => return None,
            };
            Some((kind, assumption_parts(state, assumption, None, parts)))
        }
        _ => None,
    }
}

fn handoff_parts(state: &TenantState, content: &HandoffContent) -> BTreeSet<PartId> {
    let mut parts = BTreeSet::new();
    if let Some(part) = &content.part {
        parts.insert(part.clone());
    }
    if let Some(revision) = content
        .revision
        .as_ref()
        .and_then(|rev| state.revisions.get(rev))
    {
        parts.insert(revision.part.clone());
    }
    if let Some(revision) = content
        .quote
        .as_ref()
        .and_then(|quote| state.quotes.get(quote))
        .and_then(|quote| state.revisions.get(&quote.revision))
    {
        parts.insert(revision.part.clone());
    }
    if let Some(order) = content
        .order
        .as_ref()
        .and_then(|order| state.orders.orders.get(order))
    {
        parts.insert(order.content.part.clone());
    }
    parts
}

fn inherited_request_parts(
    state: &TenantState,
    revision: &Digest,
    parts: &mut PartsLookup<'_>,
) -> BTreeSet<PartId> {
    let open: Vec<_> = state
        .products
        .assumptions_under(revision)
        .into_iter()
        .filter(|(_, assumption)| assumption.is_open())
        .map(|(id, _)| id)
        .collect();
    if open.is_empty() {
        return BTreeSet::new();
    }
    let relevant = parts.for_revision(state, revision).clone();
    if relevant.is_empty() {
        return BTreeSet::new();
    }
    let mut affected = BTreeSet::new();
    for id in open {
        let mut newly_affected = relevant.clone();
        for previous in assumption_revisions(state, id, None, Some(revision)) {
            for covered in parts.for_revision(state, previous) {
                newly_affected.remove(covered);
            }
            if newly_affected.is_empty() {
                break;
            }
        }
        affected.extend(newly_affected);
    }
    affected
}

fn assumption_parts(
    state: &TenantState,
    assumption: &Digest,
    linked_revision: Option<&Digest>,
    parts: &mut PartsLookup<'_>,
) -> BTreeSet<PartId> {
    let mut affected = BTreeSet::new();
    for id in assumption_revisions(state, assumption, linked_revision, None) {
        affected.extend(parts.for_revision(state, id).iter().cloned());
    }
    affected
}

#[cfg(test)]
fn design_change(
    state: &TenantState,
    part: Option<&PartId>,
    event: &EventKind,
    parts: &mut RevisionParts,
) -> Option<&'static str> {
    let matches_part = |p: &PartId| part.is_none_or(|target| target == p);
    match event {
        EventKind::RevisionCreated { content, .. } if matches_part(&content.part) => {
            Some("revision")
        }
        EventKind::DesignProposed { content, .. } if matches_part(&content.revision.part) => {
            Some("proposal")
        }
        EventKind::DesignRequestCreated { content, .. } if matches_part(&content.part) => {
            Some("design_request")
        }
        EventKind::DesignRequestClosed { request_id, .. }
            if state
                .design_requests
                .get(request_id)
                .is_some_and(|request| matches_part(&request.content.part)) =>
        {
            Some("design_request_resolved")
        }
        EventKind::DesignAdopted { proposal } | EventKind::DesignDeclined { proposal, .. }
            if state
                .design_proposals
                .get(proposal)
                .is_some_and(|p| matches_part(&p.content.revision.part)) =>
        {
            Some(if matches!(event, EventKind::DesignAdopted { .. }) {
                "adoption"
            } else {
                "decline"
            })
        }
        EventKind::Order {
            record: OrderEvent::HandoffRequested { content, .. },
        } if part.is_none_or(|part| handoff_for_part(state, content, part)) => {
            Some("design_request")
        }
        EventKind::Order {
            record: OrderEvent::HandoffResolved { handoff, .. },
        } if state
            .orders
            .handoffs
            .get(handoff)
            .is_some_and(|h| part.is_none_or(|part| handoff_for_part(state, &h.content, part))) =>
        {
            Some("design_request_resolved")
        }
        EventKind::Product {
            record: ProductEvent::RevisionCreated { revision, .. },
        } if revision_adds_inherited_request(state, revision, part, parts) => {
            Some("design_request")
        }
        EventKind::Product {
            record:
                ProductEvent::Verification {
                    record:
                        VerificationEvent::AssumptionRestedOn {
                            assumption,
                            revision,
                        },
                },
        } => part
            .is_none_or(|part| {
                assumption_affects_part(state, assumption, Some(revision), part, parts)
            })
            .then_some("design_request"),
        EventKind::Product {
            record: ProductEvent::Verification { record },
        } => {
            let (assumption, kind) = match record {
                VerificationEvent::AssumptionRecorded { assumption, .. } => {
                    (assumption, "design_request")
                }
                VerificationEvent::AssumptionAnswered { assumption, .. } => {
                    (assumption, "design_request_resolved")
                }
                _ => return None,
            };
            part.is_none_or(|part| assumption_affects_part(state, assumption, None, part, parts))
                .then_some(kind)
        }
        _ => None,
    }
}

#[cfg(test)]
fn handoff_for_part(state: &TenantState, content: &HandoffContent, part: &PartId) -> bool {
    let revision_for_part = |revision: &Digest| {
        state
            .revisions
            .get(revision)
            .is_some_and(|revision| &revision.part == part)
    };
    content.part.as_ref() == Some(part)
        || content.revision.as_ref().is_some_and(revision_for_part)
        || content
            .quote
            .as_ref()
            .and_then(|quote| state.quotes.get(quote))
            .is_some_and(|quote| revision_for_part(&quote.revision))
        || content
            .order
            .as_ref()
            .and_then(|order| state.orders.orders.get(order))
            .is_some_and(|order| &order.content.part == part)
}

#[cfg(test)]
fn revision_adds_inherited_request(
    state: &TenantState,
    revision: &Digest,
    part: Option<&PartId>,
    parts: &mut RevisionParts,
) -> bool {
    let mut open = state
        .products
        .assumptions_under(revision)
        .into_iter()
        .filter(|(_, assumption)| assumption.is_open())
        .peekable();
    if open.peek().is_none() {
        return false;
    }
    if let Some(part) = part {
        return parts.for_revision(state, revision).contains(part)
            && open.any(|(id, _)| {
                !assumption_revisions(state, id, None, Some(revision))
                    .any(|previous| parts.for_revision(state, previous).contains(part))
            });
    }
    let relevant = parts.for_revision(state, revision).clone();
    if relevant.is_empty() {
        return false;
    }
    open.any(|(id, _)| {
        let mut newly_affected = relevant.clone();
        for previous in assumption_revisions(state, id, None, Some(revision)) {
            for covered in parts.for_revision(state, previous) {
                newly_affected.remove(covered);
            }
            if newly_affected.is_empty() {
                return false;
            }
        }
        true
    })
}

#[cfg(test)]
fn assumption_affects_part(
    state: &TenantState,
    assumption: &Digest,
    linked_revision: Option<&Digest>,
    part: &PartId,
    parts: &mut RevisionParts,
) -> bool {
    assumption_revisions(state, assumption, linked_revision, None)
        .any(|id| parts.for_revision(state, id).contains(part))
}

fn assumption_revisions<'a>(
    state: &'a TenantState,
    assumption: &Digest,
    linked_revision: Option<&'a Digest>,
    before_revision: Option<&'a Digest>,
) -> impl Iterator<Item = &'a Digest> {
    let record = state.products.verification.assumptions.get(assumption);
    let mut affected: BTreeSet<_> = match linked_revision {
        Some(revision) => BTreeSet::from([revision]),
        None => record
            .into_iter()
            .flat_map(|record| &record.rests)
            .collect(),
    };
    record
        .and_then(|record| state.products.products.get(&record.content.product))
        .into_iter()
        .flat_map(|product| &product.revisions)
        .take_while(move |id| before_revision != Some(*id))
        .filter(move |id| {
            if state
                .products
                .revisions
                .get(*id)
                .and_then(|rev| rev.parent.as_ref())
                .is_some_and(|parent| affected.contains(parent))
            {
                affected.insert(*id);
            }
            affected.contains(*id)
        })
}

#[derive(Default)]
struct RevisionParts(BTreeMap<Digest, BTreeSet<PartId>>);

impl RevisionParts {
    fn for_revision(&mut self, state: &TenantState, revision: &Digest) -> &BTreeSet<PartId> {
        self.0
            .entry(revision.clone())
            .or_insert_with(|| product_revision_parts(state, revision))
    }
}

enum PartsLookup<'a> {
    Mutable(&'a mut RevisionParts),
    Staged {
        base: &'a RevisionParts,
        pending: &'a mut BTreeMap<Digest, BTreeSet<PartId>>,
    },
}

impl PartsLookup<'_> {
    fn for_revision(&mut self, state: &TenantState, revision: &Digest) -> &BTreeSet<PartId> {
        match self {
            Self::Mutable(parts) => parts.for_revision(state, revision),
            Self::Staged { base, pending } => {
                if let Some(cached) = base.0.get(revision) {
                    return cached;
                }
                pending
                    .entry(revision.clone())
                    .or_insert_with(|| product_revision_parts(state, revision))
            }
        }
    }
}

fn product_revision_parts(state: &TenantState, root: &Digest) -> BTreeSet<PartId> {
    let mut pending = Vec::new();
    if let Some(revision) = state.products.revisions.get(root) {
        pending.extend(revision.lines.iter().map(|line| &line.item));
    }
    let mut visited = BTreeSet::new();
    let mut parts = BTreeSet::new();
    while let Some(item) = pending.pop() {
        match item {
            Item::PartRevision(id) => {
                if let Some(revision) = state.revisions.get(id) {
                    parts.insert(revision.part.clone());
                }
            }
            Item::ProductRevision(id) if visited.insert(id) => {
                if let Some(revision) = state.products.revisions.get(id) {
                    pending.extend(revision.lines.iter().map(|line| &line.item));
                }
            }
            _ => {}
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn scoped_assumption_link_depends_on_the_linked_revision_only() {
        let part = PartId::parse("plate").unwrap();
        let revision = Digest::of(b"plate revision");
        let including = Digest::of(b"product with plate");
        let excluding = Digest::of(b"product without plate");
        let assumption = Digest::of(b"assumption");
        let mut state = TenantState::default();
        state.revisions.insert(
            revision.clone(),
            RevisionContent {
                part: part.clone(),
                parent: None,
                artifacts: BTreeMap::new(),
                material: None,
                quantity: None,
                units: BTreeMap::new(),
            },
        );
        let line = json!({
            "designator": "P1", "item": {"part_revision": revision},
            "quantity": {"value": 1, "unit": "each"}, "route": "make"
        });
        state.products.products.insert(
            crate::ids::ProductId::parse("assembly").unwrap(),
            crate::product::Product {
                name: "Assembly".to_owned(),
                revisions: vec![including.clone(), excluding.clone()],
            },
        );
        for (id, parent, lines) in [
            (&including, None, vec![line]),
            (&excluding, Some(&including), vec![]),
        ] {
            state.products.revisions.insert(
                id.clone(),
                serde_json::from_value(json!({
                    "product": "assembly", "parent": parent, "lines": lines
                }))
                .unwrap(),
            );
        }
        state.products.verification.assumptions.insert(
            assumption.clone(),
            serde_json::from_value(json!({
                "content": {"product": "assembly", "question": "Does it fit?", "assumed": "Yes"},
                "recorded": {"by": "mario", "at_ms": 1},
                "rests": [&including, &excluding]
            }))
            .unwrap(),
        );
        let link = |revision: &Digest| EventKind::Product {
            record: ProductEvent::Verification {
                record: VerificationEvent::AssumptionRestedOn {
                    assumption: assumption.clone(),
                    revision: revision.clone(),
                },
            },
        };
        let mut parts = RevisionParts::default();
        assert_eq!(
            design_change(&state, Some(&part), &link(&including), &mut parts),
            Some("design_request")
        );
        assert_eq!(
            design_change(&state, Some(&part), &link(&excluding), &mut parts),
            None
        );
        assert_eq!(
            design_change(&state, None, &link(&excluding), &mut parts),
            Some("design_request")
        );
    }

    #[test]
    fn quote_delta_matches_only_comparable_tiers_and_keeps_signed_totals() {
        let base = Map::from_iter([
            (
                "standard".to_owned(),
                json!({"price": {"total": {"ex_gst_cents": 1000, "incl_gst_cents": 1150}}}),
            ),
            (
                "express".to_owned(),
                json!({"price": {"total": {"ex_gst_cents": 2000, "incl_gst_cents": 2300}}}),
            ),
        ]);
        let proposed = json!({"standard": {"price": {"total": {"ex_gst_cents": 900, "incl_gst_cents": 1035}}}});
        assert_eq!(
            json!(quote_delta(&base, &proposed)),
            json!({
                "standard": {"currency": "NZD", "ex_gst_cents": -100, "incl_gst_cents": -115}
            })
        );
    }

    fn full_log_replay_changes(
        hub: &Hub,
        tenant: &TenantId,
        state_seq: u64,
        part: Option<&PartId>,
        after_seq: u64,
    ) -> (Vec<Value>, u64, bool) {
        let mut cursor = after_seq;
        let mut changes = Vec::new();
        if after_seq < state_seq {
            let mut at_event = TenantState::default();
            let mut parts = RevisionParts::default();
            for event in hub.log.read(tenant).unwrap() {
                let seq = event.body.seq;
                if seq > state_seq {
                    break;
                }
                at_event.apply(&event).unwrap();
                if seq <= after_seq {
                    continue;
                }
                cursor = seq;
                if let Some(kind) = design_change(&at_event, part, &event.body.kind, &mut parts) {
                    changes.push(json!({
                        "seq": seq,
                        "at_ms": event.body.at_ms,
                        "tenant": event.body.tenant,
                        "actor": event.body.actor,
                        "kind": kind,
                        "event": event.body.kind,
                    }));
                    if changes.len() == PAGE_SIZE {
                        break;
                    }
                }
            }
        }
        (changes, cursor, cursor < state_seq)
    }

    fn test_context(tenant: &str, actor: &str) -> Context {
        Context {
            tenant: TenantId::parse(tenant).unwrap(),
            actor: ActorId::parse(actor).unwrap(),
            role: crate::hub::Role::Staff,
            run: None,
        }
    }

    fn exec_ok(hub: &Hub, ctx: &Context, command: crate::hub::Command) -> ToolResult {
        let res = hub.execute(ctx, command);
        assert!(res.ok, "command failed: {}", res.summary);
        res
    }

    fn assert_all_pages_match_replay(
        hub: &Hub,
        ctx: &Context,
        part: Option<&PartId>,
    ) -> Vec<Value> {
        let state_seq = hub.state(&ctx.tenant).unwrap().seq;
        let mut collected = Vec::new();
        let mut after_seq = 0;
        let mut cursor: Option<String> = None;
        loop {
            let by_seq = exec_ok(
                hub,
                ctx,
                crate::hub::Command::Product(crate::product::ProductCommand::Design(
                    crate::design::DesignCommand::Changes {
                        part: part.cloned(),
                        after_seq,
                    },
                )),
            );
            let by_cursor = exec_ok(
                hub,
                ctx,
                crate::hub::Command::Product(crate::product::ProductCommand::Design(
                    crate::design::DesignCommand::ChangesCursor {
                        part: part.cloned(),
                        cursor: cursor.clone(),
                    },
                )),
            );
            let (expected_changes, expected_next_seq, expected_has_more) =
                full_log_replay_changes(hub, &ctx.tenant, state_seq, part, after_seq);

            assert_eq!(by_seq.metadata["changes"], json!(expected_changes));
            assert_eq!(by_seq.metadata["next_seq"], json!(expected_next_seq));
            assert_eq!(by_seq.metadata["has_more"], json!(expected_has_more));

            assert_eq!(by_cursor.metadata["changes"], json!(expected_changes));
            assert_eq!(by_cursor.metadata["next_seq"], json!(expected_next_seq));
            assert_eq!(by_cursor.metadata["has_more"], json!(expected_has_more));

            collected.extend(expected_changes);
            if !expected_has_more {
                break;
            }
            assert!(expected_next_seq > after_seq);
            after_seq = expected_next_seq;
            cursor = by_cursor.metadata["next_cursor"]
                .as_str()
                .map(ToOwned::to_owned);
        }
        collected
    }

    #[test]
    fn index_matches_full_log_replay_for_unfiltered_per_part_pagination_and_assumptions() {
        use crate::design::{DesignCommand, DesignRequestDecision, DesignRequestInput};
        use crate::hub::Command;
        use crate::ids::ProductId;
        use crate::order::OrderCommand;
        use crate::product::{Line, ProductCommand};
        use crate::verification::{AssumptionContent, VerificationCommand};

        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let ctx = test_context("acme", "mario");
        let plate = PartId::parse("plate").unwrap();
        let bracket = PartId::parse("bracket").unwrap();
        let unused = PartId::parse("unused").unwrap();

        for (part, name) in [
            (&plate, "Plate"),
            (&bracket, "Bracket"),
            (&unused, "Unused"),
        ] {
            exec_ok(
                &hub,
                &ctx,
                Command::CreatePart {
                    part: part.clone(),
                    name: name.to_owned(),
                },
            );
        }
        let art = exec_ok(
            &hub,
            &ctx,
            Command::AddArtifact {
                bytes: b"ISO-10303-21;END-ISO-10303-21;".to_vec(),
                media_type: STEP_MEDIA_TYPE.to_owned(),
                name: Some("part.step".to_owned()),
            },
        );
        let art_digest = Digest::parse(art.artifacts[0].as_str()).unwrap();
        let make_rev = |part: &PartId, parent: Option<Digest>, qty: u32| -> Digest {
            let res = exec_ok(
                &hub,
                &ctx,
                Command::CreateRevision {
                    part: part.clone(),
                    parent,
                    artifacts: BTreeMap::from([("geometry".to_owned(), art_digest.clone())]),
                    material: Some("6061-T6".to_owned()),
                    quantity: Some(qty),
                    units: BTreeMap::new(),
                },
            );
            Digest::parse(res.metadata["revision"].as_str().unwrap()).unwrap()
        };

        let mut plate_rev = make_rev(&plate, None, 1);
        let mut bracket_rev = make_rev(&bracket, None, 1);

        // Design request created and closed on plate.
        let req = exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Design(DesignCommand::Request(Box::new(
                DesignRequestInput {
                    part: plate.clone(),
                    revision: plate_rev.clone(),
                    goal: "Add 1mm chamfer on top edges".to_owned(),
                    target: None,
                },
            )))),
        );
        let req_id = Digest::parse(req.metadata["request_id"].as_str().unwrap()).unwrap();
        exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Design(DesignCommand::ResolveRequest {
                request_id: req_id,
                status: DesignRequestDecision::Resolved,
                note: Some("Done".to_owned()),
                proposal: None,
            })),
        );

        // Scoped handoff (plate) and unscoped zero-part handoff (matches unfiltered only).
        let h_scoped = exec_ok(
            &hub,
            &ctx,
            Command::Order(OrderCommand::RequestHandoff {
                content: HandoffContent {
                    topic: "design_change".to_owned(),
                    summary: "Check plate tolerance".to_owned(),
                    part: Some(plate.clone()),
                    revision: None,
                    quote: None,
                    order: None,
                },
            }),
        );
        let h_scoped_id = Digest::parse(h_scoped.metadata["handoff"].as_str().unwrap()).unwrap();
        exec_ok(
            &hub,
            &ctx,
            Command::Order(OrderCommand::ResolveHandoff {
                handoff: h_scoped_id,
                resolution: "Checked".to_owned(),
            }),
        );
        let h_unscoped = exec_ok(
            &hub,
            &ctx,
            Command::Order(OrderCommand::RequestHandoff {
                content: HandoffContent {
                    topic: "other".to_owned(),
                    summary: "General design question".to_owned(),
                    part: None,
                    revision: None,
                    quote: None,
                    order: None,
                },
            }),
        );
        let h_unscoped_id =
            Digest::parse(h_unscoped.metadata["handoff"].as_str().unwrap()).unwrap();
        exec_ok(
            &hub,
            &ctx,
            Command::Order(OrderCommand::ResolveHandoff {
                handoff: h_unscoped_id,
                resolution: "Answered".to_owned(),
            }),
        );

        // Product revisions + open assumption + inherited assumption request + zero-part rest + answer.
        let product = ProductId::parse("assembly").unwrap();
        exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Create {
                product: product.clone(),
                name: "Assembly".to_owned(),
            }),
        );
        let make_line = |des: &str, rev: &Digest| -> Line {
            serde_json::from_value(json!({
                "designator": des,
                "item": {"part_revision": rev},
                "quantity": {"value": 1, "unit": "each"},
                "route": "make"
            }))
            .unwrap()
        };
        let prod_rev1 = exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Revise {
                product: product.clone(),
                parent: None,
                lines: vec![make_line("P1", &plate_rev)],
                change: None,
            }),
        );
        let prod_rev1_id =
            Digest::parse(prod_rev1.metadata["product_revision"].as_str().unwrap()).unwrap();

        let assumption = exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Verify(
                VerificationCommand::RecordAssumption {
                    content: AssumptionContent {
                        product: product.clone(),
                        question: "Does bracket clear plate?".to_owned(),
                        assumed: "Yes".to_owned(),
                    },
                    revisions: vec![prod_rev1_id.clone()],
                },
            )),
        );
        let assumption_id =
            Digest::parse(assumption.metadata["assumption"].as_str().unwrap()).unwrap();

        // Inherited assumption: prod_rev2 inherits open assumption from prod_rev1 and introduces bracket.
        let prod_rev2 = exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Revise {
                product: product.clone(),
                parent: Some(prod_rev1_id),
                lines: vec![make_line("P1", &plate_rev), make_line("B1", &bracket_rev)],
                change: None,
            }),
        );
        let prod_rev2_id =
            Digest::parse(prod_rev2.metadata["product_revision"].as_str().unwrap()).unwrap();

        // Product revision with an external file line (zero part revisions); resting assumption on it affects zero parts.
        let ext_line: Line = serde_json::from_value(json!({
            "designator": "E1",
            "item": {"external": art_digest},
            "quantity": {"value": 1, "unit": "each"},
            "route": "buy"
        }))
        .unwrap();
        let prod_rev3 = exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Revise {
                product: product.clone(),
                parent: Some(prod_rev2_id),
                lines: vec![ext_line],
                change: None,
            }),
        );
        let prod_rev3_id =
            Digest::parse(prod_rev3.metadata["product_revision"].as_str().unwrap()).unwrap();
        exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Verify(VerificationCommand::RestOn {
                assumption: assumption_id.clone(),
                revision: prod_rev3_id,
            })),
        );
        // Answering the assumption later must not change earlier point-in-time classification.
        exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Sourcing(
                crate::sourcing::SourcingCommand::DeclarePolicy {
                    content: serde_json::from_value(json!({
                        "offer_validity_days": 30,
                        "gst_basis_points": 1500,
                        "approvers": ["mario"],
                        "fx": {}
                    }))
                    .unwrap(),
                },
            )),
        );
        exec_ok(
            &hub,
            &ctx,
            Command::Product(ProductCommand::Verify(
                VerificationCommand::AnswerAssumption {
                    assumption: assumption_id,
                    answer: Some("Confirmed".to_owned()),
                },
            )),
        );

        // Push past PAGE_SIZE (100) to exercise multi-page boundaries for unfiltered and per-part.
        for qty in 2..=105 {
            plate_rev = make_rev(&plate, Some(plate_rev), qty);
            if qty % 3 == 0 {
                bracket_rev = make_rev(&bracket, Some(bracket_rev), qty);
            }
        }
        // Trailing non-design event to test has_more / next_seq at the tail.
        exec_ok(
            &hub,
            &ctx,
            Command::AddArtifact {
                bytes: b"trailing non-design artifact".to_vec(),
                media_type: "text/plain".to_owned(),
                name: Some("note.txt".to_owned()),
            },
        );

        let all = assert_all_pages_match_replay(&hub, &ctx, None);
        let plate_changes = assert_all_pages_match_replay(&hub, &ctx, Some(&plate));
        let bracket_changes = assert_all_pages_match_replay(&hub, &ctx, Some(&bracket));
        let unused_changes = assert_all_pages_match_replay(&hub, &ctx, Some(&unused));

        assert!(all.len() > PAGE_SIZE);
        assert!(plate_changes.len() > PAGE_SIZE);
        assert!(bracket_changes.len() > 30);
        assert!(unused_changes.is_empty());
        // Unscoped handoff + zero-part RestOn appear in unfiltered feed but not in per-part feeds.
        assert!(all.len() > plate_changes.len() + bracket_changes.len());
    }

    #[test]
    fn index_stays_in_sync_across_delta_tail_reads_and_full_rebuilds() {
        use crate::hub::Command;

        let dir = tempfile::tempdir().unwrap();
        let hub_a = Hub::open(dir.path());
        let hub_b = Hub::open(dir.path());
        let ctx = test_context("acme", "mario");
        let plate = PartId::parse("plate").unwrap();
        let bracket = PartId::parse("bracket").unwrap();

        exec_ok(
            &hub_a,
            &ctx,
            Command::CreatePart {
                part: plate.clone(),
                name: "Plate".to_owned(),
            },
        );
        exec_ok(
            &hub_a,
            &ctx,
            Command::CreatePart {
                part: bracket.clone(),
                name: "Bracket".to_owned(),
            },
        );
        let art = exec_ok(
            &hub_a,
            &ctx,
            Command::AddArtifact {
                bytes: b"ISO-10303-21;END-ISO-10303-21;".to_vec(),
                media_type: STEP_MEDIA_TYPE.to_owned(),
                name: Some("part.step".to_owned()),
            },
        );
        let art_digest = Digest::parse(art.artifacts[0].as_str()).unwrap();
        let rev1 = exec_ok(
            &hub_a,
            &ctx,
            Command::CreateRevision {
                part: plate.clone(),
                parent: None,
                artifacts: BTreeMap::from([("geometry".to_owned(), art_digest.clone())]),
                material: None,
                quantity: Some(1),
                units: BTreeMap::new(),
            },
        );
        let rev1_id = Digest::parse(rev1.metadata["revision"].as_str().unwrap()).unwrap();

        // Populate hub_a cache.
        assert_all_pages_match_replay(&hub_a, &ctx, None);
        assert_all_pages_match_replay(&hub_a, &ctx, Some(&plate));

        // Cross-process write via hub_b -> hub_a must pick up changes via TailRead::Delta.
        let rev2 = exec_ok(
            &hub_b,
            &ctx,
            Command::CreateRevision {
                part: plate.clone(),
                parent: Some(rev1_id),
                artifacts: BTreeMap::from([("geometry".to_owned(), art_digest.clone())]),
                material: None,
                quantity: Some(2),
                units: BTreeMap::new(),
            },
        );
        let _rev2_id = Digest::parse(rev2.metadata["revision"].as_str().unwrap()).unwrap();
        exec_ok(
            &hub_b,
            &ctx,
            Command::CreateRevision {
                part: bracket.clone(),
                parent: None,
                artifacts: BTreeMap::from([("geometry".to_owned(), art_digest)]),
                material: None,
                quantity: Some(1),
                units: BTreeMap::new(),
            },
        );

        let delta_all = assert_all_pages_match_replay(&hub_a, &ctx, None);
        assert_eq!(delta_all.len(), 3);
        assert_eq!(
            assert_all_pages_match_replay(&hub_a, &ctx, Some(&plate)).len(),
            2
        );
        assert_eq!(
            assert_all_pages_match_replay(&hub_a, &ctx, Some(&bracket)).len(),
            1
        );

        // Force TailRead::Full fallback by perturbing committed_len past EOF, then appending via hub_b.
        {
            let slot = hub_a.slot(&ctx.tenant).unwrap();
            let mut cached = slot.lock().unwrap();
            let entry = cached.as_mut().unwrap();
            entry.committed_len = u64::MAX;
        }
        exec_ok(
            &hub_b,
            &ctx,
            Command::AddArtifact {
                bytes: b"trigger-full-fallback".to_vec(),
                media_type: "text/plain".to_owned(),
                name: Some("trigger.txt".to_owned()),
            },
        );
        let full_all = assert_all_pages_match_replay(&hub_a, &ctx, None);
        assert_eq!(full_all.len(), 3);
        assert_eq!(
            assert_all_pages_match_replay(&hub_a, &ctx, Some(&plate)).len(),
            2
        );

        // Hub::verify also rebuilds DesignChangeIndex cleanly.
        hub_a.verify(&ctx.tenant).unwrap();
        assert_eq!(assert_all_pages_match_replay(&hub_a, &ctx, None).len(), 3);
        assert_eq!(
            assert_all_pages_match_replay(&hub_a, &ctx, Some(&bracket)).len(),
            1
        );
    }

    #[test]
    fn benchmark_incremental_design_changes_vs_full_log_replay() {
        use std::time::Instant;

        use crate::design::DesignCommand;
        use crate::hub::Command;
        use crate::product::ProductCommand;

        for target_events in [100_usize, 500, 1500] {
            let dir = tempfile::tempdir().unwrap();
            let hub = Hub::open(dir.path());
            let ctx = test_context("bench", "mario");
            let plate = PartId::parse("plate").unwrap();

            exec_ok(
                &hub,
                &ctx,
                Command::CreatePart {
                    part: plate.clone(),
                    name: "Plate".to_owned(),
                },
            );
            let art = exec_ok(
                &hub,
                &ctx,
                Command::AddArtifact {
                    bytes: b"ISO-10303-21;END-ISO-10303-21;".to_vec(),
                    media_type: STEP_MEDIA_TYPE.to_owned(),
                    name: Some("plate.step".to_owned()),
                },
            );
            let art_digest = Digest::parse(art.artifacts[0].as_str()).unwrap();
            let mut parent = None;
            for qty in 1..=(target_events.saturating_sub(2) as u32) {
                let res = exec_ok(
                    &hub,
                    &ctx,
                    Command::CreateRevision {
                        part: plate.clone(),
                        parent,
                        artifacts: BTreeMap::from([("geometry".to_owned(), art_digest.clone())]),
                        material: Some("6061-T6".to_owned()),
                        quantity: Some(qty),
                        units: BTreeMap::new(),
                    },
                );
                parent = Some(Digest::parse(res.metadata["revision"].as_str().unwrap()).unwrap());
            }

            let before_seq = hub.state(&ctx.tenant).unwrap().seq;
            assert_eq!(before_seq as usize, target_events);

            // Append one new event to make after_seq < state.seq.
            exec_ok(
                &hub,
                &ctx,
                Command::CreateRevision {
                    part: plate.clone(),
                    parent,
                    artifacts: BTreeMap::from([("geometry".to_owned(), art_digest)]),
                    material: Some("6061-T6".to_owned()),
                    quantity: Some(target_events as u32),
                    units: BTreeMap::new(),
                },
            );
            let after_seq = before_seq;
            let state_seq = hub.state(&ctx.tenant).unwrap().seq;
            let cursor = format!("design-v1:bench:plate:{after_seq}");

            // Measure full-log replay (baseline before).
            let replay_start = Instant::now();
            let (expected_changes, expected_next_seq, expected_has_more) =
                full_log_replay_changes(&hub, &ctx.tenant, state_seq, Some(&plate), after_seq);
            let replay_elapsed = replay_start.elapsed();

            // Measure incremental indexed poll (after), averaged over 20 runs.
            let iterations = 20_u32;
            let index_start = Instant::now();
            let mut last_res = None;
            for _ in 0..iterations {
                last_res = Some(exec_ok(
                    &hub,
                    &ctx,
                    Command::Product(ProductCommand::Design(DesignCommand::ChangesCursor {
                        part: Some(plate.clone()),
                        cursor: Some(cursor.clone()),
                    })),
                ));
            }
            let index_avg = index_start.elapsed() / iterations;

            let res = last_res.unwrap();
            assert_eq!(res.metadata["changes"], json!(expected_changes));
            assert_eq!(res.metadata["next_seq"], json!(expected_next_seq));
            assert_eq!(res.metadata["has_more"], json!(expected_has_more));

            eprintln!(
                "design.changes @ {target_events} events: full_replay={:?}, indexed_poll_avg={:?}",
                replay_elapsed, index_avg
            );
            if target_events >= 500 {
                assert!(
                    index_avg * 5 < replay_elapsed,
                    "expected indexed poll ({index_avg:?}) to be >5x faster than full replay ({replay_elapsed:?}) at {target_events} events"
                );
            }
        }
    }
}
