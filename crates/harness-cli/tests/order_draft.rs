//! The job drafted from a confirmed order, filled in at the job editor and run
//! on the real engine: its holes are where the part has them, and the release
//! gate waits for the customer's requirements.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::editor::{draft_from_nothing, setup_with_travel, values};
use common::Lsh;
use serde_json::{json, Value};

/// mill-1's setup, typed as in `job_setup.rs`.
fn declare_setup(lsh: &Lsh) -> String {
    let form = lsh.write(
        "setup.json",
        &json!({
            "format": "lightspeed-setup-draft-1",
            "values": values(&[
                ("machine", "mill-1"), ("profile_id", "mill-3x-v1"), ("profile_version", "1.0.0"),
                ("x_min", "-150"), ("x_max", "150"), ("x_margin", "2"), ("x_rate", "6000"), ("x_accel", "500"),
                ("y_min", "-150"), ("y_max", "150"), ("y_margin", "2"), ("y_rate", "6000"), ("y_accel", "500"),
                ("z_min", "-120"), ("z_max", "120"), ("z_margin", "2"), ("z_rate", "4000"), ("z_accel", "400"),
                ("min_rpm", "1000"), ("max_rpm", "18000"), ("max_power_kw", "3.5"), ("max_torque_nm", "4.5"),
                ("gauge_x", "0"), ("gauge_y", "0"), ("gauge_z", "90"),
            ]),
            "nose": [["0", "24"], ["20", "24"]],
        }),
    );
    let declared = lsh.ok("shop", &["job", "setup-form", &form, "--declare"]);
    declared["metadata"]["setup"].as_str().unwrap().to_owned()
}

fn id<'a>(answer: &'a Value, key: &str) -> &'a str {
    answer["metadata"][key].as_str().unwrap()
}

/// A plate drawn about its centre with a 10 mm hole at (10, 5), and an M6
/// thread asked for in its email.
fn ordered(lsh: &Lsh) -> Value {
    let book = lsh.write(
        "book.json",
        &json!({
            "materials": {"6061-T6": {"density_kg_m3": 2700, "price_per_kg_cents": 1000, "removal_rate_mm3_min": 1000}},
            "machine_rate_cents_per_hour": {"mill-1": 6000}, "setup_cents": 2500, "per_hole_minutes": 1.0,
            "stock_allowance_mm_per_side": 1.0, "gst_basis_points": 1500, "validity_days": 7
        }),
    );
    lsh.ok("shop", &["declare-price-book", &book]);
    let stock = lsh.write(
        "stock.json",
        &json!({"material": "6061-T6", "shape": {"kind": "box", "size_mm": [42, 32, 12]}}),
    );
    lsh.ok("shop", &["job", "declare-stock", "al-42x32x12", &stock]);

    lsh.ok("buyer", &["create-part", "lid", "Lid"]);
    let email = lsh.root.path().join("email.txt");
    std::fs::write(&email, "Tapped M6x1.0\n").unwrap();
    let email = lsh.ok(
        "buyer",
        &[
            "add-artifact",
            email.to_str().unwrap(),
            "--media-type",
            "text/plain",
        ],
    );
    let read = lsh.ok(
        "buyer",
        &[
            "read-intake",
            "lid",
            email["artifacts"][0].as_str().unwrap(),
        ],
    );
    let thread = read["metadata"]["requirements"][0].as_str().unwrap();
    lsh.ok("buyer", &["confirm-requirement", thread]);

    let model = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../harness-geometry/tests/fixtures/offset_hole_plate.step"
    );
    let model = lsh.ok(
        "buyer",
        &["add-artifact", model, "--media-type", "model/step"],
    );
    let geometry = format!("geometry={}", model["artifacts"][0].as_str().unwrap());
    let made = lsh.ok(
        "buyer",
        &[
            "create-revision",
            "lid",
            "--artifact",
            &geometry,
            "--material",
            "6061-T6",
            "--quantity",
            "1",
        ],
    );
    let revision = id(&made, "revision");
    for check in ["inspect-geometry", "check-dfm"] {
        lsh.ok("buyer", &[check, revision]);
    }
    // The check does not pass: a thread cannot be read from the geometry.
    lsh.run("buyer", &["check-requirements", revision]);
    let quote = lsh.ok("buyer", &["request-quote", revision]);
    let order = lsh.ok(
        "buyer",
        &[
            "order",
            "intent",
            id(&quote, "quote"),
            "--idempotency-key",
            "k",
            "--recipient",
            "R",
            "--destination",
            "Auckland",
        ],
    );
    let order = id(&order, "order");
    lsh.ok("buyer", &["order", "confirm", order]);
    lsh.ok(
        "shop",
        &["order", "job-draft", order, "--customer", "buyer"],
    )
}

/// What a person adds to the draft: heights, the machine's setup, the grid, a
/// tool and its speeds. The envelope is read off the drawing: the plate itself,
/// and inside it the 18 mm of it clear of the hole.
fn filled(drafted: &Value, setup: &str) -> Value {
    let mut draft = drafted["metadata"]["draft"].clone();
    let typed = draft_from_nothing("unused", "unused", "", "none");
    for (key, value) in typed["values"].as_object().unwrap() {
        if draft["values"].get(key).is_none() {
            draft["values"][key] = value.clone();
        }
    }
    draft["values"]["setup"] = json!(format!("shop:{setup}"));
    for (key, value) in [
        ("inner_min_x", "-20"),
        ("inner_min_y", "-15"),
        ("inner_min_z", "-5"),
        ("inner_max_x", "-2"),
        ("inner_max_y", "15"),
        ("inner_max_z", "5"),
        ("outer_min_x", "-21"),
        ("outer_min_y", "-16"),
        ("outer_min_z", "-6"),
        ("outer_max_x", "21"),
        ("outer_max_y", "16"),
        ("outer_max_z", "6"),
        ("check_leftover", "false"),
    ] {
        draft["values"][key] = json!(value);
    }
    draft["tools"] = typed["tools"].clone();
    // The end mill goes straight down, so its maker must say that it can.
    draft["tools"][0]["values"]["centre_cutting"] = json!("true");
    let operation = &mut draft["operations"][0]["values"];
    for (key, value) in [
        ("tool", "em10-a"),
        ("source", "maker_data"),
        ("spindle_rpm", "10000"),
        ("feed", "1200"),
        ("plunge_feed", "300"),
        ("top_z", "6"),
        ("retract_z", "8"),
        ("clearance_z", "14"),
        ("retract", "feed"),
        ("retract_feed", "600"),
    ] {
        operation[key] = json!(value);
    }
    draft
}

#[test]
fn an_orders_drafted_job_runs_clean_against_the_parts_own_envelope() {
    let lsh = Lsh::new();
    setup_with_travel(&lsh, [300, 300, 240]);
    let setup = declare_setup(&lsh);
    let drafted = ordered(&lsh);
    let draft = filled(&drafted, &setup);
    let path = lsh.write("filled.json", &draft);
    let (code, recorded) = lsh.run("shop", &["job", "draft", &path, "--record"]);
    assert_eq!(code, 0, "{recorded:#}");
    let job = draft["values"]["job_id"].as_str().unwrap();
    let run = lsh.ok("shop", &["job", "run", job]);
    assert_eq!(run["metadata"]["state"], "clean", "{run:#}");

    // With the corner at 0, as the draft had it before, the same envelope is
    // cut into, or the job cannot be made at all.
    let mut wrong = draft.clone();
    wrong["values"]["job_id"] = json!("corner-at-zero");
    for key in ["corner_x", "corner_y", "corner_z"] {
        wrong["values"][key] = json!("0");
    }
    let path = lsh.write("wrong.json", &wrong);
    let (code, _) = lsh.run("shop", &["job", "draft", &path, "--record"]);
    if code == 0 {
        let (_, run) = lsh.run("shop", &["job", "run", "corner-at-zero"]);
        assert_ne!(run["metadata"]["state"], "clean", "{run:#}");
    }

    // The thread is on the shop's part, and the gate counts it until a person
    // in the shop takes it on.
    let gate = || lsh.run("shop", &["job", "gate", id(&run, "result")]).1;
    let condition = |gate: &Value| {
        gate["metadata"]["conditions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|condition| condition["number"] == 1)
            .unwrap()
            .clone()
    };
    let waiting = condition(&gate());
    assert_eq!(waiting["passed"], false, "{waiting:#}");
    assert_eq!(waiting["inputs"]["open_blocking_requirements"], 1);
    let state = lsh.ok("shop", &["state"]);
    let requirement = state["requirements"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap();
    lsh.ok("shop", &["confirm-requirement", requirement]);
    assert_eq!(condition(&gate())["passed"], true);
}
