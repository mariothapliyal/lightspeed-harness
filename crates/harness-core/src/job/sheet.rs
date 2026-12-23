//! `job.setup_sheet`: the page for the person at the machine
//! (`docs/21-jobs-and-setup-sheets.md`, the setup sheet).
//!
//! The engine gives the stock, the planned work offset, the fixtures, the
//! tools as it ran them and the operations with their key settings and
//! times ([`CamEngine::sheet`]). The hub adds the job and its records, the
//! library tools as they were at the run beside the shop's values now with a
//! "changed since run" flag, the checks at the machine, and the hashes that
//! tie the page to the job. `sheet_digest` is the canonical digest of the
//! sheet. Nothing on the sheet depends on when it was read.
//!
//! Before release the sheet is built live from a result at read time and
//! says "Not released: do not run". At release `job.export` builds the full
//! sheet with the release time, the person who exported it, the approvers
//! and the release digest, and stores it in canonical JSON, so its artifact
//! digest is its `sheet_digest`. After release the read returns that stored
//! sheet, and names in its findings each library tool that has changed since:
//! the stored sheet cannot say so itself.

use serde_json::{json, Value};

use super::engine::{CamEngine, ManifestSummary, Stage};
use super::qualification_export::StepHeader;
use super::qualified::{self, QualifiedEnv};
use super::reads::{mm, quantity_text, ReadEnv};
use super::records::{LibraryEntry, PipelineResult};
use super::release::ShopInventoryRecords;
use super::release_gate::accepted_here;
use super::stock::size_agreement;
use super::{library_changes, library_entry, NO_SHOP};
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, TenantId};
use crate::result::ToolResult;
use crate::state::TenantState;
use crate::study::rfc3339;

/// What a released sheet says about its release.
pub struct ReleaseHeader {
    /// The release digest.
    pub digest: Digest,
    /// When the export was committed.
    pub at_ms: u64,
    /// Who exported it.
    pub by: ActorId,
    /// Who approved the manifest and program, and when, oldest first.
    pub approvers: Vec<(ActorId, u64)>,
    /// The shop tenant the checks and condition 7 read, and the record
    /// digests the gate was given from it.
    pub shop: TenantId,
    pub shop_records: ShopInventoryRecords,
}

impl ReleaseHeader {
    fn approved_text(&self) -> String {
        self.approvers
            .iter()
            .map(|(by, at_ms)| format!("{by} ({})", rfc3339(*at_ms)))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The release line every page carries.
    fn text(&self) -> String {
        format!(
            "Released {} by {}, approved by {}",
            rfc3339(self.at_ms),
            self.by,
            self.approvers
                .iter()
                .map(|(by, _)| by.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    fn value(&self) -> Value {
        json!({
            "digest": self.digest,
            "at_ms": self.at_ms,
            "at": rfc3339(self.at_ms),
            "by": self.by,
            "approvers": self.approvers.iter().map(|(by, at_ms)| json!({
                "by": by, "at_ms": at_ms, "at": rfc3339(*at_ms),
            })).collect::<Vec<_>>(),
            "shop": self.shop,
            "shop_records": {
                "tools": self.shop_records.tool_records,
                "stock": self.shop_records.stock_records,
                "fixtures": self.shop_records.fixture_records,
            },
        })
    }
}

/// What a sheet is built for.
#[derive(Clone, Copy)]
pub enum SheetFor<'a> {
    /// A read before release: "Not released: do not run".
    Reading,
    Release(&'a ReleaseHeader),
    /// The program saved for one qualification step. Not a release.
    Step(&'a StepHeader),
}

/// A sheet built from a result, with its digest.
pub struct Built {
    pub sheet: Value,
    /// The sheet's canonical bytes, which `digest` is the hash of.
    pub bytes: Vec<u8>,
    pub digest: Digest,
    /// Whether a library tool changed since the run.
    pub changed: bool,
}

/// The `format` word of a setup sheet.
pub const SHEET_FORMAT: &str = "lightspeed-setup-sheet-1";
/// What every page of a sheet says before release.
pub const NOT_RELEASED: &str = "Not released: do not run";

/// The checks at the machine (`docs/09-safety-and-release.md`, at the machine).
pub const AT_THE_MACHINE: [&str; 5] = [
    "Tool lengths and diameters are measured and compared with this sheet.",
    "The work offset is probed or confirmed, and matches the planned offset.",
    "Stock size and fixture position are confirmed.",
    "The first run is supervised, at reduced feed where practical.",
    "The first part is inspected before more are made.",
];

/// A record word as people read it: "in_service" is "In service".
fn people(word: &str) -> String {
    super::capitalised(&word.replace('_', " "))
}

/// The measured length, diameter and status of one library tool, as one
/// moment saw them. The diameter is read from the shop's measurements, which
/// are only ever added to.
fn measured(shop: Option<&TenantState>, entry: &LibraryEntry) -> Value {
    let diameter = entry.measurement.as_ref().and_then(|measurement| {
        let assembly = shop?.tooling.assemblies.get(&entry.assembly)?;
        let index = usize::try_from(measurement.number).ok()?.checked_sub(1)?;
        Some(assembly.measurements.get(index)?.input.diameter_mm?.get())
    });
    let (length, text) = match &entry.measurement {
        Some(measurement) => (
            mm(measurement.gauge_length_mm.get()),
            format!(
                "{} (measurement {})",
                quantity_text(measurement.gauge_length_mm.get(), "mm"),
                measurement.number
            ),
        ),
        None => (Value::Null, "Not measured".to_owned()),
    };
    json!({
        "measured_gauge_length": length,
        "measured_text": text,
        "measured_diameter": diameter.map(mm),
        "measurement": entry.measurement.as_ref().map(|m| m.number),
        "status": entry.status,
        "status_text": people(&entry.status),
    })
}

fn tool_row(env: &ReadEnv, engine: &Value, at_run: Option<&LibraryEntry>) -> Value {
    let mut row = json!({
        "station": engine["station"],
        "record_id": engine["record_id"],
        "diameter": engine["diameter"],
        "flutes": engine["flutes"],
        "cutting_length": engine["cutting_length"],
        "length_comp": engine["length_comp"],
    });
    let Some(entry) = at_run else {
        row["source"] = json!("typed");
        row["source_text"] = json!("Typed in the manifest: no shop record");
        row["declared_gauge_length"] = engine["gauge_length"].clone();
        row["at_run"] = json!({
            "measured_gauge_length": engine["measured_gauge_length"],
            "measured_text": engine["measured_gauge_length"]["text"].as_str().unwrap_or("Not measured"),
            "status": Value::Null,
            "status_text": "No shop record",
        });
        row["now"] = Value::Null;
        row["changed"] = Value::Null;
        row["changed_text"] = json!("No shop record to compare with");
        return row;
    };
    let cutter = env
        .shop
        .and_then(|shop| shop.tooling.cutters.get(&entry.cutter))
        .filter(|cutter| cutter.digest == entry.cutter_digest);
    row["source"] = json!("library");
    row["source_text"] = json!("Tool library");
    row["assembly"] = json!(entry.assembly);
    row["cutter"] = json!(entry.cutter);
    row["cutter_text"] = json!(match cutter {
        Some(cutter) => format!(
            "{}: {}, {} diameter, {} flutes",
            entry.cutter,
            cutter.spec.kind.as_str().replace('_', " "),
            quantity_text(cutter.spec.diameter_mm.get(), "mm"),
            cutter.spec.flutes
        ),
        None => entry.cutter.to_string(),
    });
    row["holder"] = json!(entry.holder);
    row["stick_out"] = mm(entry.stick_out_mm.get());
    row["declared_gauge_length"] = mm(entry.declared_gauge_mm.get());
    row["at_run"] = measured(env.shop, entry);
    let Some(shop) = env.shop else {
        row["now"] = Value::Null;
        row["changed"] = Value::Null;
        row["changed_text"] = json!(NO_SHOP);
        return row;
    };
    match library_entry(shop, &entry.assembly, entry.station) {
        Ok(now) => {
            let changes = library_changes(std::slice::from_ref(entry), std::slice::from_ref(&now));
            row["now"] = measured(env.shop, &now);
            row["changed"] = json!(!changes.is_empty());
            let number = |entry: &LibraryEntry| entry.measurement.as_ref().map(|m| m.number);
            row["changed_text"] = json!(if !changes.is_empty() {
                format!(
                    "Changed since the run: {}. Run the job again before it is released.",
                    changes.join(", ")
                )
            } else if number(&now) != number(entry) {
                "Measured again, same length: the program does not change".to_owned()
            } else {
                "Unchanged since the run".to_owned()
            });
        }
        Err(error) => {
            row["now"] = Value::Null;
            row["changed"] = json!(true);
            row["changed_text"] = json!(format!(
                "Changed since the run: it cannot be used now: {error}. Run the job again before it is released."
            ));
        }
    }
    row
}

/// What the shop says now of the library tools on a released sheet, one line
/// for each tool that is not as the sheet has it. The sheet is stored at
/// release and never changes, so this is told beside it.
/// `what` is the moment the sheet was stored, such as "the release".
fn changed_since(
    env: &ReadEnv,
    content: &PipelineResult,
    sheet: &Value,
    what: &str,
) -> Vec<String> {
    if content.library.is_empty() {
        return Vec::new();
    }
    let Some(shop) = env.shop else {
        return vec![format!(
            "No shop is set, so whether a tool on this sheet has changed since {what} is not known."
        )];
    };
    let rows = sheet["tools"].as_array().map_or(&[][..], Vec::as_slice);
    let mut found = Vec::new();
    for entry in &content.library {
        let on_sheet = rows
            .iter()
            .find(|row| row["record_id"] == entry.assembly.as_str())
            .map_or(&Value::Null, |row| &row["now"]);
        let tool = format!("Tool {} (T{})", entry.assembly, entry.station);
        let now = match library_entry(shop, &entry.assembly, entry.station) {
            Ok(now) => now,
            Err(error) => {
                found.push(format!(
                    "{tool} cannot be used now, though this sheet was made with it: {error}."
                ));
                continue;
            }
        };
        let current = measured(env.shop, &now);
        // A figure an older sheet does not have is not compared.
        let differs = |what: &str, new: &Value, old: Option<&Value>| {
            let text = |value: &Value| {
                let text = value.as_str().or(value["text"].as_str());
                text.unwrap_or("not measured").to_owned()
            };
            old.filter(|old| *old != new)
                .map(|old| format!("{what} {} now, {} on this sheet", text(new), text(old)))
        };
        let changes: Vec<String> = [
            ("gauge length", "measured_gauge_length"),
            ("diameter", "measured_diameter"),
            ("status", "status_text"),
        ]
        .into_iter()
        .filter_map(|(what, key)| differs(what, &current[key], on_sheet.get(key)))
        .chain(
            (now.assembly_digest != entry.assembly_digest)
                .then(|| "its record is not the one on this sheet".to_owned()),
        )
        .collect();
        if !changes.is_empty() {
            found.push(format!(
                "{tool} changed after {what}: {}.",
                changes.join("; ")
            ));
        }
    }
    found
}

fn row(label: &str, value: impl Into<Value>) -> Value {
    json!({"label": label, "value": value.into()})
}

/// Each finding of a result that a named person accepted: where it is, what
/// it says, who accepted it and why. The reason may tell the operator what
/// to watch.
fn accepted_findings(env: &ReadEnv, content: &PipelineResult) -> Result<Vec<Value>> {
    let accepted: Vec<_> = accepted_here(env.state, content).collect();
    if accepted.is_empty() {
        return Ok(Vec::new());
    }
    let summary: Value = env.read(&content.summary)?;
    let details = &summary["reports"]["finding_details"];
    Ok(accepted
        .into_iter()
        .filter_map(|given| {
            let finding = content.findings.iter().find(|f| f.id == given.finding)?;
            let place = match &finding.operation {
                Some(operation) => format!("Operation {operation}"),
                None => "The whole job".to_owned(),
            };
            let detail = details[given.finding.as_str()].as_str();
            let what = detail.map_or_else(|| finding.code.replace('_', " "), str::to_owned);
            Some(json!({
                "finding": given.finding,
                "operation": finding.operation,
                "code": finding.code,
                "detail": detail,
                "by": given.by,
                "at_ms": given.at_ms,
                "reason": given.reason,
                "text": format!(
                    "{place}: {}. Accepted by {}: \"{}\"",
                    what.trim_end_matches('.'),
                    given.by,
                    given.reason
                ),
            }))
        })
        .collect())
}

/// `job.setup_sheet`: the setup sheet of one pipeline result. After release,
/// the sheet stored by the latest export of it; before, one built now.
pub fn setup_sheet(env: &ReadEnv, cam: &dyn CamEngine, id: &Digest) -> Result<ToolResult> {
    let content = &env.state.jobs.result(id)?.content;
    if let Some(release) = env.state.jobs.latest_release(id) {
        let bytes = (env.artifact)(&release.sheet)?;
        let sheet: Value = serde_json::from_slice(&bytes)?;
        // The stored bytes are the sheet's canonical form, so the artifact
        // the release names is the sheet's digest.
        let canon = canonical::to_bytes(&sheet)?;
        let digest = Digest::of(&canon);
        if digest != release.sheet || canon != bytes {
            return Err(Error::invalid(
                "setup sheet",
                format!(
                    "the stored sheet of release {} is not in canonical form",
                    release.release
                ),
            ));
        }
        let changed = changed_since(env, content, &sheet, "the release");
        let mut result = ToolResult::success(format!(
            "Setup sheet for job {}, result {id}: released {} by {}.",
            content.job,
            rfc3339(release.at_ms),
            release.by
        ))
        .artifact(release.sheet.clone())
        .meta("result", id.as_str())
        .meta("job", content.job.as_str())
        .meta("released", true)
        .meta("release", sheet["release"].clone())
        .meta("sheet", sheet)
        .meta("sheet_digest", digest.as_str());
        if !changed.is_empty() {
            result.findings = changed;
            result = result.next(
                "Compare every tool at the machine with its latest measurement before running this program, or run the job again and export it.",
            );
        }
        if let Some(taken) = super::release_gate::withdrawn_text(release) {
            result.findings.insert(0, taken);
        }
        return Ok(result);
    }
    if let Some(result) = step_sheet(env, cam, id, content)? {
        return Ok(result);
    }
    let built = match build(env, cam, id, SheetFor::Reading)? {
        Ok(built) => built,
        Err(refusal) => return Ok(refusal),
    };
    let summary = format!(
        "Setup sheet for job {}, result {id}: {}.",
        content.job,
        NOT_RELEASED.to_lowercase()
    );
    let mut result = ToolResult::success(summary)
        .meta("result", id.as_str())
        .meta("job", content.job.as_str())
        .meta("released", false)
        .meta("sheet", built.sheet)
        .meta("sheet_digest", built.digest.as_str());
    if built.changed {
        result.findings.push(
            "A library tool changed since this result was run. The sheet shows both values. Run the job again before it is released."
                .to_owned(),
        );
    }
    Ok(result)
}

/// The sheet stored with the program saved for the machine's next
/// qualification step, while that step is still to be recorded. None when no
/// program was saved for it from this result, or while no approval of that
/// program stands: the sheet then says "do not run".
fn step_sheet(
    env: &ReadEnv,
    cam: &dyn CamEngine,
    id: &Digest,
    content: &PipelineResult,
) -> Result<Option<ToolResult>> {
    let jobs = &env.state.jobs;
    if !jobs.qualification_exports.iter().any(|found| {
        &found.result == id
            && jobs
                .standing_approvals(&content.manifest, &found.program)
                .next()
                .is_some()
    }) {
        return Ok(None);
    }
    let steps = QualifiedEnv {
        state: env.state,
        cam,
        artifact: env.artifact,
    };
    let manifest = (env.artifact)(&content.manifest)?;
    let next = qualified::qualified(&steps, content, &manifest)?.next_step();
    let Some(export) = next.and_then(|step| jobs.exported_for(id, step).next_back()) else {
        return Ok(None);
    };
    let sheet: Value = serde_json::from_slice(&(env.artifact)(&export.sheet)?)?;
    let mut result = ToolResult::success(format!(
        "Setup sheet for job {}, result {id}: {}.",
        content.job,
        super::qualification_export::purpose(export.step)
    ))
    .artifact(export.sheet.clone())
    .meta("result", id.as_str())
    .meta("job", content.job.as_str())
    .meta("released", false)
    .meta(
        "qualification_export",
        sheet["qualification_export"].clone(),
    )
    .meta("sheet", sheet.clone())
    .meta("sheet_digest", export.sheet.as_str());
    let changed = changed_since(env, content, &sheet, "the program was saved");
    if !changed.is_empty() {
        result.findings = changed;
        result = result.next(
            "Compare every tool at the machine with its latest measurement before running this program, or run the job again and save it again.",
        );
    }
    Ok(Some(result))
}

/// Builds the sheet of one result: marked not released, with its release, or
/// for one qualification step only.
/// `Err(refusal)` for a result that stopped before the plan.
pub fn build(
    env: &ReadEnv,
    cam: &dyn CamEngine,
    id: &Digest,
    purpose: SheetFor,
) -> Result<std::result::Result<Built, ToolResult>> {
    let (release, step) = match purpose {
        SheetFor::Reading => (None, None),
        SheetFor::Release(release) => (Some(release), None),
        SheetFor::Step(step) => (None, Some(step)),
    };
    let record = env.state.jobs.result(id)?;
    let content = &record.content;
    let Some(plan) = content.output(Stage::Plan) else {
        let stage = content
            .stopped
            .as_ref()
            .map_or("compile", |stopped| stopped.stage.as_str());
        return Ok(Err(ToolResult::refusal(
            format!(
                "Result {id} stopped at {stage}, before the toolpaths were planned, so it has no setup sheet."
            ),
            "Fix the job and run it again. Nothing was changed.",
        )));
    };
    let engine = cam.sheet(&(env.artifact)(&content.manifest)?, &(env.artifact)(plan)?)?;
    let job = env.state.jobs.job(&content.job)?;
    let version = job.version(&content.version);
    let machine = version.and_then(|version| version.machine.clone());
    let part_name = env.state.parts.get(&job.part).map(|part| part.name.clone());
    let header = &engine["header"];
    let release_text = match purpose {
        SheetFor::Reading => NOT_RELEASED.to_owned(),
        SheetFor::Release(release) => release.text(),
        SheetFor::Step(step) => step.text().to_owned(),
    };
    let mut header_rows = vec![
        row("Job", content.job.as_str()),
        row(
            "Part",
            match &part_name {
                Some(name) => format!("{} ({name})", job.part),
                None => job.part.to_string(),
            },
        ),
        row("Revision", content.revision.as_str()),
        row(
            "Shop machine",
            machine
                .clone()
                .unwrap_or_else(|| "None: a bare manifest, which can never be released".into()),
        ),
        row("Machine profile", header["machine_profile"].clone()),
        row(
            "Controller",
            format!(
                "{} (post {})",
                header["dialect"].as_str().unwrap_or_default(),
                header["post_version"].as_str().unwrap_or_default()
            ),
        ),
        row("Work offset", header["work_coordinate_code"].clone()),
        row("Release", release_text.as_str()),
    ];
    // What the program needs of the controller, in the engine's words.
    let controller = &engine["controller"];
    header_rows.extend(controller["rows"].as_array().into_iter().flatten().cloned());
    if let Some(release) = release {
        header_rows.push(row("Released at", rfc3339(release.at_ms)));
        header_rows.push(row("Released by", release.by.as_str()));
        header_rows.push(row("Approved by", release.approved_text()));
        header_rows.push(row("Shop records from", release.shop.as_str()));
    }
    if let Some(step) = step {
        header_rows.push(row("Program saved at", rfc3339(step.at_ms)));
        header_rows.push(row("Program saved by", step.by.as_str()));
        header_rows.push(row("Shop records from", step.shop.as_str()));
    }
    // What the operator should know about a run that did not pass clean.
    let accepted = accepted_findings(env, content)?;
    for found in &accepted {
        header_rows.push(row("Accepted finding", found["text"].clone()));
    }
    let mut stock = engine["stock"].clone();
    let stock_id = stock["record_id"].as_str().unwrap_or_default().to_owned();
    let stock_record = env.shop.and_then(|shop| shop.jobs.stock_named(&stock_id));
    stock["record"] = stock_record.map_or(Value::Null, |record| {
        json!({"stock": stock_id, "digest": record.digest, "size_text": record.spec.shape.text()})
    });
    stock["record_material"] = json!(stock_record.map(|record| &record.spec.material));
    stock["record_text"] = json!(match (env.shop, stock_record) {
        (None, _) => format!(
            "No shop is set, so stock {stock_id} is not checked against a record: its material and size are the manifest's only."
        ),
        (Some(_), None) => format!(
            "No stock record {stock_id} in the shop: its material and size are the manifest's only. Declare it before the job can be released."
        ),
        (Some(_), Some(record)) => format!(
            "Stock record {stock_id}: {}, {}.",
            record.spec.material,
            record.spec.shape.text()
        ),
    });
    stock["cutting_material"] = engine["cutting_material"].clone();
    stock["cutting_material_text"] = json!(engine["cutting_material"]
        .as_str()
        .unwrap_or("Not declared in the manifest, so cutting forces were not checked"));
    // The manifest's stock size as the import recorded it, compared with
    // the record by the same rule the release gate uses.
    let size = match version {
        Some(version) => env.read::<ManifestSummary>(&version.summary)?.stock_size,
        None => None,
    };
    let (agreement, agreement_text) = match (&size, stock_record) {
        (None, _) => (
            Value::Null,
            "Not compared: this job version was imported before stock sizes were recorded. Import the job file again.".to_owned(),
        ),
        (Some(_), None) => (Value::Null, "Not compared: no stock record".to_owned()),
        (Some(size), Some(record)) => match size_agreement(size, &stock_id, &record.spec.shape) {
            Ok(text) => (json!(true), text),
            Err(text) => (json!(false), text),
        },
    };
    stock["agreement"] = agreement;
    stock["agreement_text"] = json!(agreement_text);
    let fixtures: Vec<Value> = engine["fixtures"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|mut fixture| {
            let id = fixture["record_id"].as_str().unwrap_or_default().to_owned();
            let record = env.shop.and_then(|shop| shop.jobs.fixture_named(&id));
            fixture["record"] = record.map_or(
                Value::Null,
                |record| json!({"fixture": id, "digest": record.digest}),
            );
            fixture["kind"] = json!(record.map(|record| record.spec.kind.title()));
            fixture["description"] = json!(record.map(|record| &record.spec.description));
            fixture["record_text"] = json!(match (env.shop, record) {
                (None, _) =>
                    format!("No shop is set, so fixture {id} is not checked against a record"),
                (Some(_), None) => format!(
                    "No fixture record {id} in the shop. Declare it before the job can be released."
                ),
                (Some(_), Some(record)) => format!(
                    "Fixture record {id}: {}, {}.",
                    record.spec.kind.title(),
                    record.spec.description
                ),
            });
            fixture
        })
        .collect();
    let tools: Vec<Value> = engine["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|tool| {
            let at_run = content
                .library
                .iter()
                .find(|entry| tool["record_id"].as_str() == Some(entry.assembly.as_str()));
            tool_row(env, tool, at_run)
        })
        .collect();
    let changed = tools.iter().any(|tool| tool["changed"] == json!(true));
    let mut footer_rows = vec![
        row("Job version", content.version.as_str()),
        row("Resolved manifest", content.manifest.as_str()),
        row(
            "Program",
            content.digests.program.as_ref().map_or_else(
                || "None: the run stopped before post".to_owned(),
                ToString::to_string,
            ),
        ),
        row("Result", id.as_str()),
        row("Engine revision", content.engine),
        row(
            "Release",
            release.map_or_else(|| "Not released".to_owned(), |r| r.digest.to_string()),
        ),
    ];
    if let Some(step) = step {
        footer_rows.push(row("Program file for this step", step.file.as_str()));
    }
    let not_checked = super::requirements::read(env.state, content, env.artifact).not_checked;
    let mut at_the_machine: Vec<String> = step
        .map(|step| step.check())
        .into_iter()
        .chain(AT_THE_MACHINE)
        .map(str::to_owned)
        .collect();
    at_the_machine.extend(
        controller["at_the_machine"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    at_the_machine.extend(super::reads::short_life(
        env,
        content,
        &engine["operations"],
    ));
    at_the_machine.extend(
        not_checked.iter().map(|found| {
            format!("Check this requirement of the part; the hub could not: {found}.")
        }),
    );
    let mut sheet = json!({
        "format": SHEET_FORMAT,
        "released": release.is_some(),
        "release": release.map_or(Value::Null, ReleaseHeader::value),
        "release_text": release_text,
        "job": content.job,
        "part": job.part,
        "part_name": part_name,
        "revision": content.revision,
        "machine": machine,
        "result": id,
        "result_state": content.state(),
        "result_state_text": super::reads::state_text(content).1,
        "header": header_rows,
        "stock": stock,
        "work_zero": engine["work_zero"],
        "fixtures": fixtures,
        "tools": tools,
        "tools_changed": changed,
        "operations": engine["operations"],
        "time": engine["time"],
        // Each finding of the run a named person accepted, and why.
        "accepted_findings": accepted,
        // The part's requirements no check of the hub covers.
        "requirements_not_checked": not_checked,
        "at_the_machine": at_the_machine,
        "footer": footer_rows,
        "engine": content.engine,
        "sheet_engine": cam.revision(),
    });
    if let Some(step) = step {
        sheet["qualification_export"] = step.value();
    }
    let bytes = canonical::to_bytes(&sheet)?;
    let digest = Digest::of(&bytes);
    Ok(Ok(Built {
        sheet,
        bytes,
        digest,
        changed,
    }))
}
