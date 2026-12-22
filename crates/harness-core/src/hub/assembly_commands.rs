//! Assembly checks and STEP assembly import. A worker reports geometry
//! facts; the hub decides from them and records the result.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::{Context, Hub, Plan, STEP_MEDIA_TYPE};
use crate::assembly::{
    length_mm, mass_mg, pitch_mm, thread_mm, unknown_unit, AssemblyCheckContent, AssemblyCommand,
    AssemblyEvent, AssemblyFacts, AssemblyWorker, CheckResult, Hole, InterfaceContent, PlacedPart,
    Placement, Uncertain, ASSEMBLY_RULES, AXIS_TOLERANCE, OVERLAP_TOLERANCE_MM3,
};
use crate::canonical;
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::gate::ChangeRequest;
use crate::ids::{Digest, PartId, ProductId, TenantId};
use crate::joint::{bores, joints, Bore, Joint, Screw, Verdict};
use crate::product::{
    Decimal, Designator, Item, Line, ProductEvent, ProductRevisionContent, Quantity, Route, Unit,
    MAX_LINES,
};
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::sourcing::{AttrValue, CatalogueItem};
use crate::state::{TenantState, MAX_FIELD_LEN};
use crate::verification::Outcome;

fn result(check: impl Into<String>, outcome: Outcome, finding: impl Into<String>) -> CheckResult {
    CheckResult {
        check: check.into(),
        outcome,
        finding: finding.into(),
        because: None,
    }
}

/// An uncertain check with the reasons it records.
fn uncertain(check: &str, finding: String, because: Uncertain) -> CheckResult {
    CheckResult {
        because: Some(because),
        ..result(check, Outcome::Uncertain, finding)
    }
}

/// One interface whose two sides are placed parts, with the joints it stands for.
struct Met<'a> {
    interface: &'a InterfaceContent,
    /// The screws of its fastener: how many the line holds and what they
    /// are, or why they are not known.
    screws: Option<std::result::Result<(u64, Screw), String>>,
    /// Every pair of holes in line between the two parts.
    all: Vec<Joint<'a>>,
    /// Which of them are this interface's, when as many are as it declares.
    own: Option<Vec<usize>>,
}

impl Met<'_> {
    fn joints(&self) -> impl Iterator<Item = &Joint<'_>> {
        self.own
            .iter()
            .flatten()
            .filter_map(|index| self.all.get(*index))
    }

    fn thread(&self) -> Option<f64> {
        match &self.screws {
            Some(Ok((_, screw))) => Some(screw.thread_mm),
            _ => None,
        }
    }

    fn pattern(&self) -> CheckResult {
        let InterfaceContent { a, b, holes, .. } = self.interface;
        let all = self.all.len();
        let finding = match (&self.own, self.thread()) {
            (Some(own), Some(thread)) if own.len() < all => format!(
                "{} pair(s) of holes that take an M{thread} screw are in line between {a} and {b}; the interface declares {holes}. {} other pair(s) in line are not part of it.",
                own.len(),
                all - own.len()
            ),
            (Some(own), None) if own.len() < all => format!(
                "{} pair(s) of holes are in line between {a} and {b} beside those of their screwed interfaces; the interface declares {holes}.",
                own.len()
            ),
            (None, Some(thread)) if all > *holes as usize => format!(
                "{all} pair(s) of holes are in line between {a} and {b}, {} of which take an M{thread} screw; the interface declares {holes}.",
                self.all.iter().filter(|joint| joint.takes(thread)).count()
            ),
            _ => format!("{all} pair(s) of holes are in line between {a} and {b}; the interface declares {holes}."),
        };
        result(
            format!("interface:{}", self.interface.name),
            Outcome::of(self.own.is_some()),
            finding,
        )
    }
}

/// Whether a catalogue item says its head is countersunk: in its name, its
/// class, its standard or its `head` attribute.
fn is_countersunk(item: &CatalogueItem) -> bool {
    let head = match item.attributes.get("head") {
        Some(AttrValue::Text { text }) => text.as_str(),
        _ => "",
    };
    let standard = item.standard.as_deref().unwrap_or_default();
    let words = format!("{} {} {standard} {head}", item.name, item.class).to_lowercase();
    ["countersunk", "flat head", "csk", "10642", "7991"]
        .iter()
        .any(|word| words.contains(word))
}

/// A part id made from any name: lowercase letters, digits and dashes.
fn part_id(name: &str, taken: &BTreeSet<PartId>) -> Result<PartId> {
    let mut base = crate::ids::slug(name, 56);
    if base.is_empty() {
        base = "part".to_owned();
    }
    let mut candidate = PartId::parse(&base)?;
    let mut number = 2;
    while taken.contains(&candidate) {
        candidate = PartId::parse(&format!("{base}-{number}"))?;
        number += 1;
    }
    Ok(candidate)
}

impl Hub {
    fn assembly_worker(&self) -> Result<&dyn AssemblyWorker> {
        super::note_worker_call();
        self.assembly.as_deref().ok_or_else(|| {
            Error::invalid(
                "hub",
                "it has no assembly worker, so it cannot read exact geometry; configure one",
            )
        })
    }

    pub(super) fn plan_assembly(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        command: AssemblyCommand,
        now_ms: u64,
    ) -> Result<Plan> {
        let event = |record| EventKind::Product {
            record: ProductEvent::Assembly { record },
        };
        match command {
            AssemblyCommand::DefineInterface { content } => {
                let result = ToolResult::success(format!(
                    "Defined interface {} of product {}: {} pair(s) of holes between {} and {}.",
                    content.name, content.product, content.holes, content.a, content.b
                ))
                .next("Run assembly.check on a product revision to check both sides against it.");
                Ok(Plan::new(result).event(event(AssemblyEvent::InterfaceDefined { content })))
            }
            AssemblyCommand::Show { revision } => {
                let product = state.products.revision(&revision)?.product.clone();
                let record = state.products.assembly.latest(&revision).ok_or_else(|| {
                    Error::invalid(
                        "assembly check",
                        format!(
                            "none is recorded for product revision {revision}; run assembly.check"
                        ),
                    )
                })?;
                // As the prototype gate judges it.
                let outdated = state.products.assembly.out_of_date(&revision, &product);
                let mut result = ToolResult::success(format!(
                    "The latest assembly check of product revision {revision} ran {} check(s).",
                    record.content.checks.len()
                ))
                .meta("record", serde_json::to_value(record)?)
                .meta("current", outdated.is_none());
                if let Some(why) = outdated {
                    result.findings.push(format!(
                        "This check is out of date: {why}. Run assembly.check again."
                    ));
                }
                Ok(Plan::new(result))
            }
            AssemblyCommand::Check { revision } => {
                let (content, facts) = self.check_assembly(context, state, shop, &revision)?;
                let mut plan = Plan::new(ToolResult::success(""));
                // `add_artifact` returns the digest of the bytes, which the content already names.
                let stored =
                    plan.add_artifact(state, facts, "application/json", "assembly-facts.json");
                let passed = content
                    .checks
                    .iter()
                    .all(|check| check.outcome == Outcome::Passed);
                let mut result = ToolResult::success(format!(
                    "Ran {} assembly check(s) on product revision {revision}: {}.",
                    content.checks.len(),
                    if passed {
                        "all passed"
                    } else {
                        "not all passed"
                    }
                ))
                .artifact(stored)
                .meta("product_revision", revision.as_str())
                .meta("passed", passed)
                .meta("checks", json!(content.checks))
                .meta(
                    "mass_g",
                    json!(content.mass_mg.map(|mg| mg as f64 / 1000.0)),
                )
                .meta("worker", json!(content.worker));
                let left_out = Self::interfaces_left_out(state, &revision)?;
                if !left_out.is_empty() {
                    result.findings.push(format!(
                        "Interfaces left out, since this revision does not hold both their lines: {}.",
                        super::bounded_list(&left_out, "; ", "interface(s)")
                    ));
                }
                result = result.meta("interfaces_left_out", json!(left_out));
                for check in content
                    .checks
                    .iter()
                    .filter(|check| check.outcome != Outcome::Passed)
                {
                    result
                        .findings
                        .push(format!("{}: {}", check.check, check.finding));
                }
                plan.result = result;
                Ok(plan.event(event(AssemblyEvent::Checked { content })))
            }
            AssemblyCommand::ImportStep {
                product,
                step,
                change,
            } => {
                let env = self.product_env(context, state, shop, true, now_ms)?;
                self.plan_assembly_import(state, &env, product, step.0, change)
            }
        }
    }

    /// Runs the worker and judges its facts. Returns the result, which names
    /// the facts by digest, and the facts as bytes to store.
    fn check_assembly(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        revision: &Digest,
    ) -> Result<(AssemblyCheckContent, Vec<u8>)> {
        let content = state.products.revision(revision)?;
        let worker = self.assembly_worker()?;
        let lines = &content.lines;

        let mut files: Vec<Vec<u8>> = Vec::new();
        let mut part_of_line: BTreeMap<usize, usize> = BTreeMap::new();
        let mut cannot = Vec::new();
        // The same lines by designator, for the record.
        let mut because = Uncertain::default();
        // Every part revision a design submission made.
        let submitted: BTreeSet<&Digest> = state
            .products
            .designs
            .submissions
            .values()
            .flat_map(|record| record.content.outputs.values())
            .map(|output| &output.revision)
            .collect();
        for (index, line) in lines.iter().enumerate() {
            match &line.item {
                Item::PartRevision(part_revision) => {
                    // Exact when the hub made the revision from STEP (a design
                    // submission or an import), whatever media type the bytes
                    // were first stored under; otherwise when its geometry is
                    // stored as STEP.
                    let revision = state.revisions.get(part_revision);
                    let made_by_hub = revision
                        .is_some_and(|revision| revision.artifacts.contains_key("assembly_source"))
                        || submitted.contains(part_revision);
                    let geometry = revision
                        .and_then(|revision| revision.artifacts.get("geometry"))
                        .filter(|digest| {
                            made_by_hub
                                || state.artifacts.get(*digest).is_some_and(|info| {
                                    info.media_type.to_lowercase().contains("step")
                                })
                        });
                    let Some(geometry) = geometry else {
                        because.not_exact.push(line.designator.clone());
                        continue;
                    };
                    part_of_line.insert(index, files.len());
                    files.push(self.artifacts.get(&context.tenant, geometry)?);
                    if line.placements.is_empty() {
                        because.not_placed.push(line.designator.clone());
                    }
                }
                Item::ProductRevision(_) => {
                    cannot.push(format!("{} (a sub-assembly, not opened)", line.designator));
                    because.cannot_open.push(line.designator.clone());
                }
                Item::Catalogue(_) => {
                    cannot.push(format!(
                        "{} (a catalogue item, with no geometry)",
                        line.designator
                    ));
                    because.cannot_open.push(line.designator.clone());
                }
                Item::External(_) => {
                    cannot.push(format!("{} (an external file, not read)", line.designator));
                    because.cannot_open.push(line.designator.clone());
                }
            }
        }
        let parts: Vec<PlacedPart<'_>> = part_of_line
            .iter()
            .map(|(line, part)| PlacedPart {
                step: &files[*part],
                placements: lines[*line]
                    .placements
                    .iter()
                    .map(Placement::matrix)
                    .collect(),
            })
            .collect();
        let mut facts = worker.facts(&parts)?;
        Self::check_facts_shape(&facts, &parts)?;
        // The facts are stored as the worker reported them.
        let bytes = canonical::to_bytes(&facts)?;
        Self::unit_axes(&mut facts);

        let line_of_part: BTreeMap<usize, usize> = part_of_line
            .iter()
            .map(|(line, part)| (*part, *line))
            .collect();
        let label = |instance: usize| -> String {
            let found = &facts.instances[instance];
            let line = line_of_part
                .get(&found.part)
                .map_or("?".to_owned(), |line| lines[*line].designator.to_string());
            format!("{line}#{}", found.placement + 1)
        };
        // Lines the checks could not see, each group led by its reason.
        let mut unchecked = Vec::new();
        let names =
            |lines: &[Designator]| lines.iter().map(ToString::to_string).collect::<Vec<_>>();
        for (what, names) in [
            ("not placed", names(&because.not_placed)),
            ("not exact geometry", names(&because.not_exact)),
            ("the hub cannot check this line", cannot),
        ] {
            if !names.is_empty() {
                unchecked.push(format!(
                    "{what}: {}",
                    super::bounded_list(&names, ", ", "line(s)")
                ));
            }
        }
        if facts.instances.is_empty() {
            unchecked.push("nothing was placed, so nothing was checked".to_owned());
            because.nothing_placed = true;
        }
        let mut checks = Vec::new();

        // Completeness: every line sits somewhere, as exact geometry.
        checks.push(if unchecked.is_empty() {
            result(
                "completeness",
                Outcome::Passed,
                format!(
                    "All {} part line(s) are placed: {} instance(s).",
                    parts.len(),
                    facts.instances.len()
                ),
            )
        } else {
            uncertain(
                "completeness",
                format!("Not checked: {}.", unchecked.join("; ")),
                because.clone(),
            )
        });

        // Interference: no two placed items share volume.
        let invalid: Vec<String> = facts
            .parts
            .iter()
            .enumerate()
            .filter(|(_, part)| !part.valid)
            .filter_map(|(part, _)| {
                line_of_part
                    .get(&part)
                    .map(|line| lines[*line].designator.to_string())
            })
            .collect();
        let clashes: Vec<String> = facts
            .overlaps
            .iter()
            .filter(|overlap| overlap.volume_mm3 > OVERLAP_TOLERANCE_MM3)
            .map(|overlap| {
                format!(
                    "{} and {} share {:.3} mm3",
                    label(overlap.a),
                    label(overlap.b),
                    overlap.volume_mm3
                )
            })
            .collect();
        checks.push(if !invalid.is_empty() {
            result(
                "interference",
                Outcome::Failed,
                format!(
                    "Not valid solids: {}.",
                    super::bounded_list(&invalid, ", ", "line(s)")
                ),
            )
        } else if !clashes.is_empty() {
            result(
                "interference",
                Outcome::Failed,
                format!("{}.", super::bounded_list(&clashes, "; ", "pair(s)")),
            )
        } else if !unchecked.is_empty() {
            uncertain(
                "interference",
                format!(
                    "No clash among the placed items, but not checked: {}.",
                    unchecked.join("; ")
                ),
                because,
            )
        } else {
            result(
                "interference",
                Outcome::Passed,
                "No two placed items share volume.",
            )
        });

        // Interfaces, and the screwed joint on each.
        checks.extend(Self::check_joints(state, content, &facts, &line_of_part));

        // Mass: part volume times declared density, and catalogue masses.
        let book = match shop {
            Some((tenant, shop_state)) => match &shop_state.price_book {
                Some(digest) => Some((digest.clone(), self.price_book(tenant, digest)?)),
                None => None,
            },
            None => None,
        };
        // `None` once the total no longer fits; a saturated part mass fails the same way.
        let mut total_mg: Option<u128> = Some(0);
        let mut unknown = Vec::new();
        let mut no_mass = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let count = line.quantity.count();
            let each_mg: Option<u128> = match &line.item {
                Item::PartRevision(part_revision) => part_of_line.get(&index).and_then(|part| {
                    let material = state.revisions.get(part_revision)?.material.as_ref()?;
                    let density = book.as_ref()?.1.materials.get(material)?.density_kg_m3;
                    let mg = facts.parts.get(*part)?.volume_mm3 * density * 1e-3;
                    (mg.is_finite() && mg >= 0.0).then_some(mg.round() as u128)
                }),
                Item::Catalogue(id) => state
                    .products
                    .sourcing
                    .catalogue
                    .get(id)
                    .and_then(|record| mass_mg(&record.content.attributes)),
                Item::ProductRevision(_) | Item::External(_) => None,
            };
            match (each_mg, count) {
                (Some(each), Some(count)) => {
                    total_mg = total_mg.and_then(|total| {
                        each.checked_mul(u128::from(count))
                            .and_then(|mg| total.checked_add(mg))
                    });
                }
                _ => {
                    // A mass in a unit not understood says which unit.
                    let unit = match &line.item {
                        Item::Catalogue(id) => state
                            .products
                            .sourcing
                            .catalogue
                            .get(id)
                            .and_then(|record| unknown_unit(&record.content.attributes, "mass")),
                        _ => None,
                    };
                    unknown.push(match unit {
                        Some(unit) => format!(
                            "{} (its mass unit \"{unit}\" is not understood; use mg, g or kg)",
                            line.designator
                        ),
                        None => line.designator.to_string(),
                    });
                    no_mass.push(line.designator.clone());
                }
            }
        }
        let total = total_mg.and_then(|mg| u64::try_from(mg).ok());
        let mass = if unknown.is_empty() { total } else { None };
        checks.push(match mass {
            Some(mg) => result("mass", Outcome::Passed, format!("The assembly weighs {:.3} g.", mg as f64 / 1000.0)),
            None if !unknown.is_empty() => uncertain(
                "mass",
                format!(
                    "No mass is known for this line: {}. A part needs a material with a declared density in the shop price book, a catalogue item needs a mass attribute, and each needs a whole count.",
                    super::bounded_list(&unknown, ", ", "line(s)")
                ),
                Uncertain {
                    no_mass,
                    mass_too_large: total.is_none(),
                    ..Uncertain::default()
                },
            ),
            None => uncertain(
                "mass",
                "The total mass is too large to hold in milligrams, so it is not reported; check the part volumes the worker measured.".to_owned(),
                Uncertain {
                    mass_too_large: true,
                    ..Uncertain::default()
                },
            ),
        });

        Ok((
            AssemblyCheckContent {
                product_revision: revision.clone(),
                worker: worker.id(),
                facts: Digest::of(&bytes),
                price_book: book.map(|(digest, _)| digest),
                checks,
                mass_mg: mass,
                interfaces: state.products.assembly.interface_digest(&content.product)?,
                rules: ASSEMBLY_RULES,
            },
            bytes,
        ))
    }

    /// Makes hole axes unit vectors, which the hub pairs holes on.
    fn unit_axes(facts: &mut AssemblyFacts) {
        let holes = facts.instances.iter_mut().flat_map(|i| &mut i.holes);
        for hole in holes {
            let length = hole.axis.iter().map(|v| v * v).sum::<f64>().sqrt();
            hole.axis = hole.axis.map(|v| v / length);
        }
    }

    /// Judges a recorded assembly check again from its stored facts, for
    /// `verify`. A clash the facts show was recorded as one, under any
    /// rules. Under today's rules nothing passed that was not placed and
    /// read, and while the product's interfaces are those it was judged
    /// against, every joint comes out as recorded. The mass is not worked
    /// out again: its densities are the shop's.
    pub(super) fn rederive_assembly_check(
        &self,
        tenant: &TenantId,
        state: &TenantState,
        record: &AssemblyCheckContent,
    ) -> Result<()> {
        let refuse = |check: &str, why: &str| {
            Err(Error::invalid(
                "assembly check",
                format!(
                    "the stored facts {} of product revision {} do not give its {check} result: {why}",
                    record.facts, record.product_revision
                ),
            ))
        };
        let stored = self.artifacts.get(tenant, &record.facts)?;
        let mut facts: AssemblyFacts = serde_json::from_slice(&stored)?;
        let outcome = |name: &str| {
            let found = record.checks.iter().find(|check| check.check == name);
            found.map(|check| check.outcome)
        };
        let clashes = facts.parts.iter().any(|part| !part.valid)
            || facts
                .overlaps
                .iter()
                .any(|overlap| overlap.volume_mm3 > OVERLAP_TOLERANCE_MM3);
        let recorded = outcome("interference");
        if clashes && recorded.is_some_and(|recorded| recorded != Outcome::Failed) {
            return refuse(
                "interference",
                "they show a clash or a solid that is not valid",
            );
        }
        if record.rules < ASSEMBLY_RULES {
            return Ok(());
        }
        let content = state.products.revision(&record.product_revision)?;
        let part_lines: Vec<usize> = content
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| matches!(line.item, Item::PartRevision(_)))
            .map(|(index, _)| index)
            .collect();
        // The worker was given each part line whose geometry is exact.
        let all_read = facts.parts.len() == part_lines.len();
        let all_seen = all_read
            && part_lines.len() == content.lines.len()
            && !facts.instances.is_empty()
            && content.lines.iter().all(|line| !line.placements.is_empty());
        let whole = if all_seen {
            Outcome::Passed
        } else {
            Outcome::Uncertain
        };
        let interference = if clashes { Outcome::Failed } else { whole };
        for (name, now) in [("completeness", whole), ("interference", interference)] {
            if outcome(name) != Some(now) {
                return refuse(name, "it is another outcome");
            }
        }
        let interfaces = state.products.assembly.interface_digest(&content.product)?;
        // With a part line not read, which line each part is of is not known.
        if !all_read || record.interfaces != interfaces {
            return Ok(());
        }
        Self::unit_axes(&mut facts);
        let line_of_part = part_lines.into_iter().enumerate().collect();
        let joints = Self::check_joints(state, content, &facts, &line_of_part);
        let named = |checks: &[CheckResult]| -> Vec<(String, Outcome)> {
            checks
                .iter()
                .filter(|check| {
                    check.check.starts_with("interface:") || check.check.starts_with("fastener:")
                })
                .map(|check| (check.check.clone(), check.outcome))
                .collect()
        };
        let (now, recorded) = (named(&joints), named(&record.checks));
        if now != recorded {
            let at = now.iter().zip(&recorded).find(|(now, then)| now != then);
            let name = at.map_or("interface", |((name, _), _)| name);
            return refuse(name, "it is another outcome, or a joint is left out");
        }
        Ok(())
    }

    /// The product's interfaces that do not apply to `revision`, each with
    /// the line it lacks.
    fn interfaces_left_out(state: &TenantState, revision: &Digest) -> Result<Vec<String>> {
        let content = state.products.revision(revision)?;
        let holds = |side: &Designator| content.lines.iter().any(|line| &line.designator == side);
        Ok(state
            .products
            .assembly
            .interfaces_of(&content.product)
            .filter_map(|interface| {
                let missing: Vec<String> = [&interface.a, &interface.b]
                    .into_iter()
                    .filter(|side| !holds(side))
                    .map(ToString::to_string)
                    .collect();
                (!missing.is_empty()).then(|| {
                    let (word, verb) = if missing.len() == 1 {
                        ("line", "is")
                    } else {
                        ("lines", "are")
                    };
                    format!(
                        "{} ({word} {} {verb} not in it)",
                        interface.name,
                        missing.join(" and ")
                    )
                })
            })
            .collect())
    }

    fn check_facts_shape(facts: &AssemblyFacts, parts: &[PlacedPart<'_>]) -> Result<()> {
        let bad = |reason: &str| {
            Error::invalid(
                "assembly worker",
                format!("its facts are malformed: {reason}"),
            )
        };
        if facts.parts.len() != parts.len() {
            return Err(bad("the number of parts differs from the request"));
        }
        if facts
            .parts
            .iter()
            .any(|part| !(part.volume_mm3.is_finite() && part.volume_mm3 >= 0.0))
        {
            return Err(bad("a part's volume is negative or not a number"));
        }
        let wanted: usize = parts.iter().map(|part| part.placements.len()).sum();
        let mut seen = BTreeSet::new();
        for instance in &facts.instances {
            let known = parts
                .get(instance.part)
                .is_some_and(|part| instance.placement < part.placements.len());
            if !known || !seen.insert((instance.part, instance.placement)) {
                return Err(bad("an instance is unknown or reported twice"));
            }
            if instance
                .holes
                .iter()
                .any(|hole| !(hole.diameter_mm > 0.0 && hole.length_mm >= 0.0))
            {
                return Err(bad("a hole has no size"));
            }
            if instance.holes.iter().any(|hole| {
                let length = hole.axis.iter().map(|v| v * v).sum::<f64>().sqrt();
                !(hole.origin_mm.iter().all(|v| v.is_finite())
                    && (length - 1.0).abs() <= AXIS_TOLERANCE)
            }) {
                return Err(bad(
                    "a hole's axis is not a unit vector, or its origin is not a number",
                ));
            }
        }
        if seen.len() != wanted {
            return Err(bad("an instance is missing"));
        }
        if facts
            .overlaps
            .iter()
            .any(|overlap| overlap.a >= facts.instances.len() || overlap.b >= facts.instances.len())
        {
            return Err(bad("an overlap names an unknown instance"));
        }
        if facts
            .overlaps
            .iter()
            .any(|overlap| !(overlap.volume_mm3.is_finite() && overlap.volume_mm3 >= 0.0))
        {
            return Err(bad("an overlap's volume is negative or not a number"));
        }
        Ok(())
    }

    /// Judges every interface of the product that applies to a revision, and
    /// the screwed joint on each, from the holes of its placed parts. One
    /// whose two lines are not both in the revision does not apply to it and
    /// gives no result (`interfaces_left_out` names it).
    fn check_joints(
        state: &TenantState,
        content: &ProductRevisionContent,
        facts: &AssemblyFacts,
        line_of_part: &BTreeMap<usize, usize>,
    ) -> Vec<CheckResult> {
        let instances: Vec<&[Hole]> = facts
            .instances
            .iter()
            .map(|instance| instance.holes.as_slice())
            .collect();
        let line_of_instance: Vec<Option<usize>> = facts
            .instances
            .iter()
            .map(|instance| line_of_part.get(&instance.part).copied())
            .collect();
        let lines = &content.lines;
        let line_by =
            |designator: &Designator| lines.iter().position(|line| &line.designator == designator);
        let applying: Vec<(&InterfaceContent, usize, usize)> = state
            .products
            .assembly
            .interfaces_of(&content.product)
            .filter_map(|interface| {
                Some((interface, line_by(&interface.a)?, line_by(&interface.b)?))
            })
            .collect();
        // The hole pairs each screw line must fill, across every interface
        // that names it.
        let mut screws_needed: BTreeMap<&Designator, (u64, Vec<&str>)> = BTreeMap::new();
        let mut bores_of: BTreeMap<usize, Vec<Bore<'_>>> = BTreeMap::new();
        for (interface, a, b) in &applying {
            if let Some(fastener) = &interface.fastener {
                let entry = screws_needed.entry(&fastener.screw).or_default();
                entry.0 = entry.0.saturating_add(u64::from(interface.holes));
                entry.1.push(&interface.name);
            }
            for side in [a, b] {
                bores_of.entry(*side).or_insert_with(|| {
                    line_of_instance
                        .iter()
                        .zip(&instances)
                        .enumerate()
                        .filter(|(_, (line, _))| **line == Some(*side))
                        .flat_map(|(at, (_, holes))| bores(at, holes))
                        .collect()
                });
            }
        }
        let placed = |line: usize| line_of_instance.contains(&Some(line));

        // The joints each interface stands for. A screwed interface takes
        // the pairs whose holes suit its screws where there are more in line
        // than it declares; one with no screws then takes what is left.
        let mut met: Vec<Option<Met<'_>>> = applying
            .iter()
            .map(|(interface, a, b)| {
                (placed(*a) && placed(*b)).then(|| Met {
                    interface,
                    screws: interface
                        .fastener
                        .as_ref()
                        .map(|fastener| Self::screws_on(state, lines, &fastener.screw)),
                    all: joints(&bores_of[a], &bores_of[b]),
                    own: None,
                })
            })
            .collect();
        let exactly =
            |wanted: u32, found: Vec<usize>| (found.len() == wanted as usize).then_some(found);
        for one in met.iter_mut().flatten() {
            let everything = (0..one.all.len()).collect();
            one.own = exactly(one.interface.holes, everything).or_else(|| {
                let thread = one.thread()?;
                let suited = one.all.iter().enumerate();
                let suited = suited.filter(|(_, joint)| joint.takes(thread));
                exactly(one.interface.holes, suited.map(|(at, _)| at).collect())
            });
        }
        let left: Vec<Option<Vec<usize>>> = met
            .iter()
            .map(|one| {
                let one = one.as_ref()?;
                if one.own.is_some() || one.screws.is_some() {
                    return None;
                }
                let beside = one.all.iter().enumerate().filter(|(_, joint)| {
                    !met.iter()
                        .flatten()
                        .filter(|other| other.screws.is_some())
                        .flat_map(Met::joints)
                        .any(|taken| joint.is_within(taken))
                });
                exactly(one.interface.holes, beside.map(|(at, _)| at).collect())
            })
            .collect();
        for (one, left) in met.iter_mut().zip(left) {
            if let (Some(one), Some(left)) = (one, left) {
                one.own = Some(left);
            }
        }

        let mut checks = Vec::new();
        for ((interface, ..), one) in applying.iter().zip(&met) {
            let Some(one) = one else {
                checks.push(result(
                    format!("interface:{}", interface.name),
                    Outcome::Uncertain,
                    format!(
                        "Line {} or {} is not a placed part with exact geometry.",
                        interface.a, interface.b
                    ),
                ));
                continue;
            };
            checks.push(one.pattern());
            if let Some(fastener) = &interface.fastener {
                let least = fastener.min_engagement_mm.as_f64();
                let (outcome, finding) = Self::check_fastener(
                    one,
                    &fastener.screw,
                    least,
                    screws_needed.get(&fastener.screw),
                    &instances,
                );
                checks.push(result(
                    format!("fastener:{}", interface.name),
                    outcome,
                    finding,
                ));
            }
        }
        checks
    }

    /// The screws a line holds: how many, and their thread, length and head,
    /// or why they are not known.
    fn screws_on(
        state: &TenantState,
        lines: &[Line],
        screw: &Designator,
    ) -> std::result::Result<(u64, Screw), String> {
        let line = lines.iter().find(|line| &line.designator == screw);
        let item = line.and_then(|line| match &line.item {
            Item::Catalogue(id) => state.products.sourcing.catalogue.get(id),
            _ => None,
        });
        let (Some(line), Some(item)) = (line, item) else {
            return Err(format!(
                "Line {screw} is not a catalogue item in this product revision."
            ));
        };
        let attributes = &item.content.attributes;
        let (Some(thread), Some(length)) = (thread_mm(attributes), length_mm(attributes, "length"))
        else {
            let unit = unknown_unit(attributes, "length").map_or(String::new(), |unit| {
                format!(" Its length unit \"{unit}\" is not understood; use mm, cm or m.")
            });
            return Err(format!("The screw on line {screw} needs a thread attribute such as M5 and a length attribute in mm.{unit}"));
        };
        // As the mass check treats it: a line not counted in whole items
        // says nothing about how many screws there are.
        let count = line.quantity.count().ok_or_else(|| {
            format!("Line {screw} is not counted in whole items (unit each), so the number of screws is not known.")
        })?;
        Ok((
            count,
            Screw {
                thread_mm: thread,
                pitch_mm: pitch_mm(attributes),
                length_mm: length,
                countersunk: is_countersunk(&item.content),
            },
        ))
    }

    /// Judges the screwed joints of one interface: enough screws, then each
    /// joint from its own stack. The first that fails says so, else the
    /// first that cannot be told.
    fn check_fastener(
        one: &Met<'_>,
        line: &Designator,
        least: f64,
        needed: Option<&(u64, Vec<&str>)>,
        instances: &[&[Hole]],
    ) -> (Outcome, String) {
        if one.own.is_none() {
            return (
                Outcome::Uncertain,
                "The hole pattern does not match, so the joint is not judged.".to_owned(),
            );
        }
        let (count, screw) = match &one.screws {
            Some(Ok((count, screw))) => (*count, screw),
            Some(Err(why)) => return (Outcome::Uncertain, why.clone()),
            None => return (Outcome::Uncertain, "It names no screw.".to_owned()),
        };
        let own = one.joints().count() as u64;
        let (total, sharing) = needed.map_or((own, &[][..]), |(total, names)| {
            (own.max(*total), names.as_slice())
        });
        if count < total {
            let across = if sharing.len() > 1 {
                let names: Vec<String> = sharing.iter().map(|name| (*name).to_owned()).collect();
                format!(
                    " across interfaces {}",
                    super::bounded_list(&names, ", ", "interface(s)")
                )
            } else {
                String::new()
            };
            return (
                Outcome::Failed,
                format!("Line {line} has {count} screw(s) for {total} hole pair(s){across}."),
            );
        }
        let mut unknown = None;
        let mut noted = None;
        let mut engaged = f64::INFINITY;
        for (index, joint) in one.joints().enumerate() {
            let others = instances
                .iter()
                .enumerate()
                .filter(|(at, _)| !joint.joins(*at))
                .flat_map(|(_, holes)| holes.iter());
            let pair = index + 1;
            match joint.judge(screw, least, &joint.on_axis(others)) {
                Verdict::Fails(why) => return (Outcome::Failed, format!("pair {pair}: {why}.")),
                Verdict::Unknown(why) => {
                    unknown.get_or_insert_with(|| format!("pair {pair}: {why}."));
                }
                Verdict::Sound { engaged_mm, note } => {
                    engaged = engaged.min(engaged_mm);
                    noted = noted.or(note.map(|note| format!(" Pair {pair}: {note}.")));
                }
            }
        }
        if let Some(why) = unknown {
            return (Outcome::Uncertain, why);
        }
        (
            Outcome::Passed,
            format!(
                "{own} M{} x {} screw(s) clear side {}, and engage side {} by {engaged:.3} mm, at least {least} mm, without bottoming out.{}",
                screw.thread_mm,
                screw.length_mm,
                one.interface.a,
                one.interface.b,
                noted.unwrap_or_default()
            ),
        )
    }

    fn plan_assembly_import(
        &self,
        state: &TenantState,
        env: &crate::sourcing::Env<'_>,
        product: ProductId,
        step: Vec<u8>,
        change: Option<ChangeRequest>,
    ) -> Result<Plan> {
        let record = state.products.product(&product)?;
        // Refused before the worker reads the caller's file: design autonomy
        // below D1, or a baselined product with no change reason.
        state.products.agent_may_revise(env.actor, &product)?;
        state
            .products
            .require_reason_if_baselined(&product, change.as_ref())?;
        let tree = self.assembly_worker()?.read_assembly(&step)?;
        if tree.is_empty() || tree.len() > MAX_LINES {
            return Err(Error::invalid(
                "STEP assembly",
                format!(
                    "it has {} distinct part(s); 1 to {MAX_LINES} can be imported",
                    tree.len()
                ),
            ));
        }
        let mut plan = Plan::new(ToolResult::success(""));
        let source = plan.add_artifact(state, step, STEP_MEDIA_TYPE, "assembly.step");
        let mut taken: BTreeSet<PartId> = state.parts.keys().cloned().collect();
        // Interfaces name lines by designator, so a part the parent revision
        // already holds keeps its designator, matched on the exact part
        // revision first, then on the part; new parts take numbers that no
        // revision of the product used and no interface of it names.
        let parent_lines: &[Line] = record
            .revisions
            .last()
            .and_then(|parent| state.products.revisions.get(parent))
            .map_or(&[], |content| content.lines.as_slice());
        let mut used: BTreeSet<Designator> = record
            .revisions
            .iter()
            .filter_map(|revision| state.products.revisions.get(revision))
            .flat_map(|content| content.lines.iter().map(|line| line.designator.clone()))
            .collect();
        for interface in state.products.assembly.interfaces_of(&product) {
            used.insert(interface.a.clone());
            used.insert(interface.b.clone());
            if let Some(fastener) = &interface.fastener {
                used.insert(fastener.screw.clone());
            }
        }
        let mut kept: BTreeSet<Designator> = BTreeSet::new();
        let mut next_number = 0_usize;
        // The part revision each geometry stands for. Among revisions with
        // the same geometry: the one a parent line holds, then the latest
        // revision of its part, then the lowest digest. A proposal nobody
        // adopted stands for no part.
        let mut by_geometry: BTreeMap<&Digest, Vec<(&Digest, &RevisionContent)>> = BTreeMap::new();
        for (revision, content) in state
            .revisions
            .iter()
            .filter(|(revision, _)| state.not_adopted(revision).is_none())
        {
            if let Some(geometry) = content.artifacts.get("geometry") {
                by_geometry
                    .entry(geometry)
                    .or_default()
                    .push((revision, content));
            }
        }
        let rank = |(revision, content): &(&Digest, &RevisionContent)| {
            let in_parent = parent_lines
                .iter()
                .any(|line| matches!(&line.item, Item::PartRevision(held) if held == *revision));
            let latest = state
                .parts
                .get(&content.part)
                .and_then(|part| part.revisions.last())
                == Some(*revision);
            (!in_parent, !latest, (*revision).clone())
        };
        // Each part's line without its designator, given after every part is known.
        let mut pending = Vec::new();
        // A part's name becomes its part name and its file's name ("<name>.step").
        let longest = MAX_FIELD_LEN - ".step".len();
        for (index, part) in tree.into_iter().enumerate() {
            if part.name.trim().is_empty() {
                return Err(Error::invalid(
                    "STEP assembly",
                    format!("part {} of the file has a blank name; name every part in the CAD file and import it again", index + 1),
                ));
            }
            if part.name.len() > longest {
                let shown: String = part.name.chars().take(48).collect();
                return Err(Error::invalid(
                    "STEP assembly",
                    format!("part {} of the file is named \"{shown}…\", which is longer than {longest} bytes; shorten the name in the CAD file and import it again", index + 1),
                ));
            }
            if part.placements.is_empty() {
                return Err(Error::invalid(
                    "STEP assembly",
                    format!("part {} has no instance", part.name),
                ));
            }
            let geometry = plan.add_artifact(
                state,
                part.step,
                STEP_MEDIA_TYPE,
                &format!("{}.step", part.name),
            );
            // The same geometry already recorded is the same part, whatever it is called here.
            let known = by_geometry
                .get(&geometry)
                .and_then(|candidates| candidates.iter().min_by_key(|candidate| rank(candidate)))
                .copied();
            let (revision, part_id, reused) = match known {
                Some((revision, content)) => (revision.clone(), content.part.clone(), true),
                None => {
                    let id = part_id(&part.name, &taken)?;
                    taken.insert(id.clone());
                    let content = RevisionContent {
                        part: id.clone(),
                        parent: None,
                        artifacts: BTreeMap::from([
                            ("geometry".to_owned(), geometry.clone()),
                            ("assembly_source".to_owned(), source.clone()),
                        ]),
                        material: None,
                        quantity: None,
                        units: BTreeMap::new(),
                    };
                    let revision = content.id()?;
                    plan.kinds.push(EventKind::PartCreated {
                        part: id.clone(),
                        name: part.name.clone(),
                    });
                    plan.kinds.push(EventKind::RevisionCreated {
                        revision: revision.clone(),
                        content,
                    });
                    (revision, id, false)
                }
            };
            let placements = part
                .placements
                .iter()
                .map(|matrix| {
                    Placement::from_matrix(matrix).ok_or_else(|| {
                        Error::invalid(
                            "STEP assembly",
                            format!("part {} has a placement that is not a number", part.name),
                        )
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let count = Decimal::from_whole(placements.len() as u64)
                .ok_or_else(|| Error::invalid("STEP assembly", "a part has too many instances"))?;
            pending.push((part.name, part_id, revision, reused, count, placements));
        }
        // A parent line not yet kept that holds `wanted`.
        let held = |kept: &BTreeSet<Designator>, wanted: &dyn Fn(&Digest) -> bool| {
            parent_lines
                .iter()
                .filter(|line| !kept.contains(&line.designator))
                .find(|line| matches!(&line.item, Item::PartRevision(held) if wanted(held)))
                .map(|line| line.designator.clone())
        };
        let mut designators: Vec<Option<Designator>> = vec![None; pending.len()];
        // The exact part revision first, then any revision of the part.
        for exact in [true, false] {
            for (slot, (_, part_id, revision, ..)) in designators.iter_mut().zip(&pending) {
                if slot.is_some() {
                    continue;
                }
                let found = held(&kept, &|held: &Digest| {
                    if exact {
                        held == revision
                    } else {
                        state
                            .revisions
                            .get(held)
                            .is_some_and(|content| &content.part == part_id)
                    }
                });
                if let Some(designator) = found {
                    kept.insert(designator.clone());
                    *slot = Some(designator);
                }
            }
        }
        let mut lines = Vec::new();
        let mut summary = Vec::new();
        for (slot, (name, part_id, revision, reused, count, placements)) in
            designators.into_iter().zip(pending)
        {
            // A kept line keeps its parent line's route and note.
            let kept_from = slot.as_ref().and_then(|designator| {
                parent_lines
                    .iter()
                    .find(|line| &line.designator == designator)
            });
            let (route, note) =
                kept_from.map_or((Route::Make, None), |line| (line.route, line.note.clone()));
            let designator = match slot {
                Some(designator) => designator,
                None => loop {
                    next_number += 1;
                    let candidate = Designator::parse(&format!("A{next_number:03}"))?;
                    if used.insert(candidate.clone()) {
                        break candidate;
                    }
                },
            };
            summary.push(json!({ "designator": designator, "part": part_id, "name": name, "quantity": placements.len(), "part_revision": revision, "reused": reused }));
            lines.push(Line {
                designator,
                item: Item::PartRevision(revision),
                quantity: Quantity {
                    value: count,
                    unit: Unit::Each,
                },
                route,
                note,
                placements,
            });
        }
        // A revision's lines are in designator order, and "A1000" sorts before "A101".
        lines.sort_by(|a, b| a.designator.cmp(&b.designator));
        summary.sort_by(|a, b| a["designator"].as_str().cmp(&b["designator"].as_str()));
        let dropped: Vec<String> = parent_lines
            .iter()
            .filter(|line| !kept.contains(&line.designator))
            .map(|line| line.designator.to_string())
            .collect();
        let content = ProductRevisionContent {
            product: product.clone(),
            parent: record.revisions.last().cloned(),
            lines,
        };
        let revision = content.id()?;
        let mut result = ToolResult::success(format!(
            "Imported a STEP assembly into product {product} as revision {revision}: {} line(s), one per distinct part.",
            content.lines.len()
        ))
        .meta("product", product.as_str())
        .meta("product_revision", revision.as_str())
        .meta("lines", summary)
        .meta("not_carried_over", json!(dropped))
        .next("Run assembly.check on the new product revision.");
        if !dropped.is_empty() {
            result.findings.push(format!(
                "Lines of the parent revision not carried over: {}. Add back any that still belong with product.revise.",
                super::bounded_list(&dropped, ", ", "line(s)")
            ));
        }
        let records = state.products.with_change(
            vec![ProductEvent::RevisionCreated { revision, content }],
            change,
            &mut result,
            state,
            env,
        )?;
        plan.result = result;
        Ok(plan.product_events(records))
    }
}
