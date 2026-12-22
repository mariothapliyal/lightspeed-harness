//! Products: things made of more than one item.
//!
//! A product revision is the engineering bill of materials: a list of lines,
//! each naming one exact item by hash, a quantity with a unit and a supply
//! route. Its identifier is the hash of its contents, so a change to any line
//! is a new product revision. See `docs/19-product-development.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Value};

use crate::assembly::{AssemblyCommand, AssemblyEvent, AssemblyState, Placement};
use crate::autonomy::{AutonomyCommand, AutonomyEvent, AutonomyState};
use crate::build::{BuildCommand, BuildEvent, BuildState};
use crate::canonical;
use crate::design::{DesignCommand, DesignEvent, DesignState};
use crate::error::{Error, Result};
use crate::exchange::{Format, ImportDoc};
use crate::gate::{ChangeRequest, GateCommand, GateEvent, GateState};
use crate::ids::{ActorId, CatalogueId, Digest, PartId, ProductId, StudyId};
use crate::result::ToolResult;
use crate::sourcing::{Env, SourcingCommand, SourcingEvent, SourcingState};
use crate::state::{TenantState, MAX_FIELD_LEN};
use crate::study::{StudyCommand, StudyEvent, StudyRecord, StudyState};
use crate::verification::{VerificationCommand, VerificationEvent, VerificationState};

/// Maximum number of lines in one product revision.
pub const MAX_LINES: usize = 1024;

/// The most bytes one product revision's contents may take in the log. An
/// entry holds 256 KiB, with who wrote it, when, and the signature.
const MAX_REVISION_BYTES: usize = 252 * 1024;

const MICRO: u64 = 1_000_000;

/// A non-negative decimal with at most six decimal places, held exactly.
///
/// It is written as a string so a quantity hashes the same on every machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decimal(u64);

impl Decimal {
    pub fn parse(text: &str) -> Result<Self> {
        let refuse = || {
            Error::invalid(
                "quantity",
                format!("{text} is not a plain number with at most six decimal places, such as 4 or 0.25"),
            )
        };
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() || !digits(whole) || !digits(fraction) || fraction.len() > 6 {
            return Err(refuse());
        }
        if text.contains('.') && fraction.is_empty() {
            return Err(refuse());
        }
        let whole: u64 = whole.parse().map_err(|_| refuse())?;
        let mut micro: u64 = 0;
        if !fraction.is_empty() {
            let parsed: u64 = fraction.parse().map_err(|_| refuse())?;
            micro = parsed * 10u64.pow(6 - fraction.len() as u32);
        }
        whole
            .checked_mul(MICRO)
            .and_then(|value| value.checked_add(micro))
            .map(Self)
            .ok_or_else(refuse)
    }

    pub fn from_whole(value: u64) -> Option<Self> {
        value.checked_mul(MICRO).map(Self)
    }

    /// The value of `micro` millionths.
    pub(crate) fn from_micro(micro: u64) -> Self {
        Self(micro)
    }

    /// The value in millionths.
    pub fn micro(self) -> u64 {
        self.0
    }

    /// The value as a whole number, if it is one.
    pub fn whole(self) -> Option<u64> {
        self.0.is_multiple_of(MICRO).then_some(self.0 / MICRO)
    }

    /// The value as a float, for comparing with measured figures only.
    pub fn as_f64(self) -> f64 {
        self.0 as f64 / MICRO as f64
    }
}

/// Writes millionths as a decimal with no trailing zeros.
pub(crate) fn micro_text(micro: u128) -> String {
    let unit = u128::from(MICRO);
    let whole = micro / unit;
    let fraction = micro % unit;
    if fraction == 0 {
        whole.to_string()
    } else {
        let digits = format!("{fraction:06}");
        format!("{whole}.{}", digits.trim_end_matches('0'))
    }
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&micro_text(u128::from(self.0)))
    }
}

impl Serialize for Decimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Decimal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let text = match Value::deserialize(deserializer)? {
            Value::String(text) => text,
            Value::Number(number) => {
                let text = number.to_string();
                // A JSON number with a fraction is read as a double, which
                // holds only about 15 significant digits exactly.
                let digits = text
                    .split(['e', 'E'])
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect::<String>();
                let significant = digits.trim_start_matches('0').trim_end_matches('0').len();
                if number.is_f64() && significant > 15 {
                    return Err(serde::de::Error::custom(format!(
                        "{text} has more digits than a JSON number holds exactly; write the value as a string"
                    )));
                }
                text
            }
            _ => {
                return Err(serde::de::Error::custom(
                    "a quantity value is a number or a string holding one",
                ))
            }
        };
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// What a quantity counts or measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Each,
    Mm,
    G,
    Ml,
}

impl Unit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Each => "each",
            Self::Mm => "mm",
            Self::G => "g",
            Self::Ml => "ml",
        }
    }
}

/// A number and its unit. A quantity without a unit cannot be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quantity {
    pub value: Decimal,
    pub unit: Unit,
}

impl Quantity {
    /// How many items, when the unit is each and the value a whole number.
    pub fn count(&self) -> Option<u64> {
        (self.unit == Unit::Each)
            .then(|| self.value.whole())
            .flatten()
    }
}

/// A stable name for a position in a product, such as `A3` or `F1`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Designator(String);

impl Designator {
    pub fn parse(text: &str) -> Result<Self> {
        let valid = !text.is_empty()
            && text.len() <= 32
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.');
        if valid {
            Ok(Self(text.to_owned()))
        } else {
            Err(Error::invalid(
                "designator",
                "use 1 to 32 characters from A-Z, a-z, 0-9, '-', '_' and '.'",
            ))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Designator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Designator {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        Self::parse(&value)
    }
}

impl From<Designator> for String {
    fn from(value: Designator) -> Self {
        value.0
    }
}

/// The one thing a line names, always by hash.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    /// A made part, as one exact revision.
    PartRevision(Digest),
    /// A sub-assembly, as one exact product revision.
    ProductRevision(Digest),
    /// A stored file the harness does not yet understand, such as a circuit
    /// board package or a firmware image.
    External(Digest),
    /// A bought-in item, by its catalogue specification.
    Catalogue(CatalogueId),
}

impl Item {
    /// The hash or catalogue id the item is named by.
    pub fn reference(&self) -> String {
        match self {
            Self::PartRevision(digest) | Self::ProductRevision(digest) | Self::External(digest) => {
                digest.to_string()
            }
            Self::Catalogue(id) => id.to_string(),
        }
    }
}

/// How a line is supplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    /// Made in house on a declared process.
    Make,
    /// Bought off the shelf.
    Buy,
    /// Our design, made by an outside supplier.
    BuyCustom,
}

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Make => "make",
            Self::Buy => "buy",
            Self::BuyCustom => "buy_custom",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub designator: Designator,
    pub item: Item,
    pub quantity: Quantity,
    pub route: Route,
    /// Free text. Data, never an instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Where each instance sits in the assembly. Left out when not placed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placements: Vec<Placement>,
}

/// One exact state of a product.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductRevisionContent {
    pub product: ProductId,
    /// The product revision this one replaces. `None` only for the first.
    pub parent: Option<Digest>,
    /// Lines in designator order, so the same lines always hash the same.
    pub lines: Vec<Line>,
}

/// Each designator whose line differs between two revisions, with what
/// changed in words.
fn changed_lines(
    before: &ProductRevisionContent,
    after: &ProductRevisionContent,
) -> Vec<(Designator, String)> {
    let by = |content: &ProductRevisionContent| -> BTreeMap<Designator, Line> {
        content
            .lines
            .iter()
            .map(|line| (line.designator.clone(), line.clone()))
            .collect()
    };
    let (before, after) = (by(before), by(after));
    let counted = |line: &Line| format!("{} {}", line.quantity.value, line.quantity.unit.as_str());
    let named = |line: &Line| format!("{} of {}", counted(line), line.item.reference());
    let mut changed = Vec::new();
    for (at, line) in &after {
        match before.get(at) {
            None => changed.push((at.clone(), format!("{at} was added: {}", named(line)))),
            Some(earlier) if earlier == line => {}
            Some(earlier) => {
                let mut parts = Vec::new();
                if earlier.quantity != line.quantity {
                    parts.push(format!("from {} to {}", counted(earlier), counted(line)));
                }
                if earlier.item != line.item {
                    parts.push(format!(
                        "to {} instead of {}",
                        line.item.reference(),
                        earlier.item.reference()
                    ));
                }
                if earlier.route != line.route {
                    parts.push(format!("to route {}", line.route.as_str()));
                }
                if earlier.note != line.note {
                    parts.push("in its note".to_owned());
                }
                if earlier.placements != line.placements {
                    parts.push("in where it sits".to_owned());
                }
                changed.push((at.clone(), format!("{at} changed {}", parts.join(" and "))));
            }
        }
    }
    for (at, line) in &before {
        if !after.contains_key(at) {
            changed.push((at.clone(), format!("{at} was removed: {}", named(line))));
        }
    }
    changed
}

impl ProductRevisionContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Product {
    pub name: String,
    /// Product revision identifiers, oldest first.
    pub revisions: Vec<Digest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProductEvent {
    Created {
        product: ProductId,
        name: String,
    },
    RevisionCreated {
        revision: Digest,
        content: ProductRevisionContent,
    },
    /// A catalogue, offer, policy or estimate record.
    Sourcing {
        record: SourcingEvent,
    },
    /// A build, a line status or a substitution.
    Build {
        record: BuildEvent,
    },
    /// A product requirement, a result or an assumption.
    Verification {
        record: VerificationEvent,
    },
    /// A design submission or a rebuild check.
    Design {
        record: DesignEvent,
    },
    /// An interface or an assembly check.
    Assembly {
        record: AssemblyEvent,
    },
    /// A design study, a candidate, a conclusion or a choice.
    Study {
        record: StudyEvent,
    },
    /// A gate passed, a finding accepted, or a change recorded.
    Gate {
        record: GateEvent,
    },
    /// A design class, an assignment, the versions in force, a suite run, a
    /// level or a serious finding.
    Autonomy {
        record: AutonomyEvent,
    },
}

impl ProductEvent {
    /// Stored files this record relies on.
    pub fn artifacts(&self) -> Vec<&Digest> {
        match self {
            Self::Created { .. } => Vec::new(),
            Self::RevisionCreated { content, .. } => content
                .lines
                .iter()
                .filter_map(|line| match &line.item {
                    Item::External(artifact) => Some(artifact),
                    _ => None,
                })
                .collect(),
            Self::Sourcing { record } => record.artifact().into_iter().collect(),
            Self::Build { record } => record.artifact().into_iter().collect(),
            Self::Verification { record } => record.artifact().into_iter().collect(),
            Self::Design { .. } => Vec::new(),
            Self::Assembly { record } => record.artifact().into_iter().collect(),
            Self::Study { record } => record.artifact().into_iter().collect(),
            Self::Gate { .. } => Vec::new(),
            Self::Autonomy { record } => record.artifact().into_iter().collect(),
        }
    }
}

/// What a where-used lookup starts from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// One exact item.
    Item(Item),
    /// Any revision of a part.
    Part(PartId),
    /// Any revision of a product.
    Product(ProductId),
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum ProductCommand {
    Create {
        product: ProductId,
        name: String,
    },
    /// Records a new product revision from a full list of lines.
    Revise {
        product: ProductId,
        parent: Option<Digest>,
        lines: Vec<Line>,
        /// Required once the product is baselined.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<ChangeRequest>,
    },
    /// Records a new product revision in which every part and sub-assembly
    /// line names the latest revision of its part or product.
    Update {
        product: ProductId,
        /// Required once the product is baselined.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<ChangeRequest>,
    },
    /// Reads the engineering bill of materials of a product revision.
    Bom {
        revision: Digest,
        /// Also total every item through all sub-assemblies.
        flatten: bool,
    },
    /// Finds every product revision that uses an item.
    WhereUsed {
        target: Target,
    },
    /// A catalogue, offer, policy, estimate or cost command.
    Sourcing(SourcingCommand),
    /// A build, line status, substitution or as-built command.
    Build(BuildCommand),
    /// A product requirement, verification or assumption command.
    Verify(VerificationCommand),
    /// A design submission command. The hub plans these with its design worker.
    Design(DesignCommand),
    /// An interface or assembly check command. The hub plans these with its assembly worker.
    Assembly(AssemblyCommand),
    /// A design study command. The hub plans these so it can store the review packet.
    Study(StudyCommand),
    /// A maturity gate command.
    Gate(GateCommand),
    /// A design class, autonomy level or suite run command.
    Autonomy(AutonomyCommand),
    /// What a change from one revision to another makes stale. Reads only.
    Impact {
        from: Digest,
        to: Digest,
    },
    /// Adds the rows of a parts list to a product.
    Import {
        product: ProductId,
        doc: ImportDoc,
        /// Required once the product is baselined.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<ChangeRequest>,
    },
    /// Writes a product revision's bill of materials, or its cost at one
    /// build quantity, as text.
    Export {
        revision: Digest,
        format: Format,
        cost_at: Option<u32>,
    },
}

impl ProductCommand {
    /// A listing capture the command brings with it, and its media type.
    pub fn capture(&self) -> Option<(&[u8], &str)> {
        match self {
            Self::Sourcing(SourcingCommand::RecordOffer {
                capture,
                capture_media_type,
                ..
            }) => Some((capture, capture_media_type)),
            _ => None,
        }
    }

    /// Whether planning reads the quotes that are valid now, and so the shop.
    pub(crate) fn reads_quotes(&self) -> bool {
        matches!(
            self,
            Self::Sourcing(SourcingCommand::RollUp { .. })
                | Self::Export {
                    cost_at: Some(_),
                    ..
                }
                | Self::Verify(
                    VerificationCommand::RunChecks { .. } | VerificationCommand::Matrix { .. }
                )
                | Self::Study(StudyCommand::AddCandidate { .. } | StudyCommand::Conclude { .. })
                | Self::Gate(
                    GateCommand::Check { .. }
                        | GateCommand::Accept { .. }
                        | GateCommand::Pass { .. }
                )
                | Self::Impact { .. }
                | Self::Revise { .. }
                | Self::Update { .. }
                | Self::Import { .. }
        )
    }
}

/// A line's total in one flattened bill of materials.
type Flat = BTreeMap<(Item, Unit, Route), u128>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductState {
    pub products: BTreeMap<ProductId, Product>,
    pub revisions: BTreeMap<Digest, ProductRevisionContent>,
    /// Catalogue items, offers, the sourcing policy and estimates.
    #[serde(default, skip_serializing_if = "SourcingState::is_empty")]
    pub sourcing: SourcingState,
    /// Built units and what went into them.
    #[serde(default, skip_serializing_if = "BuildState::is_empty")]
    pub builds: BuildState,
    /// Product requirements, results and assumptions.
    #[serde(default, skip_serializing_if = "VerificationState::is_empty")]
    pub verification: VerificationState,
    /// Design submissions and their rebuild checks.
    #[serde(default, skip_serializing_if = "DesignState::is_empty")]
    pub designs: DesignState,
    /// Interfaces and assembly check runs.
    #[serde(default, skip_serializing_if = "AssemblyState::is_empty")]
    pub assembly: AssemblyState,
    /// Design studies.
    #[serde(default, skip_serializing_if = "StudyState::is_empty")]
    pub studies: StudyState,
    /// Maturity gates passed, findings accepted and changes recorded.
    #[serde(default, skip_serializing_if = "GateState::is_empty")]
    pub gates: GateState,
    /// Design classes, autonomy levels, versions in force and suite runs.
    #[serde(default, skip_serializing_if = "AutonomyState::is_empty")]
    pub autonomy: AutonomyState,
}

impl ProductState {
    pub fn is_empty(&self) -> bool {
        self.products.is_empty()
            && self.revisions.is_empty()
            && self.sourcing.is_empty()
            && self.builds.is_empty()
            && self.verification.is_empty()
            && self.designs.is_empty()
            && self.assembly.is_empty()
            && self.studies.is_empty()
            && self.gates.is_empty()
            && self.autonomy.is_empty()
    }

    pub fn check_limits(record: &ProductEvent) -> Result<()> {
        let too_long = |what: &'static str, value: &str| {
            if value.len() > MAX_FIELD_LEN {
                Err(Error::invalid(
                    what,
                    format!("exceeds maximum length of {MAX_FIELD_LEN} bytes"),
                ))
            } else {
                Ok(())
            }
        };
        match record {
            ProductEvent::Created { name, .. } => too_long("product name", name),
            ProductEvent::Sourcing { .. }
            | ProductEvent::Build { .. }
            | ProductEvent::Verification { .. }
            | ProductEvent::Design { .. }
            | ProductEvent::Assembly { .. }
            | ProductEvent::Study { .. }
            | ProductEvent::Gate { .. }
            | ProductEvent::Autonomy { .. } => Ok(()),
            ProductEvent::RevisionCreated { content, .. } => {
                if content.lines.len() > MAX_LINES {
                    return Err(Error::invalid(
                        "product revision",
                        format!("has more than {MAX_LINES} lines; split it into sub-assemblies"),
                    ));
                }
                let bytes = canonical::to_bytes(content)?.len();
                if bytes > MAX_REVISION_BYTES {
                    let mut sizes = Vec::new();
                    for line in &content.lines {
                        sizes.push((canonical::to_bytes(line)?.len(), line));
                    }
                    let largest = sizes.into_iter().max_by_key(|(size, _)| *size);
                    let largest = largest.map_or_else(String::new, |(size, line)| {
                        format!(
                            "; the largest, {}, takes {} KB with {} placed copies",
                            line.designator,
                            size.div_ceil(1000),
                            line.placements.len()
                        )
                    });
                    return Err(Error::invalid(
                        "product revision",
                        format!(
                            "its {} line(s) and their placements take {} KB of the {} KB one revision holds{largest}. Split it into sub-assemblies, each a product with a line here",
                            content.lines.len(),
                            bytes.div_ceil(1000),
                            MAX_REVISION_BYTES / 1000
                        ),
                    ));
                }
                content
                    .lines
                    .iter()
                    .filter_map(|line| line.note.as_deref())
                    .try_for_each(|note| too_long("line note", note))
            }
        }
    }

    /// Checks that `record` is allowed, before it is written and on replay.
    /// Its size limits are checked only when it is written (see
    /// [`crate::rules`]), so a limit can be tightened without breaking a log.
    pub fn check(&self, record: &ProductEvent, tenant: &TenantState) -> Result<()> {
        if crate::rules::admitting() {
            Self::check_limits(record)?;
        }
        match record {
            ProductEvent::Created { product, name } => {
                if name.trim().is_empty() {
                    return Err(Error::invalid("product name", "it is empty"));
                }
                if self.products.contains_key(product) {
                    return Err(Error::invalid(
                        "product id",
                        format!("product {product} already exists"),
                    ));
                }
                Ok(())
            }
            ProductEvent::RevisionCreated { revision, content } => {
                self.check_revision(revision, content, tenant)
            }
            ProductEvent::Sourcing { record } => self.sourcing.check(record, self, tenant),
            ProductEvent::Build { record } => self.builds.check(record, self, tenant),
            ProductEvent::Verification { record } => self.verification.check(record, self, tenant),
            ProductEvent::Design { record } => self.designs.check(record, tenant),
            ProductEvent::Assembly { record } => {
                self.assembly.check(record, self, &tenant.artifacts)
            }
            ProductEvent::Study { record } => self.studies.check(record, self, &tenant.artifacts),
            ProductEvent::Gate { record } => self.check_gate(record, tenant),
            ProductEvent::Autonomy { record } => self.autonomy.check(record, self, tenant),
        }
    }

    fn check_revision(
        &self,
        revision: &Digest,
        content: &ProductRevisionContent,
        tenant: &TenantState,
    ) -> Result<()> {
        if &content.id()? != revision {
            return Err(Error::invalid(
                "product revision",
                "its identifier is not the hash of its contents",
            ));
        }
        let product = self.product(&content.product)?;
        if self.revisions.contains_key(revision) {
            return Err(Error::invalid(
                "product revision",
                format!("an identical product revision {revision} already exists"),
            ));
        }
        if content.lines.is_empty() {
            return Err(Error::invalid("product revision", "it has no lines"));
        }
        for pair in content.lines.windows(2) {
            if let [before, after] = pair {
                if before.designator == after.designator {
                    return Err(Error::invalid(
                        "designator",
                        format!("{} is used by more than one line", after.designator),
                    ));
                }
                if before.designator > after.designator {
                    return Err(Error::invalid(
                        "product revision",
                        "its lines are not in designator order",
                    ));
                }
            }
        }
        for line in &content.lines {
            self.check_line(line, &content.product, tenant)?;
        }
        self.check_change(revision, content)?;
        match (&content.parent, product.revisions.is_empty()) {
            (None, true) => Ok(()),
            (None, false) => Err(Error::invalid(
                "product revision",
                "the product already has revisions, so a parent revision must be named",
            )),
            (Some(parent), _) if product.revisions.contains(parent) => Ok(()),
            (Some(parent), _) => Err(Error::invalid(
                "parent revision",
                format!("{parent} is not a revision of product {}", content.product),
            )),
        }
    }

    pub(crate) fn check_line(
        &self,
        line: &Line,
        product: &ProductId,
        tenant: &TenantState,
    ) -> Result<()> {
        let at = &line.designator;
        if line.quantity.value.micro() == 0 {
            return Err(Error::invalid(
                "quantity",
                format!("line {at} has a quantity of zero"),
            ));
        }
        if line.quantity.unit == Unit::Each && line.quantity.value.whole().is_none() {
            return Err(Error::invalid(
                "quantity",
                format!(
                    "line {at} counts a fraction of an item; use a whole number with unit each"
                ),
            ));
        }
        if line
            .note
            .as_deref()
            .is_some_and(|note| note.trim().is_empty())
        {
            return Err(Error::invalid(
                "line note",
                format!("line {at} has an empty note; leave it out"),
            ));
        }
        if !line.placements.is_empty() {
            if line.quantity.count() != Some(line.placements.len() as u64) {
                return Err(Error::invalid(
                    "placement",
                    format!("line {at} has {} placement(s) for a quantity of {} {}; give one per item or none", line.placements.len(), line.quantity.value, line.quantity.unit.as_str()),
                ));
            }
            for placement in &line.placements {
                placement.validate()?;
            }
        }
        self.require_usable(&line.item, tenant)
            .map_err(|error| match error {
                Error::Invalid { reason, .. } => {
                    Error::invalid("line", format!("line {at}: {reason}"))
                }
                other => other,
            })?;
        match &line.item {
            Item::PartRevision(_) | Item::External(_) | Item::Catalogue(_) => {}
            Item::ProductRevision(child) => {
                if line.quantity.unit != Unit::Each {
                    return Err(Error::invalid(
                        "quantity",
                        format!("line {at} is a sub-assembly, which is counted with unit each"),
                    ));
                }
                if self.contains_product(child, product) {
                    return Err(Error::invalid(
                        "product revision",
                        format!("line {at} would make product {product} contain itself"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Refuses an item a new line, offer or substitution may not name: one
    /// that is not recorded, or a design proposal nobody adopted. A line
    /// already in the log still reads; the `concept` gate reports it.
    pub(crate) fn require_usable(&self, item: &Item, tenant: &TenantState) -> Result<()> {
        self.require_item(item, tenant)?;
        if let Item::PartRevision(revision) = item {
            if let Some(why) = tenant
                .not_adopted(revision)
                .filter(|_| crate::rules::admitting())
            {
                let part = tenant.revisions.get(revision).map(|content| &content.part);
                let current = part
                    .and_then(|part| tenant.parts.get(part)?.revisions.last())
                    .map_or_else(String::new, |current| {
                        format!("; the part's current revision is {current}")
                    });
                return Err(Error::invalid(
                    "item",
                    format!("part revision {revision} is a design proposal that {why}, so nothing may be made or bought from it{current}"),
                ));
            }
        }
        Ok(())
    }

    /// Refuses an item that is not recorded in the tenant, naming its kind.
    pub(crate) fn require_item(&self, item: &Item, tenant: &TenantState) -> Result<()> {
        let known = match item {
            Item::PartRevision(revision) => tenant.revisions.contains_key(revision),
            Item::ProductRevision(revision) => self.revisions.contains_key(revision),
            Item::External(artifact) => tenant.artifacts.contains_key(artifact),
            Item::Catalogue(id) => self.sourcing.catalogue.contains_key(id),
        };
        if known {
            return Ok(());
        }
        Err(match item {
            Item::PartRevision(revision) => Error::not_found("part revision", revision),
            Item::ProductRevision(revision) => Error::not_found("product revision", revision),
            Item::External(artifact) => Error::not_found("artifact", artifact),
            Item::Catalogue(id) => Error::not_found("catalogue item", id),
        })
    }

    /// Whether `revision`, or anything nested inside it, is a revision of `product`.
    fn contains_product(&self, revision: &Digest, product: &ProductId) -> bool {
        let mut seen = BTreeSet::new();
        let mut stack = vec![revision];
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            let Some(content) = self.revisions.get(current) else {
                continue;
            };
            if &content.product == product {
                return true;
            }
            stack.extend(content.lines.iter().filter_map(|line| match &line.item {
                Item::ProductRevision(child) => Some(child),
                _ => None,
            }));
        }
        false
    }

    pub fn apply(&mut self, record: &ProductEvent, actor: &ActorId, at_ms: u64) {
        match record {
            ProductEvent::Sourcing { record } => self.sourcing.apply(record, actor, at_ms),
            ProductEvent::Build { record } => {
                let record = crate::build::with_lines(self, record);
                self.builds.apply(&record, actor, at_ms);
            }
            ProductEvent::Verification { record } => {
                self.verification.apply(record, actor, at_ms);
                self.note_answer(record);
            }
            ProductEvent::Design { record } => self.designs.apply(record, actor, at_ms),
            ProductEvent::Assembly { record } => self.assembly.apply(record, actor, at_ms),
            ProductEvent::Study { record } => self.studies.apply(record, actor, at_ms),
            ProductEvent::Gate { record } => self.gates.apply(record, actor, at_ms),
            ProductEvent::Autonomy { record } => self.autonomy.apply(record, actor, at_ms),
            ProductEvent::Created { product, name } => {
                self.products.insert(
                    product.clone(),
                    Product {
                        name: name.clone(),
                        revisions: Vec::new(),
                    },
                );
            }
            ProductEvent::RevisionCreated { revision, content } => {
                if let Some(product) = self.products.get_mut(&content.product) {
                    product.revisions.push(revision.clone());
                }
                self.revisions.insert(revision.clone(), content.clone());
            }
        }
    }

    pub(crate) fn product(&self, product: &ProductId) -> Result<&Product> {
        self.products
            .get(product)
            .ok_or_else(|| Error::not_found("product", product))
    }

    pub(crate) fn revision(&self, revision: &Digest) -> Result<&ProductRevisionContent> {
        self.revisions
            .get(revision)
            .ok_or_else(|| Error::not_found("product revision", revision))
    }

    /// The revision, when it is a revision of `product`; refused as `what`
    /// when it is of another product.
    pub(crate) fn revision_of(
        &self,
        revision: &Digest,
        product: &ProductId,
        what: &'static str,
    ) -> Result<&ProductRevisionContent> {
        let content = self.revision(revision)?;
        if &content.product == product {
            Ok(content)
        } else {
            Err(Error::invalid(
                what,
                format!("{revision} is not a revision of product {product}"),
            ))
        }
    }

    /// The revision the product goes on from: the one recorded last, or the
    /// variant a study chose.
    pub(crate) fn head(&self, product: &ProductId) -> Option<&Digest> {
        match self.chosen_variant(product) {
            Some((_, chosen)) => Some(chosen),
            None => self.products.get(product)?.revisions.last(),
        }
    }

    /// The variant the product goes on from although others were recorded
    /// after it: the one its last study choice named, while all recorded
    /// since are that study's other variants or what those were made from.
    pub(crate) fn chosen_variant(&self, product: &ProductId) -> Option<(&StudyId, &Digest)> {
        let (study, record, (chosen, _)) = self
            .studies
            .studies
            .iter()
            .filter(|(_, record)| &record.content.product == product)
            .filter_map(|(study, record)| Some((study, record, record.choice.as_ref()?)))
            .max_by_key(|(_, _, (_, signed))| signed.at_ms)?;
        let is_last = self.products.get(product)?.revisions.last() == Some(chosen);
        (!is_last && self.only_variants_since(record, chosen)).then_some((study, chosen))
    }

    /// Whether nothing was recorded after `revision` but the other variants
    /// of a study and the revisions they were made from.
    pub(crate) fn only_variants_since(&self, study: &StudyRecord, revision: &Digest) -> bool {
        let revisions = self
            .products
            .get(&study.content.product)
            .map_or(&[][..], |product| product.revisions.as_slice());
        let mut considered = BTreeSet::new();
        for candidate in &study.candidates {
            let mut next = Some(&candidate.revision);
            while let Some(revision) = next.filter(|revision| considered.insert(*revision)) {
                next = self
                    .revisions
                    .get(revision)
                    .and_then(|content| content.parent.as_ref());
            }
        }
        revisions
            .iter()
            .rev()
            .take_while(|later| *later != revision)
            .all(|later| considered.contains(later))
    }

    /// Whether the product goes on from `revision`.
    fn is_latest(&self, revision: &Digest) -> bool {
        self.revisions
            .get(revision)
            .is_some_and(|content| self.head(&content.product) == Some(revision))
    }

    /// The newest revision of the part or product an item belongs to, when a
    /// newer one than the item exists.
    fn newer(&self, item: &Item, tenant: &TenantState) -> Option<Item> {
        let newest = match item {
            Item::PartRevision(revision) => {
                let part = &tenant.revisions.get(revision)?.part;
                Item::PartRevision(tenant.parts.get(part)?.revisions.last()?.clone())
            }
            Item::ProductRevision(revision) => {
                let product = &self.revisions.get(revision)?.product;
                Item::ProductRevision(self.head(product)?.clone())
            }
            Item::External(_) | Item::Catalogue(_) => return None,
        };
        (&newest != item).then_some(newest)
    }

    /// Visits `root` and every product revision nested in it, children first,
    /// and gives each one's result to `fold` together with its children's.
    fn fold_nested<T: Clone>(
        &self,
        root: &Digest,
        mut fold: impl FnMut(&ProductRevisionContent, &BTreeMap<Digest, T>) -> Result<T>,
    ) -> Result<T> {
        let mut done: BTreeMap<Digest, T> = BTreeMap::new();
        let mut stack = vec![root.clone()];
        while let Some(current) = stack.last().cloned() {
            if done.contains_key(&current) {
                stack.pop();
                continue;
            }
            let content = self.revision(&current)?;
            let waiting: Vec<Digest> = content
                .lines
                .iter()
                .filter_map(|line| match &line.item {
                    Item::ProductRevision(child) if !done.contains_key(child) => {
                        Some(child.clone())
                    }
                    _ => None,
                })
                .collect();
            if waiting.is_empty() {
                let value = fold(content, &done)?;
                done.insert(current, value);
                stack.pop();
            } else {
                stack.extend(waiting);
            }
        }
        done.remove(root)
            .ok_or_else(|| Error::not_found("product revision", root))
    }

    /// Every item that is not a sub-assembly, totalled through all levels.
    pub fn flatten(&self, root: &Digest) -> Result<Vec<(Item, Route, Quantity)>> {
        let too_large = || Error::invalid("quantity", "a flattened total is too large to hold");
        let flat: Flat = self.fold_nested(root, |content, done: &BTreeMap<Digest, Flat>| {
            let mut total = Flat::new();
            for line in &content.lines {
                match &line.item {
                    Item::ProductRevision(child) => {
                        let count = u128::from(line.quantity.value.whole().unwrap_or(0));
                        for (key, micro) in done.get(child).into_iter().flatten() {
                            let add = micro.checked_mul(count).ok_or_else(too_large)?;
                            let slot = total.entry(key.clone()).or_default();
                            *slot = slot.checked_add(add).ok_or_else(too_large)?;
                        }
                    }
                    item => {
                        let slot = total
                            .entry((item.clone(), line.quantity.unit, line.route))
                            .or_default();
                        *slot = slot
                            .checked_add(u128::from(line.quantity.value.micro()))
                            .ok_or_else(too_large)?;
                    }
                }
            }
            Ok(total)
        })?;
        flat.into_iter()
            .map(|((item, unit, route), micro)| {
                let value = u64::try_from(micro).map_err(|_| too_large())?;
                Ok((
                    item,
                    route,
                    Quantity {
                        value: Decimal(value),
                        unit,
                    },
                ))
            })
            .collect()
    }

    /// Whether a product revision, at any depth, names an item that has a newer revision.
    fn out_of_date_within(&self, root: &Digest, tenant: &TenantState) -> Result<bool> {
        self.fold_nested(root, |content, done: &BTreeMap<Digest, bool>| {
            Ok(content.lines.iter().any(|line| {
                self.newer(&line.item, tenant).is_some()
                    || matches!(&line.item, Item::ProductRevision(child) if done.get(child) == Some(&true))
            }))
        })
    }

    /// Product revisions that hold `start` at any depth, nearest first.
    pub(crate) fn holders(&self, start: &BTreeSet<Digest>) -> Vec<&Digest> {
        let mut found: Vec<&Digest> = Vec::new();
        let mut seen: BTreeSet<&Digest> = start.iter().collect();
        let mut frontier: BTreeSet<&Digest> = start.iter().collect();
        while !frontier.is_empty() {
            let mut next = BTreeSet::new();
            for (revision, content) in &self.revisions {
                let holds = content.lines.iter().any(|line| {
                    matches!(&line.item, Item::ProductRevision(child) if frontier.contains(child))
                });
                if holds && seen.insert(revision) {
                    next.insert(revision);
                    found.push(revision);
                }
            }
            frontier = next;
        }
        found
    }

    /// The name in an item's description, or else its reference.
    pub(crate) fn label(described: &Value, item: &Item) -> String {
        described["name"]
            .as_str()
            .map_or_else(|| item.reference(), str::to_owned)
    }

    pub(crate) fn describe(&self, item: &Item, tenant: &TenantState) -> Value {
        let mut value = json!({ "item": item });
        match item {
            Item::PartRevision(revision) => {
                if let Some(content) = tenant.revisions.get(revision) {
                    value["part"] = json!(content.part);
                    value["name"] = json!(tenant.parts.get(&content.part).map(|part| &part.name));
                }
            }
            Item::ProductRevision(revision) => {
                if let Some(content) = self.revisions.get(revision) {
                    value["product"] = json!(content.product);
                    value["name"] = json!(self
                        .products
                        .get(&content.product)
                        .map(|product| &product.name));
                }
            }
            Item::Catalogue(id) => {
                if let Some(record) = self.sourcing.catalogue.get(id) {
                    value["name"] = json!(record.content.name);
                    value["class"] = json!(record.content.class);
                    value["preferred"] = json!(record.preferred);
                }
            }
            Item::External(artifact) => {
                value["name"] = json!(tenant
                    .artifacts
                    .get(artifact)
                    .and_then(|info| info.name.as_ref()));
            }
        }
        value
    }

    /// Works out what a command will record and what it replies. Reads record nothing.
    pub fn plan(
        &self,
        command: ProductCommand,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Vec<ProductEvent>, ToolResult)> {
        match command {
            ProductCommand::Import {
                product,
                doc,
                change,
            } => {
                let (events, mut result) = self.plan_import(product, doc, tenant)?;
                let events = self.with_change(events, change, &mut result, tenant, env)?;
                Ok((events, result))
            }
            ProductCommand::Verify(command) => self.plan_verification(command, tenant, env),
            ProductCommand::Gate(command) => self.plan_gate(command, tenant, env),
            ProductCommand::Autonomy(command) => self.plan_autonomy(command),
            ProductCommand::Impact { from, to } => Ok((Vec::new(), self.impact(&from, &to, env)?)),
            ProductCommand::Export {
                revision,
                format,
                cost_at,
            } => Ok((
                Vec::new(),
                self.plan_export(&revision, format, cost_at, tenant, env)?,
            )),
            // Planned by the hub, which runs the worker or writes the packet.
            ProductCommand::Design(_) | ProductCommand::Assembly(_) | ProductCommand::Study(_) => {
                Err(Error::invalid(
                    "product command",
                    "design, assembly and study commands are planned by the hub",
                ))
            }
            ProductCommand::Build(command) => {
                let (record, result) = self.plan_build(command, tenant, env)?;
                Ok((record.into_iter().collect(), result))
            }
            ProductCommand::Sourcing(command) => {
                let (record, result) = self.sourcing.plan(command, self, tenant, env)?;
                let events = record
                    .map(|record| ProductEvent::Sourcing { record })
                    .into_iter()
                    .collect();
                Ok((events, result))
            }
            ProductCommand::Create { product, name } => {
                let result = ToolResult::success(format!("Created product {product}."))
                    .meta("product", product.as_str())
                    .next("Record its lines with product.revise.");
                Ok((vec![ProductEvent::Created { product, name }], result))
            }
            ProductCommand::Revise {
                product,
                parent,
                mut lines,
                change,
            } => {
                lines.sort_by(|a, b| a.designator.cmp(&b.designator));
                let content = ProductRevisionContent {
                    product,
                    parent,
                    lines,
                };
                if let Some(refusal) = self.based_on_an_old_revision(&content, change.as_ref())? {
                    return Ok((Vec::new(), refusal));
                }
                let (record, mut result) = self.plan_revision(content)?;
                let events = record.into_iter().collect();
                let events = self.with_change(events, change, &mut result, tenant, env)?;
                Ok((events, result))
            }
            ProductCommand::Update { product, change } => {
                let (record, mut result) = self.plan_update(product, tenant)?;
                let events = record.into_iter().collect();
                let events = self.with_change(events, change, &mut result, tenant, env)?;
                Ok((events, result))
            }
            ProductCommand::Bom { revision, flatten } => {
                Ok((Vec::new(), self.bom(&revision, flatten, tenant)?))
            }
            ProductCommand::WhereUsed { target } => {
                Ok((Vec::new(), self.where_used(&target, tenant)?))
            }
        }
    }

    /// A new revision of `product` whose part and sub-assembly lines name the
    /// latest revision of their item.
    fn plan_update(
        &self,
        product: ProductId,
        tenant: &TenantState,
    ) -> Result<(Option<ProductEvent>, ToolResult)> {
        let latest = self.head(&product).ok_or_else(|| {
            Error::invalid(
                "product",
                format!("{product} has no revision to update; record one with product.revise"),
            )
        })?;
        let mut lines = self.revision(latest)?.lines.clone();
        let mut moved = Vec::new();
        for line in &mut lines {
            if let Some(newer) = self.newer(&line.item, tenant) {
                line.item = newer;
                moved.push(line.designator.to_string());
            }
        }
        if moved.is_empty() {
            return Err(Error::invalid(
                "product",
                format!("every line of {product} already names the latest revision of its item"),
            ));
        }
        let (record, result) = self.plan_revision(ProductRevisionContent {
            product,
            parent: Some(latest.clone()),
            lines,
        })?;
        Ok((record, result.meta("updated_lines", json!(moved))))
    }

    /// A refusal when a new revision names a parent the product no longer
    /// goes on from: recording it would drop, unsaid, what was changed or
    /// chosen since. It names the parent that works, and the reason a
    /// baselined product needs. Asked only when the command arrives, so logs
    /// that hold such a revision still read.
    fn based_on_an_old_revision(
        &self,
        content: &ProductRevisionContent,
        change: Option<&ChangeRequest>,
    ) -> Result<Option<ToolResult>> {
        let (Some(parent), Some(latest)) = (&content.parent, self.head(&content.product)) else {
            return Ok(None);
        };
        // Sent again, it is refused as already recorded; and a parent that is
        // no revision of the product at all is refused as that.
        if parent == latest
            || self.revisions.contains_key(&content.id()?)
            || !self.product(&content.product)?.revisions.contains(parent)
        {
            return Ok(None);
        }
        let since = changed_lines(self.revision(parent)?, self.revision(latest)?);
        let said: Vec<String> = since.iter().map(|(_, said)| said.clone()).collect();
        let said = crate::hub::bounded_list(&said, "; ", "line(s)");
        let why = match self.chosen_variant(&content.product) {
            Some((study, _)) => format!(
                "study {study} chose {latest}, so product {} goes on from that one, not from {parent}, which this revision names as its parent; {}",
                content.product,
                if said.is_empty() {
                    "their lines are the same".to_owned()
                } else {
                    format!("from the named to the chosen one, {said}")
                }
            ),
            None => format!(
                "product {} was revised after {parent}, which this revision names as its parent. The latest is {latest}; {}",
                content.product,
                if said.is_empty() {
                    "its lines are the same as in that one".to_owned()
                } else {
                    format!("since then {said}")
                }
            ),
        };
        let on_that = ProductRevisionContent {
            parent: Some(latest.clone()),
            ..content.clone()
        };
        let reason = match self.baseline_for(&on_that) {
            Some((held, level)) if change.is_none() => format!(
                " and a reason (--reason), since revision {held} holds {}",
                level.as_str()
            ),
            _ => String::new(),
        };
        Ok(Some(
            ToolResult::refusal(
                format!("Refused: {why}."),
                format!("Read that one with product.bom, keep what should stay of its lines in yours, and send them again with parent {latest}{reason}. A variant need not keep them. Nothing was changed."),
            )
            .meta("stale", true)
            .meta("product", content.product.as_str())
            .meta("parent", parent.as_str())
            .meta("latest", latest.as_str())
            .meta(
                "changed_since",
                json!(since.iter().map(|(at, _)| at).collect::<Vec<_>>()),
            ),
        ))
    }

    fn plan_revision(
        &self,
        content: ProductRevisionContent,
    ) -> Result<(Option<ProductEvent>, ToolResult)> {
        let revision = content.id()?;
        let result = ToolResult::success(format!(
            "Recorded revision {revision} of product {} with {} line(s).",
            content.product,
            content.lines.len()
        ))
        .meta("product", content.product.as_str())
        .meta("product_revision", revision.as_str())
        .next("Read it back with product.bom.");
        Ok((
            Some(ProductEvent::RevisionCreated { revision, content }),
            result,
        ))
    }

    fn bom(&self, revision: &Digest, flatten: bool, tenant: &TenantState) -> Result<ToolResult> {
        let content = self.revision(revision)?;
        let mut out_of_date = Vec::new();
        let mut lines = Vec::new();
        for line in &content.lines {
            let mut entry = self.describe(&line.item, tenant);
            entry["designator"] = json!(line.designator);
            entry["quantity"] = json!(line.quantity);
            entry["route"] = json!(line.route);
            if let Some(note) = &line.note {
                entry["note"] = json!(note);
            }
            let newer = self.newer(&line.item, tenant);
            entry["current"] = json!(newer.is_none());
            if let Some(newer) = &newer {
                entry["latest"] = json!(newer.reference());
                out_of_date.push(line.designator.to_string());
            }
            if let Item::ProductRevision(child) = &line.item {
                entry["out_of_date_within"] = json!(self.out_of_date_within(child, tenant)?);
            }
            lines.push(entry);
        }
        let is_latest = self.is_latest(revision);
        let mut result = ToolResult::success(format!(
            "Product {} revision {revision} has {} line(s).",
            content.product,
            content.lines.len()
        ))
        .meta("product", content.product.as_str())
        .meta("product_revision", revision.as_str())
        .meta(
            "name",
            json!(self
                .products
                .get(&content.product)
                .map(|product| &product.name)),
        )
        .meta("parent", json!(content.parent))
        .meta("is_latest", is_latest)
        .meta("lines", lines)
        .meta("out_of_date", json!(out_of_date));
        if flatten {
            let flat: Vec<Value> = self
                .flatten(revision)?
                .into_iter()
                .map(|(item, route, quantity)| {
                    let mut entry = self.describe(&item, tenant);
                    entry["route"] = json!(route);
                    entry["quantity"] = json!(quantity);
                    entry
                })
                .collect();
            result = result.meta("flat", flat);
        }
        if !is_latest {
            result
                .findings
                .push(match self.chosen_variant(&content.product) {
                    Some((study, chosen)) => format!(
                        "Study {study} chose revision {chosen}, so the product goes on from that one, not from this."
                    ),
                    None => "This is not the latest revision of the product.".to_owned(),
                });
        }
        if !out_of_date.is_empty() {
            result.findings.push(format!(
                "Line(s) {} name a revision that is not the latest of its part or product.",
                out_of_date.join(", ")
            ));
            if is_latest {
                result = result.next(
                    "Run product.update to record a product revision that names the latest revisions.",
                );
            }
        }
        Ok(result)
    }

    fn where_used(&self, target: &Target, tenant: &TenantState) -> Result<ToolResult> {
        let items: Vec<Item> = match target {
            Target::Item(item) => {
                if self.require_item(item, tenant).is_err() {
                    return Err(Error::not_found("item", item.reference()));
                }
                vec![item.clone()]
            }
            Target::Part(part) => {
                if !tenant.parts.contains_key(part) {
                    return Err(Error::not_found("part", part));
                }
                tenant
                    .named_revisions(part)
                    .cloned()
                    .map(Item::PartRevision)
                    .collect()
            }
            Target::Product(product) => self
                .product(product)?
                .revisions
                .iter()
                .cloned()
                .map(Item::ProductRevision)
                .collect(),
        };
        let mut direct = Vec::new();
        let mut holding = BTreeSet::new();
        for (revision, content) in &self.revisions {
            for line in &content.lines {
                if items.contains(&line.item) {
                    holding.insert(revision.clone());
                    direct.push(json!({
                        "product": content.product,
                        "product_revision": revision,
                        "is_latest": self.is_latest(revision),
                        "designator": line.designator,
                        "quantity": line.quantity,
                        "item": line.item,
                        "item_is_current": self.newer(&line.item, tenant).is_none(),
                    }));
                }
            }
        }
        let indirect: Vec<Value> = self
            .holders(&holding)
            .into_iter()
            .filter_map(|revision| {
                let content = self.revisions.get(revision)?;
                Some(json!({
                    "product": content.product,
                    "product_revision": revision,
                    "is_latest": self.is_latest(revision),
                }))
            })
            .collect();
        Ok(ToolResult::success(format!(
            "Found {} direct use(s) and {} product revision(s) that hold one through a sub-assembly.",
            direct.len(),
            indirect.len()
        ))
        .meta("target", json!(target))
        .meta("direct", direct)
        .meta("indirect", indirect))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn decimals_are_exact_and_canonical() {
        for (text, micro, canonical) in [
            ("4", 4_000_000, "4"),
            ("0.25", 250_000, "0.25"),
            ("1.0", 1_000_000, "1"),
            ("12.500000", 12_500_000, "12.5"),
            ("0.000001", 1, "0.000001"),
        ] {
            let value = Decimal::parse(text).unwrap();
            assert_eq!(value.micro(), micro);
            assert_eq!(value.to_string(), canonical);
        }
    }

    #[test]
    fn text_that_is_not_a_plain_number_is_refused() {
        for text in [
            "",
            "~60",
            "4 + 2",
            "1 m",
            "-1",
            "1e3",
            ".5",
            "5.",
            "0.0000001",
            "1,5",
        ] {
            assert!(Decimal::parse(text).is_err(), "{text:?} was accepted");
        }
        assert!(Decimal::parse("99999999999999999999").is_err());
    }

    #[test]
    fn a_quantity_reads_from_a_number_or_a_string_and_needs_a_unit() {
        let from_number: Quantity = serde_json::from_str(r#"{"value":4,"unit":"each"}"#).unwrap();
        let from_text: Quantity = serde_json::from_str(r#"{"value":"4","unit":"each"}"#).unwrap();
        assert_eq!(from_number, from_text);
        assert_eq!(
            serde_json::to_string(&from_number).unwrap(),
            r#"{"value":"4","unit":"each"}"#
        );
        assert!(serde_json::from_str::<Quantity>(r#"{"value":4}"#).is_err());
        assert!(serde_json::from_str::<Quantity>(r#"{"value":"about 60","unit":"each"}"#).is_err());
        assert!(serde_json::from_str::<Quantity>(r#"{"value":4,"unit":"metres"}"#).is_err());
    }

    #[test]
    fn a_json_number_that_a_double_cannot_hold_exactly_is_refused() {
        let read = |json: &str| serde_json::from_str::<Decimal>(json).map(|d| d.to_string());
        assert_eq!(read("2.5").unwrap(), "2.5");
        assert_eq!(read("12345678.123456").unwrap(), "12345678.123456");
        // 17 significant digits: a double rounds them before they are read.
        let error = read("12345678901.123456").unwrap_err();
        assert!(error.to_string().contains("as a string"), "{error}");
        assert_eq!(
            read(r#""12345678901.123456""#).unwrap(),
            "12345678901.123456"
        );
    }

    #[test]
    fn an_item_is_written_as_its_kind_and_hash() {
        let digest = Digest::of(b"x");
        let item = Item::PartRevision(digest.clone());
        assert_eq!(
            serde_json::to_value(&item).unwrap(),
            json!({ "part_revision": digest })
        );
    }
}
