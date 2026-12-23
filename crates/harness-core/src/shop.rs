//! Declared shop capabilities, DFM reports and deterministic NZD pricing.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::geometry::{
    Feature, FeatureKind, GeometryReport, InsideCorner, SectionKind, ThinSection,
};
use crate::ids::{Digest, SetupId, TenantId};

pub const DFM_CHECK: &str = "dfm.check";
pub(crate) const DAY_MS: u64 = 86_400_000;
/// The most parts one quote covers. A larger run is a conversation, not a quote.
pub const MAX_QUOTE_QUANTITY: u32 = 1_000_000;
/// The most working days a quote promises (about ten years).
pub const MAX_LEAD_BUSINESS_DAYS: u32 = 2_600;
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
    /// Optional minimum machinable vertical wall thickness in mm (checked against inspected thin_sections).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_wall_thickness_mm: Option<f64>,
    /// Optional minimum machinable horizontal floor thickness in mm (checked against inspected thin_sections).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_floor_thickness_mm: Option<f64>,
    /// Optional maximum thin-section governing span-to-thickness ratio (chatter/deflection guard).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_thin_aspect_ratio: Option<f64>,
    /// Optional link to a declared shop machine setup (`job.declare_setup`) for auto-drafted CAM jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_id: Option<SetupId>,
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
        if self.min_wall_thickness_mm.is_some_and(|v| !positive(v))
            || self.min_floor_thickness_mm.is_some_and(|v| !positive(v))
            || self.max_thin_aspect_ratio.is_some_and(|v| !positive(v))
        {
            return Err(Error::invalid(
                "machine profile",
                "thin-section limits and aspect ratio must be positive and finite",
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

/// Optional rush / expedite tier declared inside [`LeadTimeSchedule`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpediteOption {
    /// Multiplier applied to the whole job total ex GST (setup, material and machining),
    /// in basis points (e.g. 13500 = 1.35x).
    pub price_multiplier_basis_points: u32,
    /// Baseline handling business days for expedite orders.
    pub handling_business_days: u32,
    /// Fraction of the queued standard work that expedite orders go ahead of, in basis
    /// points (0..=10000). Expedite work already queued is never bypassed.
    #[serde(default)]
    pub queue_bypass_basis_points: u32,
}

/// Shop lead-time policy declared inside [`PriceBook`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeadTimeSchedule {
    /// Baseline business days for CAM prep, inspection, packing and dispatch.
    pub handling_business_days: u32,
    /// Productive spindle hours per business day per machine profile (0 < h <= 24).
    pub available_hours_per_business_day: f64,
    /// Default stock procurement / prep business days for materials not listed below.
    #[serde(default)]
    pub default_material_lead_days: u32,
    /// Material-specific stock lead days (0 means stocked on shelf).
    #[serde(default)]
    pub material_lead_days: BTreeMap<String, u32>,
    /// Scheduling buffer in business days, added to every standard order. It does not wait
    /// for work to be queued: the first small order would then push every quote given in a
    /// quiet shop past its days.
    #[serde(default)]
    pub queue_buffer_business_days: u32,
    /// The shop's clock, in minutes ahead of UTC (720 or 780 in New Zealand). Working days
    /// are counted on its calendar; without it, on UTC's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_offset_minutes: Option<i32>,
    /// Optional expedite service tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expedite: Option<ExpediteOption>,
}

impl LeadTimeSchedule {
    pub fn validate(&self) -> Result<()> {
        if self.handling_business_days > 365
            || self.default_material_lead_days > 365
            || self.queue_buffer_business_days > 365
        {
            return Err(Error::invalid(
                "lead time schedule",
                "handling, default material and buffer days must be at most 365",
            ));
        }
        if !positive(self.available_hours_per_business_day)
            || self.available_hours_per_business_day > 24.0
            || micro(self.available_hours_per_business_day).is_none_or(|v| v == 0)
        {
            return Err(Error::invalid(
                "lead time schedule",
                "available_hours_per_business_day must be positive and at most 24",
            ));
        }
        if self
            .material_lead_days
            .iter()
            .any(|(name, &days)| name.trim().is_empty() || days > 365)
        {
            return Err(Error::invalid(
                "lead time schedule",
                "material_lead_days keys must be non-empty and values at most 365",
            ));
        }
        if self
            .utc_offset_minutes
            .is_some_and(|minutes| !(-720..=840).contains(&minutes))
        {
            return Err(Error::invalid(
                "lead time schedule",
                "utc_offset_minutes must be between -720 and 840",
            ));
        }
        if let Some(exp) = &self.expedite {
            if exp.price_multiplier_basis_points < 10_000
                || exp.price_multiplier_basis_points > 100_000
            {
                return Err(Error::invalid(
                    "lead time schedule",
                    "expedite price_multiplier_basis_points must be between 10000 and 100000",
                ));
            }
            if exp.handling_business_days > self.handling_business_days {
                return Err(Error::invalid(
                    "lead time schedule",
                    "expedite handling_business_days must not exceed standard handling_business_days",
                ));
            }
            if exp.queue_bypass_basis_points > 10_000 {
                return Err(Error::invalid(
                    "lead time schedule",
                    "expedite queue_bypass_basis_points must be between 0 and 10000",
                ));
            }
        }
        Ok(())
    }

    pub fn material_days(&self, material: &str) -> u32 {
        self.material_lead_days
            .get(material)
            .copied()
            .unwrap_or(self.default_material_lead_days)
    }

    /// `days` working days after `start_ms`, on the shop's calendar.
    pub fn ship_at_ms(&self, start_ms: u64, days: u32) -> Option<u64> {
        let offset_ms = i64::from(self.utc_offset_minutes.unwrap_or(0)) * 60_000;
        add_business_days_utc_ms(start_ms.checked_add_signed(offset_ms)?, days)?
            .checked_add_signed(-offset_ms)
    }

    /// The production days that `work` micro-minutes take on one machine.
    pub(crate) fn production_days(&self, work: u128) -> Result<u32> {
        let daily = micro(self.available_hours_per_business_day)
            .and_then(|hours| hours.checked_mul(60))
            .filter(|&daily| daily > 0)
            .ok_or_else(|| Error::invalid("lead time schedule", "invalid daily machine hours"))?;
        u32::try_from(work.div_ceil(daily))
            .map_err(|_| Error::invalid("lead time", "production days are out of range"))
    }

    /// The share of queued standard work that an expedite order goes ahead
    /// of, in basis points. All of it when the price book no longer offers
    /// expedite and orders of it are still queued.
    pub(crate) fn queue_bypass(&self) -> u32 {
        self.expedite
            .as_ref()
            .map_or(10_000, |expedite| expedite.queue_bypass_basis_points)
    }

    /// The day of `at_ms` on the shop's calendar, "2026-12-28".
    pub(crate) fn day(&self, at_ms: u64) -> String {
        let offset_ms = i64::from(self.utc_offset_minutes.unwrap_or(0)) * 60_000;
        let text = crate::study::rfc3339(at_ms.saturating_add_signed(offset_ms));
        text.get(..10).unwrap_or_default().to_owned()
    }

    /// Whose weekdays the lead time counts, for a quote's assumptions.
    pub(crate) fn calendar(&self) -> String {
        match self.utc_offset_minutes {
            None | Some(0) => "UTC weekdays".to_owned(),
            Some(minutes) => format!(
                "weekdays on the shop's clock, UTC{}{:02}:{:02}",
                if minutes < 0 { '-' } else { '+' },
                minutes.abs() / 60,
                minutes.abs() % 60
            ),
        }
    }
}

/// Committed work ahead of a new order on one machine, in micro-minutes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueAhead {
    pub expedite: u64,
    pub standard: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceTier {
    #[default]
    Standard,
    Expedite,
}

impl ServiceTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Expedite => "expedite",
        }
    }
}

/// Deterministic, cryptographically bound lead-time breakdown recorded on a quote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadTimeEstimate {
    pub service_tier: ServiceTier,
    pub handling_business_days: u32,
    pub material_lead_days: u32,
    pub queue_micro_minutes: u64,
    pub job_machining_micro_minutes: u64,
    pub production_business_days: u32,
    pub queue_buffer_business_days: u32,
    pub total_business_days: u32,
    pub estimated_ship_at_ms: u64,
}

/// Advances a UTC millisecond timestamp by `business_days` (skipping Saturdays
/// and Sundays) in O(1) integer arithmetic. Unix epoch (1970-01-01) was Thursday.
pub fn add_business_days_utc_ms(start_ms: u64, business_days: u32) -> Option<u64> {
    if business_days == 0 {
        return Some(start_ms);
    }
    let days_since_epoch = start_ms / DAY_MS;
    let time_of_day = start_ms % DAY_MS;
    // 0=Mon, 1=Tue, 2=Wed, 3=Thu, 4=Fri, 5=Sat, 6=Sun.
    let mut weekday = (days_since_epoch + 3) % 7;
    let mut calendar_days: u64 = 0;
    let mut remaining = u64::from(business_days);
    // Normalize weekend start to Monday morning before counting business days.
    if weekday == 5 {
        calendar_days += 2;
        weekday = 0;
    } else if weekday == 6 {
        calendar_days += 1;
        weekday = 0;
    }
    let full_weeks = remaining / 5;
    calendar_days = calendar_days.checked_add(full_weeks.checked_mul(7)?)?;
    remaining %= 5;
    if remaining > 0 {
        let end_weekday = weekday + remaining;
        calendar_days = calendar_days.checked_add(remaining)?;
        if end_weekday >= 5 {
            calendar_days = calendar_days.checked_add(2)?;
        }
    }
    days_since_epoch
        .checked_add(calendar_days)?
        .checked_mul(DAY_MS)?
        .checked_add(time_of_day)
}

/// Computes a deterministic [`LeadTimeEstimate`] from the shop schedule, live
/// profile queue backlog, material, machining time and service tier.
pub fn estimate_lead_time(
    schedule: &LeadTimeSchedule,
    material: &str,
    queue: QueueAhead,
    machining_micro_minutes_per_part: u64,
    quantity: u32,
    tier: ServiceTier,
    created_at_ms: u64,
) -> Result<LeadTimeEstimate> {
    let (handling, bypass_bps) = match tier {
        ServiceTier::Standard => (schedule.handling_business_days, 0_u32),
        ServiceTier::Expedite => {
            let exp = schedule.expedite.as_ref().ok_or_else(|| {
                Error::invalid(
                    "service tier",
                    "expedite tier is not declared in the shop price book",
                )
            })?;
            (exp.handling_business_days, exp.queue_bypass_basis_points)
        }
    };
    let job_micro_u128 = u128::from(machining_micro_minutes_per_part)
        .checked_mul(u128::from(quantity))
        .ok_or_else(|| Error::invalid("lead time", "machining time is out of range"))?;
    let job_machining_micro_minutes = u64::try_from(job_micro_u128)
        .map_err(|_| Error::invalid("lead time", "machining time is out of range"))?;
    // Expedite orders go ahead of standard work only: they wait for each other.
    let effective_queue_u128 = u128::from(queue.standard)
        .checked_mul(u128::from(10_000 - bypass_bps))
        .and_then(|v| v.checked_div(10_000))
        .and_then(|v| v.checked_add(u128::from(queue.expedite)))
        .ok_or_else(|| Error::invalid("lead time", "queue time is out of range"))?;
    let effective_queue_micro = u64::try_from(effective_queue_u128)
        .map_err(|_| Error::invalid("lead time", "queue time is out of range"))?;
    let total_floor_micro = effective_queue_u128
        .checked_add(job_micro_u128)
        .ok_or_else(|| Error::invalid("lead time", "total machine load is out of range"))?;
    let production_business_days = schedule.production_days(total_floor_micro)?;
    let material_lead_days = schedule.material_days(material);
    let queue_buffer_business_days = match tier {
        ServiceTier::Standard => schedule.queue_buffer_business_days,
        ServiceTier::Expedite => 0,
    };
    let total_business_days = handling
        .checked_add(material_lead_days)
        .and_then(|d| d.checked_add(production_business_days))
        .and_then(|d| d.checked_add(queue_buffer_business_days))
        .ok_or_else(|| Error::invalid("lead time", "total business days overflowed"))?
        .max(1);
    if total_business_days > MAX_LEAD_BUSINESS_DAYS {
        return Err(Error::invalid(
            "lead time",
            format!("this job needs {total_business_days} working days, more than the {MAX_LEAD_BUSINESS_DAYS} a quote can promise; ask for fewer parts"),
        ));
    }
    let estimated_ship_at_ms = schedule
        .ship_at_ms(created_at_ms, total_business_days)
        .ok_or_else(|| Error::invalid("lead time", "estimated ship timestamp overflowed"))?;
    Ok(LeadTimeEstimate {
        service_tier: tier,
        handling_business_days: handling,
        material_lead_days,
        queue_micro_minutes: effective_queue_micro,
        job_machining_micro_minutes,
        production_business_days,
        queue_buffer_business_days,
        total_business_days,
        estimated_ship_at_ms,
    })
}

/// Optional physics-backed cycle-time parameters declared on [`PriceBook`].
/// When present, machining time is volumetric roughing, surface finishing over
/// the inspected B-rep area (slowed when thin walls or floors are present),
/// drilling at the declared feed over each hole's depth, and one tool change
/// for each distinct hole diameter. The drilling terms replace the price
/// book's `per_hole_minutes`; a hole is never charged both ways.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicsPricingConfig {
    /// Surface finishing sweep rate in mm^2 per minute over the inspected B-rep surface area.
    pub finishing_area_mm2_per_min: f64,
    /// Axial drilling feed rate in mm per minute integrated over actual hole lengths.
    pub drilling_feed_mm_per_min: f64,
    /// Spindle tool-change overhead in minutes for each distinct hole diameter, beyond
    /// the roughing and finishing tool the setup already holds.
    #[serde(default)]
    pub tool_change_minutes: f64,
    /// Multiplier applied to surface finishing time in basis points when thin walls/floors exist
    /// (e.g. 12500 = 1.25x finishing time to avoid deflection/chatter; must be >= 10000).
    #[serde(default = "default_thin_section_factor_bps")]
    pub thin_section_finish_factor_bps: u32,
}

fn default_thin_section_factor_bps() -> u32 {
    10_000
}

impl PhysicsPricingConfig {
    pub fn validate(&self) -> Result<()> {
        if micro(self.finishing_area_mm2_per_min).is_none_or(|v| v == 0)
            || micro(self.drilling_feed_mm_per_min).is_none_or(|v| v == 0)
            || micro(self.tool_change_minutes).is_none()
            || self.thin_section_finish_factor_bps < 10_000
            || self.thin_section_finish_factor_bps > 100_000
        {
            return Err(Error::invalid(
                "physics pricing",
                "declare positive finishing/drilling rates, nonnegative tool_change_minutes, and thin_section_finish_factor_bps in 10000..=100000",
            ));
        }
        Ok(())
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_time: Option<LeadTimeSchedule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics_pricing: Option<PhysicsPricingConfig>,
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
        if let Some(lead_time) = &self.lead_time {
            lead_time.validate()?;
        }
        if let Some(physics) = &self.physics_pricing {
            physics.validate()?;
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
    ThinWall,
    ThinFloor,
    InsideCorner,
}

/// A concrete, machine-readable CAD or material change that resolves a DFM blocker.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DfmFix {
    WidenHole {
        min_diameter_mm: f64,
        note: String,
    },
    ShortenHole {
        max_depth_mm: f64,
        note: String,
    },
    ConvertToThroughHole {
        required_reach_mm: f64,
        max_tool_reach_mm: f64,
        note: String,
    },
    /// Rounds an inside corner so that a tool that reaches along it can cut it.
    RoundCorner {
        min_radius_mm: f64,
        note: String,
    },
    /// Makes a pocket shallower, so that a tool narrow enough for its corner reaches.
    ShortenCorner {
        max_depth_mm: f64,
        note: String,
    },
    /// Opens an undercut so that a tool can come in along its corner.
    OpenCorner {
        note: String,
    },
    /// Makes the part thinner where a hole runs through it, so that tools
    /// from both faces, or from the open one, reach along all of it.
    ThinPart {
        max_thickness_mm: f64,
        note: String,
    },
    /// Turns the whole model by 90 degrees about each axis named, in order.
    /// The part does not change.
    TurnModel {
        about: Vec<String>,
        note: String,
    },
    ShrinkAxis {
        axis: String,
        max_part_mm: f64,
        stock_allowance_per_side_mm: f64,
        note: String,
    },
    ChangeMaterial {
        allowed_materials: Vec<String>,
        note: String,
    },
    ThickenSection {
        section_kind: String,
        min_thickness_mm: f64,
        centre_mm: [f64; 3],
        note: String,
    },
}

/// Quantitative constraints and 3D feature coordinates attached to a DFM finding
/// so coding/CAD agents can remediate blockers accurately in one revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DfmRemediation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_origin_mm: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_direction: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<DfmFix>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DfmFinding {
    pub severity: Severity,
    pub location: String,
    pub reason: String,
    pub issue: DfmIssue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<DfmRemediation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileCheck {
    pub profile: Digest,
    pub capable: bool,
    pub findings: Vec<DfmFinding>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    pub area_mm2: f64,
    pub holes: Vec<Feature>,
    pub thin_sections: Vec<ThinSection>,
    pub corners: Vec<InsideCorner>,
}

impl PartShape {
    pub fn from_report(report: &GeometryReport) -> Result<Self> {
        let m = report
            .measurements
            .as_ref()
            .ok_or_else(|| Error::invalid("geometry inspection", "it has no measurements"))?;
        let holes: Vec<_> = report
            .features
            .iter()
            .filter(|f| f.kind == FeatureKind::Hole)
            .cloned()
            .collect();
        let thin_ok = report.thin_sections.iter().all(|s| {
            positive(s.thickness_mm)
                && positive(s.span_mm[0])
                && positive(s.span_mm[1])
                && s.centre_mm.iter().all(|v| v.is_finite())
                && s.normal.iter().all(|v| v.is_finite())
        });
        let sizes_ok = positive(m.volume_mm3)
            && positive(m.area_mm2)
            && thin_ok
            && holes
                .iter()
                .all(|f| positive(f.diameter_mm) && positive(f.length_mm));
        let Some(bbox_mm) = report.bbox_size_mm().filter(|_| sizes_ok) else {
            return Err(Error::invalid(
                "geometry inspection",
                "part size, volume, hole sizes and thin sections must be positive and finite",
            ));
        };
        Ok(Self {
            bbox_mm,
            volume_mm3: m.volume_mm3,
            area_mm2: m.area_mm2,
            holes,
            thin_sections: report.thin_sections.clone(),
            corners: report.corners.clone(),
        }
        .normalize_bores())
    }

    pub fn stock_mm(&self, allowance: f64) -> [f64; 3] {
        self.bbox_mm.map(|size| size + 2.0 * allowance)
    }

    /// The first way to turn the model by right angles so that it fits
    /// `travel` with its stock, as the axes to turn about in order.
    pub fn turn_to_fit(&self, travel: [f64; 3], allowance: f64) -> Option<&'static Turn> {
        let stock = self.stock_mm(allowance);
        TURNS.iter().find(|turn| {
            turn.axes
                .iter()
                .zip(travel)
                .all(|(&axis, available)| fits(stock[axis], available))
        })
    }

    /// The shape turned: sizes, places and directions in the new axes, and
    /// each thin section a wall or a floor as it now stands.
    pub fn turned(&self, turn: &Turn) -> Self {
        let put = |v: [f64; 3]| turn.axes.map(|axis| v[axis]);
        Self {
            bbox_mm: put(self.bbox_mm),
            volume_mm3: self.volume_mm3,
            area_mm2: self.area_mm2,
            holes: self
                .holes
                .iter()
                .map(|hole| Feature {
                    axis_origin_mm: put(hole.axis_origin_mm),
                    axis_direction: put(hole.axis_direction),
                    ..hole.clone()
                })
                .collect(),
            thin_sections: self
                .thin_sections
                .iter()
                .map(|section| {
                    let normal = put(section.normal);
                    ThinSection {
                        kind: if normal[2].abs() > 0.5 {
                            SectionKind::Floor
                        } else {
                            SectionKind::Wall
                        },
                        normal,
                        centre_mm: put(section.centre_mm),
                        span_directions: section.span_directions.map(put),
                        middle_mm: section.middle_mm.map(put),
                        ..section.clone()
                    }
                })
                .collect(),
            corners: self
                .corners
                .iter()
                .map(|corner| InsideCorner {
                    origin_mm: put(corner.origin_mm),
                    direction: put(corner.direction),
                    ..corner.clone()
                })
                .collect(),
        }
    }

    /// How long a hole along `direction` would be if it ran right through:
    /// the size of the part that way. A pocket or step on the way makes it shorter.
    fn thickness_along(&self, direction: [f64; 3]) -> f64 {
        self.bbox_mm
            .iter()
            .zip(direction)
            .map(|(size, along)| size * along.abs())
            .sum()
    }

    pub fn with_hole(&self, id: &str, diameter_mm: f64, length_mm: f64) -> Self {
        let mut adjusted = Self {
            bbox_mm: self.bbox_mm,
            volume_mm3: self.volume_mm3,
            area_mm2: self.area_mm2,
            holes: self.holes.clone(),
            thin_sections: self.thin_sections.clone(),
            corners: self.corners.clone(),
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

/// A turn of the model by right angles.
pub(crate) struct Turn {
    /// The axes turned about, in order.
    pub about: &'static [&'static str],
    /// Which old axis lies along each new one.
    axes: [usize; 3],
}

impl Turn {
    /// "90 degrees about Z, then 90 degrees about X".
    pub fn words(&self) -> String {
        self.about
            .iter()
            .map(|axis| format!("90 degrees about {axis}"))
            .collect::<Vec<_>>()
            .join(", then ")
    }
}

/// Every other way round for a box, the fewest turns first.
const TURNS: [Turn; 5] = [
    Turn {
        about: &["Z"],
        axes: [1, 0, 2],
    },
    Turn {
        about: &["X"],
        axes: [0, 2, 1],
    },
    Turn {
        about: &["Y"],
        axes: [2, 1, 0],
    },
    Turn {
        about: &["Z", "X"],
        axes: [1, 2, 0],
    },
    Turn {
        about: &["X", "Z"],
        axes: [2, 0, 1],
    },
];

pub(crate) fn fits(required: f64, available: f64) -> bool {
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

/// Whether a hole's ends are open, in order along `axis`, which its own runs with or against.
pub(crate) fn ends_along(hole: &Feature, axis: [f64; 3]) -> Option<[bool; 2]> {
    let along: f64 = hole
        .axis_direction
        .into_iter()
        .zip(axis)
        .map(|(a, b)| a * b)
        .sum();
    let [near, far] = hole.open_ends?;
    Some(if along < 0.0 {
        [far, near]
    } else {
        [near, far]
    })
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
            // Each end of the joined bore is the end of the section that reaches it.
            bore.open_ends = ends_along(&bore, bore.axis_direction)
                .zip(ends_along(&section, bore.axis_direction))
                .map(|(own, other)| {
                    [
                        if low < 0.0 { other[0] } else { own[0] },
                        if high > bore.length_mm {
                            other[1]
                        } else {
                            own[1]
                        },
                    ]
                });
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
    let mut block = |location: &str, issue, reason, remediation| {
        findings.push(DfmFinding {
            severity: Severity::Blocking,
            location: location.to_owned(),
            reason,
            issue,
            remediation: Some(remediation),
        })
    };
    let turn = shape.turn_to_fit(profile.travel_mm, allowance);
    for (axis, ((required, available), axis_name)) in shape
        .stock_mm(allowance)
        .into_iter()
        .zip(profile.travel_mm)
        .zip(["X", "Y", "Z"])
        .enumerate()
    {
        if !fits(required, available) {
            let max_part = (available - 2.0 * allowance).max(0.0);
            let mut fix_note = format!(
                "Reduce part {axis_name} dimension to at most {max_part:.3} mm (allowing {allowance:.3} mm stock per side)."
            );
            let mut fixes = vec![DfmFix::ShrinkAxis {
                axis: axis_name.to_owned(),
                max_part_mm: max_part,
                stock_allowance_per_side_mm: allowance,
                note: fix_note.clone(),
            }];
            // Turning the model leaves the part as it is, so it comes first.
            if let Some(turn) = turn {
                let note = format!(
                    "Turn the model {}: the part then fits as it is.",
                    turn.words()
                );
                fix_note = format!("{note} Or: {fix_note}");
                fixes.insert(
                    0,
                    DfmFix::TurnModel {
                        about: turn.about.iter().map(|axis| (*axis).to_owned()).collect(),
                        note,
                    },
                );
            }
            block(
                "part",
                DfmIssue::Travel { axis },
                format!(
                    "Part (including stock) needs {required:.3} mm on {axis_name}; {} has {available:.3} mm of travel. {fix_note}",
                    profile.name
                ),
                DfmRemediation {
                    measured_mm: Some(required),
                    limit_mm: Some(available),
                    axis_origin_mm: None,
                    axis_direction: None,
                    through: None,
                    fixes,
                },
            );
        }
    }
    let allowed_materials: Vec<String> = profile.materials.iter().cloned().collect();
    match material {
        Some(material) if profile.materials.contains(material) => {}
        Some(material) => {
            let joined = allowed_materials.join(", ");
            let fix_note = format!("Switch revision material to one of: {joined}.");
            block(
                "material",
                DfmIssue::Material,
                format!(
                    "{} is not declared to cut {material}; declared materials: {joined}.",
                    profile.name
                ),
                DfmRemediation {
                    measured_mm: None,
                    limit_mm: None,
                    axis_origin_mm: None,
                    axis_direction: None,
                    through: None,
                    fixes: vec![DfmFix::ChangeMaterial {
                        allowed_materials: allowed_materials.clone(),
                        note: fix_note,
                    }],
                },
            );
        }
        None => {
            let joined = allowed_materials.join(", ");
            let fix_note = format!("Declare a revision material from: {joined}.");
            block(
                "material",
                DfmIssue::Material,
                "The revision does not declare a material; select a material and create a new revision.".to_owned(),
                DfmRemediation {
                    measured_mm: None,
                    limit_mm: None,
                    axis_origin_mm: None,
                    axis_direction: None,
                    through: None,
                    fixes: vec![DfmFix::ChangeMaterial {
                        allowed_materials: allowed_materials.clone(),
                        note: fix_note,
                    }],
                },
            );
        }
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
        let origin = hole.axis_origin_mm;
        let direction = hole.axis_direction;
        match best_reach {
            None => {
                if let Some(smallest) = profile.tools.iter().map(|t| t.diameter_mm).reduce(f64::min)
                {
                    let mut fixes = Vec::new();
                    let min_reaching_tool = profile
                        .tools
                        .iter()
                        .filter(|t| fits(reach, t.reach_mm))
                        .min_by(|a, b| a.diameter_mm.total_cmp(&b.diameter_mm));
                    let (target_diam, fix_note) = if let Some(tool) = min_reaching_tool {
                        (
                            tool.diameter_mm,
                            format!(
                                "Widen {} at ({:.2}, {:.2}, {:.2}) mm to at least {:.3} mm diameter (tool reach {:.3} mm covers {:.3} mm).",
                                hole.id, origin[0], origin[1], origin[2], tool.diameter_mm, tool.reach_mm, reach
                            ),
                        )
                    } else {
                        let max_reach_for_smallest = profile
                            .tools
                            .iter()
                            .filter(|t| (t.diameter_mm - smallest).abs() <= 1e-9)
                            .map(|t| t.reach_mm)
                            .reduce(f64::max)
                            .unwrap_or(0.0);
                        (
                            smallest,
                            format!(
                                "Widen {} at ({:.2}, {:.2}, {:.2}) mm to at least {smallest:.3} mm diameter and keep required reach <= {max_reach_for_smallest:.3} mm.",
                                hole.id, origin[0], origin[1], origin[2]
                            ),
                        )
                    };
                    fixes.push(DfmFix::WidenHole {
                        min_diameter_mm: target_diam,
                        note: fix_note.clone(),
                    });
                    block(
                        &hole.id,
                        DfmIssue::HoleDiameter,
                        format!(
                            "{prefix}; the smallest tool on {} is {smallest:.3} mm. {fix_note}",
                            profile.name
                        ),
                        DfmRemediation {
                            measured_mm: Some(diameter),
                            limit_mm: Some(smallest),
                            axis_origin_mm: Some(origin),
                            axis_direction: Some(direction),
                            through: hole.through,
                            fixes,
                        },
                    );
                }
            }
            Some(best) if !fits(reach, best) => {
                let mut fixes = Vec::new();
                let mut option_notes = Vec::new();
                let stepped = shape
                    .holes
                    .iter()
                    .any(|other| hole.id != other.id && shares_bore(hole, other));
                if let Some(wider) = profile
                    .tools
                    .iter()
                    .filter(|t| fits(reach, t.reach_mm))
                    .min_by(|a, b| a.diameter_mm.total_cmp(&b.diameter_mm))
                {
                    let note = format!(
                        "widen {} to >= {:.3} mm diameter (tool reaches {:.3} mm)",
                        hole.id, wider.diameter_mm, wider.reach_mm
                    );
                    option_notes.push(note.clone());
                    fixes.push(DfmFix::WidenHole {
                        min_diameter_mm: wider.diameter_mm,
                        note,
                    });
                }
                if hole.through != Some(true) {
                    let note = format!("reduce {} depth to <= {best:.3} mm", hole.id);
                    option_notes.push(note.clone());
                    fixes.push(DfmFix::ShortenHole {
                        max_depth_mm: best,
                        note,
                    });
                    let thickness = shape.thickness_along(direction).max(length);
                    let half_reach = thickness / 2.0;
                    if fits(half_reach, best) && !stepped {
                        let note = format!(
                            "convert {} to a through-hole (the part is {thickness:.3} mm thick there, and from both faces that needs {half_reach:.3} mm of reach <= {best:.3} mm)",
                            hole.id
                        );
                        option_notes.push(note.clone());
                        fixes.push(DfmFix::ConvertToThroughHole {
                            required_reach_mm: half_reach,
                            max_tool_reach_mm: best,
                            note,
                        });
                    }
                }
                if hole.through == Some(true) {
                    let max_thickness_mm = if stepped { best } else { 2.0 * best };
                    let note = format!(
                        "make the part no more than {max_thickness_mm:.3} mm thick where {} runs through it",
                        hole.id
                    );
                    option_notes.push(note.clone());
                    fixes.push(DfmFix::ThinPart {
                        max_thickness_mm,
                        note,
                    });
                }
                let suffix = format!(
                    " Fix at ({:.2}, {:.2}, {:.2}) mm: {}.",
                    origin[0],
                    origin[1],
                    origin[2],
                    option_notes.join("; OR ")
                );
                block(
                    &hole.id,
                    DfmIssue::HoleReach,
                    format!(
                        "{prefix} and needs {reach:.3} mm of reach; a tool that fits on {} reaches at most {best:.3} mm.{suffix}",
                        profile.name
                    ),
                    DfmRemediation {
                        measured_mm: Some(reach),
                        limit_mm: Some(best),
                        axis_origin_mm: Some(origin),
                        axis_direction: Some(direction),
                        through: hole.through,
                        fixes,
                    },
                );
            }
            Some(_) => {}
        }
    }
    for corner in &shape.corners {
        let reach = match corner.open_ends {
            [true, true] => corner.depth_mm / 2.0,
            _ => corner.depth_mm,
        };
        let radius = |tool: &CuttingTool| tool.diameter_mm / 2.0;
        let undercut = corner.open_ends == [false, false];
        let cuts =
            |tool: &CuttingTool| fits(radius(tool), corner.radius_mm) && fits(reach, tool.reach_mm);
        if !undercut && profile.tools.iter().any(cuts) {
            continue;
        }
        let id = &corner.id;
        let mut fixes = Vec::new();
        let mut notes = Vec::new();
        if undercut {
            let note = format!("open {id} at one end, so that a tool can come in along it");
            notes.push(note.clone());
            fixes.push(DfmFix::OpenCorner { note });
        } else {
            // The narrowest tool that reaches, or the one that reaches furthest.
            let narrowest = profile
                .tools
                .iter()
                .filter(|tool| fits(reach, tool.reach_mm))
                .min_by(|a, b| a.diameter_mm.total_cmp(&b.diameter_mm));
            let longest = |a: &&CuttingTool, b: &&CuttingTool| {
                a.reach_mm
                    .total_cmp(&b.reach_mm)
                    .then_with(|| b.diameter_mm.total_cmp(&a.diameter_mm))
            };
            let both_ends = if corner.open_ends == [true, true] {
                2.0
            } else {
                1.0
            };
            if let Some(tool) = narrowest {
                let note = format!(
                    "round {id} to a radius of at least {:.3} mm (a {:.3} mm tool reaches {:.3} mm)",
                    radius(tool),
                    tool.diameter_mm,
                    tool.reach_mm
                );
                notes.push(note.clone());
                fixes.push(DfmFix::RoundCorner {
                    min_radius_mm: radius(tool),
                    note,
                });
            }
            let shallower = profile
                .tools
                .iter()
                .filter(|tool| fits(radius(tool), corner.radius_mm))
                .max_by(longest)
                .map(|tool| (tool, String::new()))
                .or_else(|| {
                    // No tool reaches and none is narrow enough: both must change.
                    let tool = profile
                        .tools
                        .iter()
                        .max_by(longest)
                        .filter(|_| narrowest.is_none())?;
                    fixes.push(DfmFix::RoundCorner {
                        min_radius_mm: radius(tool),
                        note: format!(
                            "round {id} to a radius of at least {:.3} mm, with the depth below",
                            radius(tool)
                        ),
                    });
                    Some((
                        tool,
                        format!(" and round it to at least {:.3} mm", radius(tool)),
                    ))
                });
            if let Some((tool, also)) = shallower {
                let max_depth_mm = both_ends * tool.reach_mm;
                let note = format!("make {id} no more than {max_depth_mm:.3} mm deep{also}");
                notes.push(note.clone());
                fixes.push(DfmFix::ShortenCorner { max_depth_mm, note });
            }
        }
        let shape_words = if corner.radius_mm > 0.0 {
            format!("has a radius of {:.3} mm", corner.radius_mm)
        } else {
            "is sharp".to_owned()
        };
        let c = corner.origin_mm;
        block(
            id,
            DfmIssue::InsideCorner,
            format!(
                "Inside corner {id} at ({:.2}, {:.2}, {:.2}) mm {shape_words} and is {:.3} mm deep; {} on {} can cut it. Fix: {}.",
                c[0],
                c[1],
                c[2],
                corner.depth_mm,
                if undercut {
                    "it is closed at both ends, so no straight tool"
                } else {
                    "no tool narrow enough that reaches along it"
                },
                profile.name,
                notes.join("; OR ")
            ),
            DfmRemediation {
                measured_mm: Some(corner.radius_mm),
                limit_mm: fixes.iter().find_map(|fix| match fix {
                    DfmFix::RoundCorner { min_radius_mm, .. } => Some(*min_radius_mm),
                    _ => None,
                }),
                axis_origin_mm: Some(c),
                axis_direction: Some(corner.direction),
                through: Some(corner.open_ends == [true, true]),
                fixes,
            },
        );
    }
    for section in &shape.thin_sections {
        let (kind_label, issue, min_limit) = match section.kind {
            SectionKind::Wall => ("wall", DfmIssue::ThinWall, profile.min_wall_thickness_mm),
            SectionKind::Floor => ("floor", DfmIssue::ThinFloor, profile.min_floor_thickness_mm),
        };
        let governing_span = thin_section_governing_span_mm(section);
        let aspect_required_mm = profile
            .max_thin_aspect_ratio
            .filter(|&ratio| positive(ratio) && governing_span > 0.0)
            .map(|ratio| governing_span / ratio);
        let required_mm = match (min_limit, aspect_required_mm) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        if let Some(limit_mm) = required_mm {
            if !fits(limit_mm, section.thickness_mm) {
                let c = section.centre_mm;
                let fix_note = format!(
                    "Thicken {kind_label} {} centred at ({:.2}, {:.2}, {:.2}) mm from {:.3} mm to at least {:.3} mm.",
                    section.id, c[0], c[1], c[2], section.thickness_mm, limit_mm
                );
                block(
                    &section.id,
                    issue,
                    format!(
                        "Thin {kind_label} {} is {:.3} mm thick (span {:.2} x {:.2} mm), below the {:.3} mm limit on {}. {fix_note}",
                        section.id,
                        section.thickness_mm,
                        section.span_mm[0],
                        section.span_mm[1],
                        limit_mm,
                        profile.name
                    ),
                    DfmRemediation {
                        measured_mm: Some(section.thickness_mm),
                        limit_mm: Some(limit_mm),
                        axis_origin_mm: Some(c),
                        axis_direction: Some(section.normal),
                        through: None,
                        fixes: vec![DfmFix::ThickenSection {
                            section_kind: kind_label.to_owned(),
                            min_thickness_mm: limit_mm,
                            centre_mm: c,
                            note: fix_note,
                        }],
                    },
                );
            }
        }
    }
    findings
}

/// Governing unsupported span for a thin section, matching
/// `crates/harness-geometry/src/brep/sections.rs`:
/// - Held along one direction only (cantilevered fin/wall or strut): span along that held direction.
/// - Held along both directions (bounded wall/floor): shorter span.
/// - Held nowhere: longer span if slender across both directions (`long >= 8 * max(short, thickness)`), else shorter span.
pub fn thin_section_governing_span_mm(section: &ThinSection) -> f64 {
    const SLENDER: f64 = 8.0;
    let spans = section.span_mm;
    if !spans[0].is_finite() || !spans[1].is_finite() || !section.thickness_mm.is_finite() {
        return 0.0;
    }
    let held = section.attached.map(|ends| ends[0] || ends[1]);
    let governing = match held {
        [true, false] => spans[0],
        [false, true] => spans[1],
        [false, false] => {
            let (long, short) = (spans[0].max(spans[1]), spans[0].min(spans[1]));
            if long >= SLENDER * short.max(section.thickness_mm) {
                long
            } else {
                short
            }
        }
        [true, true] => spans[0].min(spans[1]),
    };
    governing.max(0.0)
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
                        open_ends: None,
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
            open_ends: None,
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
            corners: Vec::new(),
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
            min_wall_thickness_mm: None,
            min_floor_thickness_mm: None,
            max_thin_aspect_ratio: None,
            setup_id: None,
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
            open_ends: None,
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
            area_mm2: 1440.0,
            holes: vec![wide, pilot],
            thin_sections: Vec::new(),
            corners: Vec::new(),
        };
        let profile = MachineProfile {
            name: "mill".to_owned(),
            travel_mm: [30.0; 3],
            materials: BTreeSet::from(["steel".to_owned()]),
            tools: vec![CuttingTool {
                diameter_mm: 3.0,
                reach_mm: 4.0,
            }],
            min_wall_thickness_mm: None,
            min_floor_thickness_mm: None,
            max_thin_aspect_ratio: None,
            setup_id: None,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_time: Option<LeadTimeEstimate>,
    /// What the part's requirements and questions were when it was priced
    /// (`TenantState::requirements_digest`). Quotes from before this was
    /// recorded have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirements: Option<Digest>,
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
    multiplier_bps: u32,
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
    let mut time_micro = round_ratio(
        removed_micro.checked_mul(MICRO)?,
        micro(material.removal_rate_mm3_min)?,
    )?;
    match &book.physics_pricing {
        None => {
            time_micro = time_micro.checked_add(
                micro(book.per_hole_minutes)?.checked_mul(shape.holes.len() as u128)?,
            )?
        }
        Some(physics) => {
            let base_finish = round_ratio(
                micro(shape.area_mm2)?.checked_mul(MICRO)?,
                micro(physics.finishing_area_mm2_per_min)?,
            )?;
            let finish_micro = if shape.thin_sections.is_empty() {
                base_finish
            } else {
                round_ratio(
                    base_finish.checked_mul(u128::from(physics.thin_section_finish_factor_bps))?,
                    10_000,
                )?
            };
            let drill_length: f64 = shape.holes.iter().map(|hole| hole.length_mm).sum();
            let drill_micro = round_ratio(
                micro(drill_length)?.checked_mul(MICRO)?,
                micro(physics.drilling_feed_mm_per_min)?,
            )?;
            // Quantized to 0.01 mm, so bores of one nominal size share one drill.
            let diameters: BTreeSet<u64> = shape
                .holes
                .iter()
                .map(|hole| (hole.diameter_mm * 100.0).round() as u64)
                .collect();
            let change_micro =
                micro(physics.tool_change_minutes)?.checked_mul(diameters.len() as u128)?;
            time_micro = time_micro
                .checked_add(finish_micro)?
                .checked_add(drill_micro)?
                .checked_add(change_micro)?;
        }
    }
    let machining_per_part = cents(time_micro.checked_mul(u128::from(rate))?, 60 * MICRO)?;
    let of = |cost: i64, basis_points: u32| {
        cents(
            (cost as u128).checked_mul(u128::from(basis_points))?,
            10_000,
        )
    };
    let gst = |cost: i64| of(cost, book.gst_basis_points);
    // The multiplier is on the job total, so each running total is multiplied and
    // rounded and a line is the step between two of them: the lines sum exactly.
    let setup = i64::try_from(book.setup_cents).ok()?;
    let setup_plus_material = setup.checked_add(material_per_part.checked_mul(i64::from(qty))?)?;
    let total = setup_plus_material.checked_add(machining_per_part.checked_mul(i64::from(qty))?)?;
    let setup = of(setup, multiplier_bps)?;
    let setup_plus_material = of(setup_plus_material, multiplier_bps)?;
    let total = of(total, multiplier_bps)?;
    let per_part = of(
        material_per_part.checked_add(machining_per_part)?,
        multiplier_bps,
    )?;
    // GST is rounded on the job total and shared out over the lines the same way.
    Some(PriceBreakdown {
        currency: "NZD".to_owned(),
        gst_basis_points: book.gst_basis_points,
        quantity: qty,
        setup: Amount::new(setup, gst(setup)?)?,
        material: Amount::new(
            setup_plus_material - setup,
            gst(setup_plus_material)? - gst(setup)?,
        )?,
        machining: Amount::new(
            total - setup_plus_material,
            gst(total)? - gst(setup_plus_material)?,
        )?,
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
    price_with_tier(shape, material, profile, book, qty, ServiceTier::Standard)
}

pub(crate) fn price_with_tier(
    shape: &PartShape,
    material: &str,
    profile: &str,
    book: &PriceBook,
    qty: u32,
    tier: ServiceTier,
) -> Result<PriceBreakdown> {
    let multiplier_bps = match tier {
        ServiceTier::Standard => 10_000,
        ServiceTier::Expedite => {
            book.lead_time
                .as_ref()
                .and_then(|schedule| schedule.expedite.as_ref())
                .ok_or_else(|| {
                    Error::invalid(
                        "service tier",
                        "expedite tier is not declared in the shop price book",
                    )
                })?
                .price_multiplier_basis_points
        }
    };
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
    price_from_inputs(shape, material_price, *rate, book, qty, multiplier_bps).ok_or_else(|| {
        Error::invalid(
            "quote estimate",
            "volume, machining time or totals are outside the supported range",
        )
    })
}

#[cfg(test)]
mod pricing_tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// 100 x 60 x 20 mm with four 20 mm through holes: volume and area as the
    /// geometry reader measures them.
    fn plate() -> PartShape {
        let hole = |id: &str, x: f64, y: f64| Feature {
            id: id.to_owned(),
            kind: FeatureKind::Hole,
            diameter_mm: 20.0,
            length_mm: 20.0,
            through: Some(true),
            axis_origin_mm: [x, y, -10.0],
            axis_direction: [0.0, 0.0, 1.0],
            open_ends: None,
        };
        PartShape {
            bbox_mm: [100.0, 60.0, 20.0],
            volume_mm3: 100.0 * 60.0 * 20.0 - 4.0 * PI * 100.0 * 20.0,
            area_mm2: 2.0 * (6000.0 + 2000.0 + 1200.0) - 8.0 * PI * 100.0 + 4.0 * PI * 20.0 * 20.0,
            holes: vec![
                hole("a", -30.0, -15.0),
                hole("b", -30.0, 15.0),
                hole("c", 30.0, -15.0),
                hole("d", 30.0, 15.0),
            ],
            thin_sections: Vec::new(),
            corners: Vec::new(),
        }
    }

    /// $60 an hour, $25 setup, $10 a kilogram, 1 minute a hole, 15% GST.
    fn book() -> PriceBook {
        PriceBook {
            materials: BTreeMap::from([(
                "6061-T6".to_owned(),
                MaterialPrice {
                    density_kg_m3: 2700.0,
                    price_per_kg_cents: 1000,
                    removal_rate_mm3_min: 1000.0,
                },
            )]),
            machine_rate_cents_per_hour: BTreeMap::from([("mill".to_owned(), 6000)]),
            setup_cents: 2500,
            per_hole_minutes: 1.0,
            stock_allowance_mm_per_side: 1.0,
            gst_basis_points: 1500,
            validity_days: 14,
            lead_time: Some(LeadTimeSchedule {
                handling_business_days: 2,
                available_hours_per_business_day: 8.0,
                default_material_lead_days: 0,
                material_lead_days: BTreeMap::new(),
                queue_buffer_business_days: 0,
                utc_offset_minutes: None,
                expedite: Some(ExpediteOption {
                    price_multiplier_basis_points: 13_500,
                    handling_business_days: 1,
                    queue_bypass_basis_points: 10_000,
                }),
            }),
            physics_pricing: None,
        }
    }

    fn cost(book: &PriceBook, qty: u32, tier: ServiceTier) -> PriceBreakdown {
        let price = price_with_tier(&plate(), "6061-T6", "mill", book, qty, tier).unwrap();
        let sum = |part: fn(&Amount) -> i64| {
            part(&price.setup) + part(&price.material) + part(&price.machining)
        };
        assert_eq!(sum(|a| a.ex_gst_cents), price.total.ex_gst_cents);
        assert_eq!(sum(|a| a.gst_cents), price.total.gst_cents);
        assert_eq!(sum(|a| a.incl_gst_cents), price.total.incl_gst_cents);
        price
    }

    fn money(ex_gst_cents: i64, gst_cents: i64) -> Amount {
        Amount::new(ex_gst_cents, gst_cents).unwrap()
    }

    #[test]
    fn a_standard_price_matches_the_sum_worked_by_hand() {
        // Stock 102 x 62 x 22 = 139,128 mm3 is 0.3756 kg: $3.76. Removing
        // 44,260.7 mm3 takes 44.261 min, four holes 4 min: 48.261 min, $48.26.
        let one = cost(&book(), 1, ServiceTier::Standard);
        assert_eq!(one.setup, money(2500, 375));
        assert_eq!(one.material.ex_gst_cents, 376);
        assert_eq!(one.machining.ex_gst_cents, 4826);
        assert_eq!(one.total, money(7702, 1155));
        let ten = cost(&book(), 10, ServiceTier::Standard);
        assert_eq!(ten.total, money(2500 + 10 * (376 + 4826), 8178));
        assert_eq!(ten.per_part, one.per_part);
    }

    #[test]
    fn expedite_multiplies_the_whole_total_material_included() {
        // $77.02 x 1.35 = $103.977.
        let one = cost(&book(), 1, ServiceTier::Expedite);
        assert_eq!(one.total, money(10_398, 1560));
        assert_eq!(one.setup.ex_gst_cents, 3375);
        // With $1,000 a kilogram the material is $375.65, and it is multiplied
        // too: ($25.00 + $375.65 + $48.26) x 1.35 = $606.0285.
        let mut costly = book();
        costly
            .materials
            .get_mut("6061-T6")
            .unwrap()
            .price_per_kg_cents = 100_000;
        let one = cost(&costly, 1, ServiceTier::Expedite);
        assert_eq!(one.total, money(60_603, 9090));
    }

    #[test]
    fn physics_pricing_charges_each_hole_once() {
        let mut physics = book();
        physics.physics_pricing = Some(PhysicsPricingConfig {
            finishing_area_mm2_per_min: 5000.0,
            drilling_feed_mm_per_min: 100.0,
            tool_change_minutes: 0.5,
            thin_section_finish_factor_bps: 15_000,
        });
        // Roughing 44.261, finishing 20,913.3 / 5000 = 4.183, drilling
        // 80 / 100 = 0.8 and one change for the one drill, 0.5: 49.743 min.
        // The price book's minute a hole is not added on top.
        let one = cost(&physics, 1, ServiceTier::Standard);
        assert_eq!(one.machining_micro_minutes_per_part, 49_743_396);
        assert_eq!(one.machining.ex_gst_cents, 4974);
        assert_eq!(one.total, money(7850, 1178));
        // `per_hole_minutes` has no say in it.
        physics.per_hole_minutes = 60.0;
        assert_eq!(cost(&physics, 1, ServiceTier::Standard).total, one.total);
    }
}

#[cfg(test)]
mod lead_time_and_remediation_tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn utc_business_days_skip_weekends_exactly() {
        // 1970-01-01T09:00:00Z is Thursday (day 0).
        let thu_9am = 9 * 3_600_000;
        // +1 business day = Friday (day 1).
        assert_eq!(add_business_days_utc_ms(thu_9am, 1), Some(DAY_MS + thu_9am));
        // +2 business days = Monday (day 4, skipping Sat=2 and Sun=3).
        assert_eq!(
            add_business_days_utc_ms(thu_9am, 2),
            Some(4 * DAY_MS + thu_9am)
        );
        // +5 business days = next Thursday (day 7).
        assert_eq!(
            add_business_days_utc_ms(thu_9am, 5),
            Some(7 * DAY_MS + thu_9am)
        );
        // Starting on Saturday (day 2) + 1 business day = Tuesday (day 5).
        let sat_noon = 2 * DAY_MS + 12 * 3_600_000;
        assert_eq!(
            add_business_days_utc_ms(sat_noon, 1),
            Some(5 * DAY_MS + 12 * 3_600_000)
        );
    }

    #[test]
    fn lead_time_reflects_material_queue_and_expedite_bypass() {
        let schedule = LeadTimeSchedule {
            handling_business_days: 2,
            available_hours_per_business_day: 8.0,
            default_material_lead_days: 2,
            material_lead_days: BTreeMap::from([("6061-T6".to_owned(), 0)]),
            queue_buffer_business_days: 1,
            utc_offset_minutes: None,
            expedite: Some(ExpediteOption {
                price_multiplier_basis_points: 13_500,
                handling_business_days: 1,
                queue_bypass_basis_points: 10_000,
            }),
        };
        schedule.validate().unwrap();
        let now = 10 * DAY_MS; // Sunday -> normalized cleanly
                               // Empty queue, 60 min job on 8 hr/day machine => 1 prod day.
                               // Standard: 2 handling + 0 material + 1 prod + 1 buffer = 4 business days.
        let standard_empty = estimate_lead_time(
            &schedule,
            "6061-T6",
            QueueAhead::default(),
            60 * MICRO as u64,
            1,
            ServiceTier::Standard,
            now,
        )
        .unwrap();
        assert_eq!(standard_empty.production_business_days, 1);
        assert_eq!(standard_empty.total_business_days, 4);

        // Add 16 hours (960 min) of existing shop backlog => 960 + 60 = 1020 min => ceil(1020/480) = 3 prod days!
        let busy = QueueAhead {
            expedite: 0,
            standard: 960 * MICRO as u64,
        };
        let standard_busy = estimate_lead_time(
            &schedule,
            "6061-T6",
            busy,
            60 * MICRO as u64,
            1,
            ServiceTier::Standard,
            now,
        )
        .unwrap();
        assert_eq!(standard_busy.production_business_days, 3);
        assert_eq!(standard_busy.total_business_days, 6);

        // Expedite bypasses 100% of queue, uses 1 handling day, 0 buffer => 1 + 0 + 1 + 0 = 2 business days.
        let expedite = estimate_lead_time(
            &schedule,
            "6061-T6",
            busy,
            60 * MICRO as u64,
            1,
            ServiceTier::Expedite,
            now,
        )
        .unwrap();
        assert_eq!(expedite.queue_micro_minutes, 0);
        assert_eq!(expedite.production_business_days, 1);
        assert_eq!(expedite.total_business_days, 2);
        assert!(expedite.estimated_ship_at_ms < standard_busy.estimated_ship_at_ms);

        // Expedite work already queued is waited for, whatever the bypass.
        let behind = estimate_lead_time(
            &schedule,
            "6061-T6",
            QueueAhead {
                expedite: 960 * MICRO as u64,
                standard: 960 * MICRO as u64,
            },
            60 * MICRO as u64,
            1,
            ServiceTier::Expedite,
            now,
        )
        .unwrap();
        assert_eq!(behind.production_business_days, 3);
    }

    #[test]
    fn working_days_are_counted_on_the_shops_calendar() {
        let schedule = |utc_offset_minutes| LeadTimeSchedule {
            handling_business_days: 4,
            available_hours_per_business_day: 8.0,
            default_material_lead_days: 0,
            material_lead_days: BTreeMap::new(),
            queue_buffer_business_days: 0,
            utc_offset_minutes,
            expedite: None,
        };
        let hour = 3_600_000;
        // Monday 5 January 1970, 23:30 UTC is Tuesday 12:30 in Auckland (UTC+13).
        let start = 4 * DAY_MS + 23 * hour + hour / 2;
        // Four working days on UTC's calendar is Friday 23:30 UTC: Saturday there.
        assert_eq!(
            schedule(None).ship_at_ms(start, 4),
            Some(start + 4 * DAY_MS)
        );
        // On the shop's, Tuesday and four working days is the next Monday.
        assert_eq!(
            schedule(Some(780)).ship_at_ms(start, 4),
            Some(start + 6 * DAY_MS)
        );
        assert_eq!(
            schedule(Some(780)).calendar(),
            "weekdays on the shop's clock, UTC+13:00"
        );
        assert!(schedule(Some(780)).validate().is_ok());
        assert!(schedule(Some(900)).validate().is_err());
    }

    #[test]
    fn a_lead_time_past_ten_years_is_refused_and_not_promised() {
        let schedule = LeadTimeSchedule {
            handling_business_days: 0,
            available_hours_per_business_day: 8.0,
            default_material_lead_days: 0,
            material_lead_days: BTreeMap::new(),
            queue_buffer_business_days: 0,
            utc_offset_minutes: None,
            expedite: None,
        };
        let days = |quantity| {
            estimate_lead_time(
                &schedule,
                "steel",
                QueueAhead::default(),
                480 * MICRO as u64,
                quantity,
                ServiceTier::Standard,
                0,
            )
            .map(|estimate| estimate.total_business_days)
        };
        assert_eq!(
            days(MAX_LEAD_BUSINESS_DAYS).unwrap(),
            MAX_LEAD_BUSINESS_DAYS
        );
        let refused = days(MAX_LEAD_BUSINESS_DAYS + 1).unwrap_err().to_string();
        assert!(refused.contains("2601 working days"), "{refused}");
    }

    #[test]
    fn dfm_reach_finding_exposes_all_three_valid_fixes_and_3d_coordinates() {
        let shape = PartShape {
            bbox_mm: [70.0, 50.0, 28.0],
            volume_mm3: 90_000.0,
            area_mm2: 14_000.0,
            holes: vec![Feature {
                id: "hole_1".to_owned(),
                kind: FeatureKind::Hole,
                diameter_mm: 6.0,
                length_mm: 24.0,
                through: Some(false),
                axis_origin_mm: [10.0, -5.0, 4.0],
                axis_direction: [0.0, 0.0, 1.0],
                open_ends: None,
            }],
            thin_sections: Vec::new(),
            corners: Vec::new(),
        };
        let profile = MachineProfile {
            name: "mill".to_owned(),
            travel_mm: [200.0, 200.0, 100.0],
            materials: BTreeSet::from(["6061-T6".to_owned()]),
            tools: vec![
                CuttingTool {
                    diameter_mm: 6.0,
                    reach_mm: 15.0,
                },
                CuttingTool {
                    diameter_mm: 10.0,
                    reach_mm: 30.0,
                },
            ],
            min_wall_thickness_mm: None,
            min_floor_thickness_mm: None,
            max_thin_aspect_ratio: None,
            setup_id: None,
        };
        let findings = profile_check(&shape, Some("6061-T6"), &profile, 1.0);
        assert_eq!(findings.len(), 1);
        let rem = findings[0].remediation.as_ref().unwrap();
        assert_eq!(rem.axis_origin_mm, Some([10.0, -5.0, 4.0]));
        assert_eq!(rem.measured_mm, Some(24.0));
        assert_eq!(rem.limit_mm, Some(15.0));
        assert!(rem
            .fixes
            .iter()
            .any(|f| matches!(f, DfmFix::WidenHole { min_diameter_mm, .. } if (*min_diameter_mm - 10.0).abs() < 1e-9)));
        assert!(rem
            .fixes
            .iter()
            .any(|f| matches!(f, DfmFix::ShortenHole { max_depth_mm, .. } if (*max_depth_mm - 15.0).abs() < 1e-9)));
        // Through a 28 mm part the hole is 28 mm long: 14 mm from each face.
        assert!(rem
            .fixes
            .iter()
            .any(|f| matches!(f, DfmFix::ConvertToThroughHole { required_reach_mm, .. } if (*required_reach_mm - 14.0).abs() < 1e-9)));

        // Through a 40 mm part it would need 20 mm, which nothing reaches, so
        // that is not offered.
        let thick = PartShape {
            bbox_mm: [70.0, 50.0, 40.0],
            ..shape
        };
        let findings = profile_check(&thick, Some("6061-T6"), &profile, 1.0);
        let fixes = &findings[0].remediation.as_ref().unwrap().fixes;
        assert!(!fixes
            .iter()
            .any(|f| matches!(f, DfmFix::ConvertToThroughHole { .. })));
    }

    /// docs/24 names every fix and every number it carries, and no others.
    #[test]
    fn the_document_names_the_fixes_as_they_are_sent() {
        let note = || "n".to_owned();
        let fixes = [
            DfmFix::WidenHole {
                min_diameter_mm: 1.0,
                note: note(),
            },
            DfmFix::ShortenHole {
                max_depth_mm: 1.0,
                note: note(),
            },
            DfmFix::ConvertToThroughHole {
                required_reach_mm: 1.0,
                max_tool_reach_mm: 1.0,
                note: note(),
            },
            DfmFix::ThinPart {
                max_thickness_mm: 1.0,
                note: note(),
            },
            DfmFix::RoundCorner {
                min_radius_mm: 1.0,
                note: note(),
            },
            DfmFix::ShortenCorner {
                max_depth_mm: 1.0,
                note: note(),
            },
            DfmFix::OpenCorner { note: note() },
            DfmFix::TurnModel {
                about: Vec::new(),
                note: note(),
            },
            DfmFix::ShrinkAxis {
                axis: "X".to_owned(),
                max_part_mm: 1.0,
                stock_allowance_per_side_mm: 1.0,
                note: note(),
            },
            DfmFix::ChangeMaterial {
                allowed_materials: Vec::new(),
                note: note(),
            },
            DfmFix::ThickenSection {
                section_kind: "wall".to_owned(),
                min_thickness_mm: 1.0,
                centre_mm: [0.0; 3],
                note: note(),
            },
        ];
        // A new kind of fix stops this compiling until it is listed above.
        for fix in &fixes {
            match fix {
                DfmFix::WidenHole { .. }
                | DfmFix::ShortenHole { .. }
                | DfmFix::ConvertToThroughHole { .. }
                | DfmFix::ThinPart { .. }
                | DfmFix::RoundCorner { .. }
                | DfmFix::ShortenCorner { .. }
                | DfmFix::OpenCorner { .. }
                | DfmFix::TurnModel { .. }
                | DfmFix::ShrinkAxis { .. }
                | DfmFix::ChangeMaterial { .. }
                | DfmFix::ThickenSection { .. } => {}
            }
        }
        let sent: BTreeMap<String, BTreeSet<String>> = fixes
            .iter()
            .map(|fix| {
                let value = serde_json::to_value(fix).unwrap();
                let mut fields: BTreeSet<String> =
                    value.as_object().unwrap().keys().cloned().collect();
                assert!(fields.remove("kind") && fields.remove("note"));
                (value["kind"].as_str().unwrap().to_owned(), fields)
            })
            .collect();
        let doc = include_str!("../../../docs/24-live-ordering-and-agent-conversion.md");
        let listed: BTreeMap<String, BTreeSet<String>> = doc
            .lines()
            .skip_while(|line| !line.starts_with("- `fixes`"))
            .skip(1)
            .map_while(|line| line.strip_prefix("  - `"))
            .map(|line| {
                let (kind, rest) = line.split_once('`').unwrap();
                let fields = rest
                    .strip_prefix(" (")
                    .and_then(|rest| rest.split_once(')'))
                    .map_or("", |(fields, _)| fields);
                let fields = fields.split(", ").filter(|field| !field.is_empty());
                (
                    kind.to_owned(),
                    fields
                        .map(|field| field.trim_matches('`').to_owned())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(sent, listed);
    }

    #[test]
    fn each_turn_puts_its_axes_where_it_says() {
        let shape = PartShape {
            bbox_mm: [1.0, 2.0, 3.0],
            volume_mm3: 6.0,
            area_mm2: 22.0,
            holes: Vec::new(),
            thin_sections: vec![ThinSection {
                id: "web".to_owned(),
                kind: SectionKind::Floor,
                thickness_mm: 1.0,
                span_mm: [3.0, 2.0],
                centre_mm: [0.0; 3],
                normal: [0.0, 0.0, 1.0],
                span_directions: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                attached: [[true; 2]; 2],
                middle_mm: None,
            }],
            corners: Vec::new(),
        };
        // One turn swaps the two other axes; two turns are one after the other.
        for turn in &TURNS {
            let mut size = shape.bbox_mm;
            for axis in turn.about {
                match *axis {
                    "X" => size.swap(1, 2),
                    "Y" => size.swap(0, 2),
                    _ => size.swap(0, 1),
                }
            }
            let turned = shape.turned(turn);
            assert_eq!(turned.bbox_mm, size, "{}", turn.words());
            assert_eq!(
                turned.thin_sections[0].kind == SectionKind::Floor,
                turned.thin_sections[0].normal[2] == 1.0
            );
        }
        assert_eq!(
            TURNS[3].words(),
            "90 degrees about Z, then 90 degrees about X"
        );
    }

    #[test]
    fn thin_wall_and_floor_dfm_emit_3d_remediation_and_physics_pricing_scales_time() {
        let thin_wall = ThinSection {
            id: "wall_1".to_owned(),
            kind: SectionKind::Wall,
            thickness_mm: 0.6,
            span_mm: [30.0, 15.0],
            centre_mm: [12.0, 0.0, 7.5],
            normal: [1.0, 0.0, 0.0],
            span_directions: [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            attached: [[true, true], [true, false]],
            middle_mm: None,
        };
        let shape_thin = PartShape {
            bbox_mm: [60.0, 40.0, 15.0],
            volume_mm3: 30_000.0,
            area_mm2: 12_000.0,
            holes: vec![Feature {
                id: "hole_1".to_owned(),
                kind: FeatureKind::Hole,
                diameter_mm: 8.0,
                length_mm: 15.0,
                through: Some(true),
                axis_origin_mm: [0.0, 0.0, 0.0],
                axis_direction: [0.0, 0.0, 1.0],
                open_ends: None,
            }],
            thin_sections: vec![thin_wall],
            corners: Vec::new(),
        };
        let profile = MachineProfile {
            name: "mill".to_owned(),
            travel_mm: [200.0, 200.0, 100.0],
            materials: BTreeSet::from(["6061-T6".to_owned()]),
            tools: vec![CuttingTool {
                diameter_mm: 8.0,
                reach_mm: 20.0,
            }],
            min_wall_thickness_mm: Some(1.0),
            min_floor_thickness_mm: Some(1.2),
            max_thin_aspect_ratio: Some(10.0),
            setup_id: None,
        };
        let findings = profile_check(&shape_thin, Some("6061-T6"), &profile, 1.0);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].issue, DfmIssue::ThinWall);
        let rem = findings[0].remediation.as_ref().unwrap();
        assert_eq!(rem.axis_origin_mm, Some([12.0, 0.0, 7.5]));
        // Governing span is 15.0 mm / aspect 10.0 = 1.5 mm > 1.0 mm min_wall_thickness_mm!
        assert_eq!(rem.limit_mm, Some(1.5));
        assert!(matches!(
            &rem.fixes[0],
            DfmFix::ThickenSection { section_kind, min_thickness_mm, .. }
                if section_kind == "wall" && (*min_thickness_mm - 1.5).abs() < 1e-9
        ));

        let base_book = PriceBook {
            materials: BTreeMap::from([(
                "6061-T6".to_owned(),
                MaterialPrice {
                    density_kg_m3: 2700.0,
                    price_per_kg_cents: 1200,
                    removal_rate_mm3_min: 5000.0,
                },
            )]),
            machine_rate_cents_per_hour: BTreeMap::from([("mill".to_owned(), 9000)]),
            setup_cents: 2500,
            per_hole_minutes: 0.5,
            stock_allowance_mm_per_side: 1.0,
            gst_basis_points: 1500,
            validity_days: 7,
            lead_time: None,
            physics_pricing: None,
        };
        let mut phys_book = base_book.clone();
        phys_book.physics_pricing = Some(PhysicsPricingConfig {
            finishing_area_mm2_per_min: 6000.0,
            drilling_feed_mm_per_min: 60.0,
            tool_change_minutes: 0.5,
            thin_section_finish_factor_bps: 15_000,
        });
        let p_mrr = price(&shape_thin, "6061-T6", "mill", &base_book, 1).unwrap();
        let p_phys = price(&shape_thin, "6061-T6", "mill", &phys_book, 1).unwrap();
        assert!(p_phys.machining_micro_minutes_per_part > p_mrr.machining_micro_minutes_per_part);
        assert!(p_phys.total.ex_gst_cents > p_mrr.total.ex_gst_cents);
    }
}
