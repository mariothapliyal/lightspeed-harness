use super::{
    array, count, dfm_checks, digest, enumeration, features, flag, map, measurements, money, name,
    nullable, number, object, price, quote_record, quote_status, text, thin_sections, unsigned,
    vector, Value,
};
use serde_json::json;

fn strings() -> Value {
    array(text())
}

fn digests() -> Value {
    array(digest())
}

fn rows(properties: Value) -> Value {
    array(object(properties))
}

fn decimal() -> Value {
    json!({"type": "string", "pattern": "^-?[0-9]+(\\.[0-9]{1,6})?$"})
}

fn quantity() -> Value {
    object(json!({"value": decimal(), "unit": enumeration(&["each", "mm", "g", "ml"])}))
}

fn signed() -> Value {
    object(json!({"by": name(), "at_ms": unsigned()}))
}

fn item() -> Value {
    json!({"oneOf": [
        {"type": "object", "required": ["part_revision"], "properties": {"part_revision": digest()}, "additionalProperties": false},
        {"type": "object", "required": ["product_revision"], "properties": {"product_revision": digest()}, "additionalProperties": false},
        {"type": "object", "required": ["external"], "properties": {"external": digest()}, "additionalProperties": false},
        {"type": "object", "required": ["catalogue"], "properties": {"catalogue": name()}, "additionalProperties": false}
    ]})
}

fn described(extra: Value) -> Value {
    let mut fields = json!({"item": item(), "part": name(), "product": name(),
        "name": nullable(text()), "class": text(), "preferred": flag()});
    if let (Some(fields), Value::Object(extra)) = (fields.as_object_mut(), extra) {
        fields.extend(extra);
    }
    object(fields)
}

fn route() -> Value {
    enumeration(&["make", "buy", "buy_custom"])
}

fn outcome() -> Value {
    enumeration(&["passed", "failed", "uncertain"])
}

fn truth() -> Value {
    enumeration(&["inferred", "simulated", "measured", "reported"])
}

fn method() -> Value {
    enumeration(&["analysis", "inspection", "test", "demonstration"])
}

fn build_status() -> Value {
    enumeration(&[
        "to_get", "ordered", "received", "to_make", "in_work", "made",
    ])
}

fn build_source() -> Value {
    object(
        json!({"from": enumeration(&["offer", "run", "stock"]), "offer": digest(),
        "order_reference": text(), "run": name(), "note": text()}),
    )
}

fn correction() -> Value {
    object(
        json!({"reason": text(), "taken_out": flag(), "replaced_by": unsigned(), "signed": signed()}),
    )
}

fn deliveries() -> Value {
    rows(
        json!({"quantity": decimal(), "lot": name(), "source": build_source(), "reason": text(),
        "signed": signed(), "corrected": correction(), "item": item()}),
    )
}

fn build_view() -> Value {
    json!({"build": name(), "product_revision": digest(), "quantity": count(), "started": signed(),
        "finished": nullable(signed()), "run": nullable(name()), "all_lines_in_hand": flag(),
        "lines": array(described(json!({"line": unsigned(), "route": route(), "need": quantity(),
            "status": build_status(), "source": nullable(build_source()), "received": decimal(),
            "history": rows(json!({"status": build_status(), "by": name(), "at_ms": unsigned()})),
            "deliveries": deliveries(), "as_designed": flag(), "used": described(json!({})),
            "installed": rows(json!({"unit": name(), "lot": name(), "quantity": decimal(), "signed": signed(),
                "corrected": correction(), "item": item()}))}))),
        "serials": array(name()), "units": rows(json!({"serial": name(),
            "lines": rows(json!({"line": unsigned(), "item": item(),
                "lots": rows(json!({"lot": name(), "quantity": decimal()}))}))})),
        "open": rows(json!({"line": unsigned(), "name": text(), "status": build_status()})),
        "differences": rows(json!({"line": unsigned(), "designed": described(json!({})),
            "used": described(json!({})), "reason": text(), "by": name(), "at_ms": unsigned()}))})
}

fn procedure() -> Value {
    object(json!({"name": name(), "parent": nullable(digest()),
        "steps": rows(json!({"id": name(), "title": text(), "expects": strings(), "required": flag()}))}))
}

fn standing() -> Value {
    enumeration(&[
        "match",
        "alternate_needs_approval",
        "approved_alternate",
        "rejected",
    ])
}

fn comparison() -> Value {
    map(enumeration(&["match", "mismatch", "not_stated"]))
}

fn pack_price() -> Value {
    object(
        json!({"minor_units": unsigned(), "currency": text(), "gst": enumeration(&["included", "excluded"])}),
    )
}

fn offer_view() -> Value {
    json!({"offer": digest(), "recorded_by": name(), "recorded_at_ms": unsigned(),
    "expires_at_ms": nullable(unsigned()), "stale": flag(), "comparison": comparison(),
    "standing": standing(), "approved_by": nullable(name()),
    "rejected": nullable(object(json!({"by": name(), "reason": text()}))),
    "content": object(json!({"capture": digest(), "spec": object(json!({
        "item": item(), "supplier": text(), "url": text(), "price": pack_price(), "pack": quantity(),
        "lead_time_days": unsigned(), "attributes": map(object(json!({
            "value": decimal(), "unit": text(), "text": text()})))
    }))}))})
}

fn roll_up() -> Value {
    let source = object(
        json!({"offer": digest(), "supplier": text(), "standing": standing(),
        "packs": nullable(unsigned()), "pack": quantity(), "pack_price": pack_price(),
        "nzd_per_unit": nullable(decimal()), "quote": digest(), "profile": text(),
        "price_book": digest(), "expires_at_ms": unsigned(),
        "estimate": object(json!({"content": object(json!({"item": item(),
            "cents_ex_gst": unsigned(), "per": quantity(), "reason": text()})),
            "by": name(), "at_ms": unsigned()}))}),
    );
    json!({"product": name(), "product_revision": digest(), "currency": {"const": "NZD"}, "complete": flag(),
        "builds": rows(json!({"build_quantity": count(), "complete": flag(),
            "lines": array(described(json!({"route": route(), "need": quantity(),
                "basis": enumeration(&["offered", "quoted", "estimated", "none"]),
                "to_buy": nullable(money()), "consumed": nullable(money()), "stale": flag(),
                "lead_time_days": nullable(unsigned()), "source": nullable(source), "missing": text()}))),
            "subtotals_to_buy": map(money()), "priced_to_buy": money(), "priced_consumed": money(),
            "unpriced_lines": unsigned(), "estimated_lines": unsigned(), "stale_lines": unsigned(),
            "missing": strings(), "by_supplier": rows(json!({"supplier": text(), "lines": unsigned(), "to_buy": money()})),
            "lead_time": object(json!({"longest_stated_days": nullable(unsigned()), "not_stated": strings()}))})),
        "bound_to": object(json!({"product_revision": digest(), "sourcing_policy": digest(),
            "offers": digests(), "quotes": digests()})), "assumptions": strings()})
}

fn check() -> Value {
    object(
        json!({"check": enumeration(&["cost_at_most", "lead_time_at_most", "distinct_items_at_most",
        "no_interference", "interfaces_match", "mass_at_most", "deflection_at_most", "first_frequency_at_least"]),
        "build_quantity": count(), "cents_ex_gst": unsigned(), "days": unsigned(), "count": unsigned(),
        "grams": decimal(), "feature": text(), "mm": decimal(), "hz": decimal()}),
    )
}

fn assumption() -> Value {
    object(
        json!({"content": object(json!({"product": name(), "question": text(), "assumed": text()})),
        "recorded": signed(), "rests": digests(), "answer": nullable(object(json!({
            "confirmed": flag(), "answer": nullable(text()), "signed": signed(), "revisions_then": unsigned()})))}),
    )
}

fn verification_matrix() -> Value {
    let result = object(
        json!({"requirement": digest(), "product_revision": digest(),
        "method": method(), "outcome": outcome(), "truth": truth(), "by_hub": flag(), "finding": text(),
        "bound": object(json!({"sourcing_policy": digest(), "offers": digests(), "quotes": digests(),
            "structural_report": digest(), "assembly_facts": digest(), "assembly_check": digest()})),
        "build": nullable(name()), "artifact": nullable(digest()), "assumptions": digests()}),
    );
    json!({"product": name(), "product_revision": digest(), "all_verified": flag(), "counts": map(unsigned()),
        "requirements": rows(json!({"requirement": digest(), "statement": text(), "source": text(),
            "method": nullable(method()), "check": nullable(check()), "state": text(), "reason": text(),
            "result": nullable(object(json!({"content": result, "recorded": signed()})))})),
        "proposals": rows(json!({"requirement": digest(), "statement": text()})),
        "open_assumptions": rows(json!({"assumption": digest(), "question": text(), "assumed": text()})),
        "rejected_assumptions": digests()})
}

fn structural_measurements() -> Value {
    object(
        json!({"deflection_mm": decimal(), "max_displacement_mm": decimal(), "peak_von_mises_mpa": decimal(),
        "mesh_change_percent": decimal(), "first_frequency_hz": decimal()}),
    )
}

fn worker() -> Value {
    object(json!({"name": text(), "version": text(), "sandboxed": flag()}))
}

fn design_kind() -> Value {
    enumeration(&["script", "exact"])
}

fn parameters() -> Value {
    map(object(
        json!({"value": decimal(), "unit": text(), "min": decimal(), "max": decimal()}),
    ))
}

/// What an edit kept from its base, and the base's parameters it dropped.
fn inherited() -> Value {
    object(
        json!({"parameters": parameters(), "parameters_left_out": parameters(),
        "materials": map(text()), "quantities": map(count())}),
    )
}

fn measured() -> Value {
    object(json!({"volume_mm3": decimal(), "bbox_mm": vector(3, decimal())}))
}

fn design_outputs() -> Value {
    map(object(
        json!({"part": name(), "geometry": digest(), "revision": digest(),
        "prediction": nullable(measured()), "measured": nullable(measured())}),
    ))
}

fn design_output_name() -> Value {
    json!({"type": "string", "pattern": "^[A-Za-z0-9_-]{1,64}$"})
}

fn design_request_content() -> Value {
    json!({"part": name(), "revision": digest(), "goal": text(), "target": object(json!({
        "kind": enumeration(&["face", "edge", "body", "point"]), "entity_id": text(), "label": text(),
        "point_mm": vector(3, number()), "normal": vector(3, number())
    }))})
}

fn design_request_record() -> Value {
    let mut fields = design_request_content();
    fields["id"] = digest();
    fields["tenant"] = name();
    fields["author"] = name();
    fields["created_at_ms"] = unsigned();
    fields["status"] = enumeration(&["open", "resolved", "dismissed"]);
    fields["resolution_note"] = text();
    fields["resolved_by_proposal"] = digest();
    fields["closed_by"] = name();
    fields["closed_at_ms"] = unsigned();
    object(fields)
}

fn design_context() -> Value {
    json!({"part": name(), "part_name": text(), "current_revision": nullable(digest()),
    "revision": nullable(digest()), "is_current": flag(), "material": nullable(text()), "quantity": nullable(count()),
    "design_json": nullable(object(json!({}))),
    "design_source": nullable(object(json!({"tree": digest(), "entry": text(), "submission": nullable(digest()),
        "parameters": nullable(parameters()), "is_solidcraft_json": flag()}))),
    "body_names": strings(), "output_name": nullable(design_output_name()), "proposal": design_proposal_context(),
    "sibling_outputs": map(object(json!({"part": name(), "revision": digest(), "current_revision": nullable(digest())}))),
    "measurements": nullable(object(json!({"recorded": flag(), "evidence": digest(), "valid": flag(),
        "measurements": measurements(), "features": features(), "thin_sections": thin_sections(),
        "findings": strings(), "submission_measured": measured()}))),
    "dfm": nullable(object(json!({"recorded": flag(), "evidence": digest(), "passed": flag(),
        "findings": strings(), "profiles": dfm_checks(), "assumptions": strings()}))),
    "dfm_findings": strings(), "open_questions": rows(json!({"question": digest(), "text": text(),
            "source": super::super::source_schema(true)})),
    "current_quote": nullable(object(json!({"quote": digest(), "status": quote_status(), "record": quote_record()}))),
    "fieldcraft_results": rows(json!({"simulated": {"const": true}, "advisory": {"const": true},
        "product_revision": digest(), "part_revision": digest(), "feature": text(), "report": digest(),
        "engine": object(json!({"name": text(), "version": text()})), "converged": flag(),
        "failure": nullable(text()), "measurements": structural_measurements(), "recorded": signed()})),
    "design_requests": array(design_request_record()),
    "outstanding_requests": array(json!({"oneOf": [
        super::tagged("assumption", &[("assumption", digest()), ("product", name()),
            ("question", text()), ("assumed", text()), ("recorded", signed())]),
        super::tagged("handoff", &[("handoff", digest()), ("topic", text()),
            ("summary", text()), ("part", nullable(name())), ("revision", nullable(digest())),
            ("quote", nullable(digest())), ("order", nullable(digest())),
            ("created_by", name()), ("created_at_ms", unsigned())]),
        super::tagged("design_request", &[("request", design_request_record())])
    ]}))})
}

fn design_estimates() -> Value {
    map(object(
        json!({"profile_name": text(), "price": price(), "lead_time": nullable(super::lead_time())}),
    ))
}

fn design_preflight() -> Value {
    let estimates = design_estimates();
    json!({"parameters": parameters(), "inherited": inherited(),
        "committed": {"const": false}, "stale": flag(), "passed": flag(), "part": name(),
        "base_revision": digest(), "current_revision": nullable(digest()), "primary_output": design_output_name(),
        "material": nullable(text()), "quantity": count(), "worker": worker(), "geometry_valid": flag(),
        "measurements": measurements(), "features": features(), "thin_sections": thin_sections(),
        "capable_profiles": strings(), "profiles": dfm_checks(), "estimates": estimates,
        "outputs": map(object(json!({"geometry_valid": flag(), "passed": flag(), "material": nullable(text()),
            "quantity": count(), "measurements": measurements(), "features": features(), "thin_sections": thin_sections(),
            "capable_profiles": strings(), "profiles": dfm_checks(), "estimates": estimates,
            "findings": strings(), "prediction_findings": strings()})))})
}

fn design_proposal_verification() -> Value {
    let mut fields = design_preflight();
    fields["predictions_verified"] = flag();
    fields["base_estimates"] = design_estimates();
    fields["base_measurements"] = nullable(measurements());
    fields["base_dfm_findings"] = nullable(strings());
    fields["quote_delta"] = map(object(json!({
        "currency": {"const": "NZD"}, "ex_gst_cents": super::integer(), "incl_gst_cents": super::integer()
    })));
    fields
}

fn design_propose() -> Value {
    let mut fields = design_proposal_verification();
    fields["committed"] = flag();
    fields["proposal"] = digest();
    fields["revision"] = digest();
    fields["verification"] = digest();
    fields["request_id"] = digest();
    fields
}

fn part_revision() -> Value {
    object(json!({
        "part": name(), "parent": nullable(digest()), "artifacts": map(digest()),
        "material": nullable(text()), "quantity": nullable(count()), "units": map(super::field::unit())
    }))
}

fn proposal_content() -> Value {
    object(
        json!({"revision": part_revision(), "output": design_output_name(), "rationale": text(), "request_id": digest(),
            "parameters": parameters()}),
    )
}

fn design_proposal_context() -> Value {
    let decision = json!({"oneOf": [
        super::schema(&[("status", json!({"const": "adopted"}), true)]),
        super::schema(&[("status", json!({"const": "declined"}), true), ("reason", text(), false)])
    ]});
    object(json!({
        "record": object(json!({
            "content": proposal_content(),
            "proposed_by": name(), "proposed_at_ms": unsigned(),
            "decision": {"type": "array", "prefixItems": [decision, name(), unsigned()], "minItems": 3, "maxItems": 3}
        })),
        "report": digest(),
        "verification": object(json!({
            "part": name(), "base": digest(), "rationale": text(), "source": digest(), "geometry": digest(),
            "parameters": parameters(), "predictions": map(measured()), "verification": object(design_proposal_verification()),
            "findings": strings(), "request_id": digest()
        }))
    }))
}

fn design_change_event() -> Value {
    let tagged = |kind, fields: &[(&str, Value, bool)]| {
        let mut fields = fields.to_vec();
        fields.push(("type", json!({"const": kind}), true));
        super::schema(&fields)
    };
    let product_revision = object(json!({
        "product": name(), "parent": nullable(digest()),
        "lines": rows(json!({"designator": {"type": "string", "pattern": "^[A-Za-z0-9_.-]{1,32}$"},
            "item": item(), "quantity": quantity(),
            "route": route(), "note": text(), "placements": rows(json!({
                "at": vector(3, decimal()), "rotation": vector(3, vector(3, decimal()))
            }))}))
    }));
    let order = |kind, extra: (&str, Value, bool)| {
        super::schema(&[
            ("order_event", json!({"const": kind}), true),
            ("handoff", digest(), true),
            extra,
        ])
    };
    let assumption_event = |kind, fields: &[(&str, Value, bool)]| {
        let mut fields = fields.to_vec();
        fields.push(("verification", json!({"const": kind}), true));
        fields.push(("assumption", digest(), true));
        super::schema(&fields)
    };
    let verification = json!({"oneOf": [
        assumption_event("assumption_recorded", &[("content", object(json!({
            "product": name(), "question": text(), "assumed": text()
        })), true)]),
        assumption_event("assumption_rested_on", &[("revision", digest(), true)]),
        assumption_event("assumption_answered", &[
            ("confirmed", flag(), true), ("answer", nullable(text()), true)
        ])
    ]});
    let mut event = object(json!({
        "type": enumeration(&["revision_created", "design_proposed", "design_adopted", "design_declined",
            "design_request_created", "design_request_closed", "order", "product"])
    }));
    event["oneOf"] = json!([
        tagged(
            "revision_created",
            &[
                ("revision", digest(), true),
                ("content", part_revision(), true)
            ]
        ),
        tagged(
            "design_proposed",
            &[
                ("proposal", digest(), true),
                ("content", proposal_content(), true)
            ]
        ),
        tagged("design_adopted", &[("proposal", digest(), true)]),
        tagged(
            "design_declined",
            &[("proposal", digest(), true), ("reason", text(), false)]
        ),
        tagged(
            "design_request_created",
            &[
                ("request_id", digest(), true),
                ("tenant", name(), true),
                ("content", object(design_request_content()), true)
            ]
        ),
        tagged(
            "design_request_closed",
            &[
                ("request_id", digest(), true),
                ("status", enumeration(&["resolved", "dismissed"]), true),
                ("note", text(), false),
                ("proposal", digest(), false)
            ]
        ),
        tagged(
            "order",
            &[(
                "record",
                json!({"oneOf": [
                    order("handoff_requested", ("content", super::handoff_content(), true)),
                    order("handoff_resolved", ("resolution", text(), true))
                ]}),
                true
            )]
        ),
        tagged(
            "product",
            &[(
                "record",
                json!({"oneOf": [
                    super::tagged("revision_created", &[("revision", digest()), ("content", product_revision)]),
                    super::tagged("verification", &[("record", verification)])
                ]}),
                true
            )]
        )
    ]);
    event
}

pub(super) fn public_design_metadata(tool: &str) -> Option<Value> {
    Some(match tool {
        "design.context" => design_context(),
        "design.preflight" => design_preflight(),
        "design.propose" => design_propose(),
        "design.changes" => {
            json!({"next_seq": unsigned(), "next_cursor": text(), "has_more": flag(), "changes": rows(json!({
                "seq": unsigned(), "at_ms": unsigned(), "tenant": name(), "actor": name(),
                "kind": enumeration(&["revision", "proposal", "adoption", "decline", "design_request", "design_request_resolved"]),
                "event": design_change_event()
            }))})
        }
        _ => return None,
    })
}

fn assembly_checks() -> Value {
    rows(
        json!({"check": text(), "outcome": outcome(), "finding": text(), "because": object(json!({
        "not_placed": strings(), "not_exact": strings(), "cannot_open": strings(), "nothing_placed": flag(),
        "no_mass": strings(), "mass_too_large": flag()}))}),
    )
}

fn level() -> Value {
    enumeration(&["concept", "prototype", "pilot", "production"])
}

fn basis() -> Value {
    object(
        json!({"as_of_ms": unsigned(), "requirements": digests(), "results": digests(), "assumptions": digests(),
        "submissions": digests(), "proposals": digests(), "assembly_check": digest(), "build": name(), "sourcing_policy": digest(),
        "offers": digests(), "quotes": digests(), "evidence": digests(), "acceptances": digests(),
        "measured_builds": array(name()), "rules": unsigned()}),
    )
}

fn conditions() -> Value {
    rows(json!({"key": text(), "text": text(), "acceptable": flag()}))
}

fn change_record() -> Value {
    object(
        json!({"recorded": signed(), "content": object(json!({"product": name(),
        "from": digest(), "to": digest(), "reason": text(), "closes": strings()}))}),
    )
}

fn impact() -> Value {
    let line = object(
        json!({"designator": text(), "quantity": quantity(), "route": route(), "item": item()}),
    );
    let lines = array(line.clone());
    json!({"product": name(), "from": digest(), "to": digest(),
        "lines": object(json!({"added": lines, "removed": lines,
            "changed": rows(json!({"designator": text(), "fields": strings(), "from": line, "to": line}))})),
        "requirements": rows(json!({"requirement": digest(), "statement": text(), "check": nullable(check()),
            "old_result": nullable(object(json!({"outcome": outcome(), "truth": truth(), "finding": text()}))),
            "can_rely_on": {"const": false}, "class": enumeration(&["no_result", "basis_unknown", "basis_unchanged", "basis_changed"]),
            "causes": strings(), "reason": text()})),
        "requirement_counts": map(unsigned()), "costs_void": strings(),
        "builds_of_old_revision": rows(json!({"build": name(), "quantity": count(), "finished": flag()})),
        "old_revision_levels": rows(json!({"level": level(), "by": name(), "at_ms": unsigned()})),
        "open_assumptions_on_old_revision": rows(json!({"assumption": digest(), "question": text(), "also_under_new_revision": flag()})),
        "holders_of_old_revision": rows(json!({"product_revision": digest(), "product": nullable(name()),
            "holds": nullable(level()), "unfinished_builds": array(name())})),
        "studies_naming_old_revision": rows(json!({"study": digest(), "concluded": flag(), "finalist": flag(), "chosen": flag()})),
        "assembly_check_of_old_revision": nullable(object(json!({"facts": digest(), "at_ms": unsigned(),
            "checks": rows(json!({"check": text(), "outcome": outcome()}))}))),
        "structural_records_of_old_revision": rows(json!({"feature": text(), "part_revision": digest(), "report": digest(), "converged": flag()})),
        "change": nullable(change_record())})
}

fn evaluation() -> Value {
    object(
        json!({"gates": rows(json!({"requirement": digest(), "outcome": outcome(), "finding": text()})),
        "measures": rows(json!({"name": text(), "value": nullable(unsigned()), "note": nullable(text())})),
        "ranked": flag(), "reasons": strings()}),
    )
}

fn study_record() -> Value {
    object(
        json!({"content": object(json!({"product": name(), "question": text(), "fixed": digests(),
        "measures": rows(json!({"measure": enumeration(&["cost_at", "lead_time_at", "mass", "distinct_items"]),
            "build_quantity": count(), "better": enumeration(&["lower", "higher"])})),
        "budget": object(json!({"max_candidates": count(), "wall_minutes": count(),
            "max_worker_seconds": unsigned(), "max_model_cents": unsigned()}))})),
        "opened": signed(), "candidates": rows(json!({"revision": digest(), "evaluation": evaluation(),
            "spend": object(json!({"worker_seconds": unsigned(), "model_cents": unsigned()})),
            "note": nullable(text()), "added": signed()})),
        "conclusion": nullable(object(json!({"ranking": digests(), "finalists": digests(), "unranked": digests(),
            "packet": digest(), "concluded": signed()}))),
        "choice": nullable(json!({"type": "array", "minItems": 2, "maxItems": 2, "prefixItems": [digest(), signed()]}))}),
    )
}

fn autonomy() -> Value {
    let design_level = enumeration(&["D0", "D1", "D2", "D3", "D4"]);
    let versions = object(json!({"model": text(), "harness": text(), "skills": text()}));
    let run = object(
        json!({"run": digest(), "class": name(), "agent": text(), "versions": versions,
        "seed": unsigned(), "budgets": map(unsigned()),
        "tasks": unsigned(), "passed_tasks": unsigned(), "qualifies_for": nullable(design_level.clone()), "recorded": signed()}),
    );
    json!({"classes": rows(json!({"class": name(), "statement": text(), "set_level": design_level,
        "effective_level": nullable(design_level.clone()), "reason": nullable(text()), "rests_on": nullable(run.clone()),
        "history": rows(json!({"level": design_level, "run": digest(), "reason": text(), "set": signed()})),
        "declared": signed(), "products": array(name()), "suite_runs": array(run),
        "serious_findings": rows(json!({"class": name(), "product_revision": digest(),
            "statement": text(), "order": unsigned(), "recorded": signed()}))})),
        "versions_in_force": nullable(object(json!({"versions": versions, "declared": signed()}))),
        "ceiling": design_level,
        "ceiling_record": nullable(object(json!({"level": design_level, "reason": text(), "set": signed()}))),
        "assignment_history": rows(json!({"product": name(), "class": name(), "assigned": signed()}))})
}

pub(super) fn metadata(tool: &str) -> Option<Value> {
    Some(match tool {
        "product.create" => json!({"product": name()}),
        "product.revise" => json!({"product": name(), "product_revision": digest(),
            "stale": flag(), "parent": digest(), "latest": digest(), "changed_since": strings()}),
        "product.update" => {
            json!({"product": name(), "product_revision": digest(), "updated_lines": strings()})
        }
        "product.bom" => {
            json!({"product": name(), "product_revision": digest(), "name": nullable(text()),
            "parent": nullable(digest()), "is_latest": flag(), "out_of_date": strings(),
            "lines": array(described(json!({"designator": text(), "quantity": quantity(), "route": route(),
                "note": text(), "current": flag(), "latest": text(), "out_of_date_within": flag()}))),
            "flat": array(described(json!({"route": route(), "quantity": quantity()})))})
        }
        "product.where_used" => {
            json!({"target": object(json!({"item": item(), "part": name(), "product": name()})),
            "direct": rows(json!({"product": name(), "product_revision": digest(), "is_latest": flag(),
                "designator": text(), "quantity": quantity(), "item": item(), "item_is_current": flag()})),
            "indirect": rows(json!({"product": name(), "product_revision": digest(), "is_latest": flag()}))})
        }
        "product.import" => json!({"product": name(), "product_revision": digest(),
            "imported": rows(json!({"at": text(), "designator": text(), "item": item(), "quantity": quantity()})),
            "catalogue_items_added": array(name()), "catalogue_items_reused": array(name()), "catalogue_items_given_class_part": array(name()),
            "links_not_imported": rows(json!({"at": text(), "item": text(), "url": text()})),
            "not_imported": strings(), "refused": rows(json!({"at": text(), "name": text(), "reason": text()}))}),
        "product.export" => {
            json!({"product_revision": digest(), "format": enumeration(&["csv", "markdown", "bom_toml"]), "text": text()})
        }
        "product.impact" => impact(),
        "cost.roll_up" => roll_up(),
        "catalogue.add" => json!({"catalogue_item": name()}),
        "offer.record" => {
            json!({"offer": digest(), "comparison": comparison(), "standing": standing()})
        }
        "offer.show" => offer_view(),
        "offer.list" => json!({"item": item(), "offers": rows(offer_view())}),
        "build.start" => json!({"build": name(), "product_revision": digest()}),
        "build.set_status" | "build.substitute" | "build.install" => {
            json!({"build": name(), "line": unsigned()})
        }
        "build.assign_serials" => json!({"build": name()}),
        "build.as_built" => build_view(),
        "build.draft_procedure" => json!({"product_revision": digest(), "procedure": procedure(),
            "order": {"const": "confirmed"}, "confirmed": signed(),
            "proposed_plan": object(json!({"plan": digest(), "proposed": signed(),
                "steps": rows(json!({"title": text(), "tool": text(), "items": array(item())}))}))}),
        "build.where_lot" => json!({"lot": name(), "builds": array(name()), "units": array(name()),
            "uses": array(described(json!({"build": name(), "product_revision": digest(), "line": unsigned(),
                "delivered": decimal(), "not_installed": decimal(), "deliveries": deliveries(),
                "units": rows(json!({"serial": name(), "quantity": decimal()})),
                "no_longer_in": rows(json!({"serial": name(), "quantity": decimal(), "taken_out": flag(),
                    "reason": text(), "signed": signed()}))})))}),
        "build.plan_assembly" => json!({"product_revision": digest(), "plan": digest()}),
        "product.requirement.add" => json!({"requirement": digest()}),
        "verification.check" => json!({"product_revision": digest(), "passed": flag(),
            "checks": rows(json!({"requirement": digest(), "statement": text(), "outcome": outcome(), "finding": text()}))}),
        "verification.record" => json!({"requirement": digest(), "passed": flag()}),
        "verification.matrix" => verification_matrix(),
        "verification.record_structural" => {
            json!({"product_revision": digest(), "part_revision": digest(),
            "feature": text(), "converged": flag(), "evidence": {"const": "simulated"}, "measurements": structural_measurements()})
        }
        "assumption.record" => json!({"assumption": digest()}),
        "assumption.list" => {
            json!({"product": name(), "assumptions": rows(json!({"assumption": digest(), "record": assumption()}))})
        }
        "design.submit" => {
            json!({"submission": digest(), "kind": design_kind(), "worker": nullable(worker()),
            "parameters": parameters(), "inherited": inherited(),
            "unchanged": flag(), "outputs": design_outputs(), "predictions_hold": flag(), "output": name(), "part": name(), "current_revision": nullable(digest())})
        }
        "design.rebuild" => {
            json!({"submission": digest(), "proposal": digest(), "passed": flag(), "worker": worker(),
                "same_worker_version": flag()})
        }
        "design.show" => json!({"submission": digest(), "record": object(json!({
            "content": object(json!({"kind": design_kind(), "tree": nullable(digest()), "parameters": parameters(),
                "worker": nullable(worker()), "outputs": design_outputs(), "findings": strings()})),
            "by": name(), "at_ms": unsigned(), "rebuilds": rows(json!({"reproduced": flag(), "worker": worker(),
                "by": name(), "at_ms": unsigned()}))}))}),
        "design.decline" => json!({"proposal": digest(), "part": name(), "request_id": digest()}),
        "design.request" => {
            json!({"request_id": digest(), "part": name(), "revision": digest(), "status": {"const": "open"}})
        }
        "design.requests" => json!({"requests": array(design_request_record())}),
        "design.resolve_request" => {
            json!({"request_id": digest(), "status": enumeration(&["resolved", "dismissed"])})
        }
        "assembly.check" => {
            json!({"product_revision": digest(), "passed": flag(), "checks": assembly_checks(),
            "mass_g": nullable(number()), "worker": worker(), "interfaces_left_out": strings()})
        }
        "assembly.show" => {
            json!({"current": flag(), "record": object(json!({"by": name(), "at_ms": unsigned(),
            "content": object(json!({"product_revision": digest(), "worker": worker(), "facts": digest(),
                "price_book": nullable(digest()), "checks": assembly_checks(), "mass_mg": nullable(unsigned()), "interfaces": digest(), "rules": unsigned()}))}))})
        }
        "assembly.import_step" => {
            json!({"product": name(), "product_revision": digest(), "not_carried_over": strings(),
            "lines": rows(json!({"designator": text(), "part": name(), "name": text(), "quantity": count(),
                "part_revision": digest(), "reused": flag()}))})
        }
        "study.open" => json!({"study": digest()}),
        "study.add_candidate" => {
            json!({"study": digest(), "product_revision": digest(), "ranked": flag(),
            "evaluation": evaluation(), "candidates": count(), "candidates_left": unsigned()})
        }
        "study.conclude" => {
            json!({"study": digest(), "ranking": digests(), "finalists": digests(), "unranked": digests(),
            "packet": digest(), "text": text()})
        }
        "study.show" => {
            json!({"study": digest(), "record": study_record(), "ranking": digests(), "finalists": digests(),
            "unranked": digests(), "budget_used": object(json!({"candidates": unsigned(), "minutes": unsigned(),
                "reported_worker_seconds": nullable(unsigned()), "reported_model_cents": nullable(unsigned())}))})
        }
        "gate.check" => {
            json!({"product_revision": digest(), "level": level(), "passed": flag(), "held": flag(),
            "missing": conditions(), "met": conditions(), "basis": basis()})
        }
        "gate.pass" => {
            json!({"product_revision": digest(), "level": level(), "met": conditions(), "basis": basis()})
        }
        "gate.show" => json!({"product": name(), "revisions": rows(json!({
            "product_revision": digest(), "holds": nullable(level()), "change": nullable(change_record()),
            "stands_at": nullable(level()),
            "levels": rows(json!({"level": level(), "by": name(), "at_ms": unsigned(), "basis": basis(),
                "stands": flag(), "lapsed_because": conditions()})),
            "acceptances": rows(json!({"acceptance": digest(), "level": level(), "key": text(), "reason": text(),
                "by": name(), "at_ms": unsigned()}))}))}),
        "autonomy.show" => autonomy(),
        "assumption.rest_on" | "cost.estimate" | "interface.define" => json!({}),
        _ => return None,
    })
}
