//! Units, lots and deliveries of a build, and the order of its assembly.
//!
//! A line may arrive in several deliveries, each from a named lot. A build's
//! units get serial numbers, and an install records which unit holds how
//! much of which lot, so a lot can be traced to every unit that holds it. An
//! assembly plan puts the work in an order, with the tool for each step, and
//! counts only once a named person confirms it. See
//! `docs/19-product-development.md`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::build::{
    build_procedure, check_source, work_step, BuildEvent, BuildLine, BuildRecord, BuildState,
    LineRef, Signed, Source, Status, StatusChange,
};
use crate::error::{Error, Result};
use crate::ids::{ActorId, BuildId, Digest, LotId, SerialId};
use crate::product::{micro_text, Decimal, Item, ProductEvent, ProductState, Unit};
use crate::result::ToolResult;
use crate::sourcing::Env;
use crate::state::{nonblank, TenantState};

/// Maximum number of steps in an assembly plan, checked when a plan is
/// recorded (not on replay, see `crate::rules`). It is its own number, not
/// derived from the run ledger's tunable limit.
pub const MAX_ASSEMBLY_STEPS: usize = 62;

// The drafted procedure adds a start and a finish step, and must fit what the
// run ledger accepts.
const _: () = assert!(MAX_ASSEMBLY_STEPS + 2 <= crate::ledger::MAX_PROCEDURE_STEPS);

/// Why a delivery or an install no longer counts. The record it corrects
/// stays where it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correction {
    pub reason: String,
    /// The items were in the unit and were taken out, so they are not left
    /// to install again. Otherwise the record was wrong from the start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub taken_out: bool,
    /// The position, in the same list, of the record that took its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<usize>,
    pub signed: Signed,
}

/// One arrival of some of a line's items, from one lot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub quantity: Decimal,
    pub lot: LotId,
    pub source: Source,
    /// Why more arrived after the line was already in hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub signed: Signed,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrected: Option<Correction>,
    /// What it was, once the line uses another item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Item>,
}

/// Some of a lot put into one unit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Install {
    pub unit: SerialId,
    pub lot: LotId,
    pub quantity: Decimal,
    pub signed: Signed,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrected: Option<Correction>,
    /// What it was, once the line uses another item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Item>,
}

/// What a corrected delivery should have said.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivered {
    pub quantity: Decimal,
    pub lot: LotId,
    pub source: Source,
}

/// What a corrected install should have said, or what was fitted instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fitted {
    pub unit: SerialId,
    pub lot: LotId,
    pub quantity: Decimal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssemblyStep {
    pub title: String,
    /// The tool the step needs, or "by hand".
    pub tool: String,
    /// The items the step fits.
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssemblyPlan {
    /// Steps in the order they are done.
    pub steps: Vec<AssemblyStep>,
    pub proposed: Signed,
    /// Until a named person confirms the order, it is a proposal.
    pub confirmed: Option<Signed>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "unit_event", rename_all = "snake_case")]
pub enum UnitEvent {
    Received {
        build: BuildId,
        line: usize,
        quantity: Decimal,
        lot: LotId,
        source: Source,
        /// Why, when the line was already in hand or the build finished.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// What arrived: the item the line used then. Absent in entries from
        /// before it was written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<Item>,
    },
    SerialsAssigned {
        build: BuildId,
        serials: Vec<SerialId>,
    },
    Installed {
        build: BuildId,
        line: usize,
        unit: SerialId,
        lot: LotId,
        quantity: Decimal,
    },
    /// A delivery recorded wrong, named by its position on the line.
    DeliveryCorrected {
        build: BuildId,
        line: usize,
        delivery: usize,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<Delivered>,
    },
    /// An install recorded wrong, or whose items were taken out again, named
    /// by its position on the line.
    InstallCorrected {
        build: BuildId,
        line: usize,
        install: usize,
        reason: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        taken_out: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<Fitted>,
    },
    AssemblyPlanned {
        revision: Digest,
        steps: Vec<AssemblyStep>,
    },
    AssemblyConfirmed {
        revision: Digest,
        /// The digest of the steps the person read and confirmed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plan: Option<Digest>,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum UnitCommand {
    /// Records one delivery of some of a line's items, from one lot.
    Receive {
        build: BuildId,
        line: LineRef,
        quantity: Decimal,
        lot: LotId,
        source: Source,
        /// Needed once the line is in hand or the build finished.
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Corrects a delivery by its position on the line, as `build.as_built`
    /// lists them. What is given takes the place of what was recorded; with
    /// nothing given the delivery is withdrawn.
    CorrectDelivery {
        build: BuildId,
        line: LineRef,
        delivery: usize,
        reason: String,
        quantity: Option<Decimal>,
        lot: Option<LotId>,
        source: Option<Source>,
    },
    /// Corrects an install the same way, or records that its items were
    /// taken out of the unit and, if given, what was fitted instead.
    CorrectInstall {
        build: BuildId,
        line: LineRef,
        install: usize,
        reason: String,
        taken_out: bool,
        unit: Option<SerialId>,
        lot: Option<LotId>,
        quantity: Option<Decimal>,
    },
    /// Gives each unit of a build its serial number.
    AssignSerials {
        build: BuildId,
        serials: Vec<SerialId>,
    },
    /// Records that a unit holds some of a lot.
    Install {
        build: BuildId,
        line: LineRef,
        unit: SerialId,
        lot: LotId,
        quantity: Decimal,
    },
    /// Finds every delivery of a lot and every unit that holds it.
    WhereLot { lot: LotId },
    /// Proposes the order of assembly for a product revision, with a tool per step.
    PlanAssembly {
        revision: Digest,
        steps: Vec<AssemblyStep>,
    },
    /// Confirms the plan with this digest, as `build.plan_assembly` returned it.
    ConfirmAssembly { revision: Digest, plan: Digest },
}

/// The digest of an assembly plan's steps, which a confirmation names.
pub fn plan_digest(steps: &[AssemblyStep]) -> Result<Digest> {
    crate::canonical::digest(&steps)
}

fn total(quantities: impl Iterator<Item = Decimal>) -> u128 {
    quantities
        .map(|quantity| u128::from(quantity.micro()))
        .sum()
}

impl BuildLine {
    /// The deliveries that no correction took away.
    pub fn standing_deliveries(&self) -> impl Iterator<Item = &Delivery> {
        self.deliveries
            .iter()
            .filter(|delivery| delivery.corrected.is_none())
    }

    /// What the units hold: the installs that no correction took away.
    pub fn standing_installs(&self) -> impl Iterator<Item = &Install> {
        self.installed
            .iter()
            .filter(|install| install.corrected.is_none())
    }

    /// How much has arrived in recorded deliveries, in millionths.
    pub fn received_micro(&self) -> u128 {
        total(self.standing_deliveries().map(|delivery| delivery.quantity))
    }

    /// The item a delivery or an install was of, given what it names.
    fn item_of<'a>(&'a self, named: &'a Option<Item>) -> &'a Item {
        named.as_ref().unwrap_or_else(|| self.used())
    }

    /// Keeps, with each delivery and install so far, the item it was of:
    /// the line is about to use another.
    pub(crate) fn keep_items(&mut self) {
        let used = self.used().clone();
        let deliveries = self.deliveries.iter_mut().map(|entry| &mut entry.item);
        let installs = self.installed.iter_mut().map(|entry| &mut entry.item);
        for item in deliveries.chain(installs) {
            item.get_or_insert_with(|| used.clone());
        }
    }

    /// The items a lot was delivered as on this line, each once.
    fn items_of_lot(&self, lot: &LotId) -> Vec<&Item> {
        let mut items = Vec::new();
        for delivery in self.deliveries.iter().filter(|entry| &entry.lot == lot) {
            let item = self.item_of(&delivery.item);
            if !items.contains(&item) {
                items.push(item);
            }
        }
        items
    }

    fn delivered_from(&self, lot: &LotId, item: &Item) -> u128 {
        total(
            self.standing_deliveries()
                .filter(|delivery| &delivery.lot == lot && self.item_of(&delivery.item) == item)
                .map(|delivery| delivery.quantity),
        )
    }

    /// How much of a lot has gone into units, with what was taken out again:
    /// that is not left to install.
    fn installed_from(&self, lot: &LotId, item: &Item) -> u128 {
        total(
            self.installed
                .iter()
                .filter(|install| {
                    &install.lot == lot
                        && self.item_of(&install.item) == item
                        && install
                            .corrected
                            .as_ref()
                            .is_none_or(|correction| correction.taken_out)
                })
                .map(|install| install.quantity),
        )
    }

    pub(crate) fn installed_in(&self, unit: &SerialId) -> u128 {
        total(
            self.standing_installs()
                .filter(|install| &install.unit == unit)
                .map(|install| install.quantity),
        )
    }

    /// Each corrected record of the line: what it is, its position and why.
    pub(crate) fn corrections(&self) -> impl Iterator<Item = (&'static str, usize, &Correction)> {
        let deliveries = self
            .deliveries
            .iter()
            .enumerate()
            .filter_map(|(at, entry)| Some(("delivery", at, entry.corrected.as_ref()?)));
        let installs = self
            .installed
            .iter()
            .enumerate()
            .filter_map(|(at, entry)| Some(("install", at, entry.corrected.as_ref()?)));
        deliveries.chain(installs)
    }

    /// Marks a delivery corrected and adds what takes its place.
    fn correct_delivery(&mut self, at: usize, reason: &str, with: Option<&Delivered>, by: &Signed) {
        let replaced_by = with.map(|_| self.deliveries.len());
        let Some(found) = self.deliveries.get_mut(at) else {
            return;
        };
        found.corrected = Some(Correction {
            reason: reason.to_owned(),
            taken_out: false,
            replaced_by,
            signed: by.clone(),
        });
        if let Some(with) = with {
            self.deliveries.push(Delivery {
                quantity: with.quantity,
                lot: with.lot.clone(),
                source: with.source.clone(),
                reason: Some(reason.to_owned()),
                signed: by.clone(),
                corrected: None,
                item: None,
            });
        }
    }

    /// Marks an install corrected and adds what takes its place.
    fn correct_install(
        &mut self,
        at: usize,
        reason: &str,
        taken_out: bool,
        with: Option<&Fitted>,
        by: &Signed,
    ) {
        let replaced_by = with.map(|_| self.installed.len());
        let Some(found) = self.installed.get_mut(at) else {
            return;
        };
        found.corrected = Some(Correction {
            reason: reason.to_owned(),
            taken_out,
            replaced_by,
            signed: by.clone(),
        });
        if let Some(with) = with {
            self.installed.push(Install {
                unit: with.unit.clone(),
                lot: with.lot.clone(),
                quantity: with.quantity,
                signed: by.clone(),
                corrected: None,
                item: None,
            });
        }
    }

    /// Sets whether the line is in hand from what has arrived, after a
    /// delivery or a correction of one. `had` is whether it had all it needs
    /// before. A line set in hand with no deliveries is left as it was set.
    fn settle(&mut self, had: bool, by: &Signed) {
        let has = self.received_micro() >= u128::from(self.planned.need.micro());
        let status = match (had, has, self.status.is_done()) {
            (_, true, false) => Status::done_for(self.planned.route),
            (true, false, true) => Status::first(self.planned.route),
            _ => return,
        };
        self.status = status;
        self.source = has
            .then(|| self.standing_deliveries().last().map(|d| d.source.clone()))
            .flatten();
        self.history.push(StatusChange {
            status,
            by: by.by.clone(),
            at_ms: by.at_ms,
        });
    }
}

/// Refuses a correction of a record that is not there or is corrected already.
fn check_correctable(
    what: &'static str,
    found: Option<Option<&Correction>>,
    at: usize,
    reason: &str,
) -> Result<()> {
    match found {
        None => Err(Error::invalid(
            what,
            format!("the line has no {what} {at}; build.as_built lists them, counting from 0"),
        )),
        Some(Some(earlier)) => Err(Error::invalid(
            what,
            format!(
                "{what} {at} was corrected already{}",
                earlier.replaced_by.map_or_else(String::new, |by| {
                    format!("; {what} {by} took its place, so correct that one")
                })
            ),
        )),
        Some(None) => nonblank("reason", reason),
    }
}

/// Refuses what a unit cannot hold: more of a lot than is left, or more than
/// one unit takes.
fn check_fits(
    build: &BuildId,
    record: &BuildRecord,
    line: &BuildLine,
    unit: &SerialId,
    lot: &LotId,
    quantity: Decimal,
) -> Result<()> {
    if !record.serials.contains(unit) {
        return Err(Error::invalid(
            "unit",
            format!("build {build} has no unit with serial number {unit}"),
        ));
    }
    check_amount("installed quantity", quantity, line.planned.unit)?;
    let amount = u128::from(quantity.micro());
    let delivered = line.delivered_from(lot, line.used());
    if delivered == 0 {
        return Err(Error::invalid(
            "lot",
            format!("no delivery of lot {lot} is recorded on this line"),
        ));
    }
    let left = delivered.saturating_sub(line.installed_from(lot, line.used()));
    if amount > left {
        return Err(Error::invalid(
            "installed quantity",
            format!("only {} of lot {lot} is left to install", micro_text(left)),
        ));
    }
    let per_unit = record.per_unit(line);
    if line.installed_in(unit) + amount > per_unit {
        return Err(Error::invalid(
            "installed quantity",
            format!("one unit takes {} on this line; if what it holds was recorded wrong or was replaced, correct that install with build.correct_install", micro_text(per_unit)),
        ));
    }
    Ok(())
}

impl BuildRecord {
    /// How much of a line one unit takes, in millionths.
    pub(crate) fn per_unit(&self, line: &BuildLine) -> u128 {
        u128::from(line.planned.need.micro()) / u128::from(self.quantity.max(1))
    }
}

fn check_amount(what: &'static str, quantity: Decimal, unit: Unit) -> Result<()> {
    if quantity.micro() == 0 {
        return Err(Error::invalid(what, "it is zero"));
    }
    if unit == Unit::Each && quantity.whole().is_none() {
        return Err(Error::invalid(what, "it counts a fraction of an item"));
    }
    Ok(())
}

impl BuildState {
    /// Checks that a unit record is allowed, before it is written and on replay.
    pub(crate) fn check_units(
        &self,
        record: &UnitEvent,
        products: &ProductState,
        tenant: &TenantState,
    ) -> Result<()> {
        match record {
            UnitEvent::Received {
                build,
                line,
                quantity,
                source,
                reason,
                item,
                ..
            } => {
                let found = match reason {
                    None => self.open_line(build, *line)?.1,
                    Some(reason) => {
                        nonblank("reason", reason)?;
                        self.line(build, *line)?.1
                    }
                };
                if found.status.is_done() && reason.is_none() {
                    return Err(Error::invalid(
                        "delivery",
                        format!("the line is already {}; a replacement or a further delivery needs a reason", found.status.as_str()),
                    ));
                }
                if item.as_ref().is_some_and(|item| item != found.used()) {
                    return Err(Error::invalid(
                        "delivery",
                        format!(
                            "the line uses {} now, not the item that was recorded as arriving",
                            found.used().reference()
                        ),
                    ));
                }
                check_amount("delivery quantity", *quantity, found.planned.unit)?;
                check_source(source, found.used(), products, tenant)
            }
            UnitEvent::DeliveryCorrected {
                build,
                line,
                delivery,
                reason,
                with,
            } => {
                let (record, found) = self.line(build, *line)?;
                let earlier = found.deliveries.get(*delivery);
                check_correctable(
                    "delivery",
                    earlier.map(|entry| entry.corrected.as_ref()),
                    *delivery,
                    reason,
                )?;
                if let Some(with) = with {
                    if earlier.is_some_and(|e| {
                        (e.quantity, &e.lot, &e.source) == (with.quantity, &with.lot, &with.source)
                    }) {
                        return Err(Error::invalid(
                            "correction",
                            "it says what is already recorded",
                        ));
                    }
                    check_amount("delivery quantity", with.quantity, found.planned.unit)?;
                    check_source(&with.source, found.used(), products, tenant)?;
                }
                // Tried on a copy, where whose signature it carries is not read.
                let mut after = found.clone();
                after.correct_delivery(*delivery, reason, with.as_ref(), &record.started);
                for install in after.standing_installs() {
                    let lot = &install.lot;
                    let holding = || after.standing_installs().filter(|held| &held.lot == lot);
                    let used = total(holding().map(|held| held.quantity));
                    let left = after.delivered_from(lot, after.used());
                    if used > left {
                        let units: BTreeSet<&str> =
                            holding().map(|held| held.unit.as_str()).collect();
                        let units: Vec<&str> = units.into_iter().collect();
                        return Err(Error::invalid(
                            "correction",
                            format!(
                                "unit(s) {} hold {} of lot {lot} and it would leave {} delivered; record the right delivery with build.receive and a reason, correct those installs, then correct this one",
                                units.join(", "),
                                micro_text(used),
                                micro_text(left)
                            ),
                        ));
                    }
                }
                Ok(())
            }
            UnitEvent::InstallCorrected {
                build,
                line,
                install,
                reason,
                taken_out,
                with,
            } => {
                let (record, found) = self.line(build, *line)?;
                let earlier = found.installed.get(*install);
                check_correctable(
                    "install",
                    earlier.map(|entry| entry.corrected.as_ref()),
                    *install,
                    reason,
                )?;
                let Some(with) = with else {
                    return Ok(());
                };
                if !taken_out
                    && earlier.is_some_and(|e| {
                        (&e.unit, &e.lot, e.quantity) == (&with.unit, &with.lot, with.quantity)
                    })
                {
                    return Err(Error::invalid(
                        "correction",
                        "it says what is already recorded",
                    ));
                }
                let mut after = found.clone();
                after.correct_install(*install, reason, *taken_out, None, &record.started);
                check_fits(build, record, &after, &with.unit, &with.lot, with.quantity)
            }
            UnitEvent::SerialsAssigned { build, serials } => {
                let record = self.build(build)?;
                if record.finished.is_some() {
                    return Err(Error::invalid(
                        "build",
                        format!("{build} is finished and takes no more changes"),
                    ));
                }
                if !record.serials.is_empty() {
                    return Err(Error::invalid(
                        "serial numbers",
                        format!("build {build} already has them"),
                    ));
                }
                if serials.len() != record.quantity as usize {
                    return Err(Error::invalid(
                        "serial numbers",
                        format!(
                            "build {build} makes {} unit(s), so it needs that many serial numbers",
                            record.quantity
                        ),
                    ));
                }
                let distinct: BTreeSet<&SerialId> = serials.iter().collect();
                if distinct.len() != serials.len() {
                    return Err(Error::invalid(
                        "serial numbers",
                        "one is given more than once",
                    ));
                }
                for other in self.builds.values() {
                    if other.serials.iter().any(|s| distinct.contains(s)) {
                        if let Some(taken) =
                            serials.iter().find(|serial| other.serials.contains(serial))
                        {
                            return Err(Error::invalid(
                                "serial numbers",
                                format!("{taken} already names a unit of another build"),
                            ));
                        }
                    }
                }
                Ok(())
            }
            UnitEvent::Installed {
                build,
                line,
                unit,
                lot,
                quantity,
            } => {
                let (record, found) = self.open_line(build, *line)?;
                check_fits(build, record, found, unit, lot, *quantity)
            }
            UnitEvent::AssemblyPlanned { revision, steps } => {
                let needed: BTreeSet<Item> = products
                    .flatten(revision)?
                    .into_iter()
                    .map(|(item, _, _)| item)
                    .collect();
                if steps.is_empty() || crate::rules::over(steps.len(), MAX_ASSEMBLY_STEPS) {
                    return Err(Error::invalid(
                        "assembly plan",
                        format!("give 1 to {MAX_ASSEMBLY_STEPS} steps"),
                    ));
                }
                if self
                    .assembly
                    .get(revision)
                    .is_some_and(|plan| &plan.steps == steps)
                {
                    return Err(Error::invalid(
                        "assembly plan",
                        "it is the same as the plan already recorded",
                    ));
                }
                let mut fitted = BTreeSet::new();
                for (index, step) in steps.iter().enumerate() {
                    nonblank("step title", &step.title)?;
                    if step.tool.trim().is_empty() {
                        return Err(Error::invalid(
                            "tool",
                            format!(
                                "step {} names no tool; write \"by hand\" if it needs none",
                                index + 1
                            ),
                        ));
                    }
                    nonblank("tool", &step.tool)?;
                    for item in &step.items {
                        if !needed.contains(item) {
                            return Err(Error::invalid(
                                "assembly plan",
                                format!(
                                    "step {} fits {}, which is not an item of the product revision",
                                    index + 1,
                                    item.reference()
                                ),
                            ));
                        }
                        fitted.insert(item.clone());
                    }
                }
                if let Some(missed) = needed.difference(&fitted).next() {
                    return Err(Error::invalid(
                        "assembly plan",
                        format!("no step fits item {}", missed.reference()),
                    ));
                }
                Ok(())
            }
            UnitEvent::AssemblyConfirmed {
                revision,
                plan: named,
            } => {
                let plan = self.assembly.get(revision).ok_or_else(|| {
                    Error::invalid(
                        "assembly plan",
                        format!("none is recorded for product revision {revision}"),
                    )
                })?;
                if plan.confirmed.is_some() {
                    return Err(Error::invalid("assembly plan", "it is already confirmed"));
                }
                let recorded = plan_digest(&plan.steps)?;
                match named {
                    None => Err(Error::invalid(
                        "assembly plan",
                        "the confirmation names no plan; name the digest of the plan that was read",
                    )),
                    Some(named) if named != &recorded => Err(Error::invalid(
                        "assembly plan",
                        format!("{named} is not the plan recorded for product revision {revision}, which is {recorded}; read the current plan and confirm that one"),
                    )),
                    Some(_) => Ok(()),
                }
            }
        }
    }

    pub(crate) fn apply_units(&mut self, record: &UnitEvent, actor: &ActorId, at_ms: u64) {
        let signed = || Signed {
            by: actor.clone(),
            at_ms,
        };
        match record {
            UnitEvent::Received {
                build,
                line,
                quantity,
                lot,
                source,
                reason,
                ..
            } => {
                let Some(found) = self.line_mut(build, *line) else {
                    return;
                };
                found.deliveries.push(Delivery {
                    quantity: *quantity,
                    lot: lot.clone(),
                    source: source.clone(),
                    reason: reason.clone(),
                    signed: signed(),
                    corrected: None,
                    item: None,
                });
                // The line is in hand only once what has arrived reaches what it needs.
                found.settle(false, &signed());
            }
            UnitEvent::DeliveryCorrected {
                build,
                line,
                delivery,
                reason,
                with,
            } => {
                let Some(record) = self.builds.get_mut(build) else {
                    return;
                };
                let finished = record.finished.is_some();
                let Some(found) = record.lines.get_mut(*line) else {
                    return;
                };
                let had = found.received_micro() >= u128::from(found.planned.need.micro());
                found.correct_delivery(*delivery, reason, with.as_ref(), &signed());
                // A finished build stays finished; build.as_built says it is short.
                if !finished {
                    found.settle(had, &signed());
                }
            }
            UnitEvent::InstallCorrected {
                build,
                line,
                install,
                reason,
                taken_out,
                with,
            } => {
                if let Some(found) = self.line_mut(build, *line) {
                    found.correct_install(*install, reason, *taken_out, with.as_ref(), &signed());
                }
            }
            UnitEvent::SerialsAssigned { build, serials } => {
                if let Some(record) = self.builds.get_mut(build) {
                    record.serials.clone_from(serials);
                }
            }
            UnitEvent::Installed {
                build,
                line,
                unit,
                lot,
                quantity,
            } => {
                if let Some(found) = self.line_mut(build, *line) {
                    found.installed.push(Install {
                        unit: unit.clone(),
                        lot: lot.clone(),
                        quantity: *quantity,
                        signed: signed(),
                        corrected: None,
                        item: None,
                    });
                }
            }
            UnitEvent::AssemblyPlanned { revision, steps } => {
                self.assembly.insert(
                    revision.clone(),
                    AssemblyPlan {
                        steps: steps.clone(),
                        proposed: signed(),
                        confirmed: None,
                    },
                );
            }
            UnitEvent::AssemblyConfirmed { revision, .. } => {
                if let Some(plan) = self.assembly.get_mut(revision) {
                    plan.confirmed = Some(signed());
                }
            }
        }
    }

    /// Each unit of a build, with the lots it holds on each line.
    pub(crate) fn units_view(record: &BuildRecord) -> Vec<Value> {
        record
            .serials
            .iter()
            .map(|serial| {
                let lines: Vec<Value> = record
                    .lines
                    .iter()
                    .enumerate()
                    .filter(|(_, line)| line.standing_installs().any(|install| &install.unit == serial))
                    .map(|(index, line)| {
                        let lots: Vec<Value> = line
                            .standing_installs()
                            .filter(|install| &install.unit == serial)
                            .map(|install| json!({ "lot": install.lot, "quantity": install.quantity }))
                            .collect();
                        json!({ "line": index, "item": line.used(), "lots": lots })
                    })
                    .collect();
                json!({ "serial": serial, "lines": lines })
            })
            .collect()
    }
}

impl ProductState {
    pub(crate) fn plan_units(
        &self,
        command: UnitCommand,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Option<ProductEvent>, ToolResult)> {
        let event = |record| {
            Some(ProductEvent::Build {
                record: BuildEvent::Units { record },
            })
        };
        match command {
            UnitCommand::Receive {
                build,
                line,
                quantity,
                lot,
                source,
                reason,
            } => {
                let index = self.builds.resolve(&build, &line)?;
                self.sourcing
                    .require_approver(env.actor, "record that items arrived")?;
                let found = self.builds.line(&build, index)?.1;
                let after = found.received_micro() + u128::from(quantity.micro());
                let need = u128::from(found.planned.need.micro());
                let item = found.used().clone();
                let result = ToolResult::success(format!(
                    "Recorded a delivery of {quantity} of {} from lot {lot} on line {index} of build {build}: {} of {} received{}.",
                    item.reference(),
                    micro_text(after),
                    micro_text(need),
                    if after >= need { "; the line is in hand" } else { "" }
                ))
                .meta("build", build.as_str())
                .meta("line", index)
                .meta("received", micro_text(after))
                .meta("need", micro_text(need))
                .meta("in_hand", after >= need);
                Ok((
                    event(UnitEvent::Received {
                        build,
                        line: index,
                        quantity,
                        lot,
                        source,
                        reason,
                        item: Some(item),
                    }),
                    result,
                ))
            }
            UnitCommand::CorrectDelivery {
                build,
                line,
                delivery,
                reason,
                quantity,
                lot,
                source,
            } => {
                let index = self.builds.resolve(&build, &line)?;
                self.sourcing
                    .require_approver(env.actor, "correct a delivery")?;
                let (record, found) = self.builds.line(&build, index)?;
                let given = quantity.is_some() || lot.is_some() || source.is_some();
                // What is not given is as it was recorded.
                let with = found
                    .deliveries
                    .get(delivery)
                    .filter(|_| given)
                    .map(|was| Delivered {
                        quantity: quantity.unwrap_or(was.quantity),
                        lot: lot.unwrap_or_else(|| was.lot.clone()),
                        source: source.unwrap_or_else(|| was.source.clone()),
                    });
                let mut after = found.clone();
                after.correct_delivery(delivery, &reason, with.as_ref(), &record.started);
                let (received, need) = (
                    after.received_micro(),
                    u128::from(found.planned.need.micro()),
                );
                let mut result = ToolResult::success(match &with {
                    Some(with) => format!(
                        "Corrected delivery {delivery} on line {index} of build {build}: it is {} of lot {}. The first record is kept with the reason.",
                        with.quantity, with.lot
                    ),
                    None => format!(
                        "Withdrew delivery {delivery} on line {index} of build {build}. Its record is kept with the reason."
                    ),
                })
                .meta("build", build.as_str())
                .meta("line", index)
                .meta("received", micro_text(received))
                .meta("need", micro_text(need))
                .meta("in_hand", received >= need);
                if received < need && found.received_micro() >= need {
                    result.findings.push(format!(
                        "Line {index} now has {} of {}{}.",
                        micro_text(received),
                        micro_text(need),
                        if record.finished.is_some() {
                            ", and the build is finished"
                        } else {
                            ", so it is no longer in hand"
                        }
                    ));
                }
                Ok((
                    event(UnitEvent::DeliveryCorrected {
                        build,
                        line: index,
                        delivery,
                        reason,
                        with,
                    }),
                    result,
                ))
            }
            UnitCommand::CorrectInstall {
                build,
                line,
                install,
                reason,
                taken_out,
                unit,
                lot,
                quantity,
            } => {
                let index = self.builds.resolve(&build, &line)?;
                self.sourcing
                    .require_approver(env.actor, "correct an install")?;
                let found = self.builds.line(&build, index)?.1;
                let given = unit.is_some() || lot.is_some() || quantity.is_some();
                let was = found.installed.get(install);
                let with = was.filter(|_| given).map(|was| Fitted {
                    unit: unit.unwrap_or_else(|| was.unit.clone()),
                    lot: lot.unwrap_or_else(|| was.lot.clone()),
                    quantity: quantity.unwrap_or(was.quantity),
                });
                let gone = was.map_or_else(String::new, |was| {
                    format!(
                        "{} of lot {} {} unit {}",
                        was.quantity,
                        was.lot,
                        if taken_out {
                            "was taken out of"
                        } else {
                            "was never in"
                        },
                        was.unit
                    )
                });
                let result = ToolResult::success(format!(
                    "Corrected install {install} on line {index} of build {build}: {gone}{}. The first record is kept with the reason.",
                    with.as_ref().map_or_else(String::new, |with| format!(
                        "; unit {} holds {} of lot {}",
                        with.unit, with.quantity, with.lot
                    ))
                ))
                .meta("build", build.as_str())
                .meta("line", index);
                Ok((
                    event(UnitEvent::InstallCorrected {
                        build,
                        line: index,
                        install,
                        reason,
                        taken_out,
                        with,
                    }),
                    result,
                ))
            }
            UnitCommand::AssignSerials { build, serials } => {
                let result = ToolResult::success(format!(
                    "Gave build {build} {} serial number(s).",
                    serials.len()
                ))
                .meta("build", build.as_str());
                Ok((event(UnitEvent::SerialsAssigned { build, serials }), result))
            }
            UnitCommand::Install {
                build,
                line,
                unit,
                lot,
                quantity,
            } => {
                let index = self.builds.resolve(&build, &line)?;
                let result = ToolResult::success(format!(
                    "Unit {unit} of build {build} now holds {quantity} of lot {lot} on line {index}."
                ))
                .meta("build", build.as_str())
                .meta("line", index);
                Ok((
                    event(UnitEvent::Installed {
                        build,
                        line: index,
                        unit,
                        lot,
                        quantity,
                    }),
                    result,
                ))
            }
            UnitCommand::WhereLot { lot } => Ok((None, self.where_lot(&lot, tenant))),
            UnitCommand::PlanAssembly { revision, steps } => {
                let plan = plan_digest(&steps)?;
                let result = ToolResult::success(format!(
                    "Recorded assembly plan {plan} of {} step(s) for product revision {revision}. It is a proposal until a named person confirms the order.",
                    steps.len()
                ))
                .meta("product_revision", revision.as_str())
                .meta("plan", plan.as_str())
                .next("A named person reads the plan and confirms it with build.confirm_assembly, naming this plan digest.");
                Ok((
                    event(UnitEvent::AssemblyPlanned { revision, steps }),
                    result,
                ))
            }
            UnitCommand::ConfirmAssembly { revision, plan } => {
                let result = ToolResult::success(format!(
                    "Confirmed assembly plan {plan} for product revision {revision}."
                ))
                .meta("plan", plan.as_str())
                .next("Draft the procedure with build.draft_procedure; it now follows this order.");
                Ok((
                    event(UnitEvent::AssemblyConfirmed {
                        revision,
                        plan: Some(plan),
                    }),
                    result,
                ))
            }
        }
    }

    fn where_lot(&self, lot: &LotId, tenant: &TenantState) -> ToolResult {
        let mut found = Vec::new();
        let mut units = BTreeSet::new();
        let mut builds = BTreeSet::new();
        let mut before = Vec::new();
        for (build, record) in &self.builds.builds {
            let uses = record.lines.iter().enumerate().flat_map(|(index, line)| {
                let items = line.items_of_lot(lot).into_iter();
                items.map(move |item| (index, line, item))
            });
            for (index, line, item) in uses {
                let delivered = line.delivered_from(lot, item);
                if delivered > 0 {
                    builds.insert(build.clone());
                }
                let of_it = |held: &&Install| &held.lot == lot && line.item_of(&held.item) == item;
                let mut corrected = Vec::new();
                for install in line.installed.iter().filter(of_it) {
                    let Some(correction) = &install.corrected else {
                        continue;
                    };
                    before.push(format!(
                        "Unit {} of build {build} {} {} of it on line {index}. {} corrected that: {}",
                        install.unit,
                        if correction.taken_out {
                            "held, until it was taken out,"
                        } else {
                            "was recorded by mistake as holding"
                        },
                        install.quantity,
                        correction.signed.by,
                        correction.reason
                    ));
                    corrected.push(json!({
                        "serial": install.unit, "quantity": install.quantity,
                        "taken_out": correction.taken_out, "reason": correction.reason,
                        "signed": correction.signed,
                    }));
                }
                let held: Vec<Value> = line
                    .standing_installs()
                    .filter(of_it)
                    .map(|install| {
                        units.insert(install.unit.clone());
                        json!({ "serial": install.unit, "quantity": install.quantity })
                    })
                    .collect();
                let mut entry = self.describe(item, tenant);
                entry["build"] = json!(build);
                entry["product_revision"] = json!(record.product_revision);
                entry["line"] = json!(index);
                entry["delivered"] = json!(micro_text(delivered));
                entry["not_installed"] = json!(micro_text(
                    delivered.saturating_sub(line.installed_from(lot, item))
                ));
                entry["deliveries"] = json!(line
                    .deliveries
                    .iter()
                    .filter(|entry| &entry.lot == lot && line.item_of(&entry.item) == item)
                    .collect::<Vec<_>>());
                entry["units"] = json!(held);
                entry["no_longer_in"] = json!(corrected);
                found.push(entry);
            }
        }
        let mut result = ToolResult::success(format!(
            "Lot {lot} is in {} build(s) and {} unit(s).",
            builds.len(),
            units.len()
        ))
        .meta("lot", lot.as_str())
        .meta("builds", json!(builds))
        .meta("units", json!(units))
        .meta("uses", found);
        result.findings = before;
        result
    }

    /// The run ledger procedure for a confirmed assembly plan: its steps in
    /// their order, each with its tool.
    pub(crate) fn draft_from_plan(
        &self,
        revision: &Digest,
        plan: &AssemblyPlan,
    ) -> Result<ToolResult> {
        let content = self.revision(revision)?;
        let mut steps = Vec::new();
        for (index, step) in plan.steps.iter().enumerate() {
            let title = format!("{} (tool: {})", step.title.trim(), step.tool.trim());
            steps.push(work_step(&format!("step-{:03}", index + 1), title, 240)?);
        }
        let procedure = build_procedure(&content.product, steps, "Finish the build")?;
        Ok(ToolResult::success(format!(
            "Drafted an assembly procedure of {} step(s) in the confirmed order, each with its tool.",
            procedure.steps.len()
        ))
        .meta("product_revision", revision.as_str())
        .meta("order", "confirmed")
        .meta("confirmed", json!(plan.confirmed))
        .meta("procedure", serde_json::to_value(&procedure)?)
        .next("Register it with the run ledger and start a run."))
    }
}
