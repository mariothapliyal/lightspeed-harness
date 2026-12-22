//! Assembly checks: where each item sits, how items meet, and whether the
//! assembly is sound.
//!
//! A geometry worker reports facts only: volumes, the volume two placed
//! items share, and the holes it found. The decisions are made here, in
//! code, from those facts: whether items clash, whether a hole pattern
//! matches its interface, whether a screw fits its joint, and what the
//! assembly weighs. See `docs/19-product-development.md`.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::design::{FileBytes, WorkerId};
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, ProductId};
use crate::joint::Head;
use crate::product::{Decimal, Designator, ProductState};
use crate::sourcing::{AttrValue, CatalogueItem};
use crate::verification::Outcome;

/// The number of the rules an assembly check is judged by now. Rules 1 judge
/// a screwed joint from the stack along its axis (see [`crate::joint`]).
pub const ASSEMBLY_RULES: u32 = 1;

/// `ASSEMBLY_RULES`, or in a test the number of a later build.
pub(crate) fn rules_now() -> u32 {
    ASSEMBLY_RULES + crate::rules::later()
}

/// Two placed items clash when they share more than this volume.
pub const OVERLAP_TOLERANCE_MM3: f64 = 0.001;
/// Two holes are in line when their axes are this close, in millimetres.
pub const COAXIAL_TOLERANCE_MM: f64 = 0.05;
/// Two axes are parallel when the cosine of their angle is this close to one:
/// an angle of up to about 1.4 milliradians.
pub const PARALLEL_TOLERANCE: f64 = 1e-6;
/// How far the rows of a placement's rotation may be from unit vectors at
/// right angles, as a dot product. Such a rotation turns a direction by at
/// most about 0.2 milliradians from the true one, well inside
/// `PARALLEL_TOLERANCE`, once the hub has made each hole axis a unit vector.
pub const ROTATION_TOLERANCE: f64 = 1e-4;
/// How far from one the length of a hole axis a worker reports may be. A
/// rotation within `ROTATION_TOLERANCE` stretches a direction by less than
/// this; the hub refuses a longer or shorter axis and makes the rest unit
/// vectors before pairing holes.
pub const AXIS_TOLERANCE: f64 = 1e-3;

const MICRO: i64 = 1_000_000;

/// A decimal that may be negative, with at most six decimal places, held exactly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignedDecimal(i64);

impl SignedDecimal {
    pub fn parse(text: &str) -> Result<Self> {
        let (negative, digits) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let magnitude = Decimal::parse(digits).map_err(|_| {
            Error::invalid(
                "number",
                format!("{text:?} is not a number with at most six decimal places, such as 4, -12.5 or 0.25"),
            )
        })?;
        let value = i64::try_from(magnitude.micro())
            .map_err(|_| Error::invalid("number", format!("{text} is too large")))?;
        Ok(Self(if negative { -value } else { value }))
    }

    /// Rounds to six decimal places.
    pub fn from_f64(value: f64) -> Option<Self> {
        let scaled = (value * MICRO as f64).round();
        (scaled.is_finite() && scaled.abs() < 9.0e18).then_some(Self(scaled as i64))
    }

    pub fn as_f64(self) -> f64 {
        self.0 as f64 / MICRO as f64
    }

    /// The absolute value in millionths, exactly.
    pub fn unsigned_abs_micro(self) -> u64 {
        self.0.unsigned_abs()
    }
}

impl fmt::Display for SignedDecimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let text = crate::product::micro_text(u128::from(self.0.unsigned_abs()));
        write!(f, "{sign}{text}")
    }
}

impl Serialize for SignedDecimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for SignedDecimal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let text = match Value::deserialize(deserializer)? {
            Value::String(text) => text,
            Value::Number(number) => number.to_string(),
            _ => return Err(serde::de::Error::custom("a number or a string holding one")),
        };
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// Where one instance of an item sits in the assembly, in millimetres.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub at: [SignedDecimal; 3],
    /// Rows of the rotation matrix. Left out when the item is not turned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[[SignedDecimal; 3]; 3]>,
}

/// A placement as three rows of rotation and translation.
pub type Matrix = [[f64; 4]; 3];

impl Placement {
    pub fn matrix(&self) -> Matrix {
        let mut rows = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ];
        for (index, out) in rows.iter_mut().enumerate() {
            if let Some(rotation) = &self.rotation {
                for (cell, value) in out.iter_mut().zip(rotation[index]) {
                    *cell = value.as_f64();
                }
            }
            out[3] = self.at[index].as_f64();
        }
        rows
    }

    pub fn from_matrix(matrix: &Matrix) -> Option<Self> {
        let mut rotation = [[SignedDecimal::default(); 3]; 3];
        let mut at = [SignedDecimal::default(); 3];
        let mut turned = false;
        for (index, (row, out)) in matrix.iter().zip(rotation.iter_mut()).enumerate() {
            for (column, (cell, value)) in out.iter_mut().zip(row).enumerate() {
                *cell = SignedDecimal::from_f64(*value)?;
                let identity = if index == column { MICRO } else { 0 };
                turned |= cell.0 != identity;
            }
            at[index] = SignedDecimal::from_f64(row[3])?;
        }
        Some(Self {
            at,
            rotation: turned.then_some(rotation),
        })
    }

    /// A rotation keeps lengths: its rows are unit vectors at right angles.
    pub fn validate(&self) -> Result<()> {
        let Some(rotation) = &self.rotation else {
            return Ok(());
        };
        let row = |index: usize| rotation[index].map(SignedDecimal::as_f64);
        for a in 0..3 {
            for b in a..3 {
                let want = if a == b { 1.0 } else { 0.0 };
                if (dot(row(a), row(b)) - want).abs() > ROTATION_TOLERANCE {
                    return Err(Error::invalid(
                        "placement",
                        "its rotation is not a rotation: rows must be unit vectors at right angles",
                    ));
                }
            }
        }
        // The third row is the cross product of the first two, not its opposite.
        let (x, y) = (row(0), row(1));
        let cross = [
            x[1] * y[2] - x[2] * y[1],
            x[2] * y[0] - x[0] * y[2],
            x[0] * y[1] - x[1] * y[0],
        ];
        if dot(cross, row(2)) <= 0.0 {
            return Err(Error::invalid(
                "placement",
                "its rotation is a mirror image, not a rotation: model the mirrored part as its own part",
            ));
        }
        Ok(())
    }
}

/// A hole a worker found, in assembly coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hole {
    /// A point on the axis, at one end of the hole.
    pub origin_mm: [f64; 3],
    /// The direction of the axis from that end, as a unit vector.
    pub axis: [f64; 3],
    pub diameter_mm: f64,
    pub length_mm: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartFacts {
    pub valid: bool,
    pub volume_mm3: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InstanceFacts {
    /// Position of the part in the request.
    pub part: usize,
    /// Position of the placement in that part's list.
    pub placement: usize,
    pub holes: Vec<Hole>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Overlap {
    /// Positions in `instances`.
    pub a: usize,
    pub b: usize,
    pub volume_mm3: f64,
}

/// What a worker measured. It decides nothing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssemblyFacts {
    pub parts: Vec<PartFacts>,
    pub instances: Vec<InstanceFacts>,
    /// Every pair of instances that share volume.
    pub overlaps: Vec<Overlap>,
}

pub struct PlacedPart<'a> {
    pub step: &'a [u8],
    pub placements: Vec<Matrix>,
}

/// One distinct part of a STEP assembly, with where each copy sits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TreePart {
    pub name: String,
    #[serde(skip)]
    pub step: Vec<u8>,
    pub placements: Vec<Matrix>,
}

/// A worker that reads exact geometry and reports facts about an assembly.
pub trait AssemblyWorker: Send + Sync {
    fn id(&self) -> WorkerId;
    fn facts(&self, parts: &[PlacedPart<'_>]) -> Result<AssemblyFacts>;
    /// Splits a STEP assembly into its distinct parts and their placements.
    fn read_assembly(&self, step: &[u8]) -> Result<Vec<TreePart>>;
}

/// A screwed joint on an interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fastener {
    /// The line that holds the screws.
    pub screw: Designator,
    /// The least length of thread that must be engaged in side B.
    pub min_engagement_mm: Decimal,
}

/// How two lines of a product meet: side A's holes line up with side B's.
/// It names lines by designator, so it holds across product revisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterfaceContent {
    pub product: ProductId,
    pub name: String,
    /// The side with clearance holes.
    pub a: Designator,
    /// The side the holes continue into.
    pub b: Designator,
    /// How many pairs of holes are in line.
    pub holes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fastener: Option<Fastener>,
}

impl InterfaceContent {
    pub(crate) fn key(&self) -> String {
        format!("{}/{}", self.product, self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceRecord {
    pub content: InterfaceContent,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub check: String,
    pub outcome: Outcome,
    pub finding: String,
    /// Why the check is uncertain, as data the prototype gate decides from.
    /// Set on `completeness`, `interference` and `mass` when uncertain; left
    /// out on checks recorded before it was kept, which no person may accept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub because: Option<Uncertain>,
}

/// The reasons an assembly check could not decide, by line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uncertain {
    /// Part lines with exact geometry and no placement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_placed: Vec<Designator>,
    /// Part lines whose geometry is not exact (not STEP).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_exact: Vec<Designator>,
    /// Lines the hub cannot open: catalogue items, external files and sub-assemblies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cannot_open: Vec<Designator>,
    /// The worker was given no instance, so nothing was checked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nothing_placed: bool,
    /// Lines with no known mass.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_mass: Vec<Designator>,
    /// The total mass does not fit in milligrams.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mass_too_large: bool,
}

impl Uncertain {
    /// True when the only reason a completeness or interference check is
    /// uncertain is lines the hub cannot open, and something was placed and checked.
    pub fn only_lines_the_hub_cannot_open(&self) -> bool {
        self.not_placed.is_empty()
            && self.not_exact.is_empty()
            && !self.cannot_open.is_empty()
            && !self.nothing_placed
    }

    /// True when the only reason the mass is uncertain is lines with no known mass.
    pub fn only_unknown_masses(&self) -> bool {
        !self.no_mass.is_empty() && !self.mass_too_large
    }
}

/// One run of the assembly checks on one exact product revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssemblyCheckContent {
    pub product_revision: Digest,
    pub worker: WorkerId,
    /// The stored facts the worker reported.
    pub facts: Digest,
    /// The shop price book the densities came from, if one was used.
    pub price_book: Option<Digest>,
    pub checks: Vec<CheckResult>,
    /// The mass in milligrams, when every line's mass is known.
    pub mass_mg: Option<u64>,
    /// The digest of the product's interfaces the checks were judged
    /// against: `AssemblyState::interface_digest`. Left out when the product
    /// had none, as in checks recorded before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interfaces: Option<Digest>,
    /// The number of the rules it was judged by: `ASSEMBLY_RULES`. Left out
    /// for the first, which did not judge a joint from its stack.
    #[serde(default, skip_serializing_if = "crate::gate::is_first_rules")]
    pub rules: u32,
}

impl AssemblyCheckContent {
    /// Whether another check of the same revision came out alike: judged
    /// against the same interfaces, with the same outcomes in the same words
    /// and the same mass. Prices in the shop's book, or a worker that writes
    /// its facts another way, do not make it say something else.
    pub(crate) fn says_the_same(&self, other: &Self) -> bool {
        self.product_revision == other.product_revision
            && self.interfaces == other.interfaces
            && self.checks == other.checks
            && self.mass_mg == other.mass_mg
    }

    /// Whether it judged a screwed joint by rules earlier than number `rules`.
    fn judged_joints_before(&self, rules: u32) -> bool {
        self.rules < rules
            && self
                .checks
                .iter()
                .any(|check| check.check.starts_with("fastener:"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssemblyCheckRecord {
    pub content: AssemblyCheckContent,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "assembly_event", rename_all = "snake_case")]
pub enum AssemblyEvent {
    InterfaceDefined { content: InterfaceContent },
    Checked { content: AssemblyCheckContent },
}

impl AssemblyEvent {
    pub fn artifact(&self) -> Option<&Digest> {
        match self {
            Self::Checked { content } => Some(&content.facts),
            Self::InterfaceDefined { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum AssemblyCommand {
    DefineInterface {
        content: InterfaceContent,
    },
    /// Runs the assembly checks on a product revision.
    Check {
        revision: Digest,
    },
    /// Reads the latest assembly check of a product revision.
    Show {
        revision: Digest,
    },
    /// Makes a product revision from a STEP assembly: one line per distinct part.
    ImportStep {
        product: ProductId,
        step: FileBytes,
        /// Required once the product is baselined.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<crate::gate::ChangeRequest>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssemblyState {
    /// Interfaces by product and name.
    pub interfaces: BTreeMap<String, InterfaceRecord>,
    /// Check runs in the order they were recorded.
    pub checks: Vec<AssemblyCheckRecord>,
}

impl AssemblyState {
    pub fn is_empty(&self) -> bool {
        self.interfaces.is_empty() && self.checks.is_empty()
    }

    pub fn latest(&self, revision: &Digest) -> Option<&AssemblyCheckRecord> {
        self.checks
            .iter()
            .rev()
            .find(|record| &record.content.product_revision == revision)
    }

    /// The check of `revision` whose content has this digest.
    pub(crate) fn recorded_as(
        &self,
        revision: &Digest,
        digest: &Digest,
    ) -> Result<Option<&AssemblyCheckContent>> {
        for record in self.checks.iter().rev() {
            if &record.content.product_revision == revision
                && &crate::canonical::digest(&record.content)? == digest
            {
                return Ok(Some(&record.content));
            }
        }
        Ok(None)
    }

    /// The digest of every interface of `product`, in key order, or `None`
    /// when it has none.
    pub fn interface_digest(&self, product: &ProductId) -> Result<Option<Digest>> {
        let interfaces: Vec<&InterfaceContent> = self.interfaces_of(product).collect();
        if interfaces.is_empty() {
            return Ok(None);
        }
        crate::canonical::digest(&interfaces).map(Some)
    }

    /// Why the latest assembly check of `revision` (a revision of `product`)
    /// no longer counts;
    /// `None` when it counts, or none is recorded. It was judged against
    /// interfaces that have been defined or redefined since (one recorded
    /// before their digest was kept counts only while the product has none),
    /// or its screwed joints were judged by earlier rules.
    pub fn out_of_date(&self, revision: &Digest, product: &ProductId) -> Option<&'static str> {
        self.out_of_date_by(revision, product, rules_now())
    }

    /// [`Self::out_of_date`] by the assembly rules numbered `rules`, which a
    /// recorded gate pass was judged by. The first, 0, look at the
    /// interfaces only.
    pub(crate) fn out_of_date_by(
        &self,
        revision: &Digest,
        product: &ProductId,
        rules: u32,
    ) -> Option<&'static str> {
        let record = self.latest(revision)?;
        if !self.has_current_interfaces(revision, product) {
            Some(
                "the product's interfaces changed after the latest assembly check of this revision",
            )
        } else if record.content.judged_joints_before(rules) {
            Some("the latest assembly check of this revision judged its screwed joints by earlier rules, which passed some that do not hold")
        } else {
            None
        }
    }

    /// Whether an assembly check of `revision` is recorded and still counts.
    pub fn is_current(&self, revision: &Digest, product: &ProductId) -> bool {
        self.latest(revision).is_some() && self.out_of_date(revision, product).is_none()
    }

    /// Whether the latest check of `revision` was judged against the
    /// product's interfaces of now.
    fn has_current_interfaces(&self, revision: &Digest, product: &ProductId) -> bool {
        match (self.latest(revision), self.interface_digest(product)) {
            (Some(record), Ok(now)) => record.content.interfaces == now,
            _ => false,
        }
    }

    pub fn interfaces_of<'a>(
        &'a self,
        product: &'a ProductId,
    ) -> impl Iterator<Item = &'a InterfaceContent> + 'a {
        // Keys are "{product}/{name}", so the product's interfaces are one
        // key range; the product test keeps the answer exact whatever the ids hold.
        let prefix = format!("{product}/");
        self.interfaces
            .range::<String, _>(prefix.clone()..)
            .take_while(move |(key, _)| key.starts_with(&prefix))
            .map(|(_, record)| &record.content)
            .filter(move |content| &content.product == product)
    }

    /// Checks that `record` is allowed, before it is written and on replay.
    pub fn check(
        &self,
        record: &AssemblyEvent,
        products: &ProductState,
        artifacts: &BTreeMap<Digest, crate::state::ArtifactInfo>,
    ) -> Result<()> {
        match record {
            AssemblyEvent::InterfaceDefined { content } => {
                products.product(&content.product)?;
                crate::design::check_output_name(&content.name).map_err(|_| {
                    Error::invalid("interface name", "use 1 to 64 letters, digits, '_' and '-'")
                })?;
                if content.a == content.b {
                    return Err(Error::invalid(
                        "interface",
                        "its two sides are the same line",
                    ));
                }
                if content.holes == 0 {
                    return Err(Error::invalid("interface", "it has no holes"));
                }
                if content
                    .fastener
                    .as_ref()
                    .is_some_and(|fastener| fastener.min_engagement_mm.micro() == 0)
                {
                    return Err(Error::invalid(
                        "fastener",
                        "its least thread engagement is zero",
                    ));
                }
                let known = self.interfaces.get(&content.key());
                if known.is_some_and(|known| &known.content == content) {
                    return Err(Error::invalid("interface", "it is already defined so"));
                }
                // A new interface names lines one revision holds: the
                // product's latest, or the variant a study chose. Before the
                // product has a revision, interfaces may be agreed ahead of
                // design; one a revision does not hold both lines of gives
                // that revision no check result.
                let head = products.head(&content.product);
                let latest = products.product(&content.product)?.revisions.last();
                let named = || {
                    [head, latest]
                        .into_iter()
                        .flatten()
                        .filter_map(|revision| products.revisions.get(revision))
                };
                let missing = |held: &crate::product::ProductRevisionContent| {
                    [&content.a, &content.b]
                        .into_iter()
                        .find(|side| !held.lines.iter().any(|line| &&line.designator == side))
                };
                if known.is_none() && named().all(|held| missing(held).is_some()) {
                    if let Some(side) = named().find_map(missing) {
                        return Err(Error::invalid(
                            "interface",
                            format!("line {side} is not in the latest revision of product {}; name lines that revision holds", content.product),
                        ));
                    }
                }
                Ok(())
            }
            AssemblyEvent::Checked { content } => {
                let revision = products.revision(&content.product_revision)?;
                if !artifacts.contains_key(&content.facts) {
                    return Err(Error::not_found("assembly facts", &content.facts));
                }
                if content.checks.is_empty() {
                    return Err(Error::invalid(
                        "assembly check",
                        "it records no checks; run assembly.check",
                    ));
                }
                let now = rules_now();
                if content.rules > now || (crate::rules::admitting() && content.rules != now) {
                    return Err(Error::invalid(
                        "assembly check",
                        format!("it was judged by assembly rules {}, and this hub knows rules up to {now}; use the hub that wrote it or a newer one", content.rules),
                    ));
                }
                // A record with no digest was written before it was kept;
                // `is_current` treats it as out of date once interfaces exist.
                if content.interfaces.is_some()
                    && content.interfaces != self.interface_digest(&revision.product)?
                {
                    return Err(Error::invalid(
                        "assembly check",
                        "it names interfaces other than the product's interfaces when it was recorded",
                    ));
                }
                Ok(())
            }
        }
    }

    pub fn apply(&mut self, record: &AssemblyEvent, actor: &ActorId, at_ms: u64) {
        match record {
            AssemblyEvent::InterfaceDefined { content } => {
                self.interfaces.insert(
                    content.key(),
                    InterfaceRecord {
                        content: content.clone(),
                        by: actor.clone(),
                        at_ms,
                    },
                );
            }
            AssemblyEvent::Checked { content } => self.checks.push(AssemblyCheckRecord {
                content: content.clone(),
                by: actor.clone(),
                at_ms,
            }),
        }
    }
}

pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Whether two holes share an axis, within the tolerances.
pub fn coaxial(a: &Hole, b: &Hole) -> bool {
    if dot(a.axis, b.axis).abs() < 1.0 - PARALLEL_TOLERANCE {
        return false;
    }
    let offset = [
        b.origin_mm[0] - a.origin_mm[0],
        b.origin_mm[1] - a.origin_mm[1],
        b.origin_mm[2] - a.origin_mm[2],
    ];
    let along = dot(offset, a.axis);
    let across = (dot(offset, offset) - along * along).max(0.0).sqrt();
    across <= COAXIAL_TOLERANCE_MM
}

/// The thread size of a screw from its catalogue attributes: `thread` as
/// words such as "M5" or "M5x0.8".
pub fn thread_mm(attributes: &BTreeMap<String, AttrValue>) -> Option<f64> {
    let AttrValue::Text { text } = attributes.get("thread")? else {
        return None;
    };
    leading_number(text.trim().strip_prefix(['M', 'm'])?).filter(|size| *size > 0.0)
}

/// The number `text` starts with, with a decimal point or a decimal comma.
fn leading_number(text: &str) -> Option<f64> {
    let digits = |text: &str| text.chars().take_while(char::is_ascii_digit).count();
    let whole = digits(text);
    let after = text.get(whole..)?;
    let places = after.strip_prefix(['.', ',']).map_or(0, digits);
    let number = text.get(
        ..if places == 0 {
            whole
        } else {
            whole + 1 + places
        },
    )?;
    number.replace(',', ".").parse().ok()
}

/// The pitch a `thread` attribute states, such as 1.25 in "M10x1.25". A
/// number too large to be a pitch, such as the length in "M5x16", is not one.
pub fn pitch_mm(attributes: &BTreeMap<String, AttrValue>) -> Option<f64> {
    let AttrValue::Text { text } = attributes.get("thread")? else {
        return None;
    };
    let (_, after) = text.split_once(['x', 'X', '\u{d7}'])?;
    let thread = thread_mm(attributes)?;
    leading_number(after.trim()).filter(|pitch| *pitch > 0.0 && *pitch < thread / 4.0)
}

/// Screw standards by head, each by the number after ISO or DIN. A cap
/// screw's have the head sizes of ISO 4762.
const CAP_STANDARDS: [u32; 3] = [912, 4762, 14579];
const FLAT_STANDARDS: [u32; 13] = [
    84, 85, 931, 933, 1207, 1580, 4014, 4017, 7045, 7380, 7984, 7985, 14583,
];
const COUNTERSUNK_STANDARDS: [u32; 12] = [
    963, 964, 965, 966, 2009, 2010, 7046, 7047, 7991, 10642, 14581, 14582,
];

/// What a catalogue item says of its screw's head, in its standard, its
/// name, its class or its `head` attribute. A sign that it is countersunk
/// outweighs the rest, then its standard outweighs words. What none of these
/// says is [`Head::NotStated`].
pub fn screw_head(item: &CatalogueItem) -> Head {
    let head = match item.attributes.get("head") {
        Some(AttrValue::Text { text }) => text.as_str(),
        _ => "",
    };
    let words = |text: &str| {
        let plain = text.to_lowercase();
        let plain = plain.split(|c: char| !c.is_alphanumeric());
        let plain: Vec<&str> = plain.filter(|word| !word.is_empty()).collect();
        format!(" {} ", plain.join(" "))
    };
    let (all, head) = (
        words(&format!("{} {} {head}", item.name, item.class)),
        words(head),
    );
    let has = |phrases: &[&str]| {
        phrases
            .iter()
            .any(|phrase| all.contains(&format!(" {phrase} ")))
    };
    let is = |phrases: &[&str]| phrases.iter().any(|phrase| head.trim() == *phrase);
    let mut standards = standard_numbers(item.standard.as_deref().unwrap_or_default(), true);
    standards.extend(standard_numbers(&item.name, false));
    let made_to = |numbers: &[u32]| standards.iter().any(|number| numbers.contains(number));

    let socket = has(&["socket"]);
    if made_to(&COUNTERSUNK_STANDARDS)
        || all.contains("countersunk")
        || has(&["csk", "flat head", "flathead", "oval head", "raised head"])
        || is(&["flat", "oval"])
    {
        Head::Countersunk
    } else if has(&["shoulder", "set screw", "grub"]) {
        Head::NotStated
    } else if made_to(&FLAT_STANDARDS) {
        Head::Flat
    } else if made_to(&CAP_STANDARDS) {
        Head::Cap
    } else if has(&[
        "button", "pan", "cheese", "flange", "flanged", "truss", "low head",
    ]) || (has(&["hex", "hexagon", "hexagonal"]) && !socket)
    {
        Head::Flat
    } else if has(&["cap screw", "cap head", "socket head", "shcs"]) || is(&["cap", "socket"]) {
        Head::Cap
    } else {
        Head::NotStated
    }
}

/// The numbers `text` gives after ISO, DIN or EN, such as 4762 in
/// "DIN EN ISO 4762:2004". With `bare`, the first number counts too.
fn standard_numbers(text: &str, bare: bool) -> Vec<u32> {
    let lower = text.to_lowercase();
    let mut found = Vec::new();
    let mut named = bare;
    let mut rest = lower.as_str();
    while let Some(first) = rest.chars().next() {
        let same = |c: char| {
            (c.is_ascii_digit(), c.is_alphabetic())
                == (first.is_ascii_digit(), first.is_alphabetic())
        };
        let end = rest.find(|c| !same(c)).unwrap_or(rest.len());
        let (token, after) = rest.split_at(end);
        if first.is_ascii_digit() {
            if named {
                found.extend(token.parse::<u32>().ok());
            }
            named = false;
        } else if first.is_alphabetic() {
            named = matches!(token, "iso" | "din" | "en");
        }
        rest = after;
    }
    found
}

/// Millimetres per unit of a length symbol. Exact SI symbols, and the
/// all-capital forms that cannot be confused; "Mm" is a megametre, so it is
/// not read as a millimetre.
fn mm_per(unit: &str) -> Option<f64> {
    match unit.trim() {
        "mm" | "MM" => Some(1.0),
        "cm" | "CM" => Some(10.0),
        "m" => Some(1000.0),
        _ => None,
    }
}

/// Milligrams per unit of a mass symbol. Exact SI symbols, and the
/// all-capital forms that cannot be confused; "Mg" is a megagram and "MG"
/// could be either, so neither is read.
fn mg_per(unit: &str) -> Option<u128> {
    match unit.trim() {
        "mg" => Some(1),
        "g" | "G" => Some(1000),
        "kg" | "KG" => Some(1_000_000),
        _ => None,
    }
}

/// The unit of a catalogue attribute that is a measure in a unit not
/// understood as a length (or, for `mass`, a mass), to name in a finding.
pub fn unknown_unit(attributes: &BTreeMap<String, AttrValue>, key: &str) -> Option<String> {
    let AttrValue::Measure { unit, .. } = attributes.get(key)? else {
        return None;
    };
    let understood = if key == "mass" {
        mg_per(unit).is_some()
    } else {
        mm_per(unit).is_some()
    };
    (!understood).then(|| unit.clone())
}

/// A catalogue attribute as millimetres, if it is a length.
pub fn length_mm(attributes: &BTreeMap<String, AttrValue>, key: &str) -> Option<f64> {
    let AttrValue::Measure { value, unit } = attributes.get(key)? else {
        return None;
    };
    Some(value.as_f64() * mm_per(unit)?)
}

/// A catalogue item's `mass` attribute in milligrams.
pub fn mass_mg(attributes: &BTreeMap<String, AttrValue>) -> Option<u128> {
    let AttrValue::Measure { value, unit } = attributes.get("mass")? else {
        return None;
    };
    let per_unit = mg_per(unit)?;
    // To the nearest milligram.
    Some((u128::from(value.micro()) * per_unit + 500_000) / 1_000_000)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn hole(x: f64, y: f64, z: f64, diameter: f64, length: f64) -> Hole {
        Hole {
            origin_mm: [x, y, z],
            axis: [0.0, 0.0, 1.0],
            diameter_mm: diameter,
            length_mm: length,
        }
    }

    #[test]
    fn signed_decimals_are_exact_and_placements_round_trip() {
        for (text, canonical) in [
            ("-12.5", "-12.5"),
            ("0", "0"),
            ("3.250000", "3.25"),
            ("-0.000001", "-0.000001"),
        ] {
            assert_eq!(SignedDecimal::parse(text).unwrap().to_string(), canonical);
        }
        assert!(SignedDecimal::parse("--1").is_err());
        // The refusal names the text as given, sign and all, and what a number looks like.
        let refusal = SignedDecimal::parse("-1.5x").unwrap_err().to_string();
        assert!(refusal.contains("-1.5x"), "{refusal}");
        assert!(refusal.contains("-12.5"), "{refusal}");
        assert!(SignedDecimal::parse("1e3").is_err());
        let moved: Placement = serde_json::from_str(r#"{"at":[10,-5.5,"0"]}"#).unwrap();
        assert_eq!(
            serde_json::to_string(&moved).unwrap(),
            r#"{"at":["10","-5.5","0"]}"#
        );
        assert_eq!(Placement::from_matrix(&moved.matrix()).unwrap(), moved);
        let turned = Placement::from_matrix(&[
            [0.0, -1.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 2.0],
            [0.0, 0.0, 1.0, 3.0],
        ])
        .unwrap();
        assert!(turned.rotation.is_some());
        turned.validate().unwrap();
        let skewed = Placement::from_matrix(&[
            [1.0, 0.5, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ])
        .unwrap();
        assert!(skewed.validate().is_err());
        // A mirror keeps lengths but is not a rotation.
        let mirrored = Placement::from_matrix(&[
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ])
        .unwrap();
        assert!(mirrored
            .validate()
            .unwrap_err()
            .to_string()
            .contains("mirror"));
    }

    #[test]
    fn holes_are_in_line_only_when_they_share_an_axis() {
        let through = hole(40.0, 0.0, 10.0, 5.5, 10.0);
        assert!(coaxial(&through, &hole(40.0, 0.04, 0.0, 4.2, 10.0)));
        // The planted fault: a hole 1 mm off.
        assert!(!coaxial(&through, &hole(41.0, 0.0, 0.0, 4.2, 10.0)));
        // A hole along another direction is never in line.
        let mut sideways = hole(40.0, 0.0, 0.0, 4.2, 10.0);
        sideways.axis = [1.0, 0.0, 0.0];
        assert!(!coaxial(&through, &sideways));
        // Opposite directions along the same line are the same axis.
        let mut flipped = hole(40.0, 0.0, 30.0, 4.2, 10.0);
        flipped.axis = [0.0, 0.0, -1.0];
        assert!(coaxial(&through, &flipped));
    }

    #[test]
    fn a_screws_head_is_told_by_its_standard_or_its_words_and_never_guessed() {
        let head = |name: &str, standard: Option<&str>, head: Option<&str>| {
            let mut item =
                json!({ "name": name, "class": "screw", "standard": standard, "attributes": {} });
            if let Some(head) = head {
                item["attributes"]["head"] = json!({ "text": head });
            }
            screw_head(&serde_json::from_value(item).unwrap())
        };
        for (name, standard, attribute, expected) in [
            ("M5 x 12", Some("ISO 14581"), None, Head::Countersunk),
            ("M5 x 12", Some("DIN 965"), None, Head::Countersunk),
            (
                "M5 x 12",
                Some("DIN EN ISO 7046-1:2011"),
                None,
                Head::Countersunk,
            ),
            ("M5 x 12", Some("10642"), None, Head::Countersunk),
            ("Screw DIN965 M5x12", None, None, Head::Countersunk),
            ("Flat head socket cap screw", None, None, Head::Countersunk),
            ("M5 screw", None, Some("Countersunk"), Head::Countersunk),
            // A standard's year is not its number: 2009 is countersunk.
            ("M5 x 12", Some("ISO 4762:2009"), None, Head::Cap),
            ("M5 x 12", Some("DIN 912"), None, Head::Cap),
            ("M5x12 ISO 14579 A2-70", None, None, Head::Cap),
            ("Hexagon socket head cap screw", None, None, Head::Cap),
            ("M5 screw", None, Some("cap"), Head::Cap),
            ("Button head socket cap screw", None, None, Head::Flat),
            ("Hex head bolt", Some("ISO 4017"), None, Head::Flat),
            ("Pan Torx M5", None, None, Head::Flat),
            ("Socket head shoulder screw", None, None, Head::NotStated),
            ("M5 x 16 screw", None, None, Head::NotStated),
            ("M5 x 16 screw", Some("ISO 99999"), None, Head::NotStated),
        ] {
            assert_eq!(
                head(name, standard, attribute),
                expected,
                "{name:?} {standard:?} {attribute:?}"
            );
        }
    }

    #[test]
    fn catalogue_attributes_give_thread_length_and_mass() {
        let attributes: BTreeMap<String, AttrValue> = serde_json::from_str(
            r#"{"thread":{"text":"M5x0.8"},"length":{"value":1.6,"unit":"cm"},"mass":{"value":2.5,"unit":"g"}}"#,
        )
        .unwrap();
        assert_eq!(thread_mm(&attributes), Some(5.0));
        assert_eq!(pitch_mm(&attributes), Some(0.8));
        for (thread, pitch) in [
            ("M10x1.25", Some(1.25)),
            ("M5", None),
            ("M5x16", None),
            // A decimal comma is a decimal point, and a list's comma is not.
            ("M8x1,25", Some(1.25)),
            ("M8 x 1,25 x 30", Some(1.25)),
            ("M8x1, zinc plated", Some(1.0)),
        ] {
            let stated = BTreeMap::from([(
                "thread".to_owned(),
                AttrValue::Text {
                    text: thread.to_owned(),
                },
            )]);
            assert_eq!(pitch_mm(&stated), pitch, "{thread}");
        }
        let odd: BTreeMap<String, AttrValue> =
            serde_json::from_str(r#"{"thread":{"text":"M3,5x0,6"}}"#).unwrap();
        assert_eq!((thread_mm(&odd), pitch_mm(&odd)), (Some(3.5), Some(0.6)));
        assert_eq!(length_mm(&attributes, "length"), Some(16.0));
        assert_eq!(mass_mg(&attributes), Some(2500));
        let vague: BTreeMap<String, AttrValue> =
            serde_json::from_str(r#"{"thread":{"text":"coarse"},"mass":{"text":"light"}}"#)
                .unwrap();
        assert_eq!(thread_mm(&vague), None);
        assert_eq!(mass_mg(&vague), None);
        // Unit symbols are read as written: "Mg" is a megagram and "Mm" a megametre.
        let big: BTreeMap<String, AttrValue> = serde_json::from_str(
            r#"{"length":{"value":1,"unit":"Mm"},"mass":{"value":1,"unit":"Mg"}}"#,
        )
        .unwrap();
        assert_eq!(length_mm(&big, "length"), None);
        assert_eq!(mass_mg(&big), None);
        // A fraction of a milligram rounds to the nearest milligram.
        let light: BTreeMap<String, AttrValue> =
            serde_json::from_str(r#"{"mass":{"value":0.7,"unit":"mg"}}"#).unwrap();
        assert_eq!(mass_mg(&light), Some(1));
        // All-capital symbols that cannot be confused are read too.
        let capitals: BTreeMap<String, AttrValue> = serde_json::from_str(
            r#"{"length":{"value":16,"unit":"MM"},"width":{"value":2,"unit":"CM"},"mass":{"value":2.5,"unit":"G"},"heavy":{"value":1,"unit":"KG"}}"#,
        )
        .unwrap();
        assert_eq!(length_mm(&capitals, "length"), Some(16.0));
        assert_eq!(length_mm(&capitals, "width"), Some(20.0));
        assert_eq!(mass_mg(&capitals), Some(2500));
        assert_eq!(unknown_unit(&capitals, "mass"), None);
        // "MG" could be a milligram or a megagram, so it is not read, and is named.
        let unclear: BTreeMap<String, AttrValue> =
            serde_json::from_str(r#"{"mass":{"value":1,"unit":"MG"}}"#).unwrap();
        assert_eq!(mass_mg(&unclear), None);
        assert_eq!(unknown_unit(&unclear, "mass").as_deref(), Some("MG"));
        assert_eq!(unknown_unit(&big, "length").as_deref(), Some("Mm"));
    }
}
