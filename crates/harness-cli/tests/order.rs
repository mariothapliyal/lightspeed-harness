#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{json, Value};

fn lsh(root: &Path, tenant: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
    command
        .arg("--root")
        .arg(root)
        .args(["--tenant", tenant, "--actor", "mario"])
        .env("LSH_SHOP", "shop")
        .env_remove("LSH_DESIGN_WORKER")
        .env_remove("LSH_ASSEMBLY_WORKER");
    command
}

fn run_json(mut command: Command) -> Value {
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "command failed ({:?}):\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn lsh_order_cli_lifecycle_and_live_serve_http_flags() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("hub");

    let profile_path = dir.path().join("mill.json");
    std::fs::write(
        &profile_path,
        json!({
            "name": "mill",
            "travel_mm": [180, 140, 80],
            "materials": ["6061-T6"],
            "tools": [{"diameter_mm": 20, "reach_mm": 25}]
        })
        .to_string(),
    )
    .unwrap();
    let book_path = dir.path().join("prices.json");
    std::fs::write(
        &book_path,
        json!({
            "materials": {
                "6061-T6": {
                    "density_kg_m3": 2700,
                    "price_per_kg_cents": 1000,
                    "removal_rate_mm3_min": 1000
                }
            },
            "machine_rate_cents_per_hour": {"mill": 6000},
            "setup_cents": 2500,
            "per_hole_minutes": 1.0,
            "stock_allowance_mm_per_side": 1.0,
            "gst_basis_points": 1500,
            "validity_days": 7,
            "lead_time": {
                "handling_business_days": 2,
                "available_hours_per_business_day": 8.0,
                "default_material_lead_days": 1,
                "material_lead_days": {"6061-T6": 0},
                "queue_buffer_business_days": 1,
                "expedite": {
                    "price_multiplier_basis_points": 13500,
                    "handling_business_days": 1,
                    "queue_bypass_basis_points": 10000
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let mandate_path = dir.path().join("mandate.json");
    std::fs::write(
        &mandate_path,
        json!({
            "max_order_ex_gst_cents": 250000,
            "max_quantity": 50,
            "allowed_materials": ["6061-T6"],
            "active": true,
            "note": "CLI test mandate"
        })
        .to_string(),
    )
    .unwrap();

    // 1. Declare shop profile, price book with lead times, and buyer mandate.
    assert_eq!(
        run_json({
            let mut c = lsh(&root, "shop");
            c.arg("declare-machine-profile").arg(&profile_path);
            c
        })["ok"],
        true
    );
    assert_eq!(
        run_json({
            let mut c = lsh(&root, "shop");
            c.arg("declare-price-book").arg(&book_path);
            c
        })["ok"],
        true
    );
    assert_eq!(
        run_json({
            let mut c = lsh(&root, "buyer");
            c.args(["order", "declare-mandate"]).arg(&mandate_path);
            c
        })["ok"],
        true
    );
    let mandate = run_json({
        let mut c = lsh(&root, "buyer");
        c.args(["order", "mandate"]);
        c
    });
    assert_eq!(mandate["metadata"]["autonomous_enabled"], true);

    // 2. Submit a valid STEP part, inspect, DFM check, request an expedite quote, and place & confirm order.
    let step_path = dir.path().join("plate.step");
    std::fs::write(
        &step_path,
        include_bytes!("../../harness-geometry/tests/fixtures/plate_with_hole.step"),
    )
    .unwrap();
    assert_eq!(
        run_json({
            let mut c = lsh(&root, "buyer");
            c.args(["create-part", "plate", "Test Plate"]);
            c
        })["ok"],
        true
    );
    let attached = run_json({
        let mut c = lsh(&root, "buyer");
        c.arg("add-artifact")
            .arg(&step_path)
            .args(["--media-type", "model/step"]);
        c
    });
    let geom = attached["artifacts"][0].as_str().unwrap().to_owned();
    let rev = run_json({
        let mut c = lsh(&root, "buyer");
        c.args([
            "create-revision",
            "plate",
            "--artifact",
            &format!("geometry={geom}"),
            "--material",
            "6061-T6",
            "--quantity",
            "4",
        ]);
        c
    })["metadata"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        run_json({
            let mut c = lsh(&root, "buyer");
            c.args(["inspect-geometry", &rev]);
            c
        })["metadata"]["passed"],
        true
    );
    assert_eq!(
        run_json({
            let mut c = lsh(&root, "buyer");
            c.args(["check-dfm", &rev]);
            c
        })["metadata"]["passed"],
        true
    );
    let quote = run_json({
        let mut c = lsh(&root, "buyer");
        c.args(["request-quote", &rev, "--service-tier", "expedite"]);
        c
    });
    assert_eq!(quote["ok"], true, "{quote}");
    assert_eq!(
        quote["metadata"]["record"]["lead_time"]["service_tier"],
        "expedite"
    );
    let quote_id = quote["metadata"]["quote"].as_str().unwrap().to_owned();

    let intent = run_json({
        let mut c = lsh(&root, "buyer");
        c.args([
            "order",
            "intent",
            &quote_id,
            "--idempotency-key",
            "cli-order-1",
            "--recipient",
            "CLI Buyer",
            "--destination",
            "10 Queen St, Auckland",
            "--evidence-level",
            "inspection_report",
        ]);
        c
    });
    assert_eq!(intent["ok"], true, "{intent}");
    let order_id = intent["metadata"]["order"].as_str().unwrap().to_owned();

    assert_eq!(
        run_json({
            let mut c = lsh(&root, "buyer");
            c.args(["order", "confirm", &order_id]);
            c
        })["metadata"]["status"],
        "confirmed"
    );

    // Shop queue now holds the committed job.
    let queue = run_json({
        let mut c = lsh(&root, "shop");
        c.args(["order", "queue"]);
        c
    });
    assert_eq!(queue["metadata"]["entries"].as_array().unwrap().len(), 1);

    // Advance through Scheduled -> InProduction -> QualityCheck -> Dispatched and verify shop queue clears.
    for (stage, note) in [
        ("scheduled", "Queued for mill"),
        ("in_production", "Machining 4 parts on mill"),
        ("quality_check", "Inspecting bore diameter"),
    ] {
        assert_eq!(
            run_json({
                let mut c = lsh(&root, "buyer");
                c.args([
                    "order", "advance", &order_id, "--status", stage, "--note", note,
                ]);
                c
            })["metadata"]["status"],
            stage
        );
    }
    assert_eq!(
        run_json({
            let mut c = lsh(&root, "buyer");
            c.args([
                "order",
                "advance",
                &order_id,
                "--status",
                "dispatched",
                "--carrier",
                "NZ Post",
                "--tracking",
                "CLI-TRACK-42",
                "--note",
                "Dispatched with inspection sheet",
            ]);
            c
        })["metadata"]["status"],
        "dispatched"
    );
    let shown = run_json({
        let mut c = lsh(&root, "buyer");
        c.args(["order", "show", &order_id]);
        c
    });
    assert_eq!(
        shown["metadata"]["record"]["fulfillment"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["tracking_number"],
        "CLI-TRACK-42"
    );
    let listed = run_json({
        let mut c = lsh(&root, "buyer");
        c.args(["order", "list", "--status", "dispatched"]);
        c
    });
    assert_eq!(
        listed["metadata"]["orders"][0]["tracking"]["tracking_number"],
        "CLI-TRACK-42"
    );
    let queue_after = run_json({
        let mut c = lsh(&root, "shop");
        c.args(["order", "queue"]);
        c
    });
    assert!(queue_after["metadata"]["entries"]
        .as_array()
        .unwrap()
        .is_empty());

    // Human handoff record + staff resolution.
    let handoff = run_json({
        let mut c = lsh(&root, "buyer");
        c.args([
            "order",
            "handoff",
            "--topic",
            "shipping_note",
            "--summary",
            "Include copy of material cert in parcel",
            "--order",
            &order_id,
        ]);
        c
    });
    let handoff_id = handoff["metadata"]["handoff"].as_str().unwrap().to_owned();
    assert_eq!(
        run_json({
            let mut c = lsh(&root, "buyer");
            c.args([
                "order",
                "resolve-handoff",
                &handoff_id,
                "--resolution",
                "Cert included in pouch",
            ]);
            c
        })["ok"],
        true
    );

    // Verify both tenant logs replay cleanly.
    for tenant in ["shop", "buyer"] {
        let verified = run_json({
            let mut c = lsh(&root, tenant);
            c.arg("verify");
            c
        });
        assert!(verified["seq"].as_u64().unwrap() > 0);
    }

    // 3. Launch live `lsh serve-http` with `--public-url` and `--rate-limit-per-minute` and hit `/.well-known/mcp.json`.
    let creds = dir.path().join("creds.json");
    std::fs::write(&creds, r#"{"tok":{"tenant":"buyer","actor":"agent"}}"#).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_lsh"))
        .arg("--root")
        .arg(&root)
        .args([
            "serve-http",
            "--shop",
            "shop",
            "--bind",
            "127.0.0.1:0",
            "--credentials",
        ])
        .arg(&creds)
        .args([
            "--public-url",
            "https://live.lightspeed.nz",
            "--rate-limit-per-minute",
            "120",
            "--max-workers",
            "16",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut ready_line = String::new();
    stderr.read_line(&mut ready_line).unwrap();
    let address = ready_line
        .trim()
        .strip_prefix("Listening on http://")
        .unwrap()
        .to_owned();

    let mut stream = TcpStream::connect(&address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "GET /.well-known/mcp.json HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let _ = child.kill();
    let _ = child.wait();

    assert!(raw.starts_with("HTTP/1.1 200 OK\r\n"), "{raw}");
    let (_, body) = raw.split_once("\r\n\r\n").unwrap();
    let disc: Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        disc["transports"]["mcp_streamable_http"]["url"],
        "https://live.lightspeed.nz/mcp"
    );
}
