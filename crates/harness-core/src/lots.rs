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
    check_source, BuildCommand, BuildEvent, BuildLine, BuildRecord, BuildState, LineRef, Signed,
    Source, Status, StatusChange,
};
use crate::error::{Error, Result};
use crate::ids::{ActorId, BuildId, Digest, LotId, ProcedureId, SerialId, StepId};
use crate::ledger::{ProcedureContent, ProcedureStep};
use crate::product::{micro_text, Decimal, Item, ProductEvent, ProductState, Unit};
use crate::result::ToolResult;
use crate::sourcing::Env;
use crate::state::{TenantState, MAX_FIELD_LEN};

/// Maximum number of steps in an assembly plan: the drafted procedure adds a
/// start and a finish step, and must fit what the run ledger accepts.
pub const MAX_ASSEMBLY_STEPS: usize = crate::ledger::MAX_PROCEDURE_STEPS - 2;

/// One arrival of some of a line's items, from one lot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub quantity: Decimal,
    pub lot: LotId,
    pub source: Source,
    pub signed: Signed,
}

/// Some of a lot put into one unit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Install {
    pub unit: SerialId,
    pub lot: LotId,
    pub quantity: Decimal,
    pub signed: Signed,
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

fn nonblank(what: &'static str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(Error::invalid(what, "it is empty"));
    }
    if value.len() > MAX_FIELD_LEN {
        return Err(Error::invalid(
            what,
            format!("exceeds maximum length of {MAX_FIELD_LEN} bytes"),
        ));
    }
    Ok(())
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
    /// How much has arrived in recorded deliveries, in millionths.
    pub fn received_micro(&self) -> u128 {
        total(self.deliveries.iter().map(|delivery| delivery.quantity))
    }

    fn delivered_from(&self, lot: &LotId) -> u128 {
        total(
            self.deliveries
                .iter()
                .filter(|delivery| &delivery.lot == lot)
                .map(|delivery| delivery.quantity),
        )
    }

    fn installed_from(&self, lot: &LotId) -> u128 {
        total(
            self.installed
                .iter()
                .filter(|install| &install.lot == lot)
                .map(|install| install.quantity),
        )
    }

    fn installed_in(&self, unit: &SerialId) -> u128 {
        total(
            self.installed
                .iter()
                .filter(|install| &install.unit == unit)
                .map(|install| install.quantity),
        )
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
                ..
            } => {
                let (_, found) = self.open_line(build, *line)?;
                if found.status.is_done() {
                    return Err(Error::invalid(
                        "delivery",
                        format!("the line is already {}", found.status.as_str()),
                    ));
                }
                check_amount("delivery quantity", *quantity, found.planned.unit)?;
                check_source(source, found.used(), products, tenant)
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
                    if let Some(taken) =
                        serials.iter().find(|serial| other.serials.contains(serial))
                    {
                        return Err(Error::invalid(
                            "serial numbers",
                            format!("{taken} already names a unit of another build"),
                        ));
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
                if !record.serials.contains(unit) {
                    return Err(Error::invalid(
                        "unit",
                        format!("build {build} has no unit with serial number {unit}"),
                    ));
                }
                check_amount("installed quantity", *quantity, found.planned.unit)?;
                let amount = u128::from(quantity.micro());
                let delivered = found.delivered_from(lot);
                if delivered == 0 {
                    return Err(Error::invalid(
                        "lot",
                        format!("no delivery of lot {lot} is recorded on this line"),
                    ));
                }
                let left = delivered.saturating_sub(found.installed_from(lot));
                if amount > left {
                    return Err(Error::invalid(
                        "installed quantity",
                        format!("only {} of lot {lot} is left to install", micro_text(left)),
                    ));
                }
                let per_unit =
                    u128::from(found.planned.need.micro()) / u128::from(record.quantity.max(1));
                if found.installed_in(unit) + amount > per_unit {
                    return Err(Error::invalid(
                        "installed quantity",
                        format!("one unit takes {} on this line", micro_text(per_unit)),
                    ));
                }
                Ok(())
            }
            UnitEvent::AssemblyPlanned { revision, steps } => {
                let needed: BTreeSet<Item> = products
                    .flatten(revision)?
                    .into_iter()
                    .map(|(item, _, _)| item)
                    .collect();
                if steps.is_empty() || steps.len() > MAX_ASSEMBLY_STEPS {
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
            } => {
                let Some(found) = self
                    .builds
                    .get_mut(build)
                    .and_then(|record| record.lines.get_mut(*line))
                else {
                    return;
                };
                found.deliveries.push(Delivery {
                    quantity: *quantity,
                    lot: lot.clone(),
                    source: source.clone(),
                    signed: signed(),
                });
                // The line is in hand only once what has arrived reaches what it needs.
                if found.received_micro() >= u128::from(found.planned.need.micro()) {
                    let status = Status::done_for(found.planned.route);
                    found.status = status;
                    found.source = Some(source.clone());
                    found.history.push(StatusChange {
                        status,
                        by: actor.clone(),
                        at_ms,
                    });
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
                if let Some(found) = self
                    .builds
                    .get_mut(build)
                    .and_then(|record| record.lines.get_mut(*line))
                {
                    found.installed.push(Install {
                        unit: unit.clone(),
                        lot: lot.clone(),
                        quantity: *quantity,
                        signed: signed(),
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
                    .filter(|(_, line)| line.installed.iter().any(|install| &install.unit == serial))
                    .map(|(index, line)| {
                        let lots: Vec<Value> = line
                            .installed
                            .iter()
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
            } => {
                let index = self.builds.resolve(&build, &line)?;
                self.sourcing
                    .require_approver(env.actor, "record that items arrived")?;
                let found = self.builds.open_line(&build, index)?.1;
                let after = found.received_micro() + u128::from(quantity.micro());
                let need = u128::from(found.planned.need.micro());
                let result = ToolResult::success(format!(
                    "Recorded a delivery of {quantity} from lot {lot} on line {index} of build {build}: {} of {} received{}.",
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
                self.sourcing
                    .require_approver(env.actor, "confirm an assembly order")?;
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
        for (build, record) in &self.builds.builds {
            for (index, line) in record.lines.iter().enumerate() {
                let delivered = line.delivered_from(lot);
                if delivered == 0 {
                    continue;
                }
                builds.insert(build.clone());
                let held: Vec<Value> = line
                    .installed
                    .iter()
                    .filter(|install| &install.lot == lot)
                    .map(|install| {
                        units.insert(install.unit.clone());
                        json!({ "serial": install.unit, "quantity": install.quantity })
                    })
                    .collect();
                let mut entry = self.describe(line.used(), tenant);
                entry["build"] = json!(build);
                entry["product_revision"] = json!(record.product_revision);
                entry["line"] = json!(index);
                entry["delivered"] = json!(micro_text(delivered));
                entry["not_installed"] = json!(micro_text(
                    delivered.saturating_sub(line.installed_from(lot))
                ));
                entry["deliveries"] = json!(line
                    .deliveries
                    .iter()
                    .filter(|delivery| &delivery.lot == lot)
                    .collect::<Vec<_>>());
                entry["units"] = json!(held);
                found.push(entry);
            }
        }
        ToolResult::success(format!(
            "Lot {lot} is in {} build(s) and {} unit(s).",
            builds.len(),
            units.len()
        ))
        .meta("lot", lot.as_str())
        .meta("builds", json!(builds))
        .meta("units", json!(units))
        .meta("uses", found)
    }

    /// The run ledger procedure for a confirmed assembly plan: its steps in
    /// their order, each with its tool.
    pub(crate) fn draft_from_plan(
        &self,
        revision: &Digest,
        plan: &AssemblyPlan,
    ) -> Result<ToolResult> {
        let content = self
            .revisions
            .get(revision)
            .ok_or_else(|| Error::not_found("product revision", revision))?;
        let mut steps = vec![ProcedureStep {
            id: StepId::parse("start-build")?,
            title: "Start the build".to_owned(),
            expects: vec!["build.start".to_owned(), "build.assign_serials".to_owned()],
            required: true,
        }];
        for (index, step) in plan.steps.iter().enumerate() {
            let mut title = format!("{} (tool: {})", step.title.trim(), step.tool.trim());
            title.truncate(
                title
                    .char_indices()
                    .nth(240)
                    .map_or(title.len(), |(at, _)| at),
            );
            steps.push(ProcedureStep {
                id: StepId::parse(&format!("step-{:03}", index + 1))?,
                title,
                expects: BuildCommand::WORK_KINDS
                    .iter()
                    .map(|kind| (*kind).to_owned())
                    .collect(),
                required: true,
            });
        }
        steps.push(ProcedureStep {
            id: StepId::parse("assemble-and-finish")?,
            title: "Finish the build".to_owned(),
            expects: vec!["build.finish".to_owned()],
            required: true,
        });
        let product = content.product.as_str();
        let name = format!(
            "build-{}",
            product.get(..product.len().min(58)).unwrap_or(product)
        );
        let procedure = ProcedureContent {
            name: ProcedureId::parse(&name)?,
            parent: None,
            steps,
        };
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
