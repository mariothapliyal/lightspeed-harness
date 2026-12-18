//! Declared shop capabilities, DFM reports and deterministic NZD pricing.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::geometry::{Feature, FeatureKind, GeometryReport};
use crate::ids::{Digest, TenantId};

pub const DFM_CHECK: &str = "dfm.check";
pub(crate) const DAY_MS: u64 = 86_400_000;
pub(crate) const MICRO: u128 = 1_000_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuttingTool {
    pub diameter_mm: f64,
    pub reach_mm: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineProfile {
    pub name: String,
    pub travel_mm: [f64; 3],
    pub materials: BTreeSet<String>,
    pub tools: Vec<CuttingTool>,
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

impl MachineProfile {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::invalid(
                "machine profile",
                "declare a non-empty name",
            ));
        }
        if !self.travel_mm.into_iter().all(positive) {
            return Err(Error::invalid(
                "machine profile",
                "declare positive, finite X, Y and Z travel in mm",
            ));
        }
        if self.materials.is_empty() || self.materials.iter().any(|m| m.trim().is_empty()) {
            return Err(Error::invalid(
                "machine profile",
                "declare the materials the machine can cut",
            ));
        }
        if self.tools.is_empty()
            || self
                .tools
                .iter()
                .any(|t| !positive(t.diameter_mm) || !positive(t.reach_mm))
        {
            return Err(Error::invalid(
                "machine profile",
                "declare tools with positive, finite diameter and reach in mm",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialPrice {
    pub density_kg_m3: f64,
    pub price_per_kg_cents: u64,
    pub removal_rate_mm3_min: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriceBook {
    pub materials: BTreeMap<String, MaterialPrice>,
    pub machine_rate_cents_per_hour: BTreeMap<String, u64>,
    pub setup_cents: u64,
    pub per_hole_minutes: f64,
    pub stock_allowance_mm_per_side: f64,
    pub gst_basis_points: u32,
    pub validity_days: u32,
}

impl PriceBook {
    pub fn validate(&self) -> Result<()> {
        if self.materials.is_empty()
            || self.materials.iter().any(|(name, material)| {
                name.trim().is_empty()
                    || micro(material.density_kg_m3).is_none_or(|v| v == 0)
                    || micro(material.removal_rate_mm3_min).is_none_or(|v| v == 0)
            })
        {
            return Err(Error::invalid("price book", "declare materials with positive density and removal rate (precision: six decimals)"));
        }
        if self.machine_rate_cents_per_hour.is_empty()
            || self
                .machine_rate_cents_per_hour
                .keys()
                .any(|name| name.trim().is_empty())
        {
            return Err(Error::invalid(
                "price book",
                "declare hourly rates by machine profile name",
            ));
        }
        if micro(self.per_hole_minutes).is_none()
            || !self.stock_allowance_mm_per_side.is_finite()
            || self.stock_allowance_mm_per_side < 0.0
            || self.gst_basis_points > 10_000
            || self.validity_days == 0
        {
            return Err(Error::invalid("price book", "declare nonnegative finite time and stock allowance, GST from 0 to 10000 basis points, and positive validity days"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Blocking,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DfmIssue {
    Travel { axis: usize },
    Material,
    HoleDiameter,
    HoleReach,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DfmFinding {
    pub severity: Severity,
    pub location: String,
    pub reason: String,
    pub issue: DfmIssue,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCheck {
    pub profile: Digest,
    pub capable: bool,
    pub findings: Vec<DfmFinding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DfmReport {
    pub revision: Digest,
    pub inspection: Digest,
    pub shop: TenantId,
    pub price_book: Option<Digest>,
    pub profiles: BTreeMap<String, ProfileCheck>,
    pub assumptions: Vec<String>,
}

pub(crate) struct PartShape {
    pub bbox_mm: [f64; 3],
    pub volume_mm3: f64,
    pub holes: Vec<Feature>,
}

impl PartShape {
    pub fn from_report(report: &GeometryReport) -> Result<Self> {
        let m = report
            .measurements
            .as_ref()
            .ok_or_else(|| Error::invalid("geometry inspection", "it has no measurements"))?;
        let bbox_mm = std::array::from_fn(|i| m.bbox_max_mm[i] - m.bbox_min_mm[i]);
        let holes: Vec<_> = report
            .features
            .iter()
            .filter(|f| f.kind == FeatureKind::Hole)
            .cloned()
            .collect();
        if !bbox_mm.into_iter().all(positive)
            || !positive(m.volume_mm3)
            || holes
                .iter()
                .any(|f| !positive(f.diameter_mm) || !positive(f.length_mm))
        {
            return Err(Error::invalid(
                "geometry inspection",
                "part size, volume and hole sizes must be positive and finite",
            ));
        }
        Ok(Self {
            bbox_mm,
            volume_mm3: m.volume_mm3,
            holes,
        }
        .normalize_bores())
    }

    pub fn stock_mm(&self, allowance: f64) -> [f64; 3] {
        self.bbox_mm.map(|size| size + 2.0 * allowance)
    }

    pub fn with_hole(&self, id: &str, diameter_mm: f64, length_mm: f64) -> Self {
        let mut adjusted = Self {
            bbox_mm: self.bbox_mm,
            volume_mm3: self.volume_mm3,
            holes: self.holes.clone(),
        };
        if let Some(hole) = adjusted.holes.iter_mut().find(|h| h.id == id) {
            let volume = |d: f64, l: f64| PI * (d / 2.0).powi(2) * l;
            adjusted.volume_mm3 +=
                volume(hole.diameter_mm, hole.length_mm) - volume(diameter_mm, length_mm);
            if hole.through == Some(false) && opens_into_high_shoulder(hole, &self.holes) {
                let shift = hole.length_mm - length_mm;
                for (origin, direction) in hole.axis_origin_mm.iter_mut().zip(hole.axis_direction) {
                    *origin += shift * direction;
                }
            }
            hole.diameter_mm = diameter_mm;
            hole.length_mm = length_mm;
        }
        adjusted.normalize_bores()
    }

    pub fn normalize_bores(mut self) -> Self {
        self.holes = merge_bores(self.holes);
        self
    }
}

fn fits(required: f64, available: f64) -> bool {
    required.is_finite() && required <= available + 1e-9 * available
}

pub(crate) fn required_reach(hole: &Feature, holes: &[Feature]) -> f64 {
    if hole.through == Some(true)
        && !holes
            .iter()
            .any(|other| hole.id != other.id && shares_bore(hole, other))
    {
        hole.length_mm / 2.0
    } else {
        hole.length_mm
    }
}

fn shares_bore(hole: &Feature, other: &Feature) -> bool {
    joined_extent(hole, other).is_some()
}

fn opens_into_high_shoulder(pilot: &Feature, holes: &[Feature]) -> bool {
    holes.iter().any(|shoulder| {
        shoulder.diameter_mm > pilot.diameter_mm
            && joined_extent(pilot, shoulder)
                .is_some_and(|(low, high)| low > 0.0 && high >= pilot.length_mm)
    })
}

fn joined_extent(hole: &Feature, other: &Feature) -> Option<(f64, f64)> {
    let tolerance = 1e-7 * (hole.diameter_mm.max(other.diameter_mm) / 2.0).max(1.0);
    let dot = |a: [f64; 3], b: [f64; 3]| a.into_iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let axis = hole.axis_direction;
    let alignment = dot(axis, other.axis_direction);
    if (alignment.abs() - 1.0).abs() > 1e-12 {
        return None;
    }
    let offset = std::array::from_fn(|i| other.axis_origin_mm[i] - hole.axis_origin_mm[i]);
    let start = dot(offset, axis);
    let radial: [f64; 3] = std::array::from_fn(|i| offset[i] - start * axis[i]);
    let end = start + alignment.signum() * other.length_mm;
    let (low, high) = (start.min(end), start.max(end));
    (dot(radial, radial) <= tolerance.powi(2)
        && low <= hole.length_mm + tolerance
        && high >= -tolerance)
        .then_some((low, high))
}

fn merge_bores(holes: Vec<Feature>) -> Vec<Feature> {
    // In input order, each bore absorbs the earliest pending section it joins,
    // then looks again from the front, since the longer bore may now reach a
    // section it missed. Order and surviving ids are part of the DFM evidence.
    // A taken section leaves a gap rather than shifting the rest along.
    let mut pending: Vec<Option<Feature>> = holes.into_iter().map(Some).collect();
    let mut merged = Vec::new();
    for next in 0..pending.len() {
        let Some(mut bore) = pending[next].take() else {
            continue;
        };
        let diameter_tolerance = 2e-9 * (bore.diameter_mm / 2.0).max(1.0);
        while let Some((index, (low, high))) =
            pending[next + 1..]
                .iter()
                .enumerate()
                .find_map(|(offset, section)| {
                    let section = section.as_ref()?;
                    ((bore.diameter_mm - section.diameter_mm).abs() <= diameter_tolerance)
                        .then(|| joined_extent(&bore, section))
                        .flatten()
                        .map(|extent| (next + 1 + offset, extent))
                })
        {
            let Some(section) = pending[index].take() else {
                break;
            };
            let start = low.min(0.0);
            bore.length_mm = high.max(bore.length_mm) - start;
            for (origin, direction) in bore.axis_origin_mm.iter_mut().zip(bore.axis_direction) {
                *origin += start * direction;
            }
            bore.through = match (bore.through, section.through) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            };
        }
        merged.push(bore);
    }
    merged
}

pub(crate) fn profile_check(
    shape: &PartShape,
    material: Option<&str>,
    profile: &MachineProfile,
    allowance: f64,
) -> Vec<DfmFinding> {
    let mut findings = Vec::new();
    let mut block = |location: &str, issue, reason| {
        findings.push(DfmFinding {
            severity: Severity::Blocking,
            location: location.to_owned(),
            reason,
            issue,
        })
    };
    for (axis, ((required, available), axis_name)) in shape
        .stock_mm(allowance)
        .into_iter()
        .zip(profile.travel_mm)
        .zip(["X", "Y", "Z"])
        .enumerate()
    {
        if !fits(required, available) {
            block("part", DfmIssue::Travel { axis }, format!(
                "Part (including stock) needs {required:.3} mm on {axis_name}; {} has {available:.3} mm of travel.",
                profile.name
            ));
        }
    }
    match material {
        Some(material) if profile.materials.contains(material) => {}
        Some(material) => block("material", DfmIssue::Material, format!(
            "{} is not declared to cut {material}; declared materials: {}.",
            profile.name, profile.materials.iter().cloned().collect::<Vec<_>>().join(", ")
        )),
        None => block("material", DfmIssue::Material,
            "The revision does not declare a material; select a material and create a new revision.".to_owned()),
    }
    for hole in &shape.holes {
        let diameter = hole.diameter_mm;
        let length = hole.length_mm;
        let reach = required_reach(hole, &shape.holes);
        let best_reach = profile
            .tools
            .iter()
            .filter(|t| fits(t.diameter_mm, diameter))
            .map(|t| t.reach_mm)
            .reduce(f64::max);
        let prefix = format!(
            "Hole {} is {diameter:.3} mm in diameter and {length:.3} mm deep",
            hole.id
        );
        match best_reach {
            None => {
                if let Some(smallest) = profile.tools.iter().map(|t| t.diameter_mm).reduce(f64::min) {
                    block(&hole.id, DfmIssue::HoleDiameter, format!(
                        "{prefix}; the smallest tool on {} is {smallest:.3} mm.", profile.name
                    ));
                }
            }
            Some(best) if !fits(reach, best) => block(&hole.id, DfmIssue::HoleReach, format!(
                "{prefix} and needs {reach:.3} mm of reach; a tool that fits on {} reaches at most {best:.3} mm.",
                profile.name
            )),
            Some(_) => {}
        }
    }
    findings
}

#[cfg(test)]
mod reach_tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::geometry::Measurements;
    use crate::LengthUnit;

    /// origin/main's merge, kept to check the output (order and surviving ids)
    /// is unchanged.
    fn merge_bores_main(holes: Vec<Feature>) -> Vec<Feature> {
        let mut pending: std::collections::VecDeque<_> = holes.into();
        let mut merged = Vec::new();
        while let Some(mut bore) = pending.pop_front() {
            while let Some((index, (low, high))) =
                pending.iter().enumerate().find_map(|(index, section)| {
                    let diameter_tolerance = 2e-9 * (bore.diameter_mm / 2.0).max(1.0);
                    ((bore.diameter_mm - section.diameter_mm).abs() <= diameter_tolerance)
                        .then(|| joined_extent(&bore, section))
                        .flatten()
                        .map(|extent| (index, extent))
                })
            {
                let Some(section) = pending.remove(index) else {
                    break;
                };
                let start = low.min(0.0);
                bore.length_mm = high.max(bore.length_mm) - start;
                for (origin, direction) in bore.axis_origin_mm.iter_mut().zip(bore.axis_direction) {
                    *origin += start * direction;
                }
                bore.through = match (bore.through, section.through) {
                    (Some(false), _) | (_, Some(false)) => Some(false),
                    (Some(true), Some(true)) => Some(true),
                    _ => None,
                };
            }
            merged.push(bore);
        }
        merged
    }

    #[test]
    fn merge_bores_matches_main_in_order_and_surviving_ids() {
        let mut seed: u64 = 0x0b0e_5eed;
        let mut below = |n: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        for case in 0..2000 {
            let count = 1 + below(12) as usize;
            let holes: Vec<Feature> = (0..count)
                .map(|i| {
                    // Few axes, diameters and short sections on a coarse
                    // grid, so many sections touch and chains form.
                    let axis = below(3);
                    let sign = if below(2) == 0 { 1.0 } else { -1.0 };
                    let mut direction = [0.0; 3];
                    direction[2] = sign;
                    let x = [0.0, 0.0, 10.0][axis as usize];
                    Feature {
                        id: format!("h{case}-{i}"),
                        kind: FeatureKind::Hole,
                        diameter_mm: [4.0, 4.0, 6.0][below(3) as usize],
                        length_mm: 1.0 + below(4) as f64,
                        through: [Some(true), Some(false), None][below(3) as usize],
                        axis_origin_mm: [x, 0.0, below(10) as f64],
                        axis_direction: direction,
                    }
                })
                .collect();
            assert_eq!(
                merge_bores(holes.clone()),
                merge_bores_main(holes.clone()),
                "{holes:?}"
            );
        }
    }

    #[test]
    fn split_faces_form_one_through_bore_for_diameter_and_reach() {
        let middle = Feature {
            id: "middle".to_owned(),
            kind: FeatureKind::Hole,
            diameter_mm: 8.0,
            length_mm: 7.0,
            through: Some(true),
            axis_origin_mm: [0.0, 0.0, 2.0],
            axis_direction: [0.0, 0.0, 1.0],
        };
        let low = Feature {
            id: "low".to_owned(),
            length_mm: 2.0,
            axis_direction: [0.0, 0.0, -1.0],
            ..middle.clone()
        };
        let high = Feature {
            id: "high".to_owned(),
            length_mm: 1.0,
            axis_origin_mm: [0.0, 0.0, 9.0],
            ..middle.clone()
        };
        let report = GeometryReport {
            method: "test".to_owned(),
            source_unit: LengthUnit::Millimetre,
            valid: true,
            findings: vec![],
            measurements: Some(Measurements {
                volume_mm3: 1000.0,
                area_mm2: 900.0,
                bbox_min_mm: [0.0; 3],
                bbox_max_mm: [20.0, 20.0, 10.0],
            }),
            features: vec![low, high, middle],
            thin_sections: Vec::new(),
        };
        let shape = PartShape::from_report(&report).unwrap();
        let mut profile = MachineProfile {
            name: "mill".to_owned(),
            travel_mm: [30.0; 3],
            materials: BTreeSet::from(["steel".to_owned()]),
            tools: vec![CuttingTool {
                diameter_mm: 8.0,
                reach_mm: 5.0,
            }],
        };
        assert!(profile_check(&shape, Some("steel"), &profile, 0.0).is_empty());
        assert_eq!(shape.holes.len(), 1);
        profile.tools[0].reach_mm = 4.9;
        let findings = profile_check(&shape, Some("steel"), &profile, 0.0);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].reason.contains("needs 5.000 mm of reach"));
    }

    #[test]
    fn a_counterbore_needs_full_reach_to_the_shoulder() {
        let wide = Feature {
            id: "counterbore".to_owned(),
            kind: FeatureKind::Hole,
            diameter_mm: 8.0,
            length_mm: 6.0,
            through: Some(true),
            axis_origin_mm: [0.0, 0.0, 0.0],
            axis_direction: [0.0, 0.0, 1.0],
        };
        let pilot = Feature {
            id: "pilot".to_owned(),
            diameter_mm: 3.0,
            length_mm: 2.0,
            axis_origin_mm: [0.0, 0.0, 8.0],
            axis_direction: [0.0, 0.0, -1.0],
            ..wide.clone()
        };
        let mut shape = PartShape {
            bbox_mm: [20.0, 20.0, 8.0],
            volume_mm3: 3000.0,
            holes: vec![wide, pilot],
        };
        let profile = MachineProfile {
            name: "mill".to_owned(),
            travel_mm: [30.0; 3],
            materials: BTreeSet::from(["steel".to_owned()]),
            tools: vec![CuttingTool {
                diameter_mm: 3.0,
                reach_mm: 4.0,
            }],
        };
        let findings = profile_check(&shape, Some("steel"), &profile, 0.0);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].location, "counterbore");
        assert!(matches!(findings[0].issue, DfmIssue::HoleReach));
        assert!(findings[0].reason.contains("needs 6.000 mm of reach"));

        shape.holes[1].axis_origin_mm[0] = 1.0;
        assert!(profile_check(&shape, Some("steel"), &profile, 0.0).is_empty());
        shape.holes[1].axis_origin_mm = [0.0, 0.0, 9.0];
        assert!(profile_check(&shape, Some("steel"), &profile, 0.0).is_empty());
        shape.holes.pop();
        assert!(profile_check(&shape, Some("steel"), &profile, 0.0).is_empty());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Amount {
    pub ex_gst_cents: i64,
    pub gst_cents: i64,
    pub incl_gst_cents: i64,
}

impl Amount {
    fn new(ex_gst: i64, gst: i64) -> Option<Self> {
        Some(Self {
            ex_gst_cents: ex_gst,
            gst_cents: gst,
            incl_gst_cents: ex_gst.checked_add(gst)?,
        })
    }

    fn delta(a: Self, b: Self) -> Result<Self> {
        let subtract = |before: i64, after: i64| {
            after
                .checked_sub(before)
                .ok_or_else(|| Error::invalid("quote delta", "the amount is out of range"))
        };
        Ok(Self {
            ex_gst_cents: subtract(a.ex_gst_cents, b.ex_gst_cents)?,
            gst_cents: subtract(a.gst_cents, b.gst_cents)?,
            incl_gst_cents: subtract(a.incl_gst_cents, b.incl_gst_cents)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceBreakdown {
    pub currency: String,
    pub gst_basis_points: u32,
    pub quantity: u32,
    pub setup: Amount,
    pub material: Amount,
    pub machining: Amount,
    pub per_part: Amount,
    pub total: Amount,
    pub machining_micro_minutes_per_part: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PriceDelta {
    pub setup: Amount,
    pub material: Amount,
    pub machining: Amount,
    pub per_part: Amount,
    pub total: Amount,
}

impl PriceBreakdown {
    pub fn compare(&self, to: &Self) -> Result<PriceDelta> {
        Ok(PriceDelta {
            setup: Amount::delta(self.setup, to.setup)?,
            material: Amount::delta(self.material, to.material)?,
            machining: Amount::delta(self.machining, to.machining)?,
            per_part: Amount::delta(self.per_part, to.per_part)?,
            total: Amount::delta(self.total, to.total)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuoteContent {
    pub revision: Digest,
    pub shop: TenantId,
    pub profile_name: String,
    pub profile: Digest,
    pub price_book: Digest,
    pub dfm_evidence: Digest,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub assumptions: Vec<String>,
    pub open_questions: Vec<Digest>,
    pub price: PriceBreakdown,
}

impl QuoteContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

fn micro(value: f64) -> Option<u128> {
    let scaled = (value * MICRO as f64).round();
    (value >= 0.0 && scaled < u64::MAX as f64).then_some(scaled as u128)
}

/// `num / denom`, rounded half up; `None` on overflow or a zero `denom`.
pub(crate) fn round_ratio(num: u128, denom: u128) -> Option<u128> {
    num.checked_add(denom / 2)?.checked_div(denom)
}

fn cents(num: u128, denom: u128) -> Option<i64> {
    i64::try_from(round_ratio(num, denom)?).ok()
}

fn price_from_inputs(
    shape: &PartShape,
    material: &MaterialPrice,
    rate: u64,
    book: &PriceBook,
    qty: u32,
) -> Option<PriceBreakdown> {
    let stock = shape
        .stock_mm(book.stock_allowance_mm_per_side)
        .into_iter()
        .product::<f64>();
    let stock_micro = micro(stock)?;
    let part_micro = micro(shape.volume_mm3)?;
    if part_micro == 0 {
        return None;
    }
    let removed_micro = stock_micro.checked_sub(part_micro)?;
    let material_per_part = cents(
        stock_micro
            .checked_mul(micro(material.density_kg_m3)?)?
            .checked_mul(u128::from(material.price_per_kg_cents))?,
        MICRO * MICRO * 1_000_000_000,
    )?;
    let time_micro = round_ratio(
        removed_micro.checked_mul(MICRO)?,
        micro(material.removal_rate_mm3_min)?,
    )?
    .checked_add(micro(book.per_hole_minutes)?.checked_mul(shape.holes.len() as u128)?)?;
    let machining_per_part = cents(time_micro.checked_mul(u128::from(rate))?, 60 * MICRO)?;
    let gst = |cost: i64| {
        cents(
            (cost as u128).checked_mul(u128::from(book.gst_basis_points))?,
            10_000,
        )
    };
    let setup = i64::try_from(book.setup_cents).ok()?;
    let material = material_per_part.checked_mul(i64::from(qty))?;
    let machining = machining_per_part.checked_mul(i64::from(qty))?;
    let setup_plus_material = setup.checked_add(material)?;
    let total = setup_plus_material.checked_add(machining)?;
    let per_part = material_per_part.checked_add(machining_per_part)?;
    // Round GST on the invoice; allocate its cents in line order so the lines sum.
    Some(PriceBreakdown {
        currency: "NZD".to_owned(),
        gst_basis_points: book.gst_basis_points,
        quantity: qty,
        setup: Amount::new(setup, gst(setup)?)?,
        material: Amount::new(material, gst(setup_plus_material)? - gst(setup)?)?,
        machining: Amount::new(machining, gst(total)? - gst(setup_plus_material)?)?,
        per_part: Amount::new(per_part, gst(per_part)?)?,
        total: Amount::new(total, gst(total)?)?,
        machining_micro_minutes_per_part: u64::try_from(time_micro).ok()?,
    })
}

pub(crate) fn price(
    shape: &PartShape,
    material: &str,
    profile: &str,
    book: &PriceBook,
    qty: u32,
) -> Result<PriceBreakdown> {
    let material_price = book.materials.get(material).ok_or_else(|| {
        Error::invalid(
            "price book",
            format!("declare pricing for material {material}"),
        )
    })?;
    let rate = book
        .machine_rate_cents_per_hour
        .get(profile)
        .ok_or_else(|| {
            Error::invalid(
                "price book",
                format!("declare an hourly rate for profile {profile}"),
            )
        })?;
    price_from_inputs(shape, material_price, *rate, book, qty).ok_or_else(|| {
        Error::invalid(
            "quote estimate",
            "volume, machining time or totals are outside the supported range",
        )
    })
}
