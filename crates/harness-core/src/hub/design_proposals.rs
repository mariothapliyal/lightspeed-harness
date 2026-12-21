use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use super::design_commands::ShopRef;
use super::{Context, Hub, Plan, STEP_MEDIA_TYPE};
use crate::canonical;
use crate::design::{PreflightInput, ProposalContent, ProposalInput, SourceTree};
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
            predictions,
        } = input;
        let current = state
            .parts
            .get(&part)
            .and_then(|part| part.revisions.last());
        if current != Some(&base) {
            return Ok(stale(&part, &base, current));
        }
        statement("proposal rationale", &rationale)?;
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
            base_estimates = outcome.estimates;
        }
        let primary = outputs
            .get(&rebuilt.primary)
            .ok_or_else(|| Error::not_found("rebuilt design output", &rebuilt.primary))?;
        let delta = quote_delta(&base_estimates, &primary["estimates"]);
        checked = checked
            .meta("quote_delta", json!(delta))
            .meta("base_estimates", json!(base_estimates))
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
        let report = canonical::to_bytes(&json!({
            "part": part,
            "base": base,
            "rationale": rationale,
            "source": source,
            "geometry": geometry,
            "predictions": predictions,
            "verification": plan.result.metadata,
            "findings": plan.result.findings,
        }))?;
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
        Ok(plan.event(EventKind::DesignProposed {
            proposal,
            content: ProposalContent {
                revision,
                output: rebuilt.primary,
                rationale,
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
        let revision = &state.pending_proposal(&proposal)?.content.revision;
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
        Ok(Plan::new(
            ToolResult::success(format!(
                "Adopted design proposal {proposal} as the current revision of {}.",
                revision.part
            ))
            .meta("proposal", proposal.as_str())
            .meta("part", revision.part.as_str())
            .meta("current_revision", proposal.as_str()),
        )
        .event(EventKind::DesignAdopted { proposal }))
    }

    pub(super) fn plan_design_decline(
        &self,
        state: &TenantState,
        proposal: Digest,
        reason: Option<String>,
    ) -> Result<Plan> {
        let record = state.pending_proposal(&proposal)?;
        Ok(Plan::new(
            ToolResult::success(format!(
                "Declined design proposal {proposal}. The current revision is unchanged."
            ))
            .meta("proposal", proposal.as_str())
            .meta("part", record.content.revision.part.as_str()),
        )
        .event(EventKind::DesignDeclined { proposal, reason }))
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
                if let Some(kind) = design_change(&at_event, part, &event.body.kind) {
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

fn design_change(
    state: &TenantState,
    part: Option<&PartId>,
    event: &EventKind,
) -> Option<&'static str> {
    let matches_part = |p: &PartId| part.is_none_or(|target| target == p);
    match event {
        EventKind::RevisionCreated { content, .. } if matches_part(&content.part) => {
            Some("revision")
        }
        EventKind::DesignProposed { content, .. } if matches_part(&content.revision.part) => {
            Some("proposal")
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
        } if revision_adds_inherited_request(state, revision, part) => Some("design_request"),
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
                assumption_affects_part(state, assumption, Some(revision), None, part)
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
            part.is_none_or(|part| assumption_affects_part(state, assumption, None, None, part))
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
) -> bool {
    let open = state.products.assumptions_under(revision);
    if !open.iter().any(|(_, assumption)| assumption.is_open()) {
        return false;
    }
    product_revision_parts(state, revision)
        .filter(|found| part.is_none_or(|part| part == *found))
        .any(|found| {
            open.iter().any(|(id, assumption)| {
                assumption.is_open()
                    && !assumption_affects_part(state, id, None, Some(revision), found)
            })
        })
}

fn assumption_affects_part(
    state: &TenantState,
    assumption: &Digest,
    linked_revision: Option<&Digest>,
    before_revision: Option<&Digest>,
    part: &PartId,
) -> bool {
    let Some(record) = state.products.verification.assumptions.get(assumption) else {
        return false;
    };
    let Some(product) = state.products.products.get(&record.content.product) else {
        return false;
    };
    let mut affected: BTreeSet<_> = match linked_revision {
        Some(revision) => BTreeSet::from([revision]),
        None => record.rests.iter().collect(),
    };
    for id in &product.revisions {
        if before_revision == Some(id) {
            break;
        }
        if state
            .products
            .revisions
            .get(id)
            .and_then(|rev| rev.parent.as_ref())
            .is_some_and(|parent| affected.contains(parent))
        {
            affected.insert(id);
        }
        if affected.contains(id) && product_revision_parts(state, id).any(|found| found == part) {
            return true;
        }
    }
    false
}

fn product_revision_parts<'a>(
    state: &'a TenantState,
    root: &'a Digest,
) -> impl Iterator<Item = &'a PartId> {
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
                    parts.insert(&revision.part);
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
    parts.into_iter()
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
        assert_eq!(
            design_change(&state, Some(&part), &link(&including)),
            Some("design_request")
        );
        assert_eq!(design_change(&state, Some(&part), &link(&excluding)), None);
        assert_eq!(
            design_change(&state, None, &link(&excluding)),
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
