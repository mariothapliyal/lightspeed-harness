#!/usr/bin/env python3
"""Makes the golden workspace in tests/fixtures/golden-v1 with a given lsh.

It was run once, with lsh built at commit 5c9f5b0, to write logs in event
format 1. Do not run it again to refresh the fixture: the point of the
fixture is that it was written by an earlier release.

    python3 golden-v1.seed.py <lsh> <empty folder>
"""
import json
import subprocess
import sys
from pathlib import Path

LSH, ROOT = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
REPO = Path(__file__).resolve().parents[4]
CLI = REPO / "crates" / "harness-cli" / "tests" / "fixtures"
GEOMETRY = REPO / "crates" / "harness-geometry" / "tests" / "fixtures"
WORK = ROOT.parent / (ROOT.name + "-inputs")


def lsh(tenant, *args, actor="mario", code=0):
    done = subprocess.run(
        [LSH, "--root", ROOT, "--tenant", tenant, "--actor", actor, "--shop", "shop", *map(str, args)],
        capture_output=True, text=True)
    if done.returncode != code:
        sys.exit(f"lsh {' '.join(map(str, args))} exited {done.returncode}:\n{done.stdout}{done.stderr}")
    return json.loads(done.stdout) if done.stdout.strip() else None


def write(name, value):
    WORK.mkdir(parents=True, exist_ok=True)
    path = WORK / name
    path.write_text(value if isinstance(value, str) else json.dumps(value))
    return path


def add(tenant, path, media_type):
    return lsh(tenant, "add-artifact", path, "--media-type", media_type)["artifacts"][0]


ROOT.mkdir(parents=True)
records = json.loads((CLI / "job-shop-records.json").read_text())
release = json.loads((CLI / "job-release-records.json").read_text())

# The shop: a machine, a price book, a tool library, stock, fixtures, a setup and force data.
lsh("shop", "declare-machine-profile", write("mill.json", release["machine_profile"]))
lsh("shop", "declare-price-book", write("prices.json", {
    "materials": {"6061-T6": {"density_kg_m3": 2700, "price_per_kg_cents": 1000, "removal_rate_mm3_min": 1000}},
    "machine_rate_cents_per_hour": {"mill-1": 6000}, "setup_cents": 2500, "per_hole_minutes": 1.0,
    "stock_allowance_mm_per_side": 1.0, "gst_basis_points": 1500, "validity_days": 7,
    "lead_time": {"handling_business_days": 2, "available_hours_per_business_day": 8.0,
                  "default_material_lead_days": 1, "material_lead_days": {"6061-T6": 0},
                  "queue_buffer_business_days": 1}}))
lsh("shop", "tooling", "define-cutter", "em10", write("em10.json", records["cutter"]))
lsh("shop", "tooling", "define-holder", "bt30-er", write("holder.json", records["holder"]))
lsh("shop", "tooling", "assemble", "em10-a", write("em10-a.json", records["assembly"]))
lsh("shop", "tooling", "declare-capacity", "mill-1", write("capacity.json", release["capacity"]))
lsh("shop", "tooling", "load", "em10-a", "--machine", "mill-1", "--station", "1")
m = records["measurement"]
lsh("shop", "tooling", "measure", "em10-a", "--gauge-length", m["gauge_length_mm"], "--diameter", m["diameter_mm"],
    "--method", m["method"], "--instrument", m["instrument"])
for stock, spec in release["stock"].items():
    lsh("shop", "job", "declare-stock", stock, write(f"{stock}.json", spec))
for fixture, spec in release["fixtures"].items():
    lsh("shop", "job", "declare-fixture", fixture, write(f"{fixture}.json", spec))
lsh("shop", "auth", "issue", "--for-tenant", "acme", "--for-actor", "agent-1", "--client-name", "golden")

# The customer: a part from a STEP file, its requirements, inspection, DFM, a quote and orders.
lsh("acme", "offer", "policy", write("policy.json", release["policy"]))
lsh("acme", "create-part", "plate", "Plate")
step = add("acme", CLI / "job-plate.step", "model/step")
revision = lsh("acme", "create-revision", "plate", "--artifact", f"geometry={step}", "--material", "6061-T6",
               "--quantity", "1")["metadata"]["revision"]
lsh("acme", "inspect-geometry", revision)
lsh("acme", "check-dfm", revision)
quote = lsh("acme", "request-quote", revision)["metadata"]["quote"]
lsh("acme", "order", "declare-mandate", write("mandate.json", {
    "max_order_ex_gst_cents": 250000, "max_quantity": 50, "allowed_materials": ["6061-T6"], "active": True,
    "note": "Golden mandate"}))
order = lsh("acme", "order", "intent", quote, "--idempotency-key", "golden-1", "--recipient", "Golden Buyer",
            "--destination", "10 Queen St, Auckland", "--evidence-level", "inspection_report")["metadata"]["order"]
lsh("acme", "order", "confirm", order)
lsh("acme", "order", "advance", order, "--status", "scheduled", "--note", "Queued for mill-1")
handoff = lsh("acme", "order", "handoff", "--topic", "shipping_note", "--summary", "Pack with a cert",
              "--order", order)["metadata"]["handoff"]
lsh("acme", "order", "resolve-handoff", handoff, "--resolution", "Cert packed")
second = lsh("acme", "order", "intent", quote, "--idempotency-key", "golden-2", "--recipient", "Golden Buyer",
             "--destination", "10 Queen St, Auckland", "--evidence-level", "inspection_report")["metadata"]["order"]
lsh("acme", "order", "cancel", second, "--reason", "Ordered twice")
lsh("shop", "order", "queue")
# A requirement and a question, recorded after the quote so they do not void it.
dimension = lsh("acme", "add-dimension", "plate", "40 mm", "0.1 mm", "0.1 mm",
                "--said", "the drawing")["metadata"]["requirement"]
lsh("acme", "confirm-requirement", dimension)
question = lsh("acme", "raise-question", "plate", "Is the top face cosmetic?", "--said", "the email")["metadata"]["question"]
lsh("acme", "answer-question", question, "No.")

# A job from import to release.
lsh("acme", "job", "import", CLI / "job-face-plate-release.json")
result = lsh("acme", "job", "run", "job-face-plate-release")["metadata"]["result"]
for step_number in range(1, 5):
    evidence = add("acme", write(f"step-{step_number}.json", {"step": step_number, "passed": True}),
                   "application/json")
    lsh("acme", "job", "qualify", result, "--step", step_number, "--evidence", evidence)
lsh("acme", "job", "approve", result)
lsh("acme", "job", "export", result, "--out", WORK / "plate.nc")

# A product with a line, a requirement, an assumption, a catalogue item, an offer and a build.
lsh("acme", "product", "create", "stand", "Stand")
lsh("acme", "catalogue", "add", "m5x16", write("screw.json", {
    "name": "M5 x 16 cap screw", "class": "screw",
    "attributes": {"thread": {"text": "M5"}, "length": {"value": 16, "unit": "mm"}}}))
product_revision = lsh("acme", "product", "revise", "stand", write("lines.json", [
    {"designator": "A1", "item": {"part_revision": revision}, "quantity": {"value": 1, "unit": "each"},
     "route": "make"},
    {"designator": "F1", "item": {"catalogue": "m5x16"}, "quantity": {"value": 4, "unit": "each"},
     "route": "buy"}]))["metadata"]["product_revision"]
lsh("acme", "offer", "record", write("offer.json", {
    "item": {"catalogue": "m5x16"}, "supplier": "fastener-co", "url": "https://example.com/m5x16",
    "price": {"minor_units": 1150, "currency": "NZD", "gst": "included"}, "pack": {"value": 50, "unit": "each"},
    "attributes": {"thread": {"text": "M5"}, "length": {"value": 16, "unit": "mm"}}}),
    "--capture", write("listing.html", "<html>50 for $11.50</html>"))
requirement = lsh("acme", "requirement", "add", write("requirement.json", {
    "product": "stand", "statement": "At most three different items.", "source": "Brief", "method": "analysis",
    "check": {"check": "distinct_items_at_most", "count": 3}}))["metadata"]["requirement"]
lsh("acme", "requirement", "confirm", requirement)
lsh("acme", "requirement", "check", product_revision)
assumption = lsh("acme", "assume", "record", write("assumption.json", {
    "product": "stand", "question": "Indoor use only?", "assumed": "Yes."}),
    "--revision", product_revision)["metadata"]["assumption"]
lsh("acme", "assume", "answer", assumption, "--confirm")
lsh("acme", "build", "start", "b1", product_revision, "--quantity", "1")

# A run of a recorded procedure, and an R&D experiment with a simulated trial.
procedure = lsh("acme", "run", "procedure", write("procedure.json", {
    "name": "upload", "steps": [{"id": "upload", "title": "Upload", "expects": ["add_artifact"],
                                 "required": True}]}))["metadata"]["procedure"]
lsh("acme", "run", "start", "demo", "--procedure", procedure, "--env", write("env.json", {}))
lsh("acme", "run", "attempt", "demo", "upload")
lsh("acme", "--link", "demo/upload/1", "add-artifact", write("notes.txt", "Run notes."), "--media-type", "text/plain")
lsh("acme", "run", "done", "demo", "upload", "--outcome", "completed")
lsh("acme", "run", "finish", "demo")
lsh("acme", "research", "open", "e1", write("experiment.json", {
    "title": "Volume comparison", "hypothesis": "The alternate path leaves less stock.", "subject": "strategy",
    "conditions": {"material": "synthetic"},
    "metrics": {"remaining_certain_mm3": {"unit": "mm3", "better": "lower"},
                "remaining_possible_mm3": {"unit": "mm3", "better": "lower"}},
    "arms": {"base": {"path": "spot"}, "candidate": {"path": "sweep"}}, "baseline": "base",
    "criterion": {"primary": "remaining_possible_mm3", "min_improvement_percent": 10, "min_trials": 3,
                  "evidence": "simulated"}}))
lsh("acme", "research", "simulate-stock", "e1", "--arm", "base", CLI / "stock-trial.json")

for tenant in ("shop", "acme"):
    lsh(tenant, "verify")
print(f"seeded {ROOT}: revision {revision}, quote {quote}, order {order}, job result {result}")
