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
use crate::event::EventKind;
use crate::ids::{Digest, PartId};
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
            parameters,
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
                parameters,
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
            "parameters": rebuilt.parameters,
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
        plan.result.summary = format!("Recorded design proposal {proposal} for part {part}. The current revision is unchanged.{}", rebuilt.inherited);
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
                parameters: Some(rebuilt.parameters),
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
        let mut page = self.plan_design_changes(context, state, part, after_seq)?;
        if let Some(seq) = page.result.metadata.get("next_seq").and_then(Value::as_u64) {
            page.result = page.result.meta("next_cursor", format!("{prefix}{seq}"));
        }
        Ok(page)
    }

    pub(super) fn plan_design_changes(
        &self,
        context: &Context,
        state: &TenantState,
        part: Option<&PartId>,
        after_seq: u64,
    ) -> Result<Plan> {
        if after_seq > state.seq {
            return Err(Error::invalid(
                "design changes cursor",
                "it is ahead of the tenant log",
            ));
        }
        let mut cursor = after_seq;
        let mut changes = Vec::new();
        if after_seq < state.seq {
            let mut at_event = TenantState::default();
            let mut parts = RevisionParts::default();
            for event in self.log.read(&context.tenant)? {
                let seq = event.body.seq;
                if seq > state.seq {
                    break;
                }
                at_event.apply(&event)?;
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
        Ok(Plan::new(
            ToolResult::success(format!("Read {} design change(s).", changes.len()))
                .meta("changes", json!(changes))
                .meta("next_seq", cursor)
                .meta("has_more", cursor < state.seq),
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
        // Declining one of several answers to a request does not turn the
        // request down while another still waits for a decision.
        let waiting = state.design_proposals.iter().any(|(id, other)| {
            id != &proposal
                && other.decision.is_none()
                && other.content.request_id.as_ref() == Some(request_id)
        });
        if status == DesignRequestDecision::Dismissed && waiting {
            plan.result.findings.push(format!(
                "Design request {request_id} stays open: another proposal for it waits for a decision."
            ));
            return plan;
        }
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

fn revision_adds_inherited_request(
    state: &TenantState,
    revision: &Digest,
    part: Option<&PartId>,
    parts: &mut RevisionParts,
) -> bool {
    let mut open = state
        .products
        .own_assumptions(revision)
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
}
