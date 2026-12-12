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

fn positive(what: &'static str, value: Number) -> Result<()> {
    if value.get() > 0.0 {
        Ok(())
    } else {
        Err(Error::invalid(what, "it must be more than zero"))
    }
}

fn optional_text(what: &'static str, value: Option<&String>) -> Result<()> {
    value.map_or(Ok(()), |text| nonblank(what, text))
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
        let number = |value: Number| {
            let text = format!("{:.3}", value.get());
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        };
        match self {
            Self::Box { size_mm: [x, y, z] } => {
                format!("{} by {} by {} mm", number(*x), number(*y), number(*z))
            }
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
    let number = |value: f64| {
        quantity_text(value, "mm")
            .trim_end_matches(" mm")
            .to_owned()
    };
    match size {
        StockSize::Box { size_mm: [x, y, z] } => {
            format!("{} by {} by {} mm", number(*x), number(*y), number(*z))
        }
        StockSize::RoundBar {
            diameter_mm,
            length_mm,
        } => format!(
            "a round bar {} mm across, {} mm long",
            number(*diameter_mm),
            number(*length_mm)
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
        optional_text("stock supplier", self.supplier.as_ref())?;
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
