//! The contract between the hub and a geometry worker.
//!
//! A worker reads a model file and reports what it found. The hub never trusts
//! a worker's numbers alone: it records the report as evidence, together with
//! the worker's name and version, and can compare it with a second method.

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::units::LengthUnit;

pub struct GeometryInput<'a> {
    pub media_type: &'a str,
    pub bytes: &'a [u8],
    /// The unit the revision declares for this file. Formats that carry their
    /// own unit, such as STEP, must agree with it; formats that do not, such
    /// as STL, cannot be read without it.
    pub declared_unit: Option<LengthUnit>,
}

pub trait GeometryWorker: Send + Sync {
    fn name(&self) -> &str;
    fn version(&self) -> &str;
    /// Checks validity, measures, and finds features. An unreadable file is an
    /// error; a readable but invalid one is a report with `valid` false.
    fn inspect(&self, input: &GeometryInput<'_>) -> Result<GeometryReport>;
    /// Whether `bytes` are STEP at all: an ISO-10303-21 file whose text this
    /// worker can parse, whether or not it can measure what the file
    /// describes. The default checks only the header.
    fn parse_step(&self, bytes: &[u8]) -> Result<()> {
        let text = String::from_utf8_lossy(bytes.get(..64).unwrap_or(bytes));
        if text.trim_start().starts_with("ISO-10303-21;") {
            Ok(())
        } else {
            Err(crate::error::Error::invalid(
                "STEP file",
                "it does not start with ISO-10303-21;",
            ))
        }
    }
    /// Draws the model as SVG, for display only.
    fn render(&self, input: &GeometryInput<'_>) -> Result<Vec<u8>>;
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GeometryReport {
    /// How the numbers were obtained, for example "exact b-rep integration".
    pub method: String,
    /// The unit the file is written in. Every number below is in millimetres.
    pub source_unit: LengthUnit,
    pub valid: bool,
    pub findings: Vec<String>,
    pub measurements: Option<Measurements>,
    pub features: Vec<Feature>,
    /// Walls and floors much thinner than they are wide. Reports stored
    /// before these were found read back with none.
    #[serde(default)]
    pub thin_sections: Vec<ThinSection>,
    /// Inside corners that only a tool running along them can cut. Reports
    /// stored before these were found read back with none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub corners: Vec<InsideCorner>,
}

impl GeometryReport {
    /// The three sizes of the part's bounding box in millimetres, in the
    /// file's axis order, when the report measured one and every size is
    /// positive and finite. The one reader of an inspected part's size: the
    /// DFM shape, the release gate's part size check and the job editor.
    pub fn bbox_size_mm(&self) -> Option<[f64; 3]> {
        let m = self.measurements.as_ref()?;
        let size: [f64; 3] = std::array::from_fn(|i| m.bbox_max_mm[i] - m.bbox_min_mm[i]);
        size.into_iter()
            .all(|s| s.is_finite() && s > 0.0)
            .then_some(size)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measurements {
    pub volume_mm3: f64,
    pub area_mm2: f64,
    pub bbox_min_mm: [f64; 3],
    pub bbox_max_mm: [f64; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureKind {
    /// A cylindrical face whose material is outside it.
    Hole,
    /// A cylindrical face whose material is inside it.
    Boss,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    /// Derived from the feature's shape and position, so it stays the same
    /// across revisions that do not move or resize it.
    pub id: String,
    pub kind: FeatureKind,
    pub diameter_mm: f64,
    /// Length along the axis.
    pub length_mm: f64,
    /// For holes: whether it runs right through the part.
    pub through: Option<bool>,
    pub axis_origin_mm: [f64; 3],
    pub axis_direction: [f64; 3],
    /// For holes: whether each end is open, the one at `axis_origin_mm`
    /// first. Reports stored before this was found have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_ends: Option<[bool; 2]>,
}

/// An inside corner between two walls, closed off so that a tool can reach it
/// only along its length: the corners of a pocket, not of an open step. A
/// round tool leaves its own radius in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InsideCorner {
    /// Derived from the corner's shape and position, like a feature's.
    pub id: String,
    /// 0 for a sharp one.
    pub radius_mm: f64,
    /// Length along the corner.
    pub depth_mm: f64,
    /// Whether a tool can come in at each end, the one at `origin_mm` first.
    /// With neither open the corner is an undercut.
    pub open_ends: [bool; 2],
    /// Middle of the corner's wall at its lower end.
    pub origin_mm: [f64; 3],
    /// Unit direction along it, away from `origin_mm`.
    pub direction: [f64; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionKind {
    /// Its faces are vertical: the material stands up like a wall.
    Wall,
    /// Its faces are horizontal, with Z up as the file is written.
    Floor,
}

/// A rectangle of material between opposed parallel flat faces whose
/// governing span is at least three thicknesses, or any at most 1 mm thick.
/// The governing span is the extent away from the edge for a piece held on
/// one edge, else the smaller extent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThinSection {
    /// Derived from the section's shape and position, like a feature's.
    pub id: String,
    pub kind: SectionKind,
    /// The thinnest point of the rectangle.
    pub thickness_mm: f64,
    /// Extents of the rectangle, longer first. A piece of another shape is
    /// split into rectangles, largest first; small enclosed holes count as material.
    pub span_mm: [f64; 2],
    /// Middle of the rectangle (or the nearest material to it), halfway through.
    pub centre_mm: [f64; 3],
    /// Unit normal across the thickness, with its first non-zero component positive.
    pub normal: [f64; 3],
    /// Unit directions of `span_mm`, in the same order.
    #[serde(default)]
    pub span_directions: [[f64; 3]; 2],
    /// For each span direction, whether material carries on past its low
    /// and its high edge. A piece held on one edge only is measured from it.
    #[serde(default)]
    pub attached: [[bool; 2]; 2],
    /// Middle of the rectangle, halfway through, even where a hole leaves no
    /// material there; reports stored before it was added have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub middle_mm: Option<[f64; 3]>,
}

impl Measurements {
    /// Differences larger than the tolerances, described for a person.
    /// `relative` applies to volume and area, `absolute_mm` to the box.
    pub fn compare(&self, other: &Measurements, relative: f64, absolute_mm: f64) -> Vec<String> {
        let mut differences = Vec::new();
        for (what, a, b) in [
            ("volume (mm3)", self.volume_mm3, other.volume_mm3),
            ("area (mm2)", self.area_mm2, other.area_mm2),
        ] {
            let scale = a.abs().max(b.abs()).max(f64::MIN_POSITIVE);
            if (a - b).abs() / scale > relative {
                differences.push(format!("{what} differs: {a:.6} against {b:.6}"));
            }
        }
        for axis in 0..3 {
            for (end, a, b) in [
                ("minimum", self.bbox_min_mm[axis], other.bbox_min_mm[axis]),
                ("maximum", self.bbox_max_mm[axis], other.bbox_max_mm[axis]),
            ] {
                if (a - b).abs() > absolute_mm {
                    let name = ["x", "y", "z"][axis];
                    differences.push(format!(
                        "bounding box {end} {name} differs: {a:.6} against {b:.6} mm"
                    ));
                }
            }
        }
        differences
    }
}
