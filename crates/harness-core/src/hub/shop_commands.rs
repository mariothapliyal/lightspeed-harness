use std::collections::{BTreeMap, BTreeSet};

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::json;

use super::requirement_check::{self, RequirementsCheck};
use super::{
    Context, Hub, InspectionReport, Plan, Role, CROSS_CHECK_ABSOLUTE_MM, CROSS_CHECK_RELATIVE,
    INSPECT_CHECK, REQUIREMENTS_CHECK,
};
use crate::canonical;
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::evidence::EvidenceContent;
use crate::geometry::GeometryInput;
use crate::ids::{Digest, PartId, TenantId};
use crate::order::{EvidenceLevel, MandateAsk, OrderStatus};
use crate::requirement::RequirementKind;
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::shop::{
    estimate_lead_time, price, price_with_tier, profile_check, required_reach, DfmFinding,
    DfmIssue, DfmReport, LeadTimeEstimate, LeadTimeSchedule, MachineProfile, PartShape, PriceBook,
    PriceBreakdown, PriceDelta, ProfileCheck, QuoteContent, ServiceTier, DAY_MS, DFM_CHECK,
    MAX_QUOTE_QUANTITY,
};
use crate::state::TenantState;
use crate::units::LengthUnit;

type ShopRef<'a> = Option<(&'a TenantId, &'a TenantState)>;
type Profiles = BTreeMap<String, MachineProfile>;
const WORKER_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "+merged-bore-reach+remediation+thin-sections+inside-corners"
);

/// Whether a media type is a triangle mesh (STL) whose inspection deliberately
/// omits holes and thin sections and therefore cannot back DFM or quoting.
pub(super) fn is_mesh_media_type(media_type: &str) -> bool {
    let normalized = media_type.trim().to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "model/stl" | "application/sla" | "model/x.stl-binary"
    )
}

fn refused(summary: impl Into<String>, hint: &str) -> Plan {
    Plan::new(ToolResult::refusal(summary, hint))
}

pub(super) fn shop_required() -> Plan {
    refused(
        "No shop is configured.",
        "Ask staff to configure the shop tenant on the hub.",
    )
}

pub(super) fn profile_required() -> Plan {
    refused(
        "The shop has no declared machine profiles.",
        "Ask shop staff to run declare_machine_profile.",
    )
}

fn too_many(quantity: u32) -> Option<Plan> {
    (quantity > MAX_QUOTE_QUANTITY).then(|| {
        refused(
            format!("A quote covers at most {MAX_QUOTE_QUANTITY} parts, not {quantity}."),
            "Ask for fewer parts, or run handoff.request so a person can plan a larger run.",
        )
    })
}

fn price_book_required() -> Plan {
    refused(
        "The shop has no declared price book.",
        "Ask shop staff to run declare_price_book.",
    )
}

/// Said on a quote for a part with no recorded requirement.
const STANDARD_TOLERANCES: &str = "Standard shop tolerances assumed: no explicit drawing tolerances, threads or surface-finish requirements were declared on this part.";

/// A refusal naming each requirement or question that stops a quote, if any does.
fn requirements_refusal(check: &RequirementsCheck) -> Option<Plan> {
    let blockers = check.blockers();
    (!blockers.is_empty()).then(|| {
        let mut refusal = ToolResult::refusal(
            "This part's requirements stop the quote.",
            "Settle each one below, change the model, or take a wrong requirement back with withdraw_requirement. Then check_requirements and ask again.",
        );
        refusal.findings = blockers;
        Plan::new(refusal)
    })
}

/// Which declared figures a price is worked out from. The physics model has its
/// own drilling time, which takes the place of the time per hole.
fn priced_from(material: &str, book: &PriceBook) -> String {
    let figures = if book.physics_pricing.is_some() {
        "density and removal rate"
    } else {
        "density, removal rate and time per hole"
    };
    format!("Material: {material}. Uses the declared {figures}")
}

/// What a quote says about the requirements that are not in its price: those
/// the hub could not check, and the tolerance of each dimension it could.
fn not_priced(check: &RequirementsCheck) -> Vec<String> {
    let not_checked = check.not_checked().map(|outcome| {
        format!(
            "Not checked and not priced: {} (requirement {}). {}.",
            outcome.what(),
            outcome.requirement.short(),
            outcome.detail
        )
    });
    let drawn = check.drawn().map(|outcome| {
        format!(
            "Drawn inside its tolerance: {}{} (requirement {}). Holding the tolerance is not priced.",
            outcome.what(),
            outcome
                .record
                .feature
                .as_deref()
                .map(|feature| format!(" on {feature}"))
                .unwrap_or_default(),
            outcome.requirement.short()
        )
    });
    not_checked.chain(drawn).collect()
}

/// The thin sections a machine is not checked for, because it declares no limit
/// for them.
fn unlimited_sections(profile: &MachineProfile) -> Option<&'static str> {
    let ratio = profile.max_thin_aspect_ratio.is_some();
    let walls = ratio || profile.min_wall_thickness_mm.is_some();
    let floors = ratio || profile.min_floor_thickness_mm.is_some();
    match (walls, floors) {
        (true, true) => None,
        (true, false) => Some("thin floors"),
        (false, true) => Some("thin walls"),
        (false, false) => Some("thin walls and floors"),
    }
}

/// What a DFM check takes as given and leaves unchecked. A quote repeats it.
fn dfm_assumptions(allowance: Option<f64>, profiles: &Profiles) -> Vec<String> {
    let mut assumptions = vec![
        "Uses the inspected X/Y/Z orientation; workholding, setup access and toolpaths are not verified.".to_owned(),
        "Checked against the declared tools: size, material, holes, and inside corners that only a tool along them can cut. Not checked: slots and pockets narrower than a tool, walls taller than a tool reaches, whether a tool gets down to a hole or a pocket at the bottom of a deeper pocket, fillets along a floor or an open side, and sharp corners where a flat wall meets a round one.".to_owned(),
        "Adjacent coaxial sections of the same diameter are measured as one bore. Straight through bores assume access from both faces; stepped and blind bores require full reach.".to_owned(),
        match allowance {
            Some(mm) => format!("The price book specifies {mm} mm of stock allowance per side."),
            None => "No price book is declared; travel was checked against the bare bounding box, not stock.".to_owned(),
        },
    ];
    let mut unlimited: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, profile) in profiles {
        if let Some(sections) = unlimited_sections(profile) {
            unlimited.entry(sections).or_default().push(name);
        }
    }
    assumptions.extend(unlimited.into_iter().map(|(sections, machines)| {
        format!(
            "Not checked: {sections} on {}, with no limit declared for them.",
            machines.join(", ")
        )
    }));
    assumptions
}

fn inspection_required(state: &TenantState, revision: &Digest) -> Plan {
    match state.passed_inspection(revision) {
        // It passed, but was made on a mesh or by another build of the reader.
        Ok(_) => refused(
            "The revision needs a current, passing inspection of the feature-bearing model.",
            "Run inspect_geometry again on the exact model, a STEP file in the role geometry.",
        ),
        Err(why) => refused(
            "The revision has no geometry inspection to work from.",
            &format!("Nothing was changed: {why}."),
        ),
    }
}

fn dfm_required() -> Plan {
    refused(
        "No current DFM evidence was found for the revision and shop declarations.",
        "Run check_dfm again for this revision.",
    )
}

fn requested_revision<'a>(
    state: &'a TenantState,
    revision: &Digest,
) -> Result<&'a RevisionContent> {
    state
        .revisions
        .get(revision)
        .ok_or_else(|| Error::not_found("revision", revision))
}

fn current_revision(state: &TenantState, revision: &Digest, content: &RevisionContent) -> bool {
    state
        .parts
        .get(&content.part)
        .and_then(|part| part.revisions.last())
        == Some(revision)
}

impl Hub {
    fn shop_write_refusal(&self, context: &Context) -> Option<Plan> {
        if context.role != Role::Staff {
            Some(refused(
                "This declaration is staff-only.",
                "Ask an authorised shop staff member to submit it.",
            ))
        } else if let Some(shop) = &self.shop {
            (shop != &context.tenant).then(|| {
                refused(
                    "Declarations can only be made in the shop tenant.",
                    "Switch to the configured shop tenant using an authorised staff identity.",
                )
            })
        } else {
            Some(shop_required())
        }
    }

    pub(super) fn plan_declare_profile(
        &self,
        context: &Context,
        state: &TenantState,
        content: MachineProfile,
    ) -> Result<Plan> {
        if let Some(refusal) = self.shop_write_refusal(context) {
            return Ok(refusal);
        }
        content.validate()?;
        let mut plan = Plan::new(ToolResult::success(format!(
            "Declared machine profile {}.",
            content.name
        )));
        let profile = plan.add_artifact(
            state,
            canonical::to_bytes(&content)?,
            "application/json",
            "machine-profile.json",
        );
        plan.result = plan
            .result
            .artifact(profile.clone())
            .meta("profile", profile.as_str());
        if state.machine_profiles.get(&content.name) != Some(&profile) {
            plan.kinds.push(EventKind::MachineProfileDeclared {
                name: content.name,
                profile,
            });
        }
        Ok(plan)
    }

    pub(super) fn plan_declare_price_book(
        &self,
        context: &Context,
        state: &TenantState,
        content: PriceBook,
    ) -> Result<Plan> {
        if let Some(refusal) = self.shop_write_refusal(context) {
            return Ok(refusal);
        }
        content.validate()?;
        let mut plan = Plan::new(ToolResult::success("Declared the shop price book."));
        let price_book = plan.add_artifact(
            state,
            canonical::to_bytes(&content)?,
            "application/json",
            "price-book.json",
        );
        plan.result = plan
            .result
            .artifact(price_book.clone())
            .meta("price_book", price_book.as_str());
        if state.price_book.as_ref() != Some(&price_book) {
            plan.kinds.push(EventKind::PriceBookDeclared { price_book });
        }
        Ok(plan)
    }

    pub(super) fn read_record<T: DeserializeOwned>(
        &self,
        tenant: &TenantId,
        digest: &Digest,
    ) -> Result<T> {
        Ok(serde_json::from_slice(
            &self.artifacts.get(tenant, digest)?,
        )?)
    }

    fn profiles(&self, tenant: &TenantId, state: &TenantState) -> Result<Profiles> {
        state
            .machine_profiles
            .iter()
            .map(|(name, digest)| {
                let profile: MachineProfile = self.read_record(tenant, digest)?;
                profile.validate()?;
                if &profile.name != name {
                    return Err(Error::invalid(
                        "machine profile",
                        format!("declaration for {name} does not match its artifact"),
                    ));
                }
                Ok((name.clone(), profile))
            })
            .collect()
    }

    pub(super) fn price_book(&self, tenant: &TenantId, digest: &Digest) -> Result<PriceBook> {
        let book: PriceBook = self.read_record(tenant, digest)?;
        book.validate()?;
        Ok(book)
    }

    pub(super) fn plan_capabilities(&self, shop: ShopRef<'_>) -> Result<Plan> {
        let Some((tenant, state)) = shop else {
            return Ok(shop_required());
        };
        let profiles = self.profiles(tenant, state)?;
        let materials: BTreeSet<_> = profiles.values().flat_map(|p| &p.materials).collect();
        let lead_time_schedule = state
            .price_book
            .as_ref()
            .map(|digest| self.price_book(tenant, digest))
            .transpose()?
            .and_then(|book| book.lead_time);
        let active_queue = state.orders.active_queue_by_profile();
        let mut result = ToolResult::success(format!(
            "The shop has {} declared machine profiles.",
            profiles.len()
        ))
        .meta(
            "profiles",
            serde_json::to_value(profiles.values().collect::<Vec<_>>())?,
        )
        .meta("materials", serde_json::to_value(materials)?)
        .meta(
            "active_queue_micro_minutes_by_profile",
            serde_json::to_value(&active_queue)?,
        );
        if let Some(schedule) = lead_time_schedule {
            result = result.meta("lead_time_schedule", serde_json::to_value(schedule)?);
        }
        Ok(Plan::new(result))
    }

    fn inspection<'a>(
        &self,
        state: &'a TenantState,
        revision: &Digest,
    ) -> Option<&'a EvidenceContent> {
        let (_, evidence) = state.counted_inspection(revision)?;
        let primary = state.artifacts.get(evidence.inputs.first()?)?;
        // Mesh inspections deliberately omit holes, so an empty mesh feature list is not proof.
        let mesh = is_mesh_media_type(&primary.media_type);
        (evidence.passed
            && !mesh
            && self.geometry.as_ref().is_none_or(|worker| {
                evidence.worker == worker.name() && evidence.worker_version == worker.version()
            }))
        .then_some(evidence)
    }

    fn inspected_shape(
        &self,
        context: &Context,
        inspection: &EvidenceContent,
    ) -> Result<PartShape> {
        let report: InspectionReport = self.read_record(&context.tenant, &inspection.report)?;
        PartShape::from_report(&report.primary)
    }

    pub(super) fn plan_dfm(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        revision: Digest,
    ) -> Result<Plan> {
        let Some((tenant, shop)) = shop else {
            return Ok(shop_required());
        };
        if shop.machine_profiles.is_empty() {
            return Ok(profile_required());
        }
        let content = requested_revision(state, &revision)?;
        let Some(inspection) = self.inspection(state, &revision) else {
            return Ok(inspection_required(state, &revision));
        };
        let shape = self.inspected_shape(context, inspection)?;
        let profiles = self.profiles(tenant, shop)?;
        let allowance = shop
            .price_book
            .as_ref()
            .map(|digest| self.price_book(tenant, digest))
            .transpose()?
            .map(|book| book.stock_allowance_mm_per_side);
        let assumptions = dfm_assumptions(allowance, &profiles);
        let mut report = DfmReport {
            revision: revision.clone(),
            inspection: inspection.id()?,
            shop: tenant.clone(),
            price_book: shop.price_book.clone(),
            profiles: BTreeMap::new(),
            assumptions,
        };
        for (name, profile) in &profiles {
            let findings = profile_check(
                &shape,
                content.material.as_deref(),
                profile,
                allowance.unwrap_or(0.0),
            );
            let digest = shop
                .machine_profiles
                .get(name)
                .ok_or_else(|| Error::not_found("machine profile", name))?;
            report.profiles.insert(
                name.clone(),
                ProfileCheck {
                    profile: digest.clone(),
                    capable: findings.is_empty(),
                    findings,
                },
            );
        }
        let capable: Vec<_> = report
            .profiles
            .iter()
            .filter(|(_, p)| p.capable)
            .map(|(name, _)| name)
            .collect();
        let passed = !capable.is_empty();
        let findings: Vec<_> = report
            .profiles
            .iter()
            .flat_map(|(name, check)| {
                check
                    .findings
                    .iter()
                    .map(move |f| format!("{name}: {}", f.reason))
            })
            .collect();
        let mut plan = Plan::new(ToolResult::success(""));
        let digest = plan.add_artifact(
            state,
            canonical::to_bytes(&report)?,
            "application/json",
            "dfm-check.json",
        );
        let evidence = EvidenceContent {
            revision: revision.clone(),
            check: DFM_CHECK.to_owned(),
            worker: "harness-core".to_owned(),
            worker_version: WORKER_VERSION.to_owned(),
            inputs: vec![inspection.report.clone()],
            report: digest.clone(),
            passed,
            findings: findings.clone(),
            features: shape.holes.into_iter().map(|f| f.id).collect(),
            unchecked: Vec::new(),
        };
        let id = evidence.id()?;
        let mut result = ToolResult::success(if passed {
            format!(
                "{} machine profile(s) can make revision {revision} under the stated assumptions.",
                capable.len()
            )
        } else {
            format!("None of the declared machine profiles can make revision {revision}.")
        })
        .artifact(digest)
        .meta("evidence", id.as_str())
        .meta("passed", passed)
        .meta("capable_profiles", serde_json::to_value(capable)?)
        .meta("report", serde_json::to_value(report)?);
        result.findings = findings;
        if passed {
            result = result.next(
                "Run request_quote to obtain a binding NZD price and lead time for this revision.",
            );
        } else {
            result = result
                .next("Run propose_options to evaluate changes before creating a new revision.");
        }
        plan.result = result;
        if state.latest_check(&revision, DFM_CHECK) != Some(&evidence) {
            plan.kinds.push(EventKind::EvidenceRecorded {
                evidence: id,
                content: evidence,
            });
        }
        Ok(plan)
    }

    fn current_dfm<'a>(
        &self,
        context: &Context,
        state: &'a TenantState,
        tenant: &TenantId,
        shop: &TenantState,
        inspection: &EvidenceContent,
    ) -> Result<Option<(&'a EvidenceContent, DfmReport)>> {
        let Some(evidence) = state.latest_check(&inspection.revision, DFM_CHECK) else {
            return Ok(None);
        };
        let report: DfmReport = self.read_record(&context.tenant, &evidence.report)?;
        let current = report.revision == inspection.revision
            && report.inspection == inspection.id()?
            && &report.shop == tenant
            && report.price_book == shop.price_book
            && evidence.worker_version == WORKER_VERSION
            && shop.machine_profiles.len() == report.profiles.len()
            && report
                .profiles
                .iter()
                .all(|(name, check)| shop.machine_profiles.get(name) == Some(&check.profile));
        if !current {
            return Ok(None);
        }
        Ok(Some((evidence, report)))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_quote(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        revision: Digest,
        quantity: Option<u32>,
        service_tier: Option<ServiceTier>,
        now_ms: u64,
    ) -> Result<Plan> {
        let Some((tenant, shop)) = shop else {
            return Ok(shop_required());
        };
        if shop.machine_profiles.is_empty() {
            return Ok(profile_required());
        }
        let content = requested_revision(state, &revision)?;
        if !current_revision(state, &revision, content) {
            return Ok(refused(
                "This revision has been superseded.",
                "Request a quote for the part's latest revision.",
            ));
        }
        if state.open_questions(&content.part).next().is_some() {
            return Ok(refused(
                "The part still has open questions.",
                "Answer the open questions and run check_requirements.",
            ));
        }
        let Some(inspection) = self.inspection(state, &revision) else {
            return Ok(inspection_required(state, &revision));
        };
        let has_requirements = state.requirements_of(&content.part).next().is_some();
        let mut requirement_assumptions = vec![STANDARD_TOLERANCES.to_owned()];
        if has_requirements {
            let check = self.requirements_check(context, state, &revision)?;
            if state.latest_check(&revision, REQUIREMENTS_CHECK) != Some(&check.evidence) {
                return Ok(refused(
                    "The revision has no current requirements check.",
                    "Run check_requirements for this revision, then request the quote again.",
                ));
            }
            if let Some(refusal) = requirements_refusal(&check) {
                return Ok(refusal);
            }
            requirement_assumptions = not_priced(&check);
        }
        let Some(price_book) = &shop.price_book else {
            return Ok(price_book_required());
        };
        let Some((dfm, report)) = self.current_dfm(context, state, tenant, shop, inspection)?
        else {
            return Ok(dfm_required());
        };
        if !dfm.passed {
            return Ok(refused("No declared machine profile can make this revision.", "Run propose_options and revise the part, or ask staff to review the machine profiles."));
        }
        let Some(qty) = quantity.or(content.quantity).filter(|qty| *qty > 0) else {
            return Ok(refused(
                "The quote needs a positive quantity.",
                "Supply a positive quantity or declare it on the revision.",
            ));
        };
        if let Some(refusal) = too_many(qty) {
            return Ok(refusal);
        }
        if state.requirements_of(&content.part).any(|(_, record)| {
            matches!(record.content.requirement, RequirementKind::Quantity { count } if count != qty)
        }) {
            return Ok(refused("The quote quantity conflicts with a confirmed requirement.", "Use the required quantity, or withdraw_requirement and record the new quantity with add_requirement."));
        }
        let material = content
            .material
            .as_deref()
            .ok_or_else(|| Error::invalid("revision", "it does not declare a material"))?;
        let shape = self.inspected_shape(context, inspection)?;
        let book = self.price_book(tenant, price_book)?;
        let tier = service_tier.unwrap_or(ServiceTier::Standard);
        if tier == ServiceTier::Expedite
            && book
                .lead_time
                .as_ref()
                .and_then(|l| l.expedite.as_ref())
                .is_none()
        {
            return Ok(refused(
                "Expedite service tier is not declared in the shop price book.",
                "Request a standard quote or ask shop staff to declare an expedite tier.",
            ));
        }
        let mut best = None;
        let mut excluded = Vec::new();
        for (name, check) in report.profiles.iter().filter(|(_, check)| check.capable) {
            if !book.machine_rate_cents_per_hour.contains_key(name) {
                excluded.push(format!(
                    "Excluded capable profile {name}: no hourly rate is declared."
                ));
                continue;
            }
            let priced = price_with_tier(&shape, material, name, &book, qty, tier)?;
            if best
                .as_ref()
                .is_none_or(|(_, _, old): &(_, _, PriceBreakdown)| {
                    priced.total.ex_gst_cents < old.total.ex_gst_cents
                })
            {
                best = Some((name, &check.profile, priced));
            }
        }
        let Some((profile_name, profile, price)) = best else {
            let mut result = ToolResult::refusal(
                "No capable machine profile has a declared hourly rate.",
                "Ask shop staff to declare an hourly rate for a capable profile in the price book.",
            );
            result.findings = excluded;
            return Ok(Plan::new(result));
        };
        let created_at_ms = now_ms;
        let expires_at_ms = created_at_ms
            .checked_add(u64::from(book.validity_days) * DAY_MS)
            .ok_or_else(|| Error::invalid("quote", "expiry time is out of range"))?;
        let lead_time = book
            .lead_time
            .as_ref()
            .map(|schedule| {
                let queue = shop.orders.queue_ahead(profile_name);
                estimate_lead_time(
                    schedule,
                    material,
                    queue,
                    price.machining_micro_minutes_per_part,
                    qty,
                    tier,
                    created_at_ms,
                )
            })
            .transpose()?;
        let mut assumptions = report.assumptions;
        assumptions.extend(excluded);
        assumptions.extend(requirement_assumptions);
        assumptions.extend([
            format!("{}; no toolpath has been generated.", priced_from(material, &book)),
            "Material and machining are rounded to cents per part. Setup, material and machining are the only charged lines; GST is rounded on the job total.".to_owned(),
        ]);
        if book.physics_pricing.is_some() {
            assumptions.push(
                "Physics cycle-time model active: includes surface finishing over B-rep area, axial drilling feed and tool-change overhead."
                    .to_owned(),
            );
        }
        if let Some(lt) = &lead_time {
            assumptions.push(format!(
                "Lead time ({} tier): {} working day(s) from confirmation, including {} handling, {} material, {} production (live queue + job machining), {} buffer; {}.",
                lt.service_tier.as_str(),
                lt.total_business_days,
                lt.handling_business_days,
                lt.material_lead_days,
                lt.production_business_days,
                lt.queue_buffer_business_days,
                book.lead_time.as_ref().map(LeadTimeSchedule::calendar).unwrap_or_default(),
            ));
        }
        let requirements = state.requirements_digest(&content.part)?;
        let content = QuoteContent {
            revision,
            shop: tenant.clone(),
            profile_name: profile_name.clone(),
            profile: profile.clone(),
            price_book: price_book.clone(),
            dfm_evidence: dfm.id()?,
            created_at_ms,
            expires_at_ms,
            assumptions,
            open_questions: Vec::new(),
            price,
            lead_time,
            requirements: Some(requirements),
        };
        let quote = content.id()?;
        let result = quote_result(&quote, &content, &Standing::valid())?;
        let plan = Plan::new(result);
        Ok(if state.quotes.contains_key(&quote) {
            plan
        } else {
            plan.event(EventKind::QuoteRecorded {
                quote,
                content: Box::new(content),
            })
        })
    }
}

pub(super) struct StepPreflightOutcome {
    pub geometry_valid: bool,
    pub passed: bool,
    pub report: crate::geometry::GeometryReport,
    pub capable_profiles: Vec<String>,
    pub profile_checks: BTreeMap<String, ProfileCheck>,
    pub estimates: serde_json::Map<String, serde_json::Value>,
    pub findings: Vec<String>,
}

impl Hub {
    /// Shared zero-commit in-memory STEP geometry inspection, DFM check, and
    /// multi-tier NZD price + live lead-time preview. Used by `part.preflight`
    /// and `design.preflight`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn preflight_step_geometry(
        &self,
        tenant: &TenantId,
        shop: &TenantState,
        bytes: &[u8],
        media_type: &str,
        material: Option<&str>,
        quantity: u32,
        declared_unit: Option<LengthUnit>,
        now_ms: u64,
    ) -> Result<StepPreflightOutcome> {
        let worker = self.worker()?;
        let primary = worker.inspect(&GeometryInput {
            media_type,
            bytes,
            declared_unit,
        })?;
        if !primary.valid || primary.measurements.is_none() {
            let findings = primary.findings.clone();
            return Ok(StepPreflightOutcome {
                geometry_valid: false,
                passed: false,
                report: primary,
                capable_profiles: Vec::new(),
                profile_checks: BTreeMap::new(),
                estimates: serde_json::Map::new(),
                findings,
            });
        }
        let shape = PartShape::from_report(&primary)?;
        let profiles = self.profiles(tenant, shop)?;
        let book = shop
            .price_book
            .as_ref()
            .map(|digest| self.price_book(tenant, digest))
            .transpose()?;
        let allowance = book.as_ref().map_or(0.0, |b| b.stock_allowance_mm_per_side);
        let mut profile_checks = BTreeMap::new();
        for (name, profile) in &profiles {
            let findings = profile_check(&shape, material, profile, allowance);
            let digest = shop
                .machine_profiles
                .get(name)
                .ok_or_else(|| Error::not_found("machine profile", name))?;
            profile_checks.insert(
                name.clone(),
                ProfileCheck {
                    profile: digest.clone(),
                    capable: findings.is_empty(),
                    findings,
                },
            );
        }
        let capable: Vec<String> = profile_checks
            .iter()
            .filter(|(_, p)| p.capable)
            .map(|(name, _)| name.clone())
            .collect();
        let passed = !capable.is_empty();
        let findings: Vec<String> = profile_checks
            .iter()
            .flat_map(|(name, check)| {
                check
                    .findings
                    .iter()
                    .map(move |f| format!("{name}: {}", f.reason))
            })
            .collect();

        let mut estimates = serde_json::Map::new();
        if passed {
            if let (Some(book), Some(material)) = (&book, material) {
                for tier in [ServiceTier::Standard, ServiceTier::Expedite] {
                    if tier == ServiceTier::Expedite
                        && book
                            .lead_time
                            .as_ref()
                            .and_then(|s| s.expedite.as_ref())
                            .is_none()
                    {
                        continue;
                    }
                    let mut best: Option<(String, PriceBreakdown)> = None;
                    for name in &capable {
                        if !book.machine_rate_cents_per_hour.contains_key(name)
                            || !book.materials.contains_key(material)
                        {
                            continue;
                        }
                        if let Ok(priced) =
                            price_with_tier(&shape, material, name, book, quantity, tier)
                        {
                            let better = best.as_ref().is_none_or(|(_, cur)| {
                                priced.total.ex_gst_cents < cur.total.ex_gst_cents
                            });
                            if better {
                                best = Some((name.clone(), priced));
                            }
                        }
                    }
                    if let Some((profile_name, priced)) = best {
                        let lead_time = match &book.lead_time {
                            Some(schedule) => {
                                let queue = shop.orders.queue_ahead(&profile_name);
                                Some(estimate_lead_time(
                                    schedule,
                                    material,
                                    queue,
                                    priced.machining_micro_minutes_per_part,
                                    quantity,
                                    tier,
                                    now_ms,
                                )?)
                            }
                            None => None,
                        };
                        estimates.insert(
                            tier.as_str().to_owned(),
                            json!({
                                "profile_name": profile_name,
                                "price": priced,
                                "lead_time": lead_time,
                            }),
                        );
                    }
                }
            }
        }

        Ok(StepPreflightOutcome {
            geometry_valid: true,
            passed,
            report: primary,
            capable_profiles: capable,
            profile_checks,
            estimates,
            findings,
        })
    }
}

impl Hub {
    /// Zero-commit, zero-fsync in-memory CAD preflight: runs geometry
    /// inspection, DFM (including 3D hole + thin-section remediation), and
    /// live-queue NZD price/lead-time previews for both standard and expedite
    /// tiers in one single call. Writes nothing to disk.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_preflight_part(
        &self,
        shop: ShopRef<'_>,
        bytes: Vec<u8>,
        media_type: String,
        material: String,
        quantity: u32,
        declared_unit: Option<LengthUnit>,
        now_ms: u64,
    ) -> Result<Plan> {
        let Some((tenant, shop)) = shop else {
            return Ok(shop_required());
        };
        if shop.machine_profiles.is_empty() {
            return Ok(profile_required());
        }
        if quantity == 0 {
            return Ok(refused(
                "Preflight requires a positive quantity.",
                "Supply a quantity of at least 1.",
            ));
        }
        if let Some(refusal) = too_many(quantity) {
            return Ok(refusal);
        }
        if material.trim().is_empty() {
            return Ok(refused(
                "Preflight requires a material name.",
                "Supply a material supported by the shop capabilities.",
            ));
        }
        if is_mesh_media_type(&media_type) {
            return Ok(refused(
                "Preflight requires an exact B-rep STEP solid, not a triangle mesh (STL): mesh inspections omit holes and thin sections.",
                "Export an ISO 10303-21 STEP model (model/step) and call part.preflight again.",
            ));
        }
        let outcome = self.preflight_step_geometry(
            tenant,
            shop,
            &bytes,
            &media_type,
            Some(&material),
            quantity,
            declared_unit,
            now_ms,
        )?;
        if !outcome.geometry_valid {
            let mut result = ToolResult::success(
                "Preflight geometry check failed: the model is invalid or has no solid measurements.",
            )
            .meta("committed", false)
            .meta("passed", false)
            .meta("geometry_valid", false)
            .meta("report", serde_json::to_value(&outcome.report)?);
            result.findings = outcome.findings;
            result = result.next("Fix the geometry issues and call part.preflight again.");
            return Ok(Plan::new(result));
        }
        let StepPreflightOutcome {
            passed,
            report: primary,
            capable_profiles: capable,
            profile_checks,
            estimates,
            findings,
            ..
        } = outcome;

        let summary = if passed {
            if let Some(std_est) = estimates.get("standard") {
                let ex = std_est["price"]["total"]["ex_gst_cents"]
                    .as_i64()
                    .unwrap_or(0);
                let inc = std_est["price"]["total"]["incl_gst_cents"]
                    .as_i64()
                    .unwrap_or(0);
                let days = std_est["lead_time"]["total_business_days"].as_u64();
                let lt_note = days
                    .map(|d| format!(", est. {d} business day(s)"))
                    .unwrap_or_default();
                format!(
                    "Preflight passed on {} profile(s): est. NZD ${:.2} ex GST (NZD ${:.2} incl GST){lt_note}. Nothing was committed yet.",
                    capable.len(),
                    ex as f64 / 100.0,
                    inc as f64 / 100.0
                )
            } else {
                format!(
                    "Preflight passed on {} profile(s) (no price book or rate for {material}). Nothing was committed yet.",
                    capable.len()
                )
            }
        } else {
            format!(
                "Preflight blocked: none of the {} declared machine profile(s) can make this part in {material}.",
                profile_checks.len()
            )
        };
        let mut result = ToolResult::success(summary)
            .meta("committed", false)
            .meta("passed", passed)
            .meta("geometry_valid", true)
            .meta("measurements", serde_json::to_value(&primary.measurements)?)
            .meta("features", serde_json::to_value(&primary.features)?)
            .meta(
                "thin_sections",
                serde_json::to_value(&primary.thin_sections)?,
            )
            .meta("corners", serde_json::to_value(&primary.corners)?)
            .meta("capable_profiles", serde_json::to_value(&capable)?)
            .meta("profiles", serde_json::to_value(&profile_checks)?)
            .meta("estimates", serde_json::Value::Object(estimates));
        result.findings = findings;
        if passed {
            result = result.next(
                "Call quote.submit to atomically record this part and lock a binding NZD quote.",
            );
        } else {
            result = result.next(
                "Fix each blocking finding using the 3D remediation coordinates and call part.preflight again.",
            );
        }
        Ok(Plan::new(result))
    }

    /// Atomic single-commit submission: creates the part (if new), stores the
    /// geometry artifact, creates the next revision, records geometry
    /// inspection and DFM evidence, and issues a binding NZD quote with live
    /// queue-aware lead time in ONE hub commit. If geometry or DFM fails,
    /// refuses cleanly and writes NOTHING to the append-only log.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_submit_quote(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        idempotency_key: String,
        request: Digest,
        part: PartId,
        name: Option<String>,
        bytes: Vec<u8>,
        media_type: String,
        file_name: Option<String>,
        material: String,
        quantity: u32,
        declared_unit: Option<LengthUnit>,
        service_tier: Option<ServiceTier>,
        now_ms: u64,
    ) -> Result<Plan> {
        let Some((tenant, shop)) = shop else {
            return Ok(shop_required());
        };
        if shop.machine_profiles.is_empty() {
            return Ok(profile_required());
        }
        let Some(price_book_digest) = &shop.price_book else {
            return Ok(price_book_required());
        };
        if quantity == 0 {
            return Ok(refused(
                "The quote needs a positive quantity.",
                "Supply a quantity of at least 1.",
            ));
        }
        if let Some(refusal) = too_many(quantity) {
            return Ok(refusal);
        }
        if material.trim().is_empty() {
            return Ok(refused(
                "The quote needs a material name.",
                "Supply a material supported by the shop capabilities.",
            ));
        }
        if is_mesh_media_type(&media_type) {
            return Ok(refused(
                "Quoting requires an exact B-rep STEP solid, not a triangle mesh (STL): mesh inspections omit holes and thin sections.",
                "Export an ISO 10303-21 STEP model (model/step) and call part.preflight before quote.submit.",
            ));
        }
        if state.open_questions(&part).next().is_some() {
            return Ok(refused(
                "The part still has open questions.",
                "Answer the open questions first.",
            ));
        }
        let worker = self.worker()?;
        let primary = worker.inspect(&GeometryInput {
            media_type: &media_type,
            bytes: &bytes,
            declared_unit,
        })?;
        if !primary.valid || primary.measurements.is_none() {
            let mut result = ToolResult::refusal(
                "Geometry check failed; nothing was committed.",
                "Fix the geometry errors and call part.preflight before quote.submit.",
            )
            .meta("passed", false)
            .meta("geometry_valid", false)
            .meta("report", serde_json::to_value(&primary)?);
            result.findings = primary.findings;
            return Ok(Plan::new(result));
        }
        let shape = PartShape::from_report(&primary)?;
        let profiles = self.profiles(tenant, shop)?;
        let book = self.price_book(tenant, price_book_digest)?;
        if !book.materials.contains_key(&material) {
            return Ok(refused(
                format!("The shop price book has no rate for material {material}."),
                "Check capabilities.get for supported materials and call part.preflight.",
            ));
        }
        let mut dfm_profiles = BTreeMap::new();
        for (pname, profile) in &profiles {
            let findings = profile_check(
                &shape,
                Some(&material),
                profile,
                book.stock_allowance_mm_per_side,
            );
            let digest = shop
                .machine_profiles
                .get(pname)
                .ok_or_else(|| Error::not_found("machine profile", pname))?;
            dfm_profiles.insert(
                pname.clone(),
                ProfileCheck {
                    profile: digest.clone(),
                    capable: findings.is_empty(),
                    findings,
                },
            );
        }
        let capable: Vec<String> = dfm_profiles
            .iter()
            .filter(|(_, p)| p.capable)
            .map(|(pname, _)| pname.clone())
            .collect();
        if capable.is_empty() {
            let findings: Vec<String> = dfm_profiles
                .iter()
                .flat_map(|(pname, check)| {
                    check
                        .findings
                        .iter()
                        .map(move |f| format!("{pname}: {}", f.reason))
                })
                .collect();
            let mut result = ToolResult::refusal(
                format!(
                    "DFM blocked on all {} declared machine profile(s); nothing was committed.",
                    dfm_profiles.len()
                ),
                "Fix each blocking finding using the 3D remediation coordinates, verify with part.preflight, then call quote.submit.",
            )
            .meta("passed", false)
            .meta("profiles", serde_json::to_value(&dfm_profiles)?);
            result.findings = findings;
            return Ok(Plan::new(result));
        }

        let tier = service_tier.unwrap_or(ServiceTier::Standard);
        if tier == ServiceTier::Expedite
            && book
                .lead_time
                .as_ref()
                .and_then(|s| s.expedite.as_ref())
                .is_none()
        {
            return Ok(refused(
                "Expedite service tier is not offered by the shop price book.",
                "Request a standard tier quote instead.",
            ));
        }
        let mut priced_choices = Vec::new();
        for pname in &capable {
            if !book.machine_rate_cents_per_hour.contains_key(pname) {
                continue;
            }
            let priced = price_with_tier(&shape, &material, pname, &book, quantity, tier)?;
            let profile_digest = dfm_profiles[pname].profile.clone();
            priced_choices.push((pname.clone(), profile_digest, priced));
        }
        let Some((profile_name, profile_digest, price_breakdown)) = priced_choices
            .into_iter()
            .min_by_key(|(pname, _, p)| (p.total.ex_gst_cents, pname.clone()))
        else {
            return Ok(refused(
                "None of the capable machine profiles have a declared hourly rate.",
                "Ask shop staff to declare an hourly rate in the price book.",
            ));
        };

        let lead_time = match &book.lead_time {
            Some(schedule) => {
                let queue = shop.orders.queue_ahead(&profile_name);
                Some(estimate_lead_time(
                    schedule,
                    &material,
                    queue,
                    price_breakdown.machining_micro_minutes_per_part,
                    quantity,
                    tier,
                    now_ms,
                )?)
            }
            None => None,
        };

        // Compose the single atomic Plan.
        let mut plan = Plan::new(ToolResult::success(""));
        if !state.parts.contains_key(&part) {
            let part_name = name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| part.as_str().to_owned());
            plan.kinds.push(EventKind::PartCreated {
                part: part.clone(),
                name: part_name,
            });
        }
        let geom_name = file_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| format!("{}.step", part.as_str()));
        let geom_digest = plan.add_artifact(state, bytes, &media_type, &geom_name);

        // The same file in the same material is the same part: another
        // quantity or tier is another quote of its latest revision, beside the
        // ones already given. A quantity the part requires is the revision's.
        let latest = state
            .parts
            .get(&part)
            .and_then(|record| record.revisions.last());
        let quantity_required = state.requirements_of(&part).any(|(_, record)| {
            matches!(record.content.requirement, RequirementKind::Quantity { .. })
        });
        let same = latest
            .and_then(|id| Some((id.clone(), state.revisions.get(id)?.clone())))
            .filter(|(_, content)| {
                content.artifacts.get("geometry") == Some(&geom_digest)
                    && content.material.as_deref() == Some(material.as_str())
                    && declared_unit.is_none_or(|unit| content.units.get("geometry") == Some(&unit))
                    && (!quantity_required || content.quantity == Some(quantity))
            });
        // Two files of the revision that disagree are not settled by reading
        // one of them again, here no more than in quote.request.
        if let Some((id, _)) = &same {
            if state
                .counted_inspection(id)
                .is_some_and(|(_, found)| !found.passed && found.inputs.len() > 1)
            {
                return Ok(inspection_required(state, id));
            }
        }
        let inspected = same.as_ref().and_then(|(id, _)| {
            self.inspection(state, id)
                .filter(|evidence| evidence.inputs.first() == Some(&geom_digest))
        });
        let mut voided = Voided::default();
        let (rev_digest, rev_content) = match same {
            Some(same) => same,
            None => {
                voided = voided_by_a_revision(state, Some((tenant, shop)), &part, now_ms)?;
                let content = RevisionContent {
                    part: part.clone(),
                    parent: latest.cloned(),
                    artifacts: BTreeMap::from([("geometry".to_owned(), geom_digest.clone())]),
                    material: Some(material.clone()),
                    quantity: Some(quantity),
                    units: declared_unit
                        .map(|unit| ("geometry".to_owned(), unit))
                        .into_iter()
                        .collect(),
                };
                let revision = content.id()?;
                plan.kinds.push(EventKind::RevisionCreated {
                    revision: revision.clone(),
                    content: content.clone(),
                });
                (revision, content)
            }
        };

        // Geometry inspection evidence. One already recorded for this file
        // stands: it may hold a cross-check this one does not make.
        let inspect_evidence = match inspected {
            Some(recorded) => recorded.clone(),
            None => {
                let mut findings = primary.findings.clone();
                findings.push(
                    "Measured by one method only; inspect again with a cross_check file before relying on the numbers."
                        .to_owned(),
                );
                let report = plan.add_artifact(
                    state,
                    serde_json::to_vec_pretty(&InspectionReport {
                        primary: primary.clone(),
                        second: None,
                        differences: Vec::new(),
                        relative_tolerance: CROSS_CHECK_RELATIVE,
                        absolute_tolerance_mm: CROSS_CHECK_ABSOLUTE_MM,
                    })?,
                    "application/json",
                    "geometry-inspection.json",
                );
                let evidence = EvidenceContent {
                    revision: rev_digest.clone(),
                    check: INSPECT_CHECK.to_owned(),
                    worker: worker.name().to_owned(),
                    worker_version: worker.version().to_owned(),
                    inputs: vec![geom_digest.clone()],
                    report,
                    passed: true,
                    findings,
                    features: primary.features.iter().map(|f| f.id.clone()).collect(),
                    unchecked: Vec::new(),
                };
                plan.kinds.push(EventKind::EvidenceRecorded {
                    evidence: evidence.id()?,
                    content: evidence.clone(),
                });
                evidence
            }
        };
        let inspect_evidence_id = inspect_evidence.id()?;

        // The part's requirements, checked on this revision in the same commit.
        let mut requirement_assumptions = vec![STANDARD_TOLERANCES.to_owned()];
        if state.requirements_of(&part).next().is_some() {
            let check = requirement_check::check(
                state,
                &rev_digest,
                &rev_content,
                &inspect_evidence,
                &primary,
            )?;
            if let Some(refusal) = requirements_refusal(&check) {
                return Ok(refusal);
            }
            if state.latest_check(&rev_digest, REQUIREMENTS_CHECK) != Some(&check.evidence) {
                check.record(state, &mut plan)?;
            }
            requirement_assumptions = not_priced(&check);
        }

        // DFM evidence.
        let dfm_assumptions = dfm_assumptions(Some(book.stock_allowance_mm_per_side), &profiles);
        let dfm_report = DfmReport {
            revision: rev_digest.clone(),
            inspection: inspect_evidence_id,
            shop: tenant.clone(),
            price_book: Some(price_book_digest.clone()),
            profiles: dfm_profiles,
            assumptions: dfm_assumptions.clone(),
        };
        let dfm_findings: Vec<String> = dfm_report
            .profiles
            .iter()
            .flat_map(|(name, check)| {
                check
                    .findings
                    .iter()
                    .map(move |f| format!("{name}: {}", f.reason))
            })
            .collect();
        let dfm_report_digest = plan.add_artifact(
            state,
            canonical::to_bytes(&dfm_report)?,
            "application/json",
            "dfm-check.json",
        );
        let dfm_evidence = EvidenceContent {
            revision: rev_digest.clone(),
            check: DFM_CHECK.to_owned(),
            worker: "harness-core".to_owned(),
            worker_version: WORKER_VERSION.to_owned(),
            inputs: vec![inspect_evidence.report.clone()],
            report: dfm_report_digest,
            passed: true,
            findings: dfm_findings,
            features: shape.holes.iter().map(|f| f.id.clone()).collect(),
            unchecked: Vec::new(),
        };
        let dfm_evidence_id = dfm_evidence.id()?;
        if state.latest_check(&rev_digest, DFM_CHECK) != Some(&dfm_evidence) {
            plan.kinds.push(EventKind::EvidenceRecorded {
                evidence: dfm_evidence_id.clone(),
                content: dfm_evidence,
            });
        }

        // Quote record.
        let validity_ms = u64::from(book.validity_days)
            .checked_mul(DAY_MS)
            .ok_or_else(|| Error::invalid("price book", "validity_days overflowed"))?;
        let expires_at_ms = now_ms
            .checked_add(validity_ms)
            .ok_or_else(|| Error::invalid("quote", "expiry timestamp overflowed"))?;
        let mut quote_assumptions = dfm_assumptions;
        quote_assumptions.extend(requirement_assumptions);
        quote_assumptions.extend([
            format!("{}.", priced_from(&material, &book)),
            "Material and machining are rounded to cents per part. Setup, material and machining are the only charged lines; GST is rounded on the job total."
                .to_owned(),
        ]);
        if book.physics_pricing.is_some() {
            quote_assumptions.push(
                "Physics cycle-time model active: includes surface finishing over B-rep area, axial drilling feed and tool-change overhead."
                    .to_owned(),
            );
        }
        if let Some(lt) = &lead_time {
            quote_assumptions.push(format!(
                "Lead time ({} tier): {} working day(s) from confirmation, including {} handling, {} material, {} production (live queue + job machining), {} buffer; {}.",
                lt.service_tier.as_str(),
                lt.total_business_days,
                lt.handling_business_days,
                lt.material_lead_days,
                lt.production_business_days,
                lt.queue_buffer_business_days,
                book.lead_time.as_ref().map(LeadTimeSchedule::calendar).unwrap_or_default(),
            ));
        }
        let quote_content = QuoteContent {
            revision: rev_digest.clone(),
            shop: tenant.clone(),
            profile_name,
            profile: profile_digest,
            price_book: price_book_digest.clone(),
            dfm_evidence: dfm_evidence_id.clone(),
            created_at_ms: now_ms,
            expires_at_ms,
            assumptions: quote_assumptions,
            open_questions: Vec::new(),
            price: price_breakdown,
            lead_time,
            requirements: Some(state.requirements_digest(&part)?),
        };
        let quote_id = quote_content.id()?;
        if !state.quotes.contains_key(&quote_id) {
            plan.kinds.push(EventKind::QuoteRecorded {
                quote: quote_id.clone(),
                content: Box::new(quote_content.clone()),
            });
        }
        let mandate_eval = state.orders.evaluate_mandate(
            &MandateAsk {
                actor: &context.actor,
                total: quote_content.price.total,
                quantity,
                material: &material,
                evidence_level: EvidenceLevel::FinishedPartOnly,
                order: None,
            },
            now_ms,
        );
        let mut result = quote_result(&quote_id, &quote_content, &Standing::valid())?
            .meta("part", part.as_str())
            .meta("revision", rev_digest.as_str())
            .meta("geometry_artifact", geom_digest.as_str())
            .meta("dfm_evidence", dfm_evidence_id.as_str())
            .meta("mandate_evaluation", serde_json::to_value(&mandate_eval)?)
            .meta("idempotent_replay", false);
        result.next_actions.clear();
        result = result.next(
            "Call order.intent with this quote digest and a unique idempotency key to place your order.",
        );
        if !voided.quotes.is_empty() {
            result.findings.push(voided.text(&part));
            result = result
                .meta("voided_quotes", serde_json::to_value(&voided.quotes)?)
                .meta("stopped_orders", serde_json::to_value(&voided.orders)?);
        }
        plan.result = result.clone();
        Ok(plan.event(EventKind::QuoteSubmissionRecorded {
            key: idempotency_key,
            request,
            quote: quote_id,
            result: Box::new(result),
        }))
    }

    /// What the shop would promise if this quote were confirmed now: its
    /// working days, from now, behind today's backlog. None when the price
    /// book declares no lead times.
    pub(super) fn lead_time_now(
        &self,
        state: &TenantState,
        shop: ShopRef<'_>,
        quote: &QuoteContent,
        now_ms: u64,
    ) -> Result<Option<LeadTimeEstimate>> {
        let Some((tenant, shop)) = shop else {
            return Ok(None);
        };
        let Some(schedule) = self.price_book(tenant, &quote.price_book)?.lead_time else {
            return Ok(None);
        };
        let material = requested_revision(state, &quote.revision)?
            .material
            .as_deref()
            .ok_or_else(|| Error::invalid("revision", "it does not declare a material"))?;
        estimate_lead_time(
            &schedule,
            material,
            shop.orders.queue_ahead(&quote.profile_name),
            quote.price.machining_micro_minutes_per_part,
            quote.price.quantity,
            quote
                .lead_time
                .as_ref()
                .map_or(ServiceTier::Standard, |quoted| quoted.service_tier),
            now_ms,
        )
        .map(Some)
    }

    pub(super) fn plan_get_quote(
        &self,
        state: &TenantState,
        shop: ShopRef<'_>,
        quote: &Digest,
        now_ms: u64,
    ) -> Result<Plan> {
        let content = find_quote(state, quote)?;
        let standing = quote_standing(state, shop, content, now_ms)?;
        let mut result = quote_result(quote, content, &standing)?;
        let ordered = state.orders.order_of_quote(quote, None);
        if let Some(order) = ordered {
            result = result.meta("order", order.order.as_str());
        }
        // A quote is ordered once, so order.intent refuses this one now.
        if let Some(placed) = ordered.filter(|order| order.confirmation.is_some()) {
            result.findings.push(format!(
                "This quote is already ordered: order {} is {}.",
                placed.order,
                placed.status.as_str()
            ));
            result.next_actions = vec![
                "Run order.get to follow that order. To buy the same parts again on purpose, send order.intent with repeat: true and a new idempotency key."
                    .to_owned(),
            ];
            return Ok(Plan::new(result.meta("orderable", false)));
        }
        let mut orderable = standing.is_valid();
        if let Some(waiting) = ordered.filter(|_| orderable) {
            result.next_actions = vec![format!(
                "Order {} of this quote waits to be confirmed: run order.confirm, or order.cancel to order it another way.",
                waiting.order
            )];
        }
        if let Some(now) = orderable
            .then(|| self.lead_time_now(state, shop, content, now_ms))
            .transpose()?
            .flatten()
        {
            if let Some(slipped) = slipped(content, &now) {
                orderable = false;
                result.findings.push(slipped);
                result.next_actions =
                    vec!["Request a fresh quote; this one cannot be ordered.".to_owned()];
            }
            result = result.meta("current_lead_time", serde_json::to_value(now)?);
        }
        Ok(Plan::new(result.meta("orderable", orderable)))
    }

    pub(super) fn plan_compare_quotes(
        &self,
        state: &TenantState,
        shop: ShopRef<'_>,
        a: &Digest,
        b: &Digest,
        now_ms: u64,
    ) -> Result<Plan> {
        let from = find_quote(state, a)?;
        let to = find_quote(state, b)?;
        Ok(Plan::new(ToolResult::success("Compared both quotes: the deltas show B minus A.")
            .meta("currency", "NZD")
            .meta("a", json!({ "quote": a, "status": quote_standing(state, shop, from, now_ms)?.status, "price": from.price }))
            .meta("b", json!({ "quote": b, "status": quote_standing(state, shop, to, now_ms)?.status, "price": to.price }))
            .meta("deltas", serde_json::to_value(from.price.compare(&to.price)?)?)
            .meta("quantity_delta", i64::from(to.price.quantity) - i64::from(from.price.quantity))))
    }

    pub(super) fn plan_options(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        revision: Digest,
    ) -> Result<Plan> {
        let Some((tenant, shop)) = shop else {
            return Ok(shop_required());
        };
        if shop.machine_profiles.is_empty() {
            return Ok(profile_required());
        }
        let content = requested_revision(state, &revision)?;
        let Some(inspection) = self.inspection(state, &revision) else {
            return Ok(inspection_required(state, &revision));
        };
        let Some((dfm, report)) = self.current_dfm(context, state, tenant, shop, inspection)?
        else {
            return Ok(dfm_required());
        };
        let evidence = dfm.id()?;
        if report.profiles.values().all(|p| p.findings.is_empty()) {
            return Ok(Plan::new(
                ToolResult::success("No blocking DFM findings to address.")
                    .meta("evidence", evidence.as_str())
                    .meta("options", json!([])),
            ));
        }
        let Some(book) = &shop.price_book else {
            return Ok(price_book_required());
        };
        let profiles = self.profiles(tenant, shop)?;
        let book = self.price_book(tenant, book)?;
        let shape = self.inspected_shape(context, inspection)?;
        let options = Options {
            book: &book,
            profiles: &profiles,
            shape: &shape,
            material: content.material.as_deref(),
            quantity: content.quantity,
        };
        let proposed = options.propose(&report);
        Ok(Plan::new(ToolResult::success(format!("Proposed {} change(s) for the DFM findings; no revision was changed.", proposed.len()))
            .meta("evidence", evidence.as_str())
            .meta("options", serde_json::to_value(proposed)?)
            .meta("assumptions", json!([
                "Estimates use the revision quantity. Where no profile passes, pricing is hypothetical, not a quote.",
                "Hole changes adjust only cylindrical volume, not the bounding box. Re-inspect the revised design.",
            ]))
            .next("Check that the changes meet the requirements, create a new revision, and run the checks before requesting a quote.")))
    }
}

fn find_quote<'a>(state: &'a TenantState, quote: &Digest) -> Result<&'a QuoteContent> {
    state
        .quotes
        .get(quote)
        .ok_or_else(|| Error::not_found("quote", quote))
}

/// Why a quote no longer matches what the shop declares, if it does not.
fn shop_change(shop: ShopRef<'_>, quote: &QuoteContent) -> Option<&'static str> {
    let Some((_, shop)) = shop.filter(|(tenant, _)| *tenant == &quote.shop) else {
        return Some("it was given by another shop");
    };
    if shop.price_book.as_ref() != Some(&quote.price_book) {
        Some("the shop has declared a new price book since")
    } else if shop.machine_profiles.get(&quote.profile_name) != Some(&quote.profile) {
        Some("the shop has changed the machine it was priced on since")
    } else {
        None
    }
}

/// Whether the inspection a quote's price was worked out from still stands. A
/// cross-check made since may have shown that the file is not the part.
fn inspection_change(state: &TenantState, quote: &QuoteContent) -> Option<&'static str> {
    state
        .passed_inspection(&quote.revision)
        .is_err()
        .then_some("the part has no geometry inspection that passes now")
}

/// Whether the part's requirements and questions are as they were when it
/// was priced. A quote from before they were recorded in it needed every
/// requirement confirmed and no question open, so one that is not is new.
fn requirements_change(
    state: &TenantState,
    part: &PartId,
    quote: &QuoteContent,
) -> Result<Option<&'static str>> {
    let changed = match &quote.requirements {
        Some(priced) => priced != &state.requirements_digest(part)?,
        None => {
            state.open_questions(part).next().is_some()
                || state
                    .requirements_of(part)
                    .any(|(_, record)| record.confirmed_by.is_none())
        }
    };
    Ok(changed.then_some("the part's requirements or questions have changed since"))
}

/// Whether a quote counts for a product line that pins its exact part
/// revision: as [`quote_standing`] "valid", except that a newer revision of
/// the part does not void it.
pub(super) fn quote_usable_for_product(
    state: &TenantState,
    shop: ShopRef<'_>,
    quote: &QuoteContent,
    now: u64,
) -> Result<bool> {
    let revision = requested_revision(state, &quote.revision)?;
    Ok(shop_change(shop, quote).is_none()
        && inspection_change(state, quote).is_none()
        && requirements_change(state, &revision.part, quote)?.is_none()
        && now < quote.expires_at_ms)
}

/// Whether a quote can still be ordered, and why not.
pub(super) struct Standing {
    /// "valid", "expired" or "void".
    pub status: &'static str,
    /// Why, unless it is valid.
    pub reason: Option<&'static str>,
}

impl Standing {
    fn valid() -> Self {
        Self {
            status: "valid",
            reason: None,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.status == "valid"
    }

    /// "void: the shop has ... since", for a refusal.
    pub fn text(&self) -> String {
        match self.reason {
            Some(reason) => format!("{}: {reason}", self.status),
            None => self.status.to_owned(),
        }
    }
}

/// What a new revision of a part puts an end to.
#[derive(Default)]
struct Voided {
    quotes: Vec<Digest>,
    /// Orders not yet confirmed on one of those quotes.
    orders: Vec<Digest>,
}

impl Voided {
    fn text(&self, part: &PartId) -> String {
        let list = |ids: &[Digest], what| {
            let ids: Vec<_> = ids.iter().map(Digest::to_string).collect();
            super::bounded_list(&ids, ", ", what)
        };
        let mut text = format!(
            "This is a new revision of part {part}, so it voids quote(s) given before it: {}.",
            list(&self.quotes, "quote(s)")
        );
        if !self.orders.is_empty() {
            text.push_str(&format!(
                " Order(s) waiting to be confirmed on them can no longer be: {}. Record a new order.intent on this quote if it is still wanted.",
                list(&self.orders, "order(s)")
            ));
        }
        text
    }
}

fn voided_by_a_revision(
    state: &TenantState,
    shop: ShopRef<'_>,
    part: &PartId,
    now: u64,
) -> Result<Voided> {
    let mut voided = Voided::default();
    for (id, quote) in &state.quotes {
        let of_part = state
            .revisions
            .get(&quote.revision)
            .is_some_and(|revision| &revision.part == part);
        if of_part && quote_standing(state, shop, quote, now)?.is_valid() {
            voided.quotes.push(id.clone());
        }
    }
    voided.orders = state
        .orders
        .orders
        .values()
        .filter(|order| {
            order.status == OrderStatus::IntentRecorded
                && voided.quotes.contains(&order.content.quote)
        })
        .map(|order| order.order.clone())
        .collect();
    Ok(voided)
}

pub(super) fn quote_standing(
    state: &TenantState,
    shop: ShopRef<'_>,
    quote: &QuoteContent,
    now: u64,
) -> Result<Standing> {
    let revision = requested_revision(state, &quote.revision)?;
    let void = if !current_revision(state, &quote.revision, revision) {
        Some("the part has a newer revision")
    } else if let Some(reason) = shop_change(shop, quote) {
        Some(reason)
    } else if let Some(reason) = inspection_change(state, quote) {
        Some(reason)
    } else {
        requirements_change(state, &revision.part, quote)?
    };
    Ok(if let Some(reason) = void {
        Standing {
            status: "void",
            reason: Some(reason),
        }
    } else if now >= quote.expires_at_ms {
        Standing {
            status: "expired",
            reason: Some("its validity period is over"),
        }
    } else {
        Standing::valid()
    })
}

/// Why the shop can no longer keep the quoted working days, if it cannot. The
/// quote promises a number of working days from the day it is confirmed, so
/// time passing does not change it; work confirmed ahead of it does.
pub(super) fn slipped(quote: &QuoteContent, now: &LeadTimeEstimate) -> Option<String> {
    let quoted = quote.lead_time.as_ref()?.total_business_days;
    (now.total_business_days > quoted).then(|| {
        format!(
            "The shop's backlog has grown: this job now needs {} working days from confirmation, and {quoted} were quoted.",
            now.total_business_days
        )
    })
}

fn quote_result(quote: &Digest, content: &QuoteContent, standing: &Standing) -> Result<ToolResult> {
    let status = standing.status;
    let total = content.price.total;
    let lead_suffix = content.lead_time.as_ref().map_or_else(String::new, |lt| {
        format!(
            " Lead time ({}): {} working day(s) from confirmation.",
            lt.service_tier.as_str(),
            lt.total_business_days
        )
    });
    let mut result = ToolResult::success(format!(
        "Quote {quote} is {status}: {} NZD cents ex GST, {} cents GST, {} cents incl GST.{lead_suffix}",
        total.ex_gst_cents, total.gst_cents, total.incl_gst_cents,
    ))
    .meta("quote", quote.as_str())
    .meta("status", status)
    .meta("record", serde_json::to_value(content)?);
    if let Some(reason) = standing.reason {
        result
            .findings
            .push(format!("This quote is {status}: {reason}."));
        result = result.meta("reason", reason).next(
            "Request a fresh quote for the part's latest revision; this one cannot be ordered.",
        );
    } else {
        result = result.next(
            "Run order.intent with a unique idempotency key to accept this quote, or compare_quotes to compare alternatives.",
        );
    }
    Ok(result)
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Change<'a> {
    Hole {
        diameter_mm: f64,
        depth_mm: f64,
    },
    Material {
        material: &'a str,
    },
    Profile {
        profile: &'a str,
    },
    MoreTravel {
        min_travel_mm: [f64; 3],
    },
    /// Turns the model by 90 degrees about each axis, in order.
    Turn {
        about: &'a [&'a str],
    },
    Scale {
        factor: f64,
        bbox_mm: [f64; 3],
    },
    Tool {
        max_diameter_mm: f64,
        min_reach_mm: f64,
    },
    ThickenSection {
        min_thickness_mm: f64,
    },
    /// The smallest radius a declared tool can leave there; none when no tool
    /// can come in along the corner at all.
    RoundCorner {
        min_radius_mm: Option<f64>,
    },
}

#[derive(Serialize)]
struct OptionEstimate<'a> {
    profile: &'a str,
    finding: &'a DfmFinding,
    change: Change<'a>,
    reason: String,
    remaining_findings: Vec<DfmFinding>,
    before: Option<PriceBreakdown>,
    after: Option<PriceBreakdown>,
    before_profile: Option<String>,
    after_profile: Option<String>,
    deltas: Option<PriceDelta>,
    estimate_limits: Vec<String>,
}

struct Options<'a> {
    book: &'a PriceBook,
    profiles: &'a Profiles,
    shape: &'a PartShape,
    material: Option<&'a str>,
    quantity: Option<u32>,
}

impl Options<'_> {
    fn estimate(
        &self,
        profile: &str,
        shape: &PartShape,
        material: Option<&str>,
    ) -> Result<PriceBreakdown> {
        let qty = self
            .quantity
            .ok_or_else(|| Error::invalid("estimate", "declare a quantity on the revision"))?;
        let material = material
            .ok_or_else(|| Error::invalid("estimate", "declare a material on the revision"))?;
        price(shape, material, profile, self.book, qty)
    }

    fn estimate_candidate(
        &self,
        profile: &MachineProfile,
        shape: &PartShape,
        material: Option<&str>,
        allowance: f64,
        excluded: &mut Vec<String>,
    ) -> Result<(String, PriceBreakdown)> {
        let mut best: Option<(String, PriceBreakdown)> = None;
        for candidate in
            self.profiles
                .values()
                .map(|p| if p.name == profile.name { profile } else { p })
        {
            if profile_check(shape, material, candidate, allowance).is_empty() {
                if !self
                    .book
                    .machine_rate_cents_per_hour
                    .contains_key(&candidate.name)
                {
                    excluded.push(format!(
                        "Excluded capable profile {}: no hourly rate is declared.",
                        candidate.name
                    ));
                    continue;
                }
                let price = self.estimate(&candidate.name, shape, material)?;
                if best
                    .as_ref()
                    .is_none_or(|(_, old)| price.total.ex_gst_cents < old.total.ex_gst_cents)
                {
                    best = Some((candidate.name.clone(), price));
                }
            }
        }
        match best {
            Some(best) => Ok(best),
            None if !excluded.is_empty() => Err(Error::invalid(
                "estimate",
                "no capable machine profile has a declared hourly rate",
            )),
            None => Ok((
                profile.name.clone(),
                self.estimate(&profile.name, shape, material)?,
            )),
        }
    }

    fn propose<'a>(&'a self, report: &'a DfmReport) -> Vec<OptionEstimate<'a>> {
        let mut options = Vec::new();
        let allowance = self.book.stock_allowance_mm_per_side;
        for (name, check) in &report.profiles {
            let Some(profile) = self.profiles.get(name) else {
                continue;
            };
            for finding in &check.findings {
                let mut shape = None;
                let mut material = self.material;
                let mut target = profile;
                let mut proposed_tool = None;
                let alternative = self.profiles.values().find(|candidate| {
                    candidate.name != *name
                        && profile_check(self.shape, material, candidate, allowance).is_empty()
                });
                let (change, reason) = match finding.issue {
                    DfmIssue::Material => {
                        let selected = profile
                            .materials
                            .iter()
                            .find(|m| self.book.materials.contains_key(*m))
                            .or_else(|| profile.materials.first());
                        let Some(selected) = selected else { continue };
                        material = Some(selected);
                        (
                            Change::Material { material: selected },
                            format!("Use {selected}, which this profile is declared to cut."),
                        )
                    }
                    DfmIssue::Travel { .. } if alternative.is_some() => {
                        let Some(alt) = alternative else { continue };
                        target = alt;
                        (
                            Change::Profile { profile: &alt.name },
                            format!("The original geometry fits {} as declared.", alt.name),
                        )
                    }
                    DfmIssue::Travel { .. }
                        if self
                            .shape
                            .turn_to_fit(profile.travel_mm, allowance)
                            .is_some() =>
                    {
                        let Some(turn) = self.shape.turn_to_fit(profile.travel_mm, allowance)
                        else {
                            continue;
                        };
                        shape = Some(self.shape.turned(turn));
                        (
                            Change::Turn { about: turn.about },
                            format!(
                                "Turn the model {}; the part itself does not change.",
                                turn.words()
                            ),
                        )
                    }
                    DfmIssue::Travel { .. } => {
                        let factor = profile
                            .travel_mm
                            .into_iter()
                            .zip(self.shape.bbox_mm)
                            .map(|(travel, size)| (travel - 2.0 * allowance) / size)
                            .fold(1.0, f64::min);
                        if factor <= 0.0 {
                            options.push(OptionEstimate {
                                profile: name, finding, change: Change::MoreTravel { min_travel_mm: self.shape.stock_mm(allowance) },
                                reason: "Select a profile with travel larger than the stock allowances before resizing the part.".to_owned(),
                                remaining_findings: check.findings.clone(), before: self.estimate(name, self.shape, material).ok(),
                                after: None, before_profile: None, after_profile: None, deltas: None,
                                estimate_limits: vec!["No declared replacement profile fits the stock.".to_owned()],
                            });
                            continue;
                        }
                        let bbox_mm = self.shape.bbox_mm.map(|size| size * factor);
                        let mut holes = self.shape.holes.clone();
                        for hole in &mut holes {
                            hole.length_mm *= factor;
                            hole.diameter_mm *= factor;
                            hole.axis_origin_mm =
                                hole.axis_origin_mm.map(|coordinate| coordinate * factor);
                        }
                        let mut thin_sections = self.shape.thin_sections.clone();
                        for section in &mut thin_sections {
                            section.thickness_mm *= factor;
                            section.span_mm = section.span_mm.map(|s| s * factor);
                            section.centre_mm = section.centre_mm.map(|c| c * factor);
                        }
                        let mut corners = self.shape.corners.clone();
                        for corner in &mut corners {
                            corner.radius_mm *= factor;
                            corner.depth_mm *= factor;
                            corner.origin_mm = corner.origin_mm.map(|c| c * factor);
                        }
                        shape = Some(
                            PartShape {
                                bbox_mm,
                                volume_mm3: self.shape.volume_mm3 * factor.powi(3),
                                area_mm2: self.shape.area_mm2 * factor.powi(2),
                                holes,
                                thin_sections,
                                corners,
                            }
                            .normalize_bores(),
                        );
                        (Change::Scale { factor, bbox_mm }, format!("Scale the design to {:.2}% to fit the travel with stock; verify all dimensions still meet the requirements.", 100.0 * factor))
                    }
                    DfmIssue::ThinWall | DfmIssue::ThinFloor => {
                        let min_thickness_mm = finding
                            .remediation
                            .as_ref()
                            .and_then(|r| r.limit_mm)
                            .unwrap_or(1.0);
                        options.push(OptionEstimate {
                            profile: name,
                            finding,
                            change: Change::ThickenSection { min_thickness_mm },
                            reason: finding.reason.clone(),
                            remaining_findings: vec![finding.clone()],
                            before: None,
                            after: None,
                            before_profile: None,
                            after_profile: None,
                            deltas: None,
                            estimate_limits: vec![
                                "Thickening a wall or floor changes local geometry; edit CAD using the 3D remediation coordinates and re-run part.preflight.".to_owned(),
                            ],
                        });
                        continue;
                    }
                    DfmIssue::InsideCorner => {
                        let min_radius_mm =
                            finding.remediation.as_ref().and_then(|fix| fix.limit_mm);
                        options.push(OptionEstimate {
                            profile: name,
                            finding,
                            change: Change::RoundCorner { min_radius_mm },
                            reason: finding.reason.clone(),
                            remaining_findings: vec![finding.clone()],
                            before: None,
                            after: None,
                            before_profile: None,
                            after_profile: None,
                            deltas: None,
                            estimate_limits: vec![
                                "Changing a corner changes local geometry; edit CAD using the 3D remediation coordinates and re-run part.preflight.".to_owned(),
                            ],
                        });
                        continue;
                    }
                    DfmIssue::HoleDiameter | DfmIssue::HoleReach => {
                        let Some(hole) = self
                            .shape
                            .holes
                            .iter()
                            .find(|hole| hole.id == finding.location)
                        else {
                            continue;
                        };
                        let reach = required_reach(hole, &self.shape.holes);
                        let reachable = profile
                            .tools
                            .iter()
                            .filter(|t| t.reach_mm >= reach)
                            .min_by(|a, b| a.diameter_mm.total_cmp(&b.diameter_mm));
                        let (diameter, depth) = if let Some(tool) = reachable {
                            (hole.diameter_mm.max(tool.diameter_mm), hole.length_mm)
                        } else if hole.through != Some(true) {
                            // The deepest a tool that fits can go; when none
                            // fits, the narrowest tool and its longest reach.
                            let longest = profile
                                .tools
                                .iter()
                                .filter(|t| crate::shop::fits(t.diameter_mm, hole.diameter_mm))
                                .max_by(|a, b| a.reach_mm.total_cmp(&b.reach_mm));
                            let Some(tool) = longest.or_else(|| {
                                profile.tools.iter().min_by(|a, b| {
                                    a.diameter_mm
                                        .total_cmp(&b.diameter_mm)
                                        .then_with(|| b.reach_mm.total_cmp(&a.reach_mm))
                                })
                            }) else {
                                continue;
                            };
                            (hole.diameter_mm.max(tool.diameter_mm), tool.reach_mm)
                        } else {
                            if let Some(alt) = alternative {
                                target = alt;
                            } else {
                                let mut adjusted = profile.clone();
                                adjusted.tools.push(crate::shop::CuttingTool {
                                    diameter_mm: hole.diameter_mm,
                                    reach_mm: reach,
                                });
                                proposed_tool = Some(adjusted);
                            }
                            (hole.diameter_mm, hole.length_mm)
                        };
                        if let Some(adjusted) = &proposed_tool {
                            target = adjusted;
                            (Change::Tool { max_diameter_mm: diameter, min_reach_mm: reach },
                             format!("Ask shop staff to validate a tool at most {diameter:.3} mm wide with at least {reach:.3} mm of reach. The estimate holds declared rates and times fixed."))
                        } else if let Some(alt) = alternative.filter(|_| target.name != *name) {
                            (
                                Change::Profile { profile: &alt.name },
                                format!(
                                    "{} can make this hole without changing the geometry.",
                                    alt.name
                                ),
                            )
                        } else {
                            shape = Some(self.shape.with_hole(&hole.id, diameter, depth));
                            (Change::Hole { diameter_mm: diameter, depth_mm: depth },
                             format!("Change {} to {diameter:.3} mm diameter and {depth:.3} mm depth; verify wall thickness and clearances.", hole.id))
                        }
                    }
                };
                let adjusted = shape.as_ref().unwrap_or(self.shape);
                let mut before_excluded = Vec::new();
                let mut after_excluded = Vec::new();
                let before = self.estimate_candidate(
                    profile,
                    self.shape,
                    self.material,
                    allowance,
                    &mut before_excluded,
                );
                let after = match &change {
                    Change::Profile { profile } => self
                        .estimate(profile, adjusted, material)
                        .map(|price| ((*profile).to_owned(), price)),
                    _ => self.estimate_candidate(
                        target,
                        adjusted,
                        material,
                        allowance,
                        &mut after_excluded,
                    ),
                };
                let mut estimate_limits: Vec<_> = before_excluded
                    .into_iter()
                    .map(|note| format!("Before: {note}"))
                    .chain(
                        after_excluded
                            .into_iter()
                            .map(|note| format!("After: {note}")),
                    )
                    .collect();
                let (before_profile, before) = before
                    .map(|(p, b)| (Some(p), Some(b)))
                    .unwrap_or_else(|err| {
                        estimate_limits.push(format!("Before: {err}"));
                        (None, None)
                    });
                let (after_profile, after) =
                    after
                        .map(|(p, b)| (Some(p), Some(b)))
                        .unwrap_or_else(|err| {
                            estimate_limits.push(format!("After: {err}"));
                            (None, None)
                        });
                let deltas = before
                    .as_ref()
                    .zip(after.as_ref())
                    .and_then(|(a, b)| a.compare(b).ok());
                options.push(OptionEstimate {
                    profile: name,
                    finding,
                    change,
                    reason,
                    remaining_findings: profile_check(adjusted, material, target, allowance),
                    before,
                    after,
                    before_profile,
                    after_profile,
                    deltas,
                    estimate_limits,
                });
            }
        }
        options
    }
}

#[cfg(test)]
mod option_tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::geometry::{Feature, FeatureKind, GeometryReport, Measurements};
    use crate::shop::{CuttingTool, MaterialPrice};
    use crate::LengthUnit;

    #[test]
    fn widening_a_pilot_matches_fresh_dfm_and_pricing_of_the_merged_bore() {
        let pilot = Feature {
            id: "pilot".to_owned(),
            kind: FeatureKind::Hole,
            diameter_mm: 3.0,
            length_mm: 6.0,
            through: Some(false),
            axis_origin_mm: [0.0; 3],
            axis_direction: [0.0, 0.0, 1.0],
            open_ends: None,
        };
        let counterbore = Feature {
            id: "counterbore".to_owned(),
            diameter_mm: 8.0,
            through: Some(true),
            axis_origin_mm: [0.0, 0.0, 6.0],
            ..pilot.clone()
        };
        let mut geometry = GeometryReport {
            method: "test".to_owned(),
            source_unit: LengthUnit::Millimetre,
            valid: true,
            findings: Vec::new(),
            measurements: Some(Measurements {
                volume_mm3: 4400.0,
                area_mm2: 1000.0,
                bbox_min_mm: [0.0; 3],
                bbox_max_mm: [20.0, 20.0, 12.0],
            }),
            features: vec![pilot, counterbore],
            thin_sections: Vec::new(),
            corners: Vec::new(),
        };
        let shape = PartShape::from_report(&geometry).unwrap();
        let profile = MachineProfile {
            name: "mill".to_owned(),
            travel_mm: [30.0; 3],
            materials: BTreeSet::from(["steel".to_owned()]),
            tools: vec![CuttingTool {
                diameter_mm: 8.0,
                reach_mm: 7.0,
            }],
            min_wall_thickness_mm: None,
            min_floor_thickness_mm: None,
            max_thin_aspect_ratio: None,
            setup_id: None,
        };
        let findings = profile_check(&shape, Some("steel"), &profile, 0.0);
        assert_eq!(findings.len(), 1);
        assert!(matches!(findings[0].issue, DfmIssue::HoleDiameter));
        let digest = Digest::of(b"test");
        let report = DfmReport {
            revision: digest.clone(),
            inspection: digest.clone(),
            shop: TenantId::parse("shop").unwrap(),
            price_book: None,
            profiles: BTreeMap::from([(
                "mill".to_owned(),
                ProfileCheck {
                    profile: digest,
                    capable: false,
                    findings,
                },
            )]),
            assumptions: Vec::new(),
        };
        let book = PriceBook {
            materials: BTreeMap::from([(
                "steel".to_owned(),
                MaterialPrice {
                    density_kg_m3: 7800.0,
                    price_per_kg_cents: 1000,
                    removal_rate_mm3_min: 5000.0,
                },
            )]),
            machine_rate_cents_per_hour: BTreeMap::from([("mill".to_owned(), 6000)]),
            setup_cents: 0,
            per_hole_minutes: 1.0,
            stock_allowance_mm_per_side: 0.0,
            gst_basis_points: 0,
            validity_days: 1,
            lead_time: None,
            physics_pricing: None,
        };
        let profiles = BTreeMap::from([("mill".to_owned(), profile)]);
        let options = Options {
            book: &book,
            profiles: &profiles,
            shape: &shape,
            material: Some("steel"),
            quantity: Some(1),
        };
        let proposed = options.propose(&report);
        assert_eq!(proposed.len(), 1);
        let widened = &proposed[0];
        assert!(matches!(
            widened.change,
            Change::Hole {
                diameter_mm: 8.0,
                depth_mm: 6.0
            }
        ));

        geometry.features[0].diameter_mm = 8.0;
        geometry.measurements.as_mut().unwrap().volume_mm3 -=
            std::f64::consts::PI * (16.0 - 2.25) * 6.0;
        let fresh = PartShape::from_report(&geometry).unwrap();
        let findings = profile_check(&fresh, Some("steel"), &profiles["mill"], 0.0);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].reason.contains("needs 12.000 mm of reach"));
        assert_eq!(widened.remaining_findings, findings);
        assert_eq!(
            widened.after,
            Some(price(&fresh, "steel", "mill", &book, 1).unwrap())
        );
    }

    #[test]
    fn shortening_a_high_opening_blind_pilot_keeps_the_counterbore_blocked() {
        let pilot = Feature {
            id: "pilot".to_owned(),
            kind: FeatureKind::Hole,
            diameter_mm: 3.0,
            length_mm: 6.0,
            through: Some(false),
            axis_origin_mm: [0.0; 3],
            axis_direction: [0.0, 0.0, 1.0],
            open_ends: None,
        };
        let counterbore = Feature {
            id: "counterbore".to_owned(),
            diameter_mm: 8.0,
            through: Some(true),
            axis_origin_mm: [0.0, 0.0, 6.0],
            ..pilot.clone()
        };
        let shape = PartShape {
            bbox_mm: [20.0, 20.0, 12.0],
            volume_mm3: 4400.0,
            area_mm2: 1760.0,
            holes: vec![pilot, counterbore],
            thin_sections: Vec::new(),
            corners: Vec::new(),
        };
        let material = "steel";
        let name = "mill";
        let profile = MachineProfile {
            name: name.to_owned(),
            travel_mm: [30.0; 3],
            materials: BTreeSet::from([material.to_owned()]),
            tools: vec![CuttingTool {
                diameter_mm: 3.0,
                reach_mm: 4.0,
            }],
            min_wall_thickness_mm: None,
            min_floor_thickness_mm: None,
            max_thin_aspect_ratio: None,
            setup_id: None,
        };
        let digest = Digest::of(b"test");
        let findings = profile_check(&shape, Some(material), &profile, 0.0);
        assert_eq!(findings.len(), 2);
        let report = DfmReport {
            revision: digest.clone(),
            inspection: digest.clone(),
            shop: TenantId::parse("shop").unwrap(),
            price_book: None,
            profiles: BTreeMap::from([(
                name.to_owned(),
                ProfileCheck {
                    profile: digest,
                    capable: false,
                    findings,
                },
            )]),
            assumptions: Vec::new(),
        };
        let book = PriceBook {
            materials: BTreeMap::from([(
                material.to_owned(),
                MaterialPrice {
                    density_kg_m3: 7800.0,
                    price_per_kg_cents: 1000,
                    removal_rate_mm3_min: 5000.0,
                },
            )]),
            machine_rate_cents_per_hour: BTreeMap::from([(name.to_owned(), 6000)]),
            setup_cents: 0,
            per_hole_minutes: 0.0,
            stock_allowance_mm_per_side: 0.0,
            gst_basis_points: 0,
            validity_days: 1,
            lead_time: None,
            physics_pricing: None,
        };
        let profiles = BTreeMap::from([(name.to_owned(), profile)]);
        let options = Options {
            book: &book,
            profiles: &profiles,
            shape: &shape,
            material: Some(material),
            quantity: Some(1),
        };
        let proposed = options.propose(&report);
        let shortened = proposed
            .iter()
            .find(|option| option.finding.location == "pilot")
            .unwrap();
        assert!(matches!(
            shortened.change,
            Change::Hole { depth_mm: 4.0, .. }
        ));
        assert_eq!(shortened.remaining_findings.len(), 1);
        let remaining = &shortened.remaining_findings[0];
        assert_eq!(remaining.location, "counterbore");
        assert!(matches!(remaining.issue, DfmIssue::HoleReach));
        assert!(remaining.reason.contains("needs 6.000 mm of reach"));
    }
}
