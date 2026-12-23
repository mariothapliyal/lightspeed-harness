//! The release gate as the hub runs it (`docs/21-jobs-and-setup-sheets.md`,
//! the release gate and export): the checks the hub makes before the gate,
//! the gate's evidence built from the hub's own records, and `job.gate`, the
//! read that gives the answer condition by condition.
//!
//! The gate needs the program text: the hub makes it again in memory with
//! [`CamEngine::post`], checks its digest against the one the run recorded,
//! hands it to [`CamEngine::release`] and drops it. No answer, record or
//! artifact of this module holds it, and the read writes nothing.

use serde_json::{json, Map, Value};

use super::approval;
use super::engine::{
    CamEngine, GateEvidence, GateInput, GateOutcome, ManifestSummary, Program, Stage,
};
use super::qualification_export::EXPORT_FOR_QUALIFICATION;
use super::qualified::{self, Qualified, QualifiedEnv};
use super::reads::{self, ReadEnv};
use super::records::{not_named_text, PipelineResult, ResultRecord, ToolCheck};
use super::release::{
    AutonomyPolicy, FindingAcceptance, GateFailure, GeometryCheckEvidence, QualificationRecord,
    ReleaseApproval, RevisionClearanceEvidence, ShopInventoryRecords, CONDITIONS,
};
use super::requirements;
use super::stock::{part_size_agreement, size_agreement, StockRecord};
use super::toolpath::envelope_corners;
use super::{library_change_text, tool_check, JobFile, LibraryToolRef, NO_SHOP};
use crate::error::{Error, Result};
use crate::evidence::EvidenceContent;
use crate::hub::{inspected_size, InspectedSize, INSPECT_CHECK};
use crate::ids::{Digest, TenantId};
use crate::result::ToolResult;
use crate::shop::MachineProfile;
use crate::state::GEOMETRY_ROLE;
use crate::study::rfc3339;

/// What the gate may use beside a read's own environment.
pub struct GateEnv<'a> {
    pub read: &'a ReadEnv<'a>,
    /// The tenant of the job, which every evidence record carries.
    pub tenant: &'a TenantId,
    /// The shop tenant, when one is set.
    pub shop_tenant: Option<&'a TenantId>,
    /// The declared record of a shop machine, or none when it is not declared.
    pub machine: &'a dyn Fn(&str) -> Result<Option<MachineProfile>>,
}

/// How one check before the gate came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Passed,
    Failed,
    /// It could not be made, because something it needs is missing. The
    /// check that names that thing fails instead.
    NotChecked,
}

impl CheckState {
    fn word(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::NotChecked => "not_checked",
        }
    }
}

/// One check the hub makes before the gate, with its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub check: &'static str,
    pub title: &'static str,
    pub state: CheckState,
    pub text: String,
}

impl Check {
    fn passed(check: &'static str, title: &'static str, text: impl Into<String>) -> Self {
        Self {
            check,
            title,
            state: CheckState::Passed,
            text: text.into(),
        }
    }

    fn failed(check: &'static str, title: &'static str, text: impl Into<String>) -> Self {
        Self {
            check,
            title,
            state: CheckState::Failed,
            text: text.into(),
        }
    }

    fn not_checked(check: &'static str, title: &'static str, text: impl Into<String>) -> Self {
        Self {
            check,
            title,
            state: CheckState::NotChecked,
            text: text.into(),
        }
    }

    fn view(&self) -> Value {
        json!({
            "check": self.check,
            "title": self.title,
            "state": self.state.word(),
            "passed": self.state == CheckState::Passed,
            "text": self.text,
        })
    }
}

/// Everything the gate found for one result.
pub struct Evaluation {
    /// The checks before the gate, in the order page 21 lists them.
    pub checks: Vec<Check>,
    /// The evidence the hub built, when the manifest's profile could be read.
    pub evidence: Option<GateEvidence>,
    /// The gate's answer, when it could be run.
    pub outcome: Option<GateOutcome>,
    /// Why the gate was not run, when it was not.
    pub not_run: Option<String>,
    /// The program text, made again in memory. Export writes it after a
    /// pass; the read drops it.
    pub program: Option<Program>,
    /// The job version's manifest summary, which the answer words from.
    summary: ManifestSummary,
    /// The shop machine the job version names, if any.
    machine: Option<String>,
    /// The latest geometry inspection of the revision, by id, and whether
    /// it passed; none when the revision was never inspected.
    inspection: Option<(Digest, bool)>,
    /// The part's requirements the hub could not check, in words.
    not_checked: Vec<String>,
}

impl Evaluation {
    /// Whether every check passed and the gate passed.
    pub fn passed(&self) -> bool {
        self.checks
            .iter()
            .all(|check| check.state == CheckState::Passed)
            && matches!(self.outcome, Some(GateOutcome::Passed(_)))
    }

    /// Whether the only thing the gate wants is the machine's remaining
    /// qualification steps, recorded in order so far.
    pub fn passed_but_qualification(&self) -> bool {
        let unfinished = self.evidence.as_ref().is_some_and(|evidence| {
            evidence.qualification.check_order_and_completeness() == Ok(false)
        });
        let only = match &self.outcome {
            Some(GateOutcome::Refused(failures)) => matches!(
                failures.as_slice(),
                [GateFailure::UnqualifiedMachineOrPost { .. }]
            ),
            _ => false,
        };
        unfinished
            && only
            && self
                .checks
                .iter()
                .all(|check| check.state == CheckState::Passed)
    }
}

/// The facts the checks and the evidence share.
struct Facts<'a> {
    content: &'a PipelineResult,
    record: &'a ResultRecord,
    summary: &'a ManifestSummary,
    machine: Option<&'a str>,
    profile: Option<MachineProfile>,
    stock: Option<&'a StockRecord>,
    /// Looked up once: condition 2's evidence, its words and the answer use it.
    inspection: Option<(Digest, bool)>,
    /// The same inspection's record, for the part size check. Set only in
    /// `evaluate`, which runs the checks; `answer` leaves it empty.
    inspected: Option<&'a EvidenceContent>,
}

fn stock_record<'a>(env: &GateEnv<'a>, id: &str) -> Option<&'a StockRecord> {
    env.read.shop?.jobs.stock_named(id)
}

/// Why a check that needs the stock record is not made.
fn no_stock_text(env: &GateEnv, id: &str) -> String {
    match env.read.shop {
        None => "Not checked: no shop is set.".to_owned(),
        Some(_) => {
            format!("Not checked: there is no stock record {id} in the shop. Declare it there.")
        }
    }
}

fn no_machine_text(facts: &Facts) -> String {
    match facts.machine {
        None => "Not checked: the job names no shop machine.".to_owned(),
        Some(machine) => format!("Not checked: shop machine {machine} is not declared."),
    }
}

/// Runs the checks before the gate, builds the evidence and runs the gate.
/// An unknown result is an error; everything else is an answer.
pub fn evaluate(env: &GateEnv, cam: &dyn CamEngine, id: &Digest) -> Result<Evaluation> {
    let read = env.read;
    let state = read.state;
    let record = state.jobs.result(id)?;
    let content = &record.content;
    let job = state.jobs.job(&content.job)?;
    let version = job.version(&content.version).ok_or_else(|| {
        Error::not_found(
            "job version",
            format!("{} of {}", content.version, content.job),
        )
    })?;
    let summary: ManifestSummary = read.read(&version.summary)?;
    let manifest = (read.artifact)(&content.manifest)?;
    let machine = version.machine.as_deref();
    let mut checks = Vec::new();

    checks.push(match env.shop_tenant.filter(|_| read.shop.is_some()) {
        Some(shop) => Check::passed("shop", "Shop set", format!("The shop is {shop}.")),
        None => Check::failed("shop", "Shop set", NO_SHOP),
    });

    let finished = content.stopped.is_none()
        && content.digests.program.is_some()
        && content.output(Stage::Reverify).is_some();
    checks.push(if finished {
        Check::passed(
            "finished",
            "Finished",
            "Every stage ran, through stage 8, so there is a program.",
        )
    } else {
        Check::failed(
            "finished",
            "Finished",
            format!(
                "The result stopped at {} before stage 8, so there is no program. Fix the job and run it again.",
                content
                    .stopped
                    .as_ref()
                    .map_or("an earlier stage", |stopped| stopped.stage.as_str())
            ),
        )
    });

    checks.push(match job.latest() {
        Some(latest) if latest.version == content.version => Check::passed(
            "latest_version",
            "Latest version",
            format!("This is the newest version of job {}.", content.job),
        ),
        Some(latest) => Check::failed(
            "latest_version",
            "Latest version",
            format!(
                "A newer version of job {} was imported ({}). Run the newest version, or import this version's job file again to go back to it.",
                content.job, latest.version
            ),
        ),
        None => Check::failed(
            "latest_version",
            "Latest version",
            "The job has no versions.",
        ),
    });

    checks.push(if state.is_superseded(&content.revision) {
        Check::failed(
            "latest_revision",
            "Latest revision",
            format!(
                "A newer revision of part {} was recorded. Import the job for the newest revision and run it.",
                job.part
            ),
        )
    } else {
        Check::passed(
            "latest_revision",
            "Latest revision",
            format!(
                "Revision {} is the newest of part {}.",
                content.revision, job.part
            ),
        )
    });

    let requirements = requirements::read(state, content, read.artifact);
    checks.push(Check {
        check: "requirements_met",
        title: "Requirements met",
        state: requirements.state,
        text: requirements.text,
    });

    let mut profile = None;
    checks.push(match (machine, read.shop) {
        (None, _) => Check::failed(
            "shop_machine",
            "Shop machine",
            "The job names no shop machine (a bare manifest), so it can never be exported.",
        ),
        (Some(name), None) => Check::not_checked(
            "shop_machine",
            "Shop machine",
            format!("Shop machine {name} is not checked: no shop is set."),
        ),
        (Some(name), Some(_)) => match (env.machine)(name) {
            Ok(Some(found)) => {
                profile = Some(found);
                Check::passed(
                    "shop_machine",
                    "Shop machine",
                    format!("Shop machine {name} is declared in the shop."),
                )
            }
            Ok(None) => Check::failed(
                "shop_machine",
                "Shop machine",
                format!("Shop machine {name} is no longer declared in the shop."),
            ),
            Err(error) => Check::failed(
                "shop_machine",
                "Shop machine",
                format!("The record of shop machine {name} cannot be read: {error}."),
            ),
        },
    });

    let latest = read.state.counted_inspection(&content.revision);
    let facts = Facts {
        content,
        record,
        stock: stock_record(env, &summary.stock_record_id),
        summary: &summary,
        machine,
        profile,
        inspection: latest.map(|(id, found)| (id.clone(), found.passed)),
        inspected: latest.map(|(_, found)| found),
    };
    checks.push(library_check(env, cam, &facts, &version.library_tools));
    checks.push(engine_check(cam, &facts));

    // The program made again, with the stored plan it was posted from.
    let mut posted: Option<(Program, Vec<u8>)> = None;
    checks.push(match (finished, content.output(Stage::Plan)) {
        (true, Some(plan)) => {
            match (read.artifact)(plan)
                .and_then(|plan| cam.post(&manifest, &plan).map(|made| (made, plan)))
            {
                Ok((made, plan)) => {
                    let check = if Some(made.digest()) == content.digests.program.as_ref() {
                        Check::passed(
                            "program_unchanged",
                            "Program unchanged",
                            format!(
                                "The program made again hashes to {}, the program the run verified.",
                                made.digest()
                            ),
                        )
                    } else {
                        Check::failed(
                            "program_unchanged",
                            "Program unchanged",
                            "The program made again does not match the verified program. Nothing was exported.",
                        )
                    };
                    posted = Some((made, plan));
                    check
                }
                Err(error) => Check::failed(
                    "program_unchanged",
                    "Program unchanged",
                    format!("The program could not be made again: {error}."),
                ),
            }
        }
        _ => Check::not_checked(
            "program_unchanged",
            "Program unchanged",
            "Not checked: the result has no program.",
        ),
    });
    checks.push(travel_check(&facts));
    checks.push(machine_material_check(env, &facts));
    checks.push(cutting_material_check(env, &facts));
    checks.push(part_material_check(env, &facts));
    checks.push(stock_size_check(env, &facts));
    checks.push(part_size_check(read, &facts, &manifest));

    let evidence = cam.profile(&manifest).and_then(|identity| {
        let steps = QualifiedEnv {
            state,
            cam,
            artifact: read.artifact,
        };
        let qualified = machine
            .map(|_| qualified::qualified(&steps, content, &manifest))
            .transpose()?;
        build_evidence(
            env,
            &facts,
            &version.library_tools,
            identity,
            qualified.as_ref(),
        )
    });
    let mut outcome = None;
    let not_run = match (&evidence, &posted) {
        (Err(error), _) => Some(format!(
            "The machine profile of this result's manifest cannot be read, so the gate was not run: {error}."
        )),
        (Ok(_), _) if !finished => {
            Some("The result has no program, so the gate was not run.".to_owned())
        }
        (Ok(_), None) => {
            Some("The program could not be made again, so the gate was not run.".to_owned())
        }
        (Ok(evidence), Some((made, plan))) => {
            match run_gate(read, cam, content, &manifest, plan, made, evidence) {
                Ok(found) => {
                    outcome = Some(found);
                    None
                }
                Err(error) => Some(format!("The gate could not be run: {error}.")),
            }
        }
    };
    Ok(Evaluation {
        checks,
        evidence: evidence.ok(),
        outcome,
        not_run,
        program: posted.map(|(made, _)| made),
        inspection: facts.inspection.clone(),
        not_checked: requirements.not_checked,
        summary,
        machine: machine.map(str::to_owned),
    })
}

/// The acceptances of findings this result has. A rerun of one manifest
/// under another engine may find or word things differently; what was
/// accepted of the earlier run says nothing about this one, and must not
/// keep it from being released.
pub(crate) fn accepted_here<'a>(
    state: &'a crate::state::TenantState,
    content: &'a PipelineResult,
) -> impl Iterator<Item = &'a super::Acceptance> {
    state
        .jobs
        .acceptances_of(&content.manifest)
        .filter(|found| content.findings.iter().any(|row| row.id == found.finding))
}

fn run_gate(
    read: &ReadEnv,
    cam: &dyn CamEngine,
    content: &PipelineResult,
    manifest: &[u8],
    plan: &[u8],
    program: &Program,
    evidence: &GateEvidence,
) -> Result<GateOutcome> {
    let stored = |stage: Stage| -> Result<Vec<u8>> {
        let digest = content
            .output(stage)
            .ok_or_else(|| Error::not_found("stored report", stage.as_str()))?;
        (read.artifact)(digest)
    };
    let (stage5, agreement, stage8) = (
        stored(Stage::Verify)?,
        stored(Stage::Compare)?,
        stored(Stage::Reverify)?,
    );
    cam.release(&GateInput {
        resolved: manifest,
        plan,
        stage5: &stage5,
        agreement: &agreement,
        stage8: &stage8,
        program,
        evidence,
    })
}

fn library_check(
    env: &GateEnv,
    cam: &dyn CamEngine,
    facts: &Facts,
    tools: &[super::LibraryToolRef],
) -> Check {
    const CHECK: &str = "library_unchanged";
    const TITLE: &str = "Library unchanged";
    let content = facts.content;
    let read = env.read;
    let changed = |reason: String| {
        Check::failed(
            CHECK,
            TITLE,
            format!("The tool library changed since this result: {reason}. Run the job again."),
        )
    };
    let Some(shop) = read.shop.filter(|_| !tools.is_empty()) else {
        return if tools.is_empty() {
            Check::passed(CHECK, TITLE, "The job names no library tools.")
        } else {
            Check::not_checked(
                CHECK,
                TITLE,
                "Not checked: no shop is set, so the library tools cannot be resolved.",
            )
        };
    };
    let file = match (read.artifact)(&content.version).and_then(|bytes| JobFile::parse(&bytes)) {
        Ok(file) => file,
        Err(error) => {
            return Check::failed(
                CHECK,
                TITLE,
                format!("The job file cannot be read: {error}."),
            )
        }
    };
    let now = match file.resolve_library(shop) {
        Ok(now) => now,
        Err(error) => return changed(error.to_string()),
    };
    match cam.resolve(&file.manifest, &now.tools) {
        Ok(bytes) if Digest::of(&bytes) == content.manifest => Check::passed(
            CHECK,
            TITLE,
            "Resolving the library tools again gives the same manifest.",
        ),
        Ok(_) => changed(library_change_text(&content.library, &now.entries)),
        Err(error) => changed(error.to_string()),
    }
}

fn engine_check(cam: &dyn CamEngine, facts: &Facts) -> Check {
    const CHECK: &str = "engine_unchanged";
    const TITLE: &str = "Engine unchanged";
    let current = cam.revision();
    let made = facts.content.engine;
    // The latest recheck under the engine in force decides, whichever
    // engine made the result: one that did not agree says the result does
    // not reproduce, and an earlier one that agreed does not undo it.
    let recheck = facts
        .record
        .rechecks
        .iter()
        .rev()
        .find(|recheck| recheck.engine == current);
    match (made == current, recheck) {
        (true, Some(recheck)) if !recheck.agreed => Check::failed(
            CHECK,
            TITLE,
            format!(
                "The latest recheck under engine revision {current}, the one in force, did not agree: {} differed. The result does not reproduce here. Recheck it again; if it still differs, ask a person to look at the engine before anything is released.",
                recheck.differed.join(", ")
            ),
        ),
        (true, _) => Check::passed(
            CHECK,
            TITLE,
            format!("Made by engine revision {current}, the one in force."),
        ),
        (false, Some(recheck)) if recheck.agreed => Check::passed(
            CHECK,
            TITLE,
            format!(
                "Made by engine revision {made}; a recheck under revision {current}, the one in force, agreed."
            ),
        ),
        (false, _) => Check::failed(
            CHECK,
            TITLE,
            format!(
                "This result was made by an older engine (revision {made}; revision {current} is in force). Run the job again, or recheck it under the engine in force."
            ),
        ),
    }
}

fn travel_check(facts: &Facts) -> Check {
    const CHECK: &str = "travel";
    const TITLE: &str = "Travel";
    let (Some(machine), Some(profile)) = (facts.machine, &facts.profile) else {
        return Check::not_checked(CHECK, TITLE, no_machine_text(facts));
    };
    let summary = &facts.summary;
    if summary.linear_axes.is_empty() {
        return Check::failed(
            CHECK,
            TITLE,
            format!(
                "Profile {} names no linear axis, so its travel cannot be checked against shop machine {machine}.",
                summary.machine_profile_id
            ),
        );
    }
    let mut problems = Vec::new();
    for axis in &summary.linear_axes {
        let index = match axis.name.as_str() {
            "X" => 0,
            "Y" => 1,
            "Z" => 2,
            other => {
                problems.push(format!(
                    "axis {other} of profile {} is not X, Y or Z, so it cannot be matched with the machine's travel",
                    summary.machine_profile_id
                ));
                continue;
            }
        };
        let travel = profile.travel_mm[index];
        // A span that is not a number does not fit either.
        let fits = axis.span_mm <= travel;
        if !fits {
            problems.push(format!(
                "axis {} of profile {} spans {}, longer than the machine's {} travel of {}",
                axis.name,
                summary.machine_profile_id,
                reads::quantity_text(axis.span_mm, "mm"),
                axis.name,
                reads::quantity_text(travel, "mm")
            ));
        }
    }
    let [x, y, z] = profile.travel_mm.map(|t| reads::quantity_text(t, "mm"));
    if problems.is_empty() {
        Check::passed(
            CHECK,
            TITLE,
            format!(
                "Every linear axis of profile {} fits shop machine {machine}'s travel (X {x}, Y {y}, Z {z}).",
                summary.machine_profile_id
            ),
        )
    } else {
        Check::failed(
            CHECK,
            TITLE,
            format!("Shop machine {machine}: {}.", problems.join("; ")),
        )
    }
}

fn machine_material_check(env: &GateEnv, facts: &Facts) -> Check {
    const CHECK: &str = "machine_material";
    const TITLE: &str = "Machine material";
    let (Some(machine), Some(profile)) = (facts.machine, &facts.profile) else {
        return Check::not_checked(CHECK, TITLE, no_machine_text(facts));
    };
    let Some(stock) = facts.stock else {
        return Check::not_checked(
            CHECK,
            TITLE,
            no_stock_text(env, &facts.summary.stock_record_id),
        );
    };
    let material = &stock.spec.material;
    if profile.materials.contains(material) {
        Check::passed(
            CHECK,
            TITLE,
            format!("Shop machine {machine} takes {material}, the stock record's material."),
        )
    } else {
        Check::failed(
            CHECK,
            TITLE,
            format!(
                "Stock material {material} is not one shop machine {machine} takes ({}).",
                profile
                    .materials
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
    }
}

fn cutting_material_check(env: &GateEnv, facts: &Facts) -> Check {
    const CHECK: &str = "cutting_material";
    const TITLE: &str = "Cutting material";
    let id = &facts.summary.stock_record_id;
    let Some(name) = &facts.summary.material else {
        return Check::passed(
            CHECK,
            TITLE,
            "The manifest gives no material_cutting, so there is nothing to compare.",
        );
    };
    match facts.stock {
        None => Check::not_checked(CHECK, TITLE, no_stock_text(env, id)),
        Some(stock) if &stock.spec.material == name => Check::passed(
            CHECK,
            TITLE,
            format!("The manifest's cutting material, {name}, is stock record {id}'s material."),
        ),
        Some(stock) => Check::failed(
            CHECK,
            TITLE,
            format!(
                "The manifest's cutting material is {name}, and stock record {id} is {}.",
                stock.spec.material
            ),
        ),
    }
}

/// Whether the stock is what the part is to be made of. Compared as
/// `requirements.check` compares a material requirement with the revision:
/// as text, blind to case and outer spaces.
fn part_material_check(env: &GateEnv, facts: &Facts) -> Check {
    const CHECK: &str = "part_material";
    const TITLE: &str = "Part material";
    let id = &facts.summary.stock_record_id;
    let revision = &facts.content.revision;
    let wanted = env
        .read
        .state
        .revisions
        .get(revision)
        .and_then(|found| found.material.as_deref());
    let Some(wanted) = wanted else {
        return Check::passed(
            CHECK,
            TITLE,
            "The part's revision names no material, so there is nothing to compare the stock with.",
        );
    };
    match facts.stock {
        None => Check::not_checked(CHECK, TITLE, no_stock_text(env, id)),
        Some(stock)
            if stock
                .spec
                .material
                .trim()
                .eq_ignore_ascii_case(wanted.trim()) =>
        {
            Check::passed(
                CHECK,
                TITLE,
                format!("The part is to be {wanted}, stock record {id}'s material."),
            )
        }
        Some(stock) => Check::failed(
            CHECK,
            TITLE,
            format!(
                "The part's revision is to be made of {wanted}, and stock record {id} is {}. Make a job version with stock of the part's material, or record a revision with the right one.",
                stock.spec.material
            ),
        ),
    }
}

fn stock_size_check(env: &GateEnv, facts: &Facts) -> Check {
    const CHECK: &str = "stock_size";
    const TITLE: &str = "Stock size";
    let id = &facts.summary.stock_record_id;
    match (&facts.summary.stock_size, facts.stock) {
        (None, _) => Check::failed(
            CHECK,
            TITLE,
            "This job version was imported before stock sizes were recorded. Import the job file again.",
        ),
        (Some(_), None) => Check::not_checked(CHECK, TITLE, no_stock_text(env, id)),
        (Some(size), Some(stock)) => match size_agreement(size, id, &stock.spec.shape) {
            Ok(text) => Check::passed(CHECK, TITLE, text),
            Err(text) => Check::failed(CHECK, TITLE, text),
        },
    }
}

/// Whether the inspected part fits the job's finished part envelope
/// (page 21, decision 28). The size is the latest geometry inspection's
/// bounding box; the envelope is the stored resolved manifest's `target`,
/// read where the toolpath read reads it, so a version imported before
/// this check needs no new import. Sizes are compared largest to smallest
/// ([`part_size_agreement`]), so it is blind to which way the part is
/// turned: the CAD file's frame is not the job's part frame. Both boxes
/// always apply, whatever `check_leftover` says, because the envelope is
/// the finished part's.
fn part_size_check(read: &ReadEnv, facts: &Facts, manifest: &[u8]) -> Check {
    const CHECK: &str = "part_size";
    const TITLE: &str = "Part size";
    let part = match inspected_size(facts.inspected, read.artifact) {
        InspectedSize::NotInspected => return Check::not_checked(
            CHECK,
            TITLE,
            "Not checked: the part's geometry has not been inspected, so its size is not known. Inspect it on the part's page; condition 2 needs that too.",
        ),
        InspectedSize::NotPassed => return Check::not_checked(
            CHECK,
            TITLE,
            "Not checked: the latest geometry inspection of the part did not pass, so its size is not used. Condition 2 says why.",
        ),
        // Nothing else fails here, so this check must, to name the cause.
        InspectedSize::NoUsableSize => return Check::failed(
            CHECK,
            TITLE,
            "The latest geometry inspection of the part gives no usable size: no bounding box with three sizes above zero. Inspect the part again.",
        ),
        InspectedSize::Unreadable(error) => return Check::failed(
            CHECK,
            TITLE,
            format!("The report of the latest geometry inspection cannot be read: {error}."),
        ),
        InspectedSize::Size(size) => size,
    };
    let manifest = serde_json::from_slice::<Value>(manifest).unwrap_or_default();
    let Some((inner, outer)) = envelope_corners(&manifest) else {
        return Check::failed(
            CHECK,
            TITLE,
            "The job's manifest gives no finished part envelope the hub can read, so the part's size cannot be compared with it.",
        );
    };
    match part_size_agreement(part, inner, outer) {
        Ok(text) => {
            let leftover = if manifest["target"]["check_leftover"].as_bool() == Some(true) {
                "that no stock is left outside the outer one"
            } else {
                "nothing about stock left on the part, because this job does not check leftover"
            };
            Check::passed(
                CHECK,
                TITLE,
                format!("{text} Only sizes are compared: nothing compares the finished shape with the part's model. The run checked that no cut enters the protected inner box and {leftover}."),
            )
        }
        Err(text) => Check::failed(
            CHECK,
            TITLE,
            format!("{text} Make a new job version with the right envelope, or import the right revision of the part."),
        ),
    }
}

/// The gate's evidence, built from the workspace's and the shop's records.
fn build_evidence(
    env: &GateEnv,
    facts: &Facts,
    tools: &[super::LibraryToolRef],
    identity: super::ProfileIdentity,
    qualified: Option<&Qualified>,
) -> Result<GateEvidence> {
    let read = env.read;
    let state = read.state;
    let content = facts.content;
    let tenant = env.tenant.clone();
    let part = state.revisions.get(&content.revision).map(|r| &r.part);
    let (open_blocking, open_questions) = part.map_or((0, 0), |part| {
        (
            state
                .requirements_of(part)
                .filter(|(_, record)| record.confirmed_by.is_none())
                .count(),
            state.open_questions(part).count(),
        )
    });
    let geometry = match &facts.inspection {
        Some((id, passed)) => GeometryCheckEvidence {
            tenant: tenant.clone(),
            revision: content.revision.clone(),
            evidence_digest: id.clone(),
            passed: *passed,
        },
        // No inspection recorded: the gate fails condition 2, and the hub
        // words it. This digest names no record and is never stored.
        None => GeometryCheckEvidence {
            tenant: tenant.clone(),
            revision: content.revision.clone(),
            evidence_digest: Digest::of(b"no geometry inspection recorded"),
            passed: false,
        },
    };
    let step = |number: usize| {
        qualified
            .and_then(|found| found.steps.get(number - 1))
            .map(|step| step.evidence.clone())
    };
    let qualification = QualificationRecord {
        tenant: tenant.clone(),
        machine_profile_id: identity.machine_profile_id,
        machine_profile_version: identity.machine_profile_version,
        machine_profile_digest: identity.machine_profile_digest,
        dialect_id: identity.dialect_id,
        post_version: identity.post_version,
        decoder_suite_evidence: step(1),
        air_cut_dry_run_evidence: step(2),
        soft_material_test_cut_evidence: step(3),
        test_part_inspection_evidence: step(4),
    };
    let mut shop_records = ShopInventoryRecords {
        tenant: tenant.clone(),
        tool_records: Default::default(),
        stock_records: Default::default(),
        fixture_records: Default::default(),
    };
    if let Some(shop) = read.shop {
        // A library tool counts only when the tool check passes for it now.
        if let ToolCheck::Checked { tools: rows, .. } = tool_check(shop, facts.machine, tools) {
            for row in rows.into_iter().filter(|row| row.passed) {
                if let Ok(assembly) = shop.tooling.assembly(&row.assembly) {
                    shop_records
                        .tool_records
                        .insert(row.assembly.to_string(), assembly.digest.clone());
                }
            }
        }
        if let Some(stock) = facts.stock {
            shop_records
                .stock_records
                .insert(facts.summary.stock_record_id.clone(), stock.digest.clone());
        }
        for id in &facts.summary.fixture_record_ids {
            if let Some(fixture) = shop.jobs.fixture_named(id) {
                shop_records
                    .fixture_records
                    .insert(id.clone(), fixture.digest.clone());
            }
        }
    }
    let acceptances = accepted_here(state, content)
        .map(|found| FindingAcceptance {
            tenant: tenant.clone(),
            manifest_digest: found.manifest.clone(),
            finding_id: found.finding.clone(),
            accepted_by: found.by.clone(),
            reason: found.reason.clone(),
            accepted_at_utc: rfc3339(found.at_ms),
        })
        .collect();
    // Only those that count now: what each rests on is as it was, and its
    // maker is still an approver.
    let approvals = approval::counted(state, content)?
        .into_iter()
        .map(|found| ReleaseApproval {
            tenant: tenant.clone(),
            manifest_digest: found.manifest.clone(),
            program_digest: found.program.clone(),
            approver: found.by.clone(),
            approved_at_utc: rfc3339(found.at_ms),
        })
        .collect();
    Ok(GateEvidence {
        tenant: tenant.clone(),
        revision_clearance: RevisionClearanceEvidence {
            tenant,
            revision: content.revision.clone(),
            open_blocking_requirements: open_blocking,
            open_questions,
            // The hub records no conflicts between requirements (page 21, limits).
            conflicting_requirements: 0,
        },
        geometry_check: geometry,
        qualification,
        shop_records,
        acceptances,
        approvals,
        autonomy: AutonomyPolicy::default(),
    })
}

/// A failure in the hub's words. Where the hub knows more than the gate's
/// detail says, it says that; it never reads the detail text to decide.
/// Why a library tool of the job does not pass the tool check now.
fn tool_reasons(env: &GateEnv, facts: &Facts, assembly: &str) -> String {
    let tools: Vec<LibraryToolRef> = facts
        .content
        .library
        .iter()
        .map(|entry| LibraryToolRef {
            assembly: entry.assembly.clone(),
            station: entry.station,
        })
        .collect();
    let checked = env
        .read
        .shop
        .map(|shop| tool_check(shop, facts.machine, &tools));
    let reasons = match checked {
        Some(ToolCheck::Checked { reasons, tools, .. }) => tools
            .into_iter()
            .find(|row| row.assembly.as_str() == assembly)
            .map_or(reasons, |row| row.reasons),
        _ => Vec::new(),
    };
    if reasons.is_empty() {
        "the shop's records do not say why".to_owned()
    } else {
        reasons
            .iter()
            .map(|reason| reason.trim_end_matches('.'))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

fn failure_text(
    failure: &GateFailure,
    env: &GateEnv,
    facts: &Facts,
    evidence: &GateEvidence,
    qualification: &Value,
) -> String {
    let content = facts.content;
    match failure {
        GateFailure::RevisionNotClear { .. } => {
            let clearance = &evidence.revision_clearance;
            format!(
                "The part has {} requirement(s) nobody has confirmed and {} unanswered question(s). Confirm or answer each, then read the gate again.",
                clearance.open_blocking_requirements, clearance.open_questions
            )
        }
        GateFailure::GeometryNotPassed { .. } => {
            match &facts.inspection {
                None if geometry_file(env.read.state, &content.revision).is_none() => format!(
                    "Revision {} has no file in the role {GEOMETRY_ROLE}, so nothing says what the part is. Record a revision that has one.",
                    content.revision
                ),
                None if env
                    .read
                    .state
                    .latest_check(&content.revision, INSPECT_CHECK)
                    .is_some() =>
                {
                    format!(
                        "The geometry inspections of revision {} are of its other files, not the one in the role {GEOMETRY_ROLE}. Inspect its geometry.",
                        content.revision
                    )
                }
                None => format!(
                    "No geometry inspection is recorded for revision {}. Inspect its geometry.",
                    content.revision
                ),
                Some((id, _)) if cross_checked(env.read.state, id) => format!(
                    "The latest cross-check of revision {}'s geometry ({id}) did not pass, and it stands until a cross-check passes. Inspect the geometry again with a cross-check file, or record a revision with the right files.",
                    content.revision
                ),
                Some((id, _)) => format!(
                    "The latest geometry inspection of revision {} ({id}) did not pass.",
                    content.revision
                ),
            }
        }
        GateFailure::MissingShopRecord { kind, record_id } => match kind.as_str() {
            "tool"
                if facts
                    .summary
                    .typed_tools
                    .iter()
                    .any(|tool| &tool.record_id == record_id) =>
            {
                format!(
                    "Tool {record_id} is typed in the manifest, not taken from the tool library, so it has no shop record. A job with a typed tool cannot be exported."
                )
            }
            _ if env.read.shop.is_none() => {
                format!("The {kind} record {record_id} is not checked: no shop is set.")
            }
            "tool" => format!(
                "Tool {record_id} does not pass the tool check on {} now, so it does not count: {}.",
                facts.machine.unwrap_or("the shop machine"),
                tool_reasons(env, facts, record_id)
            ),
            "stock" => format!("There is no stock record {record_id} in the shop. Declare it there."),
            "fixture" => {
                format!("There is no fixture record {record_id} in the shop. Declare it there.")
            }
            _ => failure.text(),
        },
        GateFailure::MissingApproval { .. } if evidence.approvals.is_empty() => {
            let lapsed: Vec<String> = approval::judged(env.read.state, content)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|found| found.why_not)
                .collect();
            if lapsed.is_empty() {
                "No named person has approved this manifest and program. A person named in the sourcing policy approves it.".to_owned()
            } else {
                format!(
                    "No approval of this manifest and program counts now: {}. A person named in the sourcing policy approves it again.",
                    lapsed.join(". Also, ")
                )
            }
        }
        GateFailure::UnqualifiedMachineOrPost { .. }
            if evidence.qualification.check_order_and_completeness() == Ok(false) =>
        {
            let done = [
                &evidence.qualification.decoder_suite_evidence,
                &evidence.qualification.air_cut_dry_run_evidence,
                &evidence.qualification.soft_material_test_cut_evidence,
                &evidence.qualification.test_part_inspection_evidence,
            ]
            .iter()
            .filter(|step| step.is_some())
            .count();
            match facts.machine {
                None => "The job names no shop machine, so no qualification counts for it.".to_owned(),
                Some(machine) => {
                    let mut text = format!(
                        "{done} of 4 qualification steps are recorded for shop machine {machine} with profile {} version {} and post {} {}; step {} is next.",
                        evidence.qualification.machine_profile_id,
                        evidence.qualification.machine_profile_version,
                        evidence.qualification.dialect_id,
                        evidence.qualification.post_version,
                        done + 1
                    );
                    if let Some(why) = qualification["not_counted_text"].as_str() {
                        text.push(' ');
                        text.push_str(why);
                    }
                    text
                }
            }
        }
        _ => failure.text(),
    }
}

/// The revision's file that is the part.
fn geometry_file<'a>(
    state: &'a crate::state::TenantState,
    revision: &Digest,
) -> Option<&'a Digest> {
    state.revisions.get(revision)?.artifacts.get(GEOMETRY_ROLE)
}

/// Each confirmed requirement of a revision's part, and who confirmed it.
fn confirmed_by(state: &crate::state::TenantState, revision: &Digest) -> Vec<Value> {
    let Some(revision) = state.revisions.get(revision) else {
        return Vec::new();
    };
    state
        .requirements_of(&revision.part)
        .filter_map(|(id, record)| {
            let by = record.confirmed_by.as_ref()?;
            Some(json!({"requirement": id, "by": by}))
        })
        .collect()
}

/// Whether an inspection compared the file with a second one.
fn cross_checked(state: &crate::state::TenantState, inspection: &Digest) -> bool {
    state
        .evidence
        .get(inspection)
        .is_some_and(|found| found.inputs.len() > 1)
}

/// What the hub used for one condition, for the answer.
fn condition_inputs(
    number: u8,
    env: &GateEnv,
    facts: &Facts,
    evidence: Option<&GateEvidence>,
    qualification: &Value,
    made_again: Option<&Digest>,
) -> Value {
    let content = facts.content;
    let Some(evidence) = evidence else {
        return Value::Null;
    };
    match number {
        1 => {
            let clearance = &evidence.revision_clearance;
            json!({
                "revision": clearance.revision,
                "open_blocking_requirements": clearance.open_blocking_requirements,
                "open_questions": clearance.open_questions,
                "conflicting_requirements": clearance.conflicting_requirements,
                // Anyone on staff may confirm; the approver may want to know who did.
                "confirmed_by": confirmed_by(env.read.state, &content.revision),
                "text": "A requirement nobody has confirmed counts as open. The hub records no conflicts between requirements, so they count as 0.",
            })
        }
        2 => {
            let file = geometry_file(env.read.state, &content.revision);
            let name = file
                .and_then(|file| env.read.state.artifacts.get(file))
                .and_then(|info| info.name.as_deref());
            let cross_check = facts
                .inspection
                .as_ref()
                .map(|(id, _)| cross_checked(env.read.state, id));
            json!({
                "evidence": facts.inspection.as_ref().map(|(id, _)| id),
                "passed": facts.inspection.as_ref().map(|(_, passed)| passed),
                "role": GEOMETRY_ROLE,
                "file": file,
                "file_name": name,
                "cross_check": cross_check,
                "text": format!(
                    "Only inspections of the revision's file in the role {GEOMETRY_ROLE} count{}{}. A cross-check that failed stands until one passes.",
                    name.map_or_else(String::new, |name| format!(", {name}")),
                    match cross_check {
                        Some(true) => ", measured by two methods",
                        Some(false) => ", measured by one method only",
                        None => "",
                    }
                ),
            })
        }
        3 => json!({"manifest": content.manifest}),
        4 => json!({
            "blocking": content.finding_counts.blocking,
            "uncertain": content.finding_counts.uncertain,
            "accepted": evidence.acceptances.len(),
        }),
        5 => json!({
            "program": content.digests.program,
            "made_again": made_again,
            "agreement": content.digests.agreement,
            "reverification": content.digests.reverification,
        }),
        6 => qualification.clone(),
        7 => json!({
            "shop": env.shop_tenant,
            "tools": evidence.shop_records.tool_records,
            "stock": evidence.shop_records.stock_records,
            "fixtures": evidence.shop_records.fixture_records,
            "typed_tools": facts.summary.typed_tools.iter().map(|t| &t.record_id).collect::<Vec<_>>(),
            "text": format!(
                "The records are the shop's, named by their digests and stamped with tenant {} for the gate. A library tool counts only when the tool check passes for it now.",
                env.tenant
            ),
        }),
        _ => json!({
            "approvals": evidence.approvals.iter().map(|a| json!({"by": a.approver, "at": a.approved_at_utc})).collect::<Vec<_>>(),
            "autonomy": "A1",
            "autonomy_text": "A named person approves every release.",
        }),
    }
}

/// `job.gate`: the gate's answer for one result, condition by condition, in
/// the hub's words, with the actions allowed now. Never the program text.
/// Writes nothing.
pub fn gate(env: &GateEnv, cam: &dyn CamEngine, id: &Digest) -> Result<ToolResult> {
    let mut evaluation = evaluate(env, cam, id)?;
    // The read has no use for the text: drop it before anything is answered.
    let made_again: Option<Digest> = evaluation
        .program
        .take()
        .map(|program| program.digest().clone());
    Ok(answer(env, id, &evaluation, made_again.as_ref())?.0)
}

/// The gate's answer for an evaluation whose program text was taken out,
/// with the refusal text when it did not pass. `job.gate` returns it, and a
/// refused `job.export` gives the same checks and conditions.
pub fn answer(
    env: &GateEnv,
    id: &Digest,
    evaluation: &Evaluation,
    made_again: Option<&Digest>,
) -> Result<(ToolResult, Option<String>)> {
    let read = env.read;
    let record = read.state.jobs.result(id)?;
    let content = &record.content;
    // What `evaluate` read for this result; the answer reads nothing again.
    let facts = Facts {
        content,
        record,
        stock: stock_record(env, &evaluation.summary.stock_record_id),
        summary: &evaluation.summary,
        machine: evaluation.machine.as_deref(),
        profile: None,
        inspection: evaluation.inspection.clone(),
        inspected: None,
    };
    let qualification = reads::qualification_value(read, id, content)?;
    let passed = evaluation.passed();
    let failures: &[GateFailure] = match &evaluation.outcome {
        Some(GateOutcome::Refused(failures)) => failures,
        _ => &[],
    };
    let mut conditions = Vec::new();
    for (index, title) in CONDITIONS.iter().enumerate() {
        let number = index as u8 + 1;
        let mine: Vec<Value> = match &evaluation.evidence {
            Some(evidence) => failures
                .iter()
                .filter(|failure| failure.condition() == number)
                .map(|failure| {
                    json!({
                        "kind": failure.kind(),
                        "text": failure_text(failure, env, &facts, evidence, &qualification),
                        "gate": failure,
                    })
                })
                .collect(),
            None => Vec::new(),
        };
        let state = match &evaluation.outcome {
            None => "not_run",
            Some(_) if mine.is_empty() => "passed",
            Some(_) => "failed",
        };
        conditions.push(json!({
            "number": number,
            "title": title,
            "state": state,
            "passed": state == "passed",
            "text": match state {
                "not_run" => evaluation.not_run.clone().unwrap_or_default(),
                "passed" => "Passed.".to_owned(),
                _ => format!("{} failure(s).", mine.len()),
            },
            "failures": mine,
            "inputs": condition_inputs(number, env, &facts, evaluation.evidence.as_ref(), &qualification, made_again),
        }));
    }
    let checks: Vec<Value> = evaluation.checks.iter().map(Check::view).collect();
    let failed_checks: Vec<&str> = evaluation
        .checks
        .iter()
        .filter(|check| check.state == CheckState::Failed)
        .map(|check| check.title)
        .collect();
    let failed_conditions: Vec<String> = conditions
        .iter()
        .filter(|c| c["state"] == "failed")
        .map(|c| c["number"].to_string())
        .collect();
    // The same failures by name, once, for a person: the refusal above
    // names conditions by number only, as export and `lsh` give it.
    let failed_text = (!passed).then(|| failed_words(&failed_checks, &conditions));
    let refusal = (!passed).then(|| {
        let mut parts = Vec::new();
        if !failed_checks.is_empty() {
            parts.push(format!("checks failed: {}", failed_checks.join(", ")));
        }
        if !failed_conditions.is_empty() {
            parts.push(format!(
                "conditions failed: {}",
                failed_conditions.join(", ")
            ));
        }
        if let Some(why) = &evaluation.not_run {
            parts.push(why.trim_end_matches('.').to_owned());
        }
        parts.join("; ")
    });
    let summary = match &refusal {
        None => format!(
            "The release gate passed for result {id} of job {}.",
            content.job
        ),
        Some(why) => format!(
            "The release gate did not pass for result {id} of job {}: {why}.",
            content.job
        ),
    };
    let allowed = allowed(
        env,
        id,
        &facts,
        &qualification,
        failures,
        evaluation,
        refusal.as_deref(),
    );
    let releases = releases_value(read, id);
    let (state, state_text) = headline(read, id, evaluation);
    let acceptances: Vec<Value> = accepted_here(read.state, content)
        .map(|found| {
            json!({"finding": found.finding, "by": found.by, "at_ms": found.at_ms,
                   "reason": found.reason, "result": found.result})
        })
        .collect();
    let short = match read.read::<Value>(&content.summary) {
        Ok(summary) => reads::short_life(read, content, &summary["operations"]),
        // Another check says that the summary cannot be read.
        Err(_) => Vec::new(),
    };
    let mut answer = ToolResult::success(summary);
    // Said, not a condition: the operator may fit a fresh cutter.
    answer.findings = short;
    let mut answer = answer
        .meta("result", id.as_str())
        .meta("job", content.job.as_str())
        .meta("version", content.version.as_str())
        .meta("manifest", content.manifest.as_str())
        .meta("program", json!(content.digests.program))
        .meta("passed", passed)
        .meta("state", state)
        .meta("state_text", state_text)
        .meta("failed_text", failed_text)
        .meta("shop", env.shop_tenant.map(TenantId::as_str))
        .meta("before_gate", checks)
        .meta("conditions", conditions)
        .meta("not_run", evaluation.not_run.clone())
        .meta("approvals", reads::approvals_value(read, content)?)
        .meta("acceptances", acceptances)
        // The part's requirements no check covers, so an approval does.
        .meta("requirements_not_checked", evaluation.not_checked.clone())
        .meta("qualification", qualification)
        .meta("allowed", allowed)
        // A fact about the reader: whether the sourcing policy names them.
        .meta(
            "reader_is_approver",
            read.state.products.sourcing.is_approver(read.actor),
        )
        // Who the policy names; null when no policy is declared, so anyone
        // on staff may declare the first one.
        .meta(
            "approvers",
            read.state
                .products
                .sourcing
                .policy
                .as_ref()
                .map(|policy| json!(policy.approvers)),
        )
        .meta("released", !releases.is_empty())
        .meta("releases", releases);
    if let Some(GateOutcome::Passed(released)) = &evaluation.outcome {
        answer = answer.meta("release_digest", released.release_digest.as_str());
    }
    // What is still needed before export, one line each in the hub's words.
    let needed = failure_lines(&answer);
    Ok((answer.meta("needed", needed), refusal))
}

/// What did not pass, by name: each failed check, then each failed
/// condition with its number and title, pointing to the lists that hold them.
fn failed_words(failed_checks: &[&str], conditions: &[Value]) -> String {
    let mut out = Vec::new();
    if !failed_checks.is_empty() {
        out.push(format!(
            "Failed before the gate: {}. Each is under Checks before the gate.",
            failed_checks.join("; ")
        ));
    }
    let failed: Vec<String> = conditions
        .iter()
        .filter(|c| c["state"] == "failed")
        .map(|c| {
            format!(
                "{} ({})",
                c["number"],
                c["title"]
                    .as_str()
                    .unwrap_or_default()
                    .trim_end_matches('.')
            )
        })
        .collect();
    if !failed.is_empty() {
        out.push(format!(
            "Not met: condition {}. Each is under Release gate below, and what would put it right under Still needed.",
            failed.join("; condition ")
        ));
    }
    if out.is_empty() {
        out.push("The gate could not be run now; Still needed says why.".to_owned());
    }
    out.join(" ")
}

/// That the approval behind a release was taken back since, and what to do;
/// none when it was not.
pub(crate) fn withdrawn_text(release: &super::Release) -> Option<String> {
    let taken = release.withdrawn.as_ref()?;
    Some(format!(
        "The approval behind this release no longer stands: {}. Do not run its program.",
        taken.text()
    ))
}

/// The gate's state now, one word, and its line in the hub's words. A
/// release made earlier never makes a gate that fails now read as good:
/// `released` stays a separate fact.
fn headline(read: &ReadEnv, id: &Digest, evaluation: &Evaluation) -> (&'static str, String) {
    let last = read
        .state
        .jobs
        .latest_release(id)
        .map(|found| format!("Last exported {} by {}.", rfc3339(found.at_ms), found.by));
    match (&evaluation.outcome, evaluation.passed(), last) {
        (None, _, last) => (
            "not_run",
            match last {
                Some(last) => format!(
                    "The gate could not be run now. {last} Do not export it again until the gate passes."
                ),
                None => "The gate could not be run now. Nothing can be exported.".to_owned(),
            },
        ),
        (Some(_), true, Some(last)) => ("passed", format!("The gate passes now. {last}")),
        (Some(_), true, None) => (
            "passed",
            "The gate passes now. Nothing has been exported yet.".to_owned(),
        ),
        (Some(_), false, Some(last)) => (
            "failed",
            match read
                .state
                .jobs
                .latest_release(id)
                .and_then(withdrawn_text)
            {
                Some(taken) => format!("The gate does not pass now. {last} {taken}"),
                None => format!(
                "The gate does not pass now. {last} Something it rests on has changed since: do not export it again until each failure is put right."
                ),
            },
        ),
        (Some(_), false, None) => (
            "failed",
            "The gate does not pass now. Nothing can be exported.".to_owned(),
        ),
    }
}

/// Every export of a result, oldest first.
pub(crate) fn releases_value(read: &ReadEnv, id: &Digest) -> Vec<Value> {
    read.state
        .jobs
        .releases_of(id)
        .map(|found| {
            json!({
                "release": found.release,
                "program": found.program,
                "evidence": found.evidence,
                "sheet": found.sheet,
                "by": found.by,
                "at_ms": found.at_ms,
                "at": rfc3339(found.at_ms),
                "shop": found.shop,
                "engine": found.engine,
                // Said beside the release, which stays as it was.
                "approval_withdrawn_text": withdrawn_text(found),
            })
        })
        .collect()
}

/// Each failed check and each failure of a failed condition, in the hub's
/// words, one line each, for a refused export.
pub fn failure_lines(answer: &ToolResult) -> Vec<String> {
    let mut lines = Vec::new();
    let list = |key: &str| {
        answer
            .metadata
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    for check in list("before_gate") {
        if check["state"] == "failed" {
            lines.push(format!(
                "{}: {}",
                check["title"].as_str().unwrap_or_default(),
                check["text"].as_str().unwrap_or_default()
            ));
        }
    }
    for condition in list("conditions") {
        for failure in condition["failures"].as_array().into_iter().flatten() {
            lines.push(format!(
                "Condition {} ({}): {}",
                condition["number"],
                condition["title"].as_str().unwrap_or_default(),
                failure["text"].as_str().unwrap_or_default()
            ));
        }
    }
    if let Some(why) = answer.metadata.get("not_run").and_then(Value::as_str) {
        lines.push(why.to_owned());
    }
    lines
}

/// [`failure_lines`] without condition 6, the machine's qualification, and
/// with each check that was not made: a program for a qualification step
/// needs every one of them.
pub fn failures_but_qualification(answer: &ToolResult) -> Vec<String> {
    let not_made = answer
        .metadata
        .get("before_gate")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|check| check["state"] == "not_checked")
        .map(|check| {
            format!(
                "{}: {}",
                check["title"].as_str().unwrap_or_default(),
                check["text"].as_str().unwrap_or_default()
            )
        });
    failure_lines(answer)
        .into_iter()
        .filter(|line| !line.starts_with("Condition 6 "))
        .chain(not_made)
        .collect()
}

/// Whether the hub would give this reader the program for the next
/// qualification step now, and why not.
fn qualification_export_action(
    env: &GateEnv,
    qualification: &Value,
    passed_but_qualification: bool,
) -> Value {
    let read = env.read;
    let next = qualification["next_step"].as_u64();
    let reason = if !read.state.products.sourcing.is_approver(read.actor) {
        Some(not_named_text(read.actor, EXPORT_FOR_QUALIFICATION))
    } else {
        match next {
            Some(2 | 3) if passed_but_qualification => None,
            Some(2 | 3) => Some(
                "The gate must pass first, leaving the machine's qualification aside".to_owned(),
            ),
            Some(1) => Some("Record step 1 first; it runs no program".to_owned()),
            Some(_) => {
                Some("Step 4 measures the part cut in step 3, so it needs no program".to_owned())
            }
            None => qualification["status_text"].as_str().map(str::to_owned),
        }
    };
    let mut entry = reads::action("qualification_export", reason);
    entry["step"] = json!(next.filter(|step| matches!(step, 2 | 3)));
    // Nothing to save for: step 4 is next, or the machine is qualified.
    entry["done"] = json!(next == Some(4) || qualification["status"] == "qualified");
    entry
}

/// The actions the hub would accept now from this reader, each with the
/// reason when not: the named person's acts, the shop records the gate wants,
/// inspecting the part's geometry when no inspection is recorded, and export.
/// An entry with `done` has nothing left to do.
fn allowed(
    env: &GateEnv,
    id: &Digest,
    facts: &Facts,
    qualification: &Value,
    failures: &[GateFailure],
    evaluation: &Evaluation,
    refusal: Option<&str>,
) -> Value {
    let read = env.read;
    let content = facts.content;
    let mut actions: Vec<Value> = match reads::allowed_actions(read, id, content, qualification) {
        Value::Array(all) => all
            .into_iter()
            .filter(|entry| {
                matches!(
                    entry["action"].as_str(),
                    Some("accept_finding" | "approve" | "withdraw_approval" | "qualify")
                )
            })
            .collect(),
        _ => Vec::new(),
    };
    let declare = |action: &str, what: &str, id: &str, declared: bool| {
        let shop = env.shop_tenant.filter(|_| read.shop.is_some());
        let reason = match (shop, declared) {
            (None, _) => Some(NO_SHOP.to_owned()),
            (Some(shop), true) => Some(format!(
                "{what} {id} is already declared in the shop, {shop}."
            )),
            (Some(_), false) => None,
        };
        let mut entry = reads::action(action, reason);
        let mut extra = Map::new();
        extra.insert("record_id".into(), json!(id));
        extra.insert("tenant".into(), json!(env.shop_tenant));
        extra.insert("done".into(), json!(declared && shop.is_some()));
        if let Value::Object(map) = &mut entry {
            map.extend(extra);
        }
        entry
    };
    let stock_id = &facts.summary.stock_record_id;
    actions.push(declare(
        "declare_stock",
        "Stock",
        stock_id,
        facts.stock.is_some(),
    ));
    for fixture in &facts.summary.fixture_record_ids {
        let declared = read
            .shop
            .is_some_and(|shop| shop.jobs.fixture_named(fixture).is_some());
        actions.push(declare("declare_fixture", "Fixture", fixture, declared));
    }
    // Condition 2 fails because the revision was never inspected: the
    // inspection is made on the part's page, which shows the part's newest
    // revision, so the entry is offered only when that is the job's (the
    // gate runs even when the Latest revision check fails).
    let geometry_failed = failures
        .iter()
        .any(|failure| matches!(failure, GateFailure::GeometryNotPassed { .. }));
    let part = read.state.jobs.job(&content.job).ok().map(|job| &job.part);
    if let Some(part) = part.filter(|_| {
        geometry_failed
            && facts.inspection.is_none()
            && !read.state.is_superseded(&content.revision)
    }) {
        let mut entry = reads::action("inspect_geometry", None);
        entry["revision"] = json!(content.revision);
        entry["part"] = json!(part);
        actions.push(entry);
    }
    actions.push(qualification_export_action(
        env,
        qualification,
        evaluation.passed_but_qualification(),
    ));
    actions.push(reads::action(
        "export",
        match (evaluation.passed(), refusal) {
            (true, _) => None,
            (false, Some(why)) => Some(format!("The gate did not pass: {why}.")),
            (false, None) => Some("The gate did not pass.".to_owned()),
        },
    ));
    Value::Array(actions)
}
