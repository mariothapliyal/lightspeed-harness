//! Builds: one unit, or one lot, of a product revision, and what actually
//! went into it.
//!
//! A build freezes the flattened lines it needs when it starts. Each line
//! then moves through a status, names where its items came from, and may
//! record a substitution with a reason. The as-built view and its
//! differences from the design are computed, never typed in. See
//! `docs/19-product-development.md`.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::SerialId;
use crate::ids::{ActorId, BuildId, Digest, ProcedureId, ProductId, RunId, StepId};
use crate::ledger::{ProcedureContent, ProcedureStep};
use crate::lots::{AssemblyPlan, Delivery, Install, UnitCommand, UnitEvent};
use crate::product::{micro_text, Decimal, Item, ProductEvent, ProductState, Route, Unit};
use crate::result::ToolResult;
use crate::sourcing::Env;
use crate::state::{nonblank, TenantState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    ToGet,
    Ordered,
    Received,
    ToMake,
    InWork,
    Made,
}

impl Status {
    pub(crate) fn first(route: Route) -> Self {
        match route {
            Route::Make => Self::ToMake,
            Route::Buy | Route::BuyCustom => Self::ToGet,
        }
    }

    /// The line's items are in hand.
    pub fn is_done(self) -> bool {
        matches!(self, Self::Received | Self::Made)
    }

    /// A line moves forward, or back one step when an order or a job is cancelled.
    fn may_follow(self, from: Self) -> bool {
        matches!(
            (from, self),
            (Self::ToGet, Self::Ordered | Self::Received)
                | (Self::Ordered, Self::Received | Self::ToGet)
                | (Self::ToMake, Self::InWork | Self::Made)
                | (Self::InWork, Self::Made | Self::ToMake)
        )
    }

    /// The in-hand status for a route.
    pub(crate) fn done_for(route: Route) -> Self {
        match route {
            Route::Make => Self::Made,
            Route::Buy | Route::BuyCustom => Self::Received,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ToGet => "to_get",
            Self::Ordered => "ordered",
            Self::Received => "received",
            Self::ToMake => "to_make",
            Self::InWork => "in_work",
            Self::Made => "made",
        }
    }
}

/// Where a line's items came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum Source {
    /// Bought against a recorded offer.
    Offer {
        offer: Digest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        order_reference: Option<String>,
    },
    /// Made in a recorded run.
    Run { run: RunId },
    /// Taken from stock on hand, with a note saying which.
    Stock { note: String },
}

/// One flattened line a build needs, frozen when the build starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedLine {
    pub item: Item,
    pub unit: Unit,
    pub route: Route,
    /// The amount for the whole build.
    pub need: Decimal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Substitution {
    /// What was used instead of the designed item.
    pub item: Item,
    pub reason: String,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusChange {
    pub status: Status,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildLine {
    pub planned: PlannedLine,
    pub status: Status,
    pub source: Option<Source>,
    pub substitution: Option<Substitution>,
    /// Every status the line has had, oldest first.
    pub history: Vec<StatusChange>,
    /// Arrivals of some of the line's items, each from one lot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deliveries: Vec<Delivery>,
    /// Which unit holds how much of which lot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub installed: Vec<Install>,
}

impl BuildLine {
    /// The item actually used: the substitute if there is one.
    pub(crate) fn used(&self) -> &Item {
        self.substitution
            .as_ref()
            .map_or(&self.planned.item, |substitution| &substitution.item)
    }

    /// Whether its recorded deliveries come to less than it needs. A line set
    /// in hand with no delivery recorded is taken at its word.
    pub(crate) fn is_short(&self) -> bool {
        !self.deliveries.is_empty() && self.received_micro() < u128::from(self.planned.need.micro())
    }
}

impl BuildRecord {
    /// The lines of a finished build that turned out short, in words. A
    /// delivery corrected after the build was finished can leave one.
    pub(crate) fn short_since_finished(&self) -> Option<String> {
        self.finished.as_ref()?;
        let short: Vec<String> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.is_short())
            .map(|(index, line)| {
                format!(
                    "line {index} has {} of {}",
                    micro_text(line.received_micro()),
                    micro_text(u128::from(line.planned.need.micro()))
                )
            })
            .collect();
        (!short.is_empty()).then(|| crate::hub::bounded_list(&short, ", ", "line(s)"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signed {
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildRecord {
    pub product_revision: Digest,
    /// How many units the build makes.
    pub quantity: u32,
    pub started: Signed,
    /// The run the build was started in, if any.
    pub run: Option<RunId>,
    pub lines: Vec<BuildLine>,
    pub finished: Option<Signed>,
    /// One serial number per unit, once assigned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub serials: Vec<SerialId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "build_event", rename_all = "snake_case")]
pub enum BuildEvent {
    Started {
        build: BuildId,
        product_revision: Digest,
        quantity: u32,
        run: Option<RunId>,
        lines: Vec<PlannedLine>,
        /// The digest of the lines, which are then left empty here, when
        /// they are too many for one entry. The product revision gives them
        /// again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lines_digest: Option<Digest>,
    },
    StatusSet {
        build: BuildId,
        /// Position in the build's frozen lines.
        line: usize,
        status: Status,
        source: Option<Source>,
    },
    Substituted {
        build: BuildId,
        line: usize,
        item: Item,
        reason: String,
    },
    Finished {
        build: BuildId,
    },
    /// A delivery, serial numbers, an install or an assembly plan.
    Units {
        record: UnitEvent,
    },
}

/// Names one line of a build by its item, and by unit and route when the
/// same item is on more than one line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineRef {
    pub item: Item,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<Unit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<Route>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum BuildCommand {
    Start {
        build: BuildId,
        revision: Digest,
        quantity: u32,
    },
    SetStatus {
        build: BuildId,
        line: LineRef,
        status: Status,
        source: Option<Source>,
    },
    /// Records that a different item was used on a line, with the reason.
    Substitute {
        build: BuildId,
        line: LineRef,
        with: Item,
        reason: String,
    },
    Finish {
        build: BuildId,
    },
    /// Reads what went into a build and how it differs from the design.
    AsBuilt {
        build: BuildId,
    },
    /// Drafts an assembly procedure for the run ledger from a product revision.
    DraftProcedure {
        revision: Digest,
    },
    /// A delivery, serial number, install, lot or assembly plan command.
    Units(UnitCommand),
}

impl BuildEvent {
    /// A stored file the event names, which must be read intact when it is written.
    pub fn artifact(&self) -> Option<&Digest> {
        match self {
            Self::Substituted {
                item: Item::External(artifact),
                ..
            } => Some(artifact),
            _ => None,
        }
    }
}

impl BuildCommand {
    /// The command kinds a step of assembly work may use.
    pub(crate) const WORK_KINDS: [&'static str; 5] = [
        "build.set_status",
        "build.receive",
        "build.install",
        "build.substitute",
        "offer.record",
    ];
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildState {
    pub builds: BTreeMap<BuildId, BuildRecord>,
    /// The order of assembly for a product revision, by revision.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assembly: BTreeMap<Digest, AssemblyPlan>,
}

/// A source names something recorded, for the item actually used.
pub(crate) fn check_source(
    source: &Source,
    used: &Item,
    products: &ProductState,
    tenant: &TenantState,
) -> Result<()> {
    match source {
        Source::Offer {
            offer,
            order_reference,
        } => {
            let known = products
                .sourcing
                .offers
                .get(offer)
                .ok_or_else(|| Error::not_found("offer", offer))?;
            if &known.content.spec.item != used {
                return Err(Error::invalid(
                    "source",
                    format!("offer {offer} is for a different item; record a substitution first if another item was used"),
                ));
            }
            match order_reference {
                Some(reference) => nonblank("order reference", reference),
                None => Ok(()),
            }
        }
        Source::Run { run } => {
            if tenant.ledger.runs.contains_key(run) {
                Ok(())
            } else {
                Err(Error::not_found("run", run))
            }
        }
        Source::Stock { note } => nonblank("stock note", note),
    }
}

impl BuildState {
    pub fn is_empty(&self) -> bool {
        self.builds.is_empty() && self.assembly.is_empty()
    }

    pub(crate) fn build(&self, build: &BuildId) -> Result<&BuildRecord> {
        self.builds
            .get(build)
            .ok_or_else(|| Error::not_found("build", build))
    }

    /// A line of a build that is not finished.
    pub(crate) fn open_line<'a>(
        &'a self,
        build: &BuildId,
        line: usize,
    ) -> Result<(&'a BuildRecord, &'a BuildLine)> {
        let found = self.line(build, line)?;
        if found.0.finished.is_some() {
            return Err(Error::invalid(
                "build",
                format!("{build} is finished and takes no more changes, but for a correction or a replacement delivery with its reason"),
            ));
        }
        Ok(found)
    }

    pub(crate) fn line<'a>(
        &'a self,
        build: &BuildId,
        line: usize,
    ) -> Result<(&'a BuildRecord, &'a BuildLine)> {
        let record = self.build(build)?;
        let found = record
            .lines
            .get(line)
            .ok_or_else(|| Error::invalid("build line", format!("{build} has no line {line}")))?;
        Ok((record, found))
    }

    /// Checks that `record` is allowed, before it is written and on replay.
    pub fn check(
        &self,
        record: &BuildEvent,
        products: &ProductState,
        tenant: &TenantState,
    ) -> Result<()> {
        match record {
            BuildEvent::Started {
                build,
                product_revision,
                quantity,
                run,
                lines,
                lines_digest,
            } => {
                if self.builds.contains_key(build) {
                    return Err(Error::invalid(
                        "build id",
                        format!("build {build} already exists"),
                    ));
                }
                if let Some(run) = run {
                    if !tenant.ledger.runs.contains_key(run) {
                        return Err(Error::not_found("run", run));
                    }
                }
                let planned = planned_lines(products, product_revision, *quantity)?;
                let same = match lines_digest {
                    None => lines == &planned,
                    Some(digest) => lines.is_empty() && digest == &canonical::digest(&planned)?,
                };
                if !same {
                    return Err(Error::invalid(
                        "build",
                        "its lines are not the product revision's flattened lines at this quantity",
                    ));
                }
                Ok(())
            }
            BuildEvent::StatusSet {
                build,
                line,
                status,
                source,
            } => {
                let (_, found) = self.open_line(build, *line)?;
                if !status.may_follow(found.status) {
                    return Err(Error::invalid(
                        "status",
                        format!(
                            "a line that is {} cannot become {}",
                            found.status.as_str(),
                            status.as_str()
                        ),
                    ));
                }
                if status.is_done() && found.standing_deliveries().next().is_some() {
                    let need = u128::from(found.planned.need.micro());
                    if found.received_micro() < need {
                        return Err(Error::invalid(
                            "status",
                            format!(
                                "the line has recorded deliveries of {} of {}; record the rest with build.receive",
                                micro_text(found.received_micro()),
                                micro_text(need)
                            ),
                        ));
                    }
                }
                match source {
                    None if status.is_done() => Err(Error::invalid(
                        "source",
                        format!(
                            "a line cannot be {} without saying where its items came from: an offer, a run or stock",
                            status.as_str()
                        ),
                    )),
                    None => Ok(()),
                    Some(source) => check_source(source, found.used(), products, tenant),
                }
            }
            BuildEvent::Units { record } => self.check_units(record, products, tenant),
            BuildEvent::Substituted {
                build,
                line,
                item,
                reason,
            } => {
                let (_, found) = self.open_line(build, *line)?;
                if found.status.is_done() {
                    return Err(Error::invalid(
                        "substitution",
                        format!("the line is already {}", found.status.as_str()),
                    ));
                }
                if found.standing_deliveries().next().is_some()
                    || found.standing_installs().next().is_some()
                {
                    return Err(Error::invalid(
                        "substitution",
                        "the line already has deliveries or installs of its item; a substitution is recorded before items arrive",
                    ));
                }
                if item == &found.planned.item {
                    if found.substitution.is_none() {
                        return Err(Error::invalid(
                            "substitution",
                            "the item is the designed one, so nothing was substituted",
                        ));
                    }
                    // Naming the designed item again withdraws the substitution.
                    return nonblank("reason", reason);
                }
                if let Item::ProductRevision(_) = item {
                    return Err(Error::invalid(
                        "substitution",
                        "a sub-assembly is built from its own lines; substitute those",
                    ));
                }
                products.require_usable(item, tenant)?;
                nonblank("reason", reason)
            }
            BuildEvent::Finished { build } => {
                let record = self.build(build)?;
                if record.finished.is_some() {
                    return Err(Error::invalid(
                        "build",
                        format!("{build} is already finished"),
                    ));
                }
                let open = record
                    .lines
                    .iter()
                    .filter(|line| !line.status.is_done())
                    .count();
                if open > 0 {
                    return Err(Error::invalid(
                        "build",
                        format!("{open} line(s) are not yet received or made; read build.as_built"),
                    ));
                }
                Ok(())
            }
        }
    }

    pub fn apply(&mut self, record: &BuildEvent, actor: &ActorId, at_ms: u64) {
        let signed = || Signed {
            by: actor.clone(),
            at_ms,
        };
        match record {
            BuildEvent::Started {
                build,
                product_revision,
                quantity,
                run,
                lines,
                ..
            } => {
                self.builds.insert(
                    build.clone(),
                    BuildRecord {
                        product_revision: product_revision.clone(),
                        quantity: *quantity,
                        started: signed(),
                        run: run.clone(),
                        lines: lines
                            .iter()
                            .map(|planned| BuildLine {
                                planned: planned.clone(),
                                status: Status::first(planned.route),
                                source: None,
                                substitution: None,
                                history: Vec::new(),
                                deliveries: Vec::new(),
                                installed: Vec::new(),
                            })
                            .collect(),
                        finished: None,
                        serials: Vec::new(),
                    },
                );
            }
            BuildEvent::StatusSet {
                build,
                line,
                status,
                source,
            } => {
                if let Some(found) = self.line_mut(build, *line) {
                    found.status = *status;
                    if source.is_some() {
                        found.source.clone_from(source);
                    }
                    // A cancelled order or job no longer has a source.
                    if matches!(status, Status::ToGet | Status::ToMake) {
                        found.source = None;
                    }
                    found.history.push(StatusChange {
                        status: *status,
                        by: actor.clone(),
                        at_ms,
                    });
                }
            }
            BuildEvent::Substituted {
                build,
                line,
                item,
                reason,
            } => {
                if let Some(found) = self.line_mut(build, *line) {
                    found.keep_items();
                    found.substitution = (item != &found.planned.item).then(|| Substitution {
                        item: item.clone(),
                        reason: reason.clone(),
                        by: actor.clone(),
                        at_ms,
                    });
                    // A source named for the designed item no longer applies.
                    found.source = None;
                }
            }
            BuildEvent::Finished { build } => {
                if let Some(record) = self.builds.get_mut(build) {
                    record.finished = Some(signed());
                }
            }
            BuildEvent::Units { record } => self.apply_units(record, actor, at_ms),
        }
    }

    pub(crate) fn line_mut(&mut self, build: &BuildId, line: usize) -> Option<&mut BuildLine> {
        self.builds.get_mut(build)?.lines.get_mut(line)
    }

    /// Finds the one line a reference names.
    pub(crate) fn resolve(&self, build: &BuildId, line: &LineRef) -> Result<usize> {
        let record = self.build(build)?;
        let matches: Vec<usize> = record
            .lines
            .iter()
            .enumerate()
            .filter(|(_, found)| {
                found.planned.item == line.item
                    && line.unit.is_none_or(|unit| unit == found.planned.unit)
                    && line.route.is_none_or(|route| route == found.planned.route)
            })
            .map(|(index, _)| index)
            .collect();
        match matches.as_slice() {
            [index] => Ok(*index),
            [] => Err(Error::invalid(
                "build line",
                format!(
                    "build {build} has no line for that item; read build.as_built for its lines"
                ),
            )),
            _ => Err(Error::invalid(
                "build line",
                "the item is on more than one line; also give the unit or the route",
            )),
        }
    }
}

/// One step of assembly work, its title cut to `chars` characters.
pub(crate) fn work_step(id: &str, mut title: String, chars: usize) -> Result<ProcedureStep> {
    title.truncate(
        title
            .char_indices()
            .nth(chars)
            .map_or(title.len(), |(at, _)| at),
    );
    Ok(ProcedureStep {
        id: StepId::parse(id)?,
        title,
        expects: BuildCommand::WORK_KINDS
            .iter()
            .map(|kind| (*kind).to_owned())
            .collect(),
        required: true,
    })
}

/// A drafted build procedure for a product: a start step, the work steps,
/// then a finish step titled `finish`.
pub(crate) fn build_procedure(
    product: &ProductId,
    work: Vec<ProcedureStep>,
    finish: &str,
) -> Result<ProcedureContent> {
    let mut steps = vec![ProcedureStep {
        id: StepId::parse("start-build")?,
        title: "Start the build".to_owned(),
        expects: vec!["build.start".to_owned(), "build.assign_serials".to_owned()],
        required: true,
    }];
    steps.extend(work);
    steps.push(ProcedureStep {
        id: StepId::parse("assemble-and-finish")?,
        title: finish.to_owned(),
        expects: vec!["build.finish".to_owned()],
        required: true,
    });
    let product = product.as_str();
    let name = format!(
        "build-{}",
        product.get(..product.len().min(58)).unwrap_or(product)
    );
    Ok(ProcedureContent {
        name: ProcedureId::parse(&name)?,
        parent: None,
        steps,
    })
}

/// The most lines the entry that starts a build lists, well inside the size
/// of a log entry. A longer list is named by its digest.
const MAX_LISTED_LINES: usize = 1_000;

/// `record` with its lines, where its entry names them only by digest.
pub(crate) fn with_lines<'a>(
    products: &ProductState,
    record: &'a BuildEvent,
) -> Cow<'a, BuildEvent> {
    let BuildEvent::Started {
        product_revision,
        quantity,
        lines_digest: Some(_),
        ..
    } = record
    else {
        return Cow::Borrowed(record);
    };
    let mut full = record.clone();
    // The check before this read the same lines, so they are there.
    if let (BuildEvent::Started { lines, .. }, Ok(planned)) = (
        &mut full,
        planned_lines(products, product_revision, *quantity),
    ) {
        *lines = planned;
    }
    Cow::Owned(full)
}

/// The flattened lines of a product revision, with each amount for `quantity` units.
fn planned_lines(
    products: &ProductState,
    revision: &Digest,
    quantity: u32,
) -> Result<Vec<PlannedLine>> {
    if quantity == 0 {
        return Err(Error::invalid("build quantity", "it is zero"));
    }
    products
        .flatten(revision)?
        .into_iter()
        .map(|(item, route, per_unit)| {
            let total = per_unit
                .value
                .micro()
                .checked_mul(u64::from(quantity))
                .ok_or_else(|| {
                    Error::invalid("build quantity", "a line's total is too large to hold")
                })?;
            Ok(PlannedLine {
                item,
                unit: per_unit.unit,
                route,
                need: Decimal::from_micro(total),
            })
        })
        .collect()
}

impl ProductState {
    /// Works out what a build command will record and what it replies.
    pub(crate) fn plan_build(
        &self,
        command: BuildCommand,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Option<ProductEvent>, ToolResult)> {
        let event = |record| Some(ProductEvent::Build { record });
        match command {
            BuildCommand::Start {
                build,
                revision,
                quantity,
            } => {
                let lines = planned_lines(self, &revision, quantity)?;
                let result = ToolResult::success(format!(
                    "Started build {build} of {quantity} unit(s) with {} line(s) to get or make.",
                    lines.len()
                ))
                .meta("build", build.as_str())
                .meta("product_revision", revision.as_str())
                .next("Set each line's status with build.set_status as items are ordered, received or made.");
                let (lines, lines_digest) = if lines.len() > MAX_LISTED_LINES {
                    (Vec::new(), Some(canonical::digest(&lines)?))
                } else {
                    (lines, None)
                };
                Ok((
                    event(BuildEvent::Started {
                        build,
                        product_revision: revision,
                        quantity,
                        run: env.run.cloned(),
                        lines,
                        lines_digest,
                    }),
                    result,
                ))
            }
            BuildCommand::SetStatus {
                build,
                line,
                status,
                source,
            } => {
                let index = self.builds.resolve(&build, &line)?;
                let result = ToolResult::success(format!(
                    "Line {index} of build {build} is now {}.",
                    status.as_str()
                ))
                .meta("build", build.as_str())
                .meta("line", index);
                Ok((
                    event(BuildEvent::StatusSet {
                        build,
                        line: index,
                        status,
                        source,
                    }),
                    result,
                ))
            }
            BuildCommand::Substitute {
                build,
                line,
                with,
                reason,
            } => {
                let index = self.builds.resolve(&build, &line)?;
                let result = ToolResult::success(if with == line.item {
                    format!("Withdrew the substitution on line {index} of build {build}; the line uses the designed item again.")
                } else {
                    format!("Recorded a substitution on line {index} of build {build}. It shows as a difference from the design in build.as_built.")
                })
                .meta("build", build.as_str())
                .meta("line", index);
                Ok((
                    event(BuildEvent::Substituted {
                        build,
                        line: index,
                        item: with,
                        reason,
                    }),
                    result,
                ))
            }
            BuildCommand::Finish { build } => {
                let mut result = ToolResult::success(format!("Finished build {build}."))
                    .meta("build", build.as_str())
                    .next("Read what went into it with build.as_built.");
                if let Some(untraced) = self.untraced(self.builds.build(&build)?, tenant) {
                    result.findings.push(format!(
                        "{untraced} A finished build takes no serial number or first install, so a recall cannot find these."
                    ));
                }
                Ok((event(BuildEvent::Finished { build }), result))
            }
            BuildCommand::Units(command) => self.plan_units(command, tenant, env),
            BuildCommand::AsBuilt { build } => Ok((None, self.as_built(&build, tenant)?)),
            BuildCommand::DraftProcedure { revision } => {
                Ok((None, self.draft_procedure(&revision, tenant)?))
            }
        }
    }

    fn as_built(&self, build: &BuildId, tenant: &TenantState) -> Result<ToolResult> {
        let record = self.builds.build(build)?;
        let mut lines = Vec::new();
        let mut differences = Vec::new();
        let mut open = Vec::new();
        for (index, line) in record.lines.iter().enumerate() {
            let mut entry = self.describe(&line.planned.item, tenant);
            let name = ProductState::label(&entry, &line.planned.item);
            entry["line"] = json!(index);
            entry["route"] = json!(line.planned.route);
            entry["need"] = json!({ "value": line.planned.need, "unit": line.planned.unit });
            entry["status"] = json!(line.status);
            entry["source"] = json!(line.source);
            entry["history"] = json!(line.history);
            entry["received"] = json!(micro_text(line.received_micro()));
            entry["deliveries"] = json!(line.deliveries);
            entry["installed"] = json!(line.installed);
            entry["as_designed"] = json!(line.substitution.is_none());
            if let Some(substitution) = &line.substitution {
                let used = self.describe(&substitution.item, tenant);
                differences.push(json!({
                    "line": index,
                    "designed": { "item": line.planned.item, "name": name },
                    "used": used,
                    "reason": substitution.reason,
                    "by": substitution.by,
                    "at_ms": substitution.at_ms,
                }));
                entry["used"] = used;
            }
            if !line.status.is_done() || line.is_short() {
                open.push(json!({ "line": index, "name": name, "status": line.status }));
            }
            lines.push(entry);
        }
        let complete = open.is_empty();
        let mut result = ToolResult::success(format!(
            "Build {build}: {} of {} line(s) in hand, {} difference(s) from the design{}.",
            record.lines.len() - open.len(),
            record.lines.len(),
            differences.len(),
            if record.finished.is_some() {
                "; finished"
            } else {
                ""
            }
        ))
        .meta("build", build.as_str())
        .meta("product_revision", record.product_revision.as_str())
        .meta("quantity", record.quantity)
        .meta("started", json!(record.started))
        .meta("finished", json!(record.finished))
        .meta("run", json!(record.run))
        .meta("all_lines_in_hand", complete)
        .meta("lines", lines)
        .meta("serials", json!(record.serials))
        .meta("units", BuildState::units_view(record))
        .meta("open", json!(open));
        for difference in &differences {
            result.findings.push(format!(
                "Line {}: {} was designed; {} was used. Reason: {}",
                difference["line"],
                difference["designed"]["name"].as_str().unwrap_or_default(),
                difference["used"]["name"]
                    .as_str()
                    .unwrap_or("another item"),
                difference["reason"].as_str().unwrap_or_default()
            ));
        }
        if let Some(short) = record.short_since_finished() {
            result.findings.push(format!(
                "The build is finished, but short of what it needs: {short}."
            ));
            result = result.next(
                "Record what did arrive with build.receive and a reason. Until then the build does not count at the pilot gate.",
            );
        }
        for (index, line) in record.lines.iter().enumerate() {
            for (what, at, correction) in line.corrections() {
                result.findings.push(format!(
                    "Line {index}: {what} {at} was corrected by {}. Reason: {}",
                    correction.signed.by, correction.reason
                ));
            }
        }
        if complete && record.finished.is_none() {
            if let Some(untraced) = self.untraced(record, tenant) {
                result = result.next(format!(
                    "{untraced} Record them with build.assign_serials and build.install before the build is finished, if a lot must be traced to its units."
                ));
            }
        }
        Ok(result.meta("differences", differences))
    }

    /// What of a build no lot lookup could find: units with no serial
    /// number, or lines whose units do not hold all they take. `None` when
    /// every unit is accounted for.
    fn untraced(&self, record: &BuildRecord, tenant: &TenantState) -> Option<String> {
        if record.serials.is_empty() {
            return Some(format!(
                "None of the {} unit(s) has a serial number, so no lot is traced to a unit.",
                record.quantity
            ));
        }
        let short: Vec<String> = record
            .lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                let units: Vec<&str> = record
                    .serials
                    .iter()
                    .filter(|serial| line.installed_in(serial) < record.per_unit(line))
                    .map(|serial| serial.as_str())
                    .collect();
                let entry = self.describe(line.used(), tenant);
                (!units.is_empty()).then(|| {
                    format!(
                        "line {index} ({}) of unit(s) {}",
                        ProductState::label(&entry, line.used()),
                        units.join(", ")
                    )
                })
            })
            .collect();
        (!short.is_empty()).then(|| {
            format!(
                "No install, or not all of it, is recorded for {}.",
                crate::hub::bounded_list(&short, "; ", "line(s)")
            )
        })
    }

    /// One step per line to get or make, then a step to finish. It is a
    /// draft: a person follows it once and its deviations show where it is wrong.
    fn draft_procedure(&self, revision: &Digest, tenant: &TenantState) -> Result<ToolResult> {
        if let Some(plan) = self
            .builds
            .assembly
            .get(revision)
            .filter(|plan| plan.confirmed.is_some())
        {
            return self.draft_from_plan(revision, plan);
        }
        let content = self.revision(revision)?;
        let lines = planned_lines(self, revision, 1)?;
        // A proposed order that no named person has confirmed yet, to read before confirming.
        let proposed = self
            .builds
            .assembly
            .get(revision)
            .map(|plan| -> Result<Value> {
                Ok(json!({ "plan": crate::lots::plan_digest(&plan.steps)?, "steps": plan.steps, "proposed": plan.proposed }))
            })
            .transpose()?;
        if lines.len() > crate::lots::MAX_ASSEMBLY_STEPS {
            if let Some(proposed) = proposed {
                // Too many lines for one step each, but the proposed order can still be read.
                return Ok(ToolResult::success(format!(
                    "The product revision has {} lines, more than the {} a procedure of one step per line holds, so no procedure is drafted until a named person confirms the proposed order. Here it is to read.",
                    lines.len(),
                    crate::lots::MAX_ASSEMBLY_STEPS
                ))
                .meta("product_revision", revision.as_str())
                .meta("proposed_plan", proposed)
                .next("A named person confirms the proposed order with build.confirm_assembly, naming its plan digest; then draft the procedure again."));
            }
            return Err(Error::invalid(
                "procedure",
                format!(
                    "the product revision has {} lines, more than the {} a procedure of one step per line holds; propose an order that groups them with build.plan_assembly and have a named person confirm it",
                    lines.len(),
                    crate::lots::MAX_ASSEMBLY_STEPS
                ),
            ));
        }
        let mut steps = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let described: Value = self.describe(&line.item, tenant);
            let name = ProductState::label(&described, &line.item);
            let verb = if line.route == Route::Make {
                "Make"
            } else {
                "Get"
            };
            let title = format!(
                "{verb} {} {} of {name} per unit",
                line.need,
                line.unit.as_str()
            );
            steps.push(work_step(&format!("line-{:03}", index + 1), title, 200)?);
        }
        let procedure = build_procedure(
            &content.product,
            steps,
            "Assemble the unit and finish the build",
        )?;
        let mut result = ToolResult::success(format!(
            "Drafted an assembly procedure with {} step(s). It is a draft until a person has followed it once.",
            procedure.steps.len()
        ))
        .meta("product_revision", revision.as_str())
        .meta("procedure", serde_json::to_value(&procedure)?)
        .next("Review it, then register it with the run ledger and start a run.");
        if let Some(proposed) = proposed {
            result = result.meta("proposed_plan", proposed);
        }
        Ok(result)
    }
}
