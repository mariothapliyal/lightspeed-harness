//! Stock and fixture records: the blanks and the workholding a job names.
//!
//! They live in the shop tenant, beside the tools and machines. Each is
//! declared once and never changed: a changed blank or fixture is a new id.
//! The release gate's condition 7 names each by its id and the digest of its
//! specification. See `docs/21-jobs-and-setup-sheets.md`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::engine::StockSize;
use super::reads::{mm, quantity_text};
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest};
use crate::research::Number;
use crate::state::{nonblank, statement};
use crate::tooling::optional_text;

fn positive(what: &'static str, value: Number) -> Result<()> {
    if value.get() > 0.0 {
        Ok(())
    } else {
        Err(Error::invalid(what, "it must be more than zero"))
    }
}

/// A length in millimetres as the hub words it, without the unit.
fn mm_number(value: f64) -> String {
    quantity_text(value, "mm")
        .trim_end_matches(" mm")
        .to_owned()
}

/// The shape and size of a blank.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StockShape {
    /// A rectangular block, X by Y by Z.
    Box { size_mm: [Number; 3] },
    /// A round bar of a diameter, cut to a length.
    RoundBar {
        diameter_mm: Number,
        length_mm: Number,
    },
}

impl StockShape {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Box { size_mm } => {
                for (what, size) in ["stock size x", "stock size y", "stock size z"]
                    .into_iter()
                    .zip(size_mm)
                {
                    positive(what, *size)?;
                }
                Ok(())
            }
            Self::RoundBar {
                diameter_mm,
                length_mm,
            } => {
                positive("stock diameter", *diameter_mm)?;
                positive("stock length", *length_mm)
            }
        }
    }

    /// The size in words, such as "40 by 30 by 12 mm".
    pub fn text(&self) -> String {
        let number = |value: Number| mm_number(value.get());
        match self {
            Self::Box { size_mm } => sizes_words(size_mm.map(Number::get)),
            Self::RoundBar {
                diameter_mm,
                length_mm,
            } => format!(
                "Round bar {} mm across, {} mm long",
                number(*diameter_mm),
                number(*length_mm)
            ),
        }
    }
}

/// How far the manifest's stock may be from its record's size, per
/// dimension, and still agree (page 21, decision 9).
pub const STOCK_SIZE_TOLERANCE_MM: f64 = 0.01;

fn size_words(size: &StockSize) -> String {
    match size {
        StockSize::Box { size_mm } => sizes_words(*size_mm),
        StockSize::RoundBar {
            diameter_mm,
            length_mm,
        } => format!(
            "a round bar {} mm across, {} mm long",
            mm_number(*diameter_mm),
            mm_number(*length_mm)
        ),
    }
}

/// Whether a manifest's stock size agrees with stock record `id`, within
/// [`STOCK_SIZE_TOLERANCE_MM`] in every dimension. `Ok` and `Err` both hold
/// the hub's words. Used by the gate and the setup sheet alike.
pub fn size_agreement(
    manifest: &StockSize,
    id: &str,
    record: &StockShape,
) -> std::result::Result<String, String> {
    let pairs: Vec<(&str, f64, f64)> = match (manifest, record) {
        (StockSize::Box { size_mm }, StockShape::Box { size_mm: declared }) => ["X", "Y", "Z"]
            .into_iter()
            .zip(size_mm.iter().zip(declared))
            .map(|(axis, (m, r))| (axis, *m, r.get()))
            .collect(),
        (
            StockSize::RoundBar {
                diameter_mm,
                length_mm,
            },
            StockShape::RoundBar {
                diameter_mm: d,
                length_mm: l,
            },
        ) => vec![
            ("the diameter", *diameter_mm, d.get()),
            ("the length", *length_mm, l.get()),
        ],
        (StockSize::Box { .. }, StockShape::RoundBar { .. }) => {
            return Err(format!(
                "The manifest's stock is a box and stock record {id} is a round bar."
            ))
        }
        (StockSize::RoundBar { .. }, StockShape::Box { .. }) => {
            return Err(format!(
                "The manifest's stock is a round bar and stock record {id} is a box."
            ))
        }
    };
    // A difference that is not a number does not agree either.
    let within = |difference: f64| difference <= STOCK_SIZE_TOLERANCE_MM;
    let off: Vec<String> = pairs
        .iter()
        .filter(|(_, m, r)| !within((m - r).abs()))
        .map(|(what, m, r)| format!("{what} differs by {}", quantity_text((m - r).abs(), "mm")))
        .collect();
    if off.is_empty() {
        Ok(format!(
            "The manifest's stock, {}, agrees with stock record {id}, {}, within {}.",
            size_words(manifest),
            record.text(),
            quantity_text(STOCK_SIZE_TOLERANCE_MM, "mm")
        ))
    } else {
        Err(format!(
            "The manifest's stock is {} and stock record {id} is {}: {}, more than {}.",
            size_words(manifest),
            record.text(),
            off.join(", "),
            quantity_text(STOCK_SIZE_TOLERANCE_MM, "mm")
        ))
    }
}

/// How far each size of the inspected part may be outside the job's
/// finished part envelope and still fit (page 21, decision 28).
pub const PART_SIZE_TOLERANCE_MM: f64 = 0.01;

/// How much larger than the inspected part the envelope's outer box may be,
/// on each size. The outer box is what the leftover check allows to remain,
/// so a loose one lets a part with stock still on it pass as finished. The
/// sample jobs leave 0.08 mm.
pub const PART_SIZE_ALLOWANCE_MM: f64 = 0.1;

/// A box's three sizes in words, in its own axis order: "40 by 30 by 10 mm".
fn sizes_words(size: [f64; 3]) -> String {
    let [x, y, z] = size.map(mm_number);
    format!("{x} by {y} by {z} mm")
}

/// A box as a manifest declares it: its lower and upper corners.
pub type CornerBox = [[f64; 3]; 2];

/// A box's three sizes from its corners.
fn box_sizes([min, max]: CornerBox) -> [f64; 3] {
    std::array::from_fn(|axis| max[axis] - min[axis])
}

/// Sizes largest first.
fn largest_first(mut size: [f64; 3]) -> [f64; 3] {
    size.sort_by(|a, b| b.total_cmp(a));
    size
}

/// Whether an inspected part of sizes `part` fits a finished part envelope
/// whose inner and outer boxes have corners `inner` and `outer`: each size,
/// sorted largest to smallest, must lie between the inner box's size and
/// the outer box's size at the same place in that order, within
/// [`PART_SIZE_TOLERANCE_MM`], and the outer box may be at most
/// [`PART_SIZE_ALLOWANCE_MM`] larger. The inner box has no such limit: a
/// pocket or a hole needs it smaller. Sorting compares sizes, not positions, so it
/// is blind to which way the part is turned: any swap of axes of a true fit
/// still fits. That is the point, because the CAD file's frame is not the
/// job's part frame. `Ok` and `Err` both hold the hub's words; the caller adds
/// what to do about an `Err`, which differs between the gate and the job
/// editor.
pub fn part_size_agreement(
    part: [f64; 3],
    inner: CornerBox,
    outer: CornerBox,
) -> std::result::Result<String, String> {
    let (inner, outer) = (box_sizes(inner), box_sizes(outer));
    let envelope = format!(
        "the job's finished part envelope, {} to {}",
        sizes_words(inner),
        sizes_words(outer)
    );
    let (p, i, o) = (
        largest_first(part),
        largest_first(inner),
        largest_first(outer),
    );
    let tolerance = PART_SIZE_TOLERANCE_MM;
    // A size that is not a number does not fit either.
    let off: Vec<String> = ["largest", "middle", "smallest"]
        .into_iter()
        .enumerate()
        .filter(|&(k, _)| !(i[k] - tolerance <= p[k] && p[k] <= o[k] + tolerance))
        .map(|(k, which)| {
            format!(
                "its {which} size, {}, is more than {} outside {} to {}",
                quantity_text(p[k], "mm"),
                quantity_text(tolerance, "mm"),
                mm_number(i[k]),
                quantity_text(o[k], "mm")
            )
        })
        .collect();
    if off.is_empty() {
        let allowance = PART_SIZE_ALLOWANCE_MM;
        let loose: Vec<String> = ["largest", "middle", "smallest"]
            .into_iter()
            .enumerate()
            .filter(|&(k, _)| o[k] - p[k] > allowance + 1e-9)
            .map(|(k, which)| {
                format!(
                    "{} on its {which} size, {}",
                    quantity_text(o[k] - p[k], "mm"),
                    quantity_text(p[k], "mm")
                )
            })
            .collect();
        if !loose.is_empty() {
            return Err(format!(
                "The outer box of {envelope}, is too large for the inspected part, {}: it leaves {}, and at most {} may be left, or stock still on the part would pass as finished. Sizes are compared largest to smallest, so it does not matter which way the part is turned.",
                sizes_words(part),
                loose.join("; "),
                quantity_text(allowance, "mm")
            ));
        }
        Ok(format!(
            "The inspected part, {}, fits {envelope}, within {}.",
            sizes_words(part),
            quantity_text(tolerance, "mm")
        ))
    } else {
        Err(format!(
            "The inspected part, {}, does not fit {envelope}: {}. Sizes are compared largest to smallest, so it does not matter which way the part is turned.",
            sizes_words(part),
            off.join("; ")
        ))
    }
}

/// A blank: its material, shape and size.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StockSpec {
    pub material: String,
    pub shape: StockShape,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl StockSpec {
    pub fn validate(&self) -> Result<()> {
        nonblank("stock material", &self.material)?;
        self.shape.validate()?;
        optional_text("stock supplier", &self.supplier)?;
        self.note
            .as_ref()
            .map_or(Ok(()), |note| statement("stock note", note))
    }
}

/// A kind of workholding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixtureKind {
    Vise,
    Clamps,
    FixturePlate,
    Chuck,
    Other,
}

impl FixtureKind {
    /// Every kind, in the order a form lists them.
    pub const ALL: [Self; 5] = [
        Self::Vise,
        Self::Clamps,
        Self::FixturePlate,
        Self::Chuck,
        Self::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vise => "vise",
            Self::Clamps => "clamps",
            Self::FixturePlate => "fixture_plate",
            Self::Chuck => "chuck",
            Self::Other => "other",
        }
    }

    /// The kind's name for people.
    pub fn title(self) -> &'static str {
        match self {
            Self::Vise => "Vise",
            Self::Clamps => "Clamps",
            Self::FixturePlate => "Fixture plate",
            Self::Chuck => "Chuck",
            Self::Other => "Other",
        }
    }
}

/// A piece of workholding: its kind and what it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureSpec {
    pub kind: FixtureKind,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl FixtureSpec {
    pub fn validate(&self) -> Result<()> {
        statement("fixture description", &self.description)?;
        self.note
            .as_ref()
            .map_or(Ok(()), |note| statement("fixture note", note))
    }
}

/// What the stock and fixture forms offer, so a form lists only what the hub
/// reads: each stock shape and each fixture kind, with its name for people.
pub fn form_facts() -> Value {
    json!({
        "stock_shapes": [
            {"kind": "box", "title": "Box"},
            {"kind": "round_bar", "title": "Round bar"},
        ],
        "fixture_kinds": FixtureKind::ALL
            .iter()
            .map(|kind| json!({"kind": kind.as_str(), "title": kind.title()}))
            .collect::<Vec<_>>(),
    })
}

/// A declared blank.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StockRecord {
    /// The canonical digest of the specification.
    pub digest: Digest,
    pub spec: StockSpec,
    pub by: ActorId,
    pub at_ms: u64,
}

impl StockRecord {
    /// The record as the reads give it, worded for people.
    pub fn view(&self, id: &str) -> Value {
        let (shape, size) = match &self.spec.shape {
            StockShape::Box { size_mm: [x, y, z] } => (
                "box",
                json!({"x": mm(x.get()), "y": mm(y.get()), "z": mm(z.get())}),
            ),
            StockShape::RoundBar {
                diameter_mm,
                length_mm,
            } => (
                "round_bar",
                json!({"diameter": mm(diameter_mm.get()), "length": mm(length_mm.get())}),
            ),
        };
        json!({
            "stock": id,
            "digest": self.digest,
            "material": self.spec.material,
            "shape": shape,
            "size": size,
            "size_text": self.spec.shape.text(),
            "supplier": self.spec.supplier,
            "note": self.spec.note,
            "by": self.by,
            "at_ms": self.at_ms,
        })
    }
}

/// A declared piece of workholding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureRecord {
    /// The canonical digest of the specification.
    pub digest: Digest,
    pub spec: FixtureSpec,
    pub by: ActorId,
    pub at_ms: u64,
}

impl FixtureRecord {
    /// The record as the reads give it, worded for people.
    pub fn view(&self, id: &str) -> Value {
        json!({
            "fixture": id,
            "digest": self.digest,
            "kind": self.spec.kind.as_str(),
            "kind_text": self.spec.kind.title(),
            "description": self.spec.description,
            "note": self.spec.note,
            "by": self.by,
            "at_ms": self.at_ms,
        })
    }
}
