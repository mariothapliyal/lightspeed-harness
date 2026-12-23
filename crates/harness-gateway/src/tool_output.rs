use serde_json::{json, Value};

use super::{delivery_schema, field, schema};
use field::{count, digest, name, text};

#[path = "tool_output/staff.rs"]
mod staff;

fn object(properties: Value) -> Value {
    json!({"type": "object", "properties": properties})
}

fn array(items: Value) -> Value {
    json!({"type": "array", "items": items})
}

fn map(items: Value) -> Value {
    json!({"type": "object", "additionalProperties": items})
}

fn nullable(value: Value) -> Value {
    json!({"anyOf": [value, {"type": "null"}]})
}

fn enumeration(values: &[&str]) -> Value {
    json!({"type": "string", "enum": values})
}

fn flag() -> Value {
    json!({"type": "boolean"})
}

fn integer() -> Value {
    json!({"type": "integer"})
}

fn unsigned() -> Value {
    json!({"type": "integer", "minimum": 0})
}

fn number() -> Value {
    json!({"type": "number"})
}

fn vector(size: u8, items: Value) -> Value {
    json!({"type": "array", "minItems": size, "maxItems": size, "items": items})
}

fn tagged(kind: &str, fields: &[(&str, Value)]) -> Value {
    let mut fields: Vec<_> = fields.iter().map(|(k, v)| (*k, v.clone(), true)).collect();
    fields.push(("kind", json!({"const": kind}), true));
    schema(&fields)
}

fn dfm_finding() -> Value {
    let fixes = json!({"oneOf": [
        tagged("widen_hole", &[("min_diameter_mm", number()), ("note", text())]),
        tagged("shorten_hole", &[("max_depth_mm", number()), ("note", text())]),
        tagged("convert_to_through_hole", &[("required_reach_mm", number()), ("max_tool_reach_mm", number()), ("note", text())]),
        tagged("round_corner", &[("min_radius_mm", number()), ("note", text())]),
        tagged("shorten_corner", &[("max_depth_mm", number()), ("note", text())]),
        tagged("open_corner", &[("note", text())]),
        tagged("thin_part", &[("max_thickness_mm", number()), ("note", text())]),
        tagged("turn_model", &[("about", array(enumeration(&["X", "Y", "Z"]))), ("note", text())]),
        tagged("shrink_axis", &[("axis", text()), ("max_part_mm", number()), ("stock_allowance_per_side_mm", number()), ("note", text())]),
        tagged("change_material", &[("allowed_materials", array(text())), ("note", text())]),
        tagged("thicken_section", &[("section_kind", text()), ("min_thickness_mm", number()), ("centre_mm", vector(3, number())), ("note", text())])
    ]});
    object(json!({
        "severity": enumeration(&["blocking", "warning"]),
        "location": text(), "reason": text(),
        "issue": {"oneOf": [
            tagged("travel", &[("axis", unsigned())]),
            object(json!({"kind": enumeration(&["material", "hole_diameter", "hole_reach", "thin_wall", "thin_floor", "inside_corner"])}))
        ]},
        "remediation": object(json!({
            "measured_mm": number(), "limit_mm": number(),
            "axis_origin_mm": vector(3, number()), "axis_direction": vector(3, number()),
            "through": flag(), "fixes": array(fixes)
        }))
    }))
}

fn dfm_checks() -> Value {
    map(object(
        json!({"profile": digest(), "capable": flag(), "findings": array(dfm_finding())}),
    ))
}

fn measurements() -> Value {
    nullable(object(json!({"volume_mm3": number(), "area_mm2": number(),
        "bbox_min_mm": vector(3, number()), "bbox_max_mm": vector(3, number())})))
}

fn features() -> Value {
    array(object(
        json!({"id": text(), "kind": enumeration(&["hole", "boss"]),
        "diameter_mm": number(), "length_mm": number(), "through": nullable(flag()),
        "axis_origin_mm": vector(3, number()), "axis_direction": vector(3, number()),
        "open_ends": vector(2, flag())}),
    ))
}

fn thin_sections() -> Value {
    array(object(
        json!({"id": text(), "kind": enumeration(&["wall", "floor"]),
        "thickness_mm": number(), "span_mm": vector(2, number()), "centre_mm": vector(3, number()),
        "normal": vector(3, number()), "span_directions": vector(2, vector(3, number())),
        "attached": vector(2, vector(2, flag())), "middle_mm": vector(3, number())}),
    ))
}

fn corners() -> Value {
    array(object(
        json!({"id": text(), "radius_mm": number(), "depth_mm": number(),
        "open_ends": vector(2, flag()), "origin_mm": vector(3, number()), "direction": vector(3, number())}),
    ))
}

fn geometry_report() -> Value {
    object(
        json!({"method": text(), "source_unit": field::unit(), "valid": flag(),
        "findings": array(text()), "measurements": measurements(), "features": features(),
        "thin_sections": thin_sections(), "corners": corners()}),
    )
}

fn lead_time() -> Value {
    object(
        json!({"service_tier": enumeration(&["standard", "expedite"]),
        "handling_business_days": unsigned(), "material_lead_days": unsigned(),
        "queue_micro_minutes": unsigned(), "job_machining_micro_minutes": unsigned(),
        "production_business_days": unsigned(), "queue_buffer_business_days": unsigned(),
        "total_business_days": unsigned(), "estimated_ship_at_ms": unsigned()}),
    )
}

fn money() -> Value {
    object(json!({"ex_gst_cents": integer(), "gst_cents": integer(), "incl_gst_cents": integer()}))
}

fn price_delta() -> Value {
    object(
        json!({"setup": money(), "material": money(), "machining": money(), "per_part": money(), "total": money()}),
    )
}

fn option_estimate() -> Value {
    let change = json!({"oneOf": [
        tagged("hole", &[("diameter_mm", number()), ("depth_mm", number())]),
        tagged("material", &[("material", text())]),
        tagged("profile", &[("profile", text())]),
        tagged("more_travel", &[("min_travel_mm", vector(3, number()))]),
        tagged("turn", &[("about", array(enumeration(&["X", "Y", "Z"])))]),
        tagged("scale", &[("factor", number()), ("bbox_mm", vector(3, number()))]),
        tagged("tool", &[("max_diameter_mm", number()), ("min_reach_mm", number())]),
        tagged("thicken_section", &[("min_thickness_mm", number())]),
        tagged("round_corner", &[("min_radius_mm", nullable(number()))])
    ]});
    object(
        json!({"profile": text(), "finding": dfm_finding(), "change": change, "reason": text(),
        "remaining_findings": array(dfm_finding()), "before": nullable(price()), "after": nullable(price()),
        "before_profile": nullable(text()), "after_profile": nullable(text()),
        "deltas": nullable(price_delta()), "estimate_limits": array(text())}),
    )
}

fn price() -> Value {
    object(
        json!({"currency": text(), "gst_basis_points": unsigned(), "quantity": count(),
        "setup": money(), "material": money(), "machining": money(), "per_part": money(), "total": money(),
        "machining_micro_minutes_per_part": unsigned()}),
    )
}

fn quote_status() -> Value {
    enumeration(&["valid", "expired", "void"])
}

fn quote_record() -> Value {
    object(
        json!({"revision": digest(), "shop": name(), "profile_name": text(), "profile": digest(),
        "price_book": digest(), "dfm_evidence": digest(), "created_at_ms": unsigned(),
        "expires_at_ms": unsigned(), "assumptions": array(text()), "open_questions": array(digest()),
        "price": price(), "lead_time": lead_time(), "requirements": digest()}),
    )
}

fn mandate_evaluation() -> Value {
    schema(&[
        ("covered", flag(), true),
        ("mandate", digest(), false),
        ("reasons", array(text()), true),
    ])
}

pub(super) fn order_status() -> Value {
    enumeration(&[
        "intent_recorded",
        "confirmed",
        "scheduled",
        "in_production",
        "quality_check",
        "on_hold",
        "dispatched",
        "delivered",
        "cancelled",
    ])
}

fn evidence_level() -> Value {
    enumeration(&[
        "finished_part_only",
        "inspection_report",
        "full_traceability",
    ])
}

fn intent() -> Value {
    object(
        json!({"idempotency_key": field::idempotency_key(), "quote": digest(), "part": name(),
        "revision": digest(), "shop": name(), "profile_name": text(), "material": text(),
        "quantity": count(), "price": price(), "lead_time": lead_time(), "delivery": delivery_schema(true),
        "evidence_level": evidence_level(), "repeat": flag()}),
    )
}

fn confirmation() -> Value {
    object(
        json!({"confirmed_by": name(), "confirmed_at_ms": unsigned(), "via_mandate": digest(),
        "committed_ship_at_ms": unsigned(), "lead_time": lead_time()}),
    )
}

fn order_record() -> Value {
    let fulfillment = object(
        json!({"status": order_status(), "by": name(), "at_ms": unsigned(),
        "note": text(), "job": name(), "release_result": digest(), "carrier": text(),
        "tracking_number": text(), "evidence_artifacts": array(digest()), "action_required": text(),
        "without_evidence": text()}),
    );
    object(
        json!({"order": digest(), "content": intent(), "status": order_status(), "created_by": name(),
        "created_at_ms": unsigned(), "updated_at_ms": unsigned(), "updated_seq": unsigned(),
        "confirmation": confirmation(), "cancellation_reason": text(), "cancelled_by": name(),
        "fulfillment": array(fulfillment)}),
    )
}

fn order_row() -> Value {
    let tracking = object(
        json!({"carrier": nullable(text()), "tracking_number": text(), "at_ms": unsigned()}),
    );
    object(
        json!({"order": digest(), "idempotency_key": field::idempotency_key(), "quote": digest(),
        "part": name(), "revision": digest(), "profile_name": text(), "material": text(), "quantity": count(),
        "status": order_status(), "evidence_level": evidence_level(), "price": price(), "lead_time": nullable(lead_time()),
        "created_at_ms": unsigned(), "updated_at_ms": unsigned(), "confirmed_at_ms": nullable(unsigned()),
        "committed_ship_at_ms": nullable(unsigned()), "tracking": nullable(tracking), "action_required": nullable(text()),
        "without_evidence": nullable(text())}),
    )
}

fn handoff_content() -> Value {
    object(
        json!({"topic": text(), "summary": text(), "part": name(), "revision": digest(), "quote": digest(), "order": digest(),
        "again": count()}),
    )
}

fn handoff_record() -> Value {
    object(
        json!({"handoff": digest(), "content": handoff_content(), "created_by": name(),
        "created_at_ms": unsigned(), "resolved_by": name(), "resolved_at_ms": unsigned(), "resolution": text()}),
    )
}

fn metadata(tool: &str) -> Option<Value> {
    Some(match tool {
        "part.preflight" => {
            json!({"committed": {"const": false}, "passed": flag(), "geometry_valid": flag(),
            "measurements": measurements(), "features": features(), "thin_sections": thin_sections(), "corners": corners(),
            "report": geometry_report(), "capable_profiles": array(text()), "profiles": dfm_checks(),
            "estimates": map(object(json!({"profile_name": text(), "price": price(), "lead_time": nullable(lead_time())})))})
        }
        "dfm.check" => {
            json!({"evidence": digest(), "passed": flag(), "capable_profiles": array(text()),
            "report": object(json!({"revision": digest(), "inspection": digest(), "shop": name(),
                "price_book": nullable(digest()), "profiles": dfm_checks(), "assumptions": array(text())}))})
        }
        "quote.submit" => {
            json!({"quote": digest(), "status": quote_status(), "record": quote_record(),
            "part": name(), "revision": digest(), "geometry_artifact": digest(), "dfm_evidence": digest(),
            "mandate_evaluation": mandate_evaluation(), "idempotent_replay": flag(),
            "voided_quotes": array(digest()), "stopped_orders": array(digest()),
            "passed": flag(), "geometry_valid": flag(), "report": geometry_report(), "profiles": dfm_checks()})
        }
        "quote.request" | "quote.get" => {
            json!({"quote": digest(), "status": quote_status(), "reason": text(), "record": quote_record(),
            "order": digest(), "orderable": flag(), "current_lead_time": lead_time()})
        }
        "quote.compare" => {
            let quote =
                object(json!({"quote": digest(), "status": quote_status(), "price": price()}));
            json!({"currency": text(), "a": quote, "b": quote, "quantity_delta": integer(),
                "deltas": price_delta()})
        }
        "quote.list" => {
            json!({"quotes": array(object(json!({"quote": digest(), "part": nullable(name()),
            "revision": digest(), "quantity": count(), "profile_name": text(), "currency": text(),
            "total_ex_gst_cents": integer(), "total_incl_gst_cents": integer(), "expires_at_ms": unsigned()})))})
        }
        "mandate.get" => {
            let terms = object(
                json!({"max_order_ex_gst_cents": unsigned(), "max_total_ex_gst_cents": unsigned(),
                "total_period_days": count(), "max_open_orders": count(), "max_quantity": count(),
                "allowed_materials": array(text()), "allowed_actors": array(name()), "min_evidence_level": evidence_level(),
                "expires_at_ms": unsigned(), "active": flag(), "note": text()}),
            );
            json!({"autonomous_enabled": flag(), "expired": flag(), "mandate": digest(),
                "max_order_ex_gst_cents": unsigned(), "record": object(json!({"mandate": digest(), "content": terms,
                    "declared_by": name(), "declared_at_ms": unsigned()})),
                "spending": object(json!({"period_days": nullable(count()), "spent": money(),
                    "remaining": nullable(object(json!({"ex_gst_cents": unsigned(), "incl_gst_cents": nullable(unsigned())}))),
                    "open_orders": unsigned(), "open_orders_left": nullable(unsigned())}))})
        }
        "order.intent" => {
            json!({"order": digest(), "status": order_status(), "idempotent_replay": flag(),
            "updated_at_ms": unsigned(), "mandate_evaluation": mandate_evaluation(),
            "record": {"anyOf": [intent(), order_record()]}, "current_lead_time": lead_time()})
        }
        "order.confirm" => {
            json!({"order": digest(), "status": order_status(), "idempotent_replay": flag(),
            "updated_at_ms": unsigned(), "record": order_record(),
            "confirmation": confirmation(), "via_mandate": nullable(digest()), "committed_ship_at_ms": nullable(unsigned()),
            "lead_time": nullable(lead_time()), "price": price(), "mandate_evaluation": mandate_evaluation(),
            "quoted_business_days": nullable(unsigned()), "current_lead_time": lead_time(),
            "overruns": array(object(json!({"order": digest(), "customer": name(), "profile_name": text(),
                "queued_at_ms": unsigned(), "promised_ship_at_ms": unsigned(), "promised_business_days": unsigned(),
                "needed_business_days": unsigned(), "expected_ship_at_ms": unsigned()})))})
        }
        "order.get" | "order.cancel" => {
            json!({"order": digest(), "status": order_status(), "updated_at_ms": unsigned(),
            "record": order_record(), "reason": text(), "idempotent_replay": flag()})
        }
        "order.list" => {
            json!({"orders": array(order_row()), "changed_elsewhere": array(order_row()), "cursor": text(), "as_of_ms": unsigned()})
        }
        "handoff.request" => {
            json!({"handoff": digest(), "idempotent_replay": flag(), "record": {"anyOf": [handoff_content(), handoff_record()]}})
        }
        "handoff.list" => json!({"handoffs": array(handoff_record())}),
        "geometry.inspect" => {
            json!({"evidence": digest(), "passed": flag(), "measurements": measurements(),
            "features": features(), "thin_sections": thin_sections(), "corners": corners()})
        }
        "geometry.summary" => json!({"revision": digest(), "evidence": digest(), "passed": flag(),
            "measurements": measurements(), "features": features(), "report": object(json!({
                "primary": geometry_report(), "second": nullable(geometry_report()), "differences": array(text()),
                "relative_tolerance": number(), "absolute_tolerance_mm": number()}))}),
        "capabilities.get" => {
            json!({"profiles": array(object(json!({"name": text(), "travel_mm": vector(3, number()),
            "materials": array(text()), "tools": array(object(json!({"diameter_mm": number(), "reach_mm": number()}))),
            "min_wall_thickness_mm": number(), "min_floor_thickness_mm": number(), "max_thin_aspect_ratio": number(),
            "setup_id": name()}))), "materials": array(text()), "active_queue_micro_minutes_by_profile": map(unsigned()),
            "lead_time_schedule": object(json!({"handling_business_days": unsigned(), "available_hours_per_business_day": number(),
                "default_material_lead_days": unsigned(), "material_lead_days": map(unsigned()), "queue_buffer_business_days": unsigned(),
                "utc_offset_minutes": integer(), "expedite": object(json!({"price_multiplier_basis_points": unsigned(), "handling_business_days": unsigned(),
                    "queue_bypass_basis_points": unsigned()}))}))})
        }
        "part.create" => json!({"part": name()}),
        "file.attach" => json!({}),
        "part.list" => {
            json!({"parts": array(object(json!({"part": name(), "name": text(), "revisions": array(digest())})))})
        }
        "part.get" => {
            json!({"part": name(), "name": text(), "revisions": array(object(json!({"revision": digest(),
            "content": object(json!({"part": name(), "parent": nullable(digest()), "artifacts": map(digest()),
                "material": nullable(text()), "quantity": nullable(count()), "units": map(field::unit())}))})))})
        }
        "revision.create" => json!({"part": name(), "revision": digest()}),
        "artifact.get" => {
            json!({"artifact": digest(), "media_type": text(), "name": nullable(text()), "size": unsigned(),
            "bytes_base64": {"type": "string", "contentEncoding": "base64"}})
        }
        "requirement.add" => json!({"requirement": digest()}),
        "requirement.withdraw" => json!({"requirement": digest(), "part": name()}),
        "requirement.list" => {
            json!({"requirements": array(object(json!({"requirement": digest(), "part": name(),
            "feature": nullable(text()), "confirmed_by": nullable(name()), "requirement_kind": super::requirement_schema(),
            "source": super::source_schema(true)}))),
            "withdrawn": array(object(json!({"requirement": digest(), "part": name(),
            "requirement_kind": super::requirement_schema(), "withdrawn_by": name(),
            "withdrawn_at_ms": unsigned(), "reason": text()})))})
        }
        "requirements.check" => json!({"evidence": digest(), "passed": flag(),
            "counts": object(json!({"met": unsigned(), "not_met": unsigned(), "not_checked": unsigned()})),
            "outcomes": array(object(json!({"requirement": digest(), "what": text(), "confirmed": flag(),
                "status": enumeration(&["met", "not_met", "unchecked"]), "detail": text()})))}),
        "question.answer" => json!({"question": digest()}),
        "question.list" => {
            json!({"questions": array(object(json!({"question": digest(), "part": name(),
            "text": text(), "source": super::source_schema(true), "answer": nullable(object(json!({"by": name(), "text": text()})))})))})
        }
        "option.propose" => {
            json!({"evidence": digest(), "assumptions": array(text()), "options": array(option_estimate())})
        }
        _ => return None,
    })
}

pub(super) fn tool_result(tool: &str) -> Value {
    let fields = metadata(tool)
        .map(|fields| (fields, false))
        .or_else(|| staff::public_design_metadata(tool).map(|fields| (fields, true)))
        .or_else(|| staff::metadata(tool).map(|fields| (fields, true)));
    let metadata = fields.map_or(json!(false), |(mut properties, closed)| {
        properties["event_seq"] = unsigned();
        properties["event_digest"] = digest();
        let mut schema = object(properties);
        if closed {
            schema["additionalProperties"] = json!(false);
        }
        schema
    });
    schema(&[
        ("ok", flag(), true),
        ("summary", text(), true),
        ("artifacts", array(digest()), true),
        ("findings", array(text()), true),
        ("next_actions", array(text()), true),
        ("recovery_hint", nullable(text()), true),
        ("metadata", metadata, true),
    ])
}
