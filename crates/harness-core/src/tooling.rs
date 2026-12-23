//! Tool management: the shop's record of its cutting tools.
//!
//! Cutter and holder definitions say what a kind of tool is. The hub keeps
//! them as typed records and builds the machining engine's tool model from
//! them on demand ([`engine`]), so the engine's own checks decide whether a
//! definition makes a valid tool. See `docs/20-tool-management.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, CutterId, CutterSerial, Digest, HolderId, ToolAssemblyId};
use crate::research::{Number, ResearchState};
use crate::result::ToolResult;
use crate::state::{check_text, nonblank, statement, ArtifactInfo};

pub mod assembly;
pub mod cutting;
pub mod engine;
pub mod life;
pub mod loading;
pub mod lookup;
pub mod overview;

pub use assembly::{
    AssemblyRecord, AssemblySpec, MeasureMethod, Measurement, MeasurementInput, SerialRecord,
};
pub use cutting::{CuttingDataRecord, CuttingDataSpec, DataTruth};
pub use life::{LifeLimit, StatusChange, ToolStatus, Use};
pub use loading::{CapacityRecord, CapacitySpec, Changer, Closure, Loading};
pub use lookup::{Candidate, JobTool, JobToolCheck, ToolNeed, Usability};
pub use overview::{
    CutterEntry, HolderEntry, MachineTools, MeasurementEntry, Overview, SerialEntry, Station,
    ToolSummary,
};

/// Fewest points in a holder body profile: the face and the gauge line.
pub const MIN_BODY_POINTS: usize = 2;
/// Most points in a holder body profile.
pub const MAX_BODY_POINTS: usize = 64;
/// Most flutes a cutter may declare, as the CAM compiler accepts.
pub const MAX_FLUTES: u32 = 128;

/// The shape of a cutter's cutting end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutterKind {
    Flat,
    Ball,
    BullNose,
    Drill,
    SpotDrill,
    Chamfer,
    Engraving,
}

impl CutterKind {
    /// Every kind, in the order the forms list them.
    pub const ALL: [CutterKind; 7] = [
        Self::Flat,
        Self::Ball,
        Self::BullNose,
        Self::Drill,
        Self::SpotDrill,
        Self::Chamfer,
        Self::Engraving,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Ball => "ball",
            Self::BullNose => "bull_nose",
            Self::Drill => "drill",
            Self::SpotDrill => "spot_drill",
            Self::Chamfer => "chamfer",
            Self::Engraving => "engraving",
        }
    }

    /// Kinds whose tip is a cone of a declared included angle.
    pub fn is_pointed(self) -> bool {
        matches!(
            self,
            Self::Drill | Self::SpotDrill | Self::Chamfer | Self::Engraving
        )
    }

    /// The one kind that declares a corner radius, which it must.
    pub fn takes_corner_radius(self) -> bool {
        self == Self::BullNose
    }

    /// Drills, which cut at their centre by what they are.
    pub fn is_drill(self) -> bool {
        matches!(self, Self::Drill | Self::SpotDrill)
    }

    /// Kinds that may declare a flat tip diameter at the point.
    pub fn takes_tip_diameter(self) -> bool {
        matches!(self, Self::Chamfer | Self::Engraving)
    }
}

/// What each tool form may send, from the rules [`CutterSpec`] and
/// [`HolderSpec`] check: the tip fields each cutter kind takes, and the
/// number of holder body points. The Mac app reads these, so it holds no
/// copy of the rules.
pub fn form_facts() -> serde_json::Value {
    let kinds: Vec<serde_json::Value> = CutterKind::ALL
        .iter()
        .map(|&kind| {
            serde_json::json!({
                "kind": kind.as_str(),
                "corner_radius": kind.takes_corner_radius(),
                "point_angle": kind.is_pointed(),
                "tip_diameter": kind.takes_tip_diameter(),
                "centre_cutting": !kind.is_drill(),
            })
        })
        .collect();
    serde_json::json!({
        "cutter_kinds": kinds,
        "holder_body_points": {"fewest": MIN_BODY_POINTS, "most": MAX_BODY_POINTS},
    })
}

/// A kind of cutter, with nominal sizes in millimetres.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CutterSpec {
    pub kind: CutterKind,
    /// The diameter that cuts. Not the shank.
    pub diameter_mm: Number,
    pub shank_diameter_mm: Number,
    pub flutes: u32,
    /// Length of the cutting edges from the tip.
    pub cutting_length_mm: Number,
    /// From the tip to the end of a reduced neck, when longer than the cutting length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach_mm: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neck_diameter_mm: Option<Number>,
    pub overall_length_mm: Number,
    /// Required for a bull-nose, and only for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner_radius_mm: Option<Number>,
    /// Included angle of the point: required for drills, spot drills, chamfer and engraving cutters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point_angle_deg: Option<Number>,
    /// Flat at the tip of a chamfer or engraving cutter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_diameter_mm: Option<Number>,
    /// Whether the end cuts right across to the centre, so the tool can go
    /// straight down into metal. The maker says. Left out, it is not known,
    /// and the planner plunges the tool only when its edges run to a point on
    /// its axis, as a ball's do. A drill always does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub centre_cutting: Option<bool>,
    /// The cutter's material, such as carbide or HSS.
    pub substrate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coating: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass_g: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// How a holder grips the cutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HolderKind {
    ColletChuck,
    SideLock,
    ShrinkFit,
    Hydraulic,
    MillingChuck,
    Other,
}

/// A point on a revolved profile, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyPoint {
    pub z_mm: Number,
    pub radius_mm: Number,
}

/// A kind of holder. Its body runs from the holder face, where the cutter
/// comes out (z = 0), up to the gauge line (z = projection).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HolderSpec {
    pub kind: HolderKind,
    /// The spindle interface, such as a taper name. Compared exactly.
    pub interface: String,
    pub clamp_min_mm: Number,
    pub clamp_max_mm: Number,
    /// From the holder face to the gauge line.
    pub projection_mm: Number,
    pub body: Vec<BodyPoint>,
    /// The least shank length the holder must grip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_grip_mm: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass_g: Option<Number>,
}

fn positive(what: &'static str, value: Number) -> Result<f64> {
    let value = value.get();
    if value > 0.0 {
        Ok(value)
    } else {
        Err(Error::invalid(what, "must be more than zero"))
    }
}

pub(crate) fn optional_text(what: &'static str, value: &Option<String>) -> Result<()> {
    value.as_deref().map_or(Ok(()), |text| nonblank(what, text))
}

impl CutterSpec {
    /// The reach: the neck's end when declared, otherwise the cutting length.
    pub fn reach(&self) -> f64 {
        self.reach_mm.unwrap_or(self.cutting_length_mm).get()
    }

    /// The largest diameter anywhere on the cutter: cutting edge, neck or shank.
    pub fn largest_diameter_mm(&self) -> f64 {
        let neck = self.neck_diameter_mm.map_or(0.0, Number::get);
        self.diameter_mm
            .get()
            .max(self.shank_diameter_mm.get())
            .max(neck)
    }

    /// Length of the point from the tip to the full diameter, for pointed kinds.
    pub fn point_length_mm(&self) -> Option<f64> {
        let angle = self.point_angle_deg?.get();
        let tip = self.tip_diameter_mm.map_or(0.0, Number::get);
        Some(0.5 * (self.diameter_mm.get() - tip) / (0.5 * angle).to_radians().tan())
    }

    pub fn validate(&self) -> Result<()> {
        let diameter = positive("cutter diameter_mm", self.diameter_mm)?;
        positive("cutter shank_diameter_mm", self.shank_diameter_mm)?;
        let cutting = positive("cutter cutting_length_mm", self.cutting_length_mm)?;
        let overall = positive("cutter overall_length_mm", self.overall_length_mm)?;
        if self.flutes == 0 || crate::rules::over(self.flutes as usize, MAX_FLUTES as usize) {
            return Err(Error::invalid(
                "cutter flutes",
                format!("declare 1 to {MAX_FLUTES} flutes"),
            ));
        }
        let radius = 0.5 * diameter;
        match (self.reach_mm, self.neck_diameter_mm) {
            (None, None) => {}
            (Some(reach), Some(neck)) => {
                let reach = positive("cutter reach_mm", reach)?;
                let neck = positive("cutter neck_diameter_mm", neck)?;
                if reach <= cutting {
                    return Err(Error::invalid(
                        "cutter reach_mm",
                        "must be longer than the cutting length; leave reach and neck out when there is no reduced neck",
                    ));
                }
                if neck > diameter {
                    return Err(Error::invalid(
                        "cutter neck_diameter_mm",
                        "must be no larger than the cutting diameter",
                    ));
                }
            }
            _ => {
                return Err(Error::invalid(
                    "cutter neck",
                    "declare reach_mm and neck_diameter_mm together, or neither",
                ))
            }
        }
        if overall <= self.reach() {
            return Err(Error::invalid(
                "cutter overall_length_mm",
                "must be longer than the reach (or the cutting length when no neck is declared)",
            ));
        }
        match (self.kind.takes_corner_radius(), self.corner_radius_mm) {
            (true, Some(corner)) => {
                let corner = positive("cutter corner_radius_mm", corner)?;
                if corner >= radius {
                    return Err(Error::invalid(
                        "cutter corner_radius_mm",
                        "must be less than the radius; a corner radius equal to the radius is a ball",
                    ));
                }
                if cutting < corner {
                    return Err(Error::invalid(
                        "cutter cutting_length_mm",
                        "must be at least the corner radius",
                    ));
                }
            }
            (true, None) => {
                return Err(Error::invalid(
                    "cutter corner_radius_mm",
                    "a bull-nose must declare its corner radius",
                ))
            }
            (false, Some(_)) => {
                return Err(Error::invalid(
                    "cutter corner_radius_mm",
                    format!("is only for a bull-nose, not a {}", self.kind.as_str()),
                ))
            }
            (false, None) => {}
        }
        if self.kind == CutterKind::Ball && cutting < radius {
            return Err(Error::invalid(
                "cutter cutting_length_mm",
                "a ball must cut at least its radius",
            ));
        }
        match (self.kind.is_pointed(), self.point_angle_deg) {
            (true, Some(angle)) => {
                let angle = positive("cutter point_angle_deg", angle)?;
                if angle >= 180.0 {
                    return Err(Error::invalid(
                        "cutter point_angle_deg",
                        "must be less than 180 degrees",
                    ));
                }
            }
            (true, None) => {
                return Err(Error::invalid(
                    "cutter point_angle_deg",
                    format!("a {} must declare its point angle", self.kind.as_str()),
                ))
            }
            (false, Some(_)) => {
                return Err(Error::invalid(
                    "cutter point_angle_deg",
                    format!("is not used by a {}", self.kind.as_str()),
                ))
            }
            (false, None) => {}
        }
        if let Some(tip) = self.tip_diameter_mm {
            if !self.kind.takes_tip_diameter() {
                return Err(Error::invalid(
                    "cutter tip_diameter_mm",
                    "is only for a chamfer or engraving cutter",
                ));
            }
            let tip = tip.get();
            if tip < 0.0 || tip >= diameter {
                return Err(Error::invalid(
                    "cutter tip_diameter_mm",
                    "must be at least zero and less than the diameter",
                ));
            }
        }
        if let Some(point) = self.point_length_mm() {
            if cutting < point {
                return Err(Error::invalid(
                    "cutter cutting_length_mm",
                    format!("must be at least the length of the point, {point:.4} mm"),
                ));
            }
        }
        if self.kind.is_drill() && self.centre_cutting == Some(false) {
            return Err(Error::invalid(
                "cutter centre_cutting",
                format!(
                    "a {} always cuts at its centre; leave it out",
                    self.kind.as_str()
                ),
            ));
        }
        if let Some(mass) = self.mass_g {
            positive("cutter mass_g", mass)?;
        }
        nonblank("cutter substrate", &self.substrate)?;
        optional_text("cutter coating", &self.coating)?;
        optional_text("cutter maker", &self.maker)?;
        optional_text("cutter part_number", &self.part_number)?;
        if let Some(note) = &self.note {
            statement("cutter note", note)?;
        }
        Ok(())
    }
}

impl HolderSpec {
    pub fn validate(&self) -> Result<()> {
        nonblank("holder interface", &self.interface)?;
        let low = positive("holder clamp_min_mm", self.clamp_min_mm)?;
        let high = positive("holder clamp_max_mm", self.clamp_max_mm)?;
        if low > high {
            return Err(Error::invalid(
                "holder clamp range",
                "clamp_min_mm must be no more than clamp_max_mm",
            ));
        }
        let projection = positive("holder projection_mm", self.projection_mm)?;
        if self.body.len() < MIN_BODY_POINTS || crate::rules::over(self.body.len(), MAX_BODY_POINTS)
        {
            return Err(Error::invalid(
                "holder body",
                format!(
                    "declare {MIN_BODY_POINTS} to {MAX_BODY_POINTS} points from the face (z 0) to the gauge line"
                ),
            ));
        }
        let (Some(first), Some(last)) = (self.body.first(), self.body.last()) else {
            return Err(Error::invalid("holder body", "it has no points"));
        };
        if first.z_mm.get() != 0.0 || last.z_mm.get() != projection {
            return Err(Error::invalid(
                "holder body",
                "must start at z 0 (the face) and end at z equal to projection_mm (the gauge line)",
            ));
        }
        if self.body.windows(2).any(|pair| pair[0].z_mm > pair[1].z_mm)
            || self.body.iter().any(|point| point.radius_mm.get() <= 0.0)
        {
            return Err(Error::invalid(
                "holder body",
                "z must never decrease and every radius must be more than zero",
            ));
        }
        if self
            .body
            .iter()
            .any(|point| 2.0 * point.radius_mm.get() < high)
        {
            return Err(Error::invalid(
                "holder body",
                "must be at least as wide as the largest shank it clamps",
            ));
        }
        if let Some(grip) = self.min_grip_mm {
            positive("holder min_grip_mm", grip)?;
        }
        if let Some(mass) = self.mass_g {
            positive("holder mass_g", mass)?;
        }
        optional_text("holder maker", &self.maker)?;
        optional_text("holder part_number", &self.part_number)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CutterRecord {
    pub digest: Digest,
    pub spec: CutterSpec,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HolderRecord {
    pub digest: Digest,
    pub spec: HolderSpec,
    pub by: ActorId,
    pub at_ms: u64,
}

/// A record of tool management.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolingEvent {
    CutterDefined {
        cutter: CutterId,
        digest: Digest,
        spec: CutterSpec,
    },
    HolderDefined {
        holder: HolderId,
        digest: Digest,
        spec: HolderSpec,
    },
    Assembled {
        assembly: ToolAssemblyId,
        digest: Digest,
        spec: AssemblySpec,
    },
    Measured {
        assembly: ToolAssemblyId,
        measurement: MeasurementInput,
    },
    Dismantled {
        assembly: ToolAssemblyId,
        reason: String,
    },
    CapacityDeclared {
        machine: String,
        profile: Digest,
        spec: CapacitySpec,
    },
    Loaded {
        assembly: ToolAssemblyId,
        machine: String,
        station: u32,
    },
    Unloaded {
        assembly: ToolAssemblyId,
    },
    LifeSet {
        serial: CutterSerial,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minutes: Option<Number>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
        reason: String,
    },
    UseRecorded {
        serial: CutterSerial,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minutes: Option<Number>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    StatusSet {
        serial: CutterSerial,
        status: ToolStatus,
        reason: String,
    },
    CuttingDataRecorded {
        cutter: CutterId,
        spec: CuttingDataSpec,
    },
}

impl ToolingEvent {
    /// Artifacts this record relies on, which must be readable when it is written.
    pub fn evidence(&self) -> Option<&Digest> {
        match self {
            Self::Measured { measurement, .. } => measurement.evidence.as_ref(),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum ToolingCommand {
    DefineCutter {
        cutter: CutterId,
        spec: CutterSpec,
    },
    DefineHolder {
        holder: HolderId,
        spec: HolderSpec,
    },
    Assemble {
        assembly: ToolAssemblyId,
        spec: AssemblySpec,
    },
    Measure {
        assembly: ToolAssemblyId,
        measurement: MeasurementInput,
    },
    Dismantle {
        assembly: ToolAssemblyId,
        reason: String,
    },
    DeclareCapacity {
        machine: String,
        spec: CapacitySpec,
    },
    Load {
        assembly: ToolAssemblyId,
        machine: String,
        station: u32,
    },
    Unload {
        assembly: ToolAssemblyId,
    },
    SetLife {
        serial: CutterSerial,
        minutes: Option<Number>,
        count: Option<u32>,
        reason: String,
    },
    RecordUse {
        serial: CutterSerial,
        minutes: Option<Number>,
        count: Option<u32>,
        note: Option<String>,
    },
    SetStatus {
        serial: CutterSerial,
        status: ToolStatus,
        reason: String,
    },
    RecordCuttingData {
        cutter: CutterId,
        spec: CuttingDataSpec,
    },
    /// Reads cutting data. Writes nothing.
    CuttingData {
        cutter: CutterId,
        material: Option<String>,
        machine: Option<String>,
    },
    /// Reads one assembly with its cutter's life and status. Writes nothing.
    Show {
        assembly: ToolAssemblyId,
    },
    /// Which loaded tools on a machine meet a need. Writes nothing.
    Find {
        machine: String,
        need: ToolNeed,
    },
    /// Whether every tool a job names is loaded and usable. Writes nothing.
    CheckJob {
        machine: String,
        tools: Vec<JobTool>,
    },
    /// Every assembly, machine, definition and serial, with what the hub
    /// works out about each. Writes nothing.
    Overview,
}

command_names! {
    ToolingCommand {
        Self::DefineCutter { .. } => "tooling.define_cutter",
        Self::DefineHolder { .. } => "tooling.define_holder",
        Self::Assemble { .. } => "tooling.assemble",
        Self::Measure { .. } => "tooling.measure",
        Self::Dismantle { .. } => "tooling.dismantle",
        Self::DeclareCapacity { .. } => "tooling.declare_capacity",
        Self::Load { .. } => "tooling.load",
        Self::Unload { .. } => "tooling.unload",
        Self::SetLife { .. } => "tooling.set_life",
        Self::RecordUse { .. } => "tooling.record_use",
        Self::SetStatus { .. } => "tooling.set_status",
        Self::RecordCuttingData { .. } => "tooling.record_cutting_data",
        Self::CuttingData { .. } => "tooling.cutting_data" reads,
        Self::Show { .. } => "tooling.show" reads,
        Self::Find { .. } => "tooling.find" reads,
        Self::CheckJob { .. } => "tooling.check_job" reads,
        Self::Overview => "tooling.overview" reads,
    }
}

/// Minutes and a count, in words.
fn amounts(minutes: Option<Number>, count: Option<u32>) -> String {
    match (minutes, count) {
        (Some(minutes), Some(count)) => format!("{} minute(s) and {count} use(s)", minutes.get()),
        (Some(minutes), None) => format!("{} minute(s)", minutes.get()),
        (None, Some(count)) => format!("{count} use(s)"),
        (None, None) => "nothing".to_owned(),
    }
}

/// What tool management may read beside its own records.
pub struct ToolingEnv<'a> {
    pub machine_profiles: &'a BTreeMap<String, Digest>,
    pub artifacts: &'a BTreeMap<Digest, ArtifactInfo>,
    pub research: &'a ResearchState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolingState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cutters: BTreeMap<CutterId, CutterRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub holders: BTreeMap<HolderId, HolderRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assemblies: BTreeMap<ToolAssemblyId, AssemblyRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub serials: BTreeMap<CutterSerial, SerialRecord>,
    /// Each machine's tool capacity declarations, oldest first. The last is in force.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capacities: BTreeMap<String, Vec<CapacityRecord>>,
    /// Each cutter definition's cutting data, oldest first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cutting_data: BTreeMap<CutterId, Vec<CuttingDataRecord>>,
}

impl ToolingState {
    pub fn is_empty(&self) -> bool {
        self.cutters.is_empty()
            && self.holders.is_empty()
            && self.assemblies.is_empty()
            && self.serials.is_empty()
            && self.capacities.is_empty()
            && self.cutting_data.is_empty()
    }

    pub fn cutter(&self, id: &CutterId) -> Result<&CutterRecord> {
        self.cutters
            .get(id)
            .ok_or_else(|| Error::not_found("cutter", id))
    }

    pub fn holder(&self, id: &HolderId) -> Result<&HolderRecord> {
        self.holders
            .get(id)
            .ok_or_else(|| Error::not_found("holder", id))
    }

    fn assembly_mut(&mut self, id: &ToolAssemblyId) -> Result<&mut AssemblyRecord> {
        self.assemblies
            .get_mut(id)
            .ok_or_else(|| Error::not_found("tool assembly", id))
    }

    /// Turns a command into the records to append and the reply to give.
    /// Changes nothing; every rule is checked again by [`Self::check`].
    pub fn plan(
        &self,
        command: ToolingCommand,
        env: &ToolingEnv,
    ) -> Result<(Vec<ToolingEvent>, ToolResult)> {
        Ok(match command {
            ToolingCommand::DefineCutter { cutter, spec } => {
                spec.validate()?;
                let digest = canonical::digest(&spec)?;
                let result = ToolResult::success(format!(
                    "Defined cutter {cutter}: {} {} mm, {} flute(s).",
                    spec.kind.as_str(),
                    spec.diameter_mm.get(),
                    spec.flutes
                ))
                .meta("cutter", cutter.as_str())
                .meta("digest", digest.as_str())
                .next("Put a physical cutter of this kind in a holder with tooling.assemble.");
                (
                    vec![ToolingEvent::CutterDefined {
                        cutter,
                        digest,
                        spec,
                    }],
                    result,
                )
            }
            ToolingCommand::DefineHolder { holder, spec } => {
                spec.validate()?;
                let digest = canonical::digest(&spec)?;
                let result = ToolResult::success(format!(
                    "Defined holder {holder}: {} for shanks {} to {} mm.",
                    spec.interface,
                    spec.clamp_min_mm.get(),
                    spec.clamp_max_mm.get()
                ))
                .meta("holder", holder.as_str())
                .meta("digest", digest.as_str());
                (
                    vec![ToolingEvent::HolderDefined {
                        holder,
                        digest,
                        spec,
                    }],
                    result,
                )
            }
            ToolingCommand::Assemble { assembly, spec } => {
                let gauge = self.check_assembly(&assembly, &spec)?;
                let digest = canonical::digest(&spec)?;
                let reused = self.serials.contains_key(&spec.serial);
                let mut result = ToolResult::success(format!(
                    "Assembled {assembly}: cutter {} (serial {}) in holder {} at {} mm stick-out; declared gauge length {} mm.",
                    spec.cutter,
                    spec.serial,
                    spec.holder,
                    spec.stick_out_mm.get(),
                    gauge.get()
                ))
                .meta("assembly", assembly.as_str())
                .meta("digest", digest.as_str())
                .meta("declared_gauge_mm", gauge.get())
                .next("Measure its gauge length with tooling.measure before it is used.");
                if reused {
                    result.findings.push(format!(
                        "Cutter {} was in an earlier assembly; its use and status carry over.",
                        spec.serial
                    ));
                }
                (
                    vec![ToolingEvent::Assembled {
                        assembly,
                        digest,
                        spec,
                    }],
                    result,
                )
            }
            ToolingCommand::Measure {
                assembly,
                measurement,
            } => {
                self.check_measurement(&assembly, &measurement, env)?;
                let record = self.assembly(&assembly)?;
                let nominal = self.cutter(&record.spec.cutter)?.spec.diameter_mm.get();
                let deviations = record.deviations(nominal, &measurement);
                let mut result = ToolResult::success(format!(
                    "Recorded measurement {} of {assembly}: gauge length {} mm (declared {} mm).",
                    record.measurements.len() + 1,
                    measurement.gauge_length_mm.get(),
                    record.declared_gauge_mm.get()
                ))
                .meta("assembly", assembly.as_str())
                .meta("within_tolerance", deviations.is_empty());
                if let Some(evidence) = &measurement.evidence {
                    result = result.artifact(evidence.clone());
                }
                if deviations.is_empty() {
                    result = result.next("Load it with tooling.load.");
                } else {
                    for deviation in deviations {
                        result.findings.push(format!(
                            "Out of tolerance: {deviation}. It stays recorded. The tool is not usable and the engine refuses it until a measurement inside tolerance is recorded or a new assembly is declared."
                        ));
                    }
                    result = result.next(
                        "Check the stick-out and the setter, then measure again with tooling.measure, or declare the assembly as it really is with tooling.assemble.",
                    );
                }
                (
                    vec![ToolingEvent::Measured {
                        assembly,
                        measurement,
                    }],
                    result,
                )
            }
            ToolingCommand::Dismantle { assembly, reason } => {
                self.check_dismantle(&assembly, &reason)?;
                let serial = &self.assembly(&assembly)?.spec.serial;
                let result = ToolResult::success(format!(
                    "Dismantled {assembly}; cutter {serial} may go in a new assembly."
                ))
                .meta("assembly", assembly.as_str());
                (vec![ToolingEvent::Dismantled { assembly, reason }], result)
            }
            ToolingCommand::DeclareCapacity { machine, spec } => {
                let profile = env
                    .machine_profiles
                    .get(&machine)
                    .cloned()
                    .ok_or_else(|| Error::not_found("machine profile", &machine))?;
                self.check_capacity(&machine, &profile, &spec, env)?;
                let mut result = ToolResult::success(format!(
                    "Declared the tool capacity of {machine}: {} station(s).",
                    spec.stations
                ))
                .meta("machine", machine.as_str())
                .meta("profile", profile.as_str());
                for (limit, value) in [
                    ("gauge length", spec.max_gauge_length_mm),
                    ("tool diameter", spec.max_tool_diameter_mm),
                    ("mass", spec.max_mass_g),
                ] {
                    if value.is_none() {
                        result
                            .findings
                            .push(format!("No {limit} limit is declared, so none is checked."));
                    }
                }
                (
                    vec![ToolingEvent::CapacityDeclared {
                        machine,
                        profile,
                        spec,
                    }],
                    result,
                )
            }
            ToolingCommand::Load {
                assembly,
                machine,
                station,
            } => {
                self.check_load(&assembly, &machine, station, env)?;
                let mut result = ToolResult::success(format!(
                    "Loaded {assembly} into station {station} of {machine}."
                ))
                .meta("assembly", assembly.as_str())
                .meta("machine", machine.as_str())
                .meta("station", station);
                if self.assembly(&assembly)?.latest().is_none() {
                    result.findings.push(format!(
                        "{assembly} has not been measured, so it is not usable yet."
                    ));
                }
                (
                    vec![ToolingEvent::Loaded {
                        assembly,
                        machine,
                        station,
                    }],
                    result,
                )
            }
            ToolingCommand::Unload { assembly } => {
                self.check_unload(&assembly)?;
                let result = ToolResult::success(format!("Unloaded {assembly}."))
                    .meta("assembly", assembly.as_str());
                (vec![ToolingEvent::Unloaded { assembly }], result)
            }
            ToolingCommand::SetLife {
                serial,
                minutes,
                count,
                reason,
            } => {
                self.check_life(&serial, minutes, count, &reason)?;
                let result = ToolResult::success(format!(
                    "Set the life limit of cutter {serial}: {}.",
                    amounts(minutes, count)
                ))
                .meta("serial", serial.as_str());
                (
                    vec![ToolingEvent::LifeSet {
                        serial,
                        minutes,
                        count,
                        reason,
                    }],
                    result,
                )
            }
            ToolingCommand::RecordUse {
                serial,
                minutes,
                count,
                note,
            } => {
                self.check_use(&serial, minutes, count, note.as_deref())?;
                let found = self.serial(&serial)?;
                let more_minutes = minutes.map_or(0.0, Number::get);
                let more_count = count.map_or(0, u64::from);
                let used_minutes = found.used_minutes() + more_minutes;
                let used_count = found.used_count() + more_count;
                let mut result = ToolResult::success(format!(
                    "Recorded {} on cutter {serial}; it has now used {used_minutes} minute(s) and {used_count} use(s).",
                    amounts(minutes, count),
                ))
                .meta("serial", serial.as_str())
                .meta("used_minutes", used_minutes)
                .meta("used_count", used_count);
                for reason in found.over_life_after(more_minutes, more_count) {
                    result.findings.push(format!(
                        "Cutter {serial}: {reason}. Its status is unchanged; mark it worn with tooling.set_status if it is."
                    ));
                }
                (
                    vec![ToolingEvent::UseRecorded {
                        serial,
                        minutes,
                        count,
                        note,
                    }],
                    result,
                )
            }
            ToolingCommand::SetStatus {
                serial,
                status,
                reason,
            } => {
                self.check_status(&serial, status, &reason)?;
                let mut result =
                    ToolResult::success(format!("Cutter {serial} is now {}.", status.as_str()))
                        .meta("serial", serial.as_str())
                        .meta("status", status.as_str());
                if let Some(assembly) = self.current_assembly(&serial) {
                    if let Some(loading) = &self.assembly(assembly)?.loaded {
                        if status != ToolStatus::InService {
                            result.findings.push(format!(
                                "It is still in station {} of {} as {assembly}, and is not usable there. Unload it with tooling.unload.",
                                loading.station, loading.machine
                            ));
                        }
                    }
                }
                (
                    vec![ToolingEvent::StatusSet {
                        serial,
                        status,
                        reason,
                    }],
                    result,
                )
            }
            ToolingCommand::RecordCuttingData { cutter, spec } => {
                self.check_cutting_data(&cutter, &spec, env)?;
                let result = ToolResult::success(format!(
                    "Recorded {} cutting data for cutter {cutter} in {}: {} rpm, feed {} mm/min, plunge {} mm/min.",
                    spec.truth.as_str(),
                    spec.material,
                    spec.spindle_rpm.get(),
                    spec.feed_mm_min.get(),
                    spec.plunge_mm_min.get()
                ))
                .meta("cutter", cutter.as_str())
                .meta("truth", spec.truth.as_str());
                (
                    vec![ToolingEvent::CuttingDataRecorded { cutter, spec }],
                    result,
                )
            }
            ToolingCommand::CuttingData {
                cutter,
                material,
                machine,
            } => {
                self.cutter(&cutter)?;
                let entries =
                    self.cutting_data_for(&cutter, material.as_deref(), machine.as_deref());
                let count = |truth: DataTruth| {
                    entries
                        .iter()
                        .filter(|entry| entry.spec.truth == truth)
                        .count()
                };
                let mut result = ToolResult::success(format!(
                    "{} cutting data entr{} for cutter {cutter}: {} declared, {} simulated, {} measured, newest first. Kinds are kept apart and never averaged.",
                    entries.len(),
                    if entries.len() == 1 { "y" } else { "ies" },
                    count(DataTruth::Declared),
                    count(DataTruth::Simulated),
                    count(DataTruth::Measured)
                ))
                .meta("cutter", cutter.as_str())
                .meta("entries", serde_json::to_value(&entries)?);
                if entries.is_empty() {
                    result
                        .findings
                        .push("No cutting data matches; nothing is assumed.".to_owned());
                }
                (Vec::new(), result)
            }
            ToolingCommand::Show { assembly } => {
                let record = self.assembly(&assembly)?;
                let serial = self.serial(&record.spec.serial)?;
                let mut result = ToolResult::success(format!(
                    "{assembly}: cutter {} (serial {}, {}) in holder {}; declared gauge length {} mm, {} measurement(s).",
                    record.spec.cutter,
                    record.spec.serial,
                    serial.status().as_str(),
                    record.spec.holder,
                    record.declared_gauge_mm.get(),
                    record.measurements.len()
                ))
                .meta("assembly", serde_json::to_value(record)?)
                .meta("serial", serde_json::to_value(serial)?)
                .meta("cutter", serde_json::to_value(&self.cutter(&record.spec.cutter)?.spec)?)
                .meta("holder", serde_json::to_value(&self.holder(&record.spec.holder)?.spec)?)
                .meta("used_minutes", serial.used_minutes())
                .meta("used_count", serial.used_count())
                .meta("status", serial.status().as_str())
                .meta("may_become", serde_json::to_value(serial.status().may_become())?)
                .meta("life_limit", serde_json::to_value(serial.life_limit())?)
                .meta("over_life", serde_json::to_value(serial.over_life())?)
                .meta(
                    "measurements",
                    serde_json::to_value(self.measurement_entries(&assembly)?)?,
                )
                .meta(
                    "cutting_data",
                    serde_json::to_value(self.all_cutting_data(&record.spec.cutter))?,
                )
                .meta(
                    "standing",
                    serde_json::to_value(self.standing(&assembly, env)?)?,
                );
                if let Some(loading) = &record.loaded {
                    let usability = self.usability(&assembly, &loading.machine, env)?;
                    result.findings.extend(usability.reasons.iter().cloned());
                    result = result.meta("usability", serde_json::to_value(&usability)?);
                }
                (Vec::new(), result)
            }
            ToolingCommand::Find { machine, need } => {
                let (usable, unusable) = self.find(&machine, &need, env)?;
                let mut result = ToolResult::success(format!(
                    "{} usable tool(s) on {machine} meet the need; {} more meet it but are not usable.",
                    usable.len(),
                    unusable.len()
                ))
                .meta("machine", machine.as_str())
                .meta("usable", serde_json::to_value(&usable)?)
                .meta("not_usable", serde_json::to_value(&unusable)?);
                for candidate in &unusable {
                    result.findings.push(format!(
                        "{}: {}",
                        candidate.usability.assembly,
                        candidate.usability.reasons.join("; ")
                    ));
                }
                (Vec::new(), result)
            }
            ToolingCommand::CheckJob { machine, tools } => {
                let (passed, checks) = self.check_job(&machine, &tools, env)?;
                let failing = checks.iter().filter(|check| !check.passed).count();
                let summary = if passed {
                    format!(
                        "All {} tool(s) are loaded on {machine} and usable.",
                        checks.len()
                    )
                } else {
                    format!(
                        "{failing} of {} tool(s) are not ready on {machine}.",
                        checks.len()
                    )
                };
                let mut result = ToolResult::success(summary)
                    .meta("machine", machine.as_str())
                    .meta("passed", passed)
                    .meta("tools", serde_json::to_value(&checks)?);
                for check in &checks {
                    if !check.passed {
                        result.findings.push(format!(
                            "{}: {}",
                            check.assembly,
                            check.reasons.join("; ")
                        ));
                    }
                }
                (Vec::new(), result)
            }
            ToolingCommand::Overview => {
                let overview = self.overview(env)?;
                let usable = overview.assemblies.iter().filter(|a| a.usable).count();
                let loaded = overview
                    .assemblies
                    .iter()
                    .filter(|a| a.station.is_some())
                    .count();
                let result = ToolResult::success(format!(
                    "{} tool assembl{} ({loaded} loaded, {usable} usable), {} cutter definition(s), {} holder definition(s), {} machine(s).",
                    overview.assemblies.len(),
                    if overview.assemblies.len() == 1 { "y" } else { "ies" },
                    overview.cutters.len(),
                    overview.holders.len(),
                    overview.machines.len()
                ))
                .meta("assemblies", serde_json::to_value(&overview.assemblies)?)
                .meta("machines", serde_json::to_value(&overview.machines)?)
                .meta("cutters", serde_json::to_value(&overview.cutters)?)
                .meta("holders", serde_json::to_value(&overview.holders)?)
                .meta("serials", serde_json::to_value(&overview.serials)?)
                .meta("forms", form_facts());
                (Vec::new(), result)
            }
        })
    }

    /// Size limits for new records, kept apart from [`Self::check`] so older
    /// records still replay if a limit is tightened.
    pub fn check_limits(record: &ToolingEvent) -> Result<()> {
        match record {
            ToolingEvent::CutterDefined { spec, .. } => {
                if let Some(note) = &spec.note {
                    check_text("cutter note", note, crate::state::MAX_STATEMENT_LEN)?;
                }
            }
            ToolingEvent::HolderDefined { spec, .. } => {
                if spec.body.len() > MAX_BODY_POINTS {
                    return Err(Error::invalid(
                        "holder body",
                        format!("has more than {MAX_BODY_POINTS} points"),
                    ));
                }
            }
            ToolingEvent::LifeSet { reason, .. } | ToolingEvent::StatusSet { reason, .. } => {
                check_text("reason", reason, crate::state::MAX_STATEMENT_LEN)?;
            }
            ToolingEvent::UseRecorded { note, .. } => {
                if let Some(note) = note {
                    check_text("use note", note, crate::state::MAX_STATEMENT_LEN)?;
                }
            }
            ToolingEvent::Dismantled { reason, .. } => {
                check_text("dismantle reason", reason, crate::state::MAX_STATEMENT_LEN)?;
            }
            ToolingEvent::Assembled { .. }
            | ToolingEvent::Measured { .. }
            | ToolingEvent::CuttingDataRecorded { .. }
            | ToolingEvent::CapacityDeclared { .. }
            | ToolingEvent::Loaded { .. }
            | ToolingEvent::Unloaded { .. } => {}
        }
        Ok(())
    }

    /// Checks that `record` is allowed in this state. Used before a record is
    /// written and again when it is replayed.
    pub fn check(&self, record: &ToolingEvent, env: &ToolingEnv) -> Result<()> {
        match record {
            ToolingEvent::CutterDefined {
                cutter,
                digest,
                spec,
            } => {
                if self.cutters.contains_key(cutter) {
                    return Err(Error::invalid(
                        "cutter id",
                        format!("cutter {cutter} is already defined; a changed definition needs a new id"),
                    ));
                }
                if &canonical::digest(spec)? != digest {
                    return Err(Error::invalid(
                        "cutter",
                        "its digest is not the hash of its specification",
                    ));
                }
                spec.validate()
            }
            ToolingEvent::HolderDefined {
                holder,
                digest,
                spec,
            } => {
                if self.holders.contains_key(holder) {
                    return Err(Error::invalid(
                        "holder id",
                        format!("holder {holder} is already defined; a changed definition needs a new id"),
                    ));
                }
                if &canonical::digest(spec)? != digest {
                    return Err(Error::invalid(
                        "holder",
                        "its digest is not the hash of its specification",
                    ));
                }
                spec.validate()
            }
            ToolingEvent::Assembled {
                assembly,
                digest,
                spec,
            } => {
                if &canonical::digest(spec)? != digest {
                    return Err(Error::invalid(
                        "tool assembly",
                        "its digest is not the hash of its specification",
                    ));
                }
                self.check_assembly(assembly, spec).map(|_| ())
            }
            ToolingEvent::Measured {
                assembly,
                measurement,
            } => self.check_measurement(assembly, measurement, env),
            ToolingEvent::Dismantled { assembly, reason } => self.check_dismantle(assembly, reason),
            ToolingEvent::CapacityDeclared {
                machine,
                profile,
                spec,
            } => self.check_capacity(machine, profile, spec, env),
            ToolingEvent::Loaded {
                assembly,
                machine,
                station,
            } => self.check_load(assembly, machine, *station, env),
            ToolingEvent::Unloaded { assembly } => self.check_unload(assembly),
            ToolingEvent::LifeSet {
                serial,
                minutes,
                count,
                reason,
            } => self.check_life(serial, *minutes, *count, reason),
            ToolingEvent::UseRecorded {
                serial,
                minutes,
                count,
                note,
            } => self.check_use(serial, *minutes, *count, note.as_deref()),
            ToolingEvent::StatusSet {
                serial,
                status,
                reason,
            } => self.check_status(serial, *status, reason),
            ToolingEvent::CuttingDataRecorded { cutter, spec } => {
                self.check_cutting_data(cutter, spec, env)
            }
        }
    }

    /// Applies a record that has passed [`Self::check`].
    pub fn apply(&mut self, record: &ToolingEvent, actor: &ActorId, at_ms: u64) -> Result<()> {
        match record {
            ToolingEvent::CutterDefined {
                cutter,
                digest,
                spec,
            } => {
                self.cutters.insert(
                    cutter.clone(),
                    CutterRecord {
                        digest: digest.clone(),
                        spec: spec.clone(),
                        by: actor.clone(),
                        at_ms,
                    },
                );
            }
            ToolingEvent::HolderDefined {
                holder,
                digest,
                spec,
            } => {
                self.holders.insert(
                    holder.clone(),
                    HolderRecord {
                        digest: digest.clone(),
                        spec: spec.clone(),
                        by: actor.clone(),
                        at_ms,
                    },
                );
            }
            ToolingEvent::Assembled {
                assembly,
                digest,
                spec,
            } => {
                let projection = self.holder(&spec.holder)?.spec.projection_mm.get();
                let gauge = Number::new(spec.stick_out_mm.get() + projection)?;
                self.apply_assembly(assembly, digest, spec, gauge, actor, at_ms);
            }
            ToolingEvent::Measured {
                assembly,
                measurement,
            } => {
                self.assembly_mut(assembly)?.measurements.push(Measurement {
                    input: measurement.clone(),
                    by: actor.clone(),
                    at_ms,
                });
            }
            ToolingEvent::Dismantled { assembly, reason } => {
                self.assembly_mut(assembly)?.dismantled = Some(Closure {
                    reason: reason.clone(),
                    by: actor.clone(),
                    at_ms,
                });
            }
            ToolingEvent::CapacityDeclared {
                machine,
                profile,
                spec,
            } => {
                self.capacities
                    .entry(machine.clone())
                    .or_default()
                    .push(CapacityRecord {
                        spec: spec.clone(),
                        profile: profile.clone(),
                        by: actor.clone(),
                        at_ms,
                    });
            }
            ToolingEvent::Loaded {
                assembly,
                machine,
                station,
            } => {
                self.assembly_mut(assembly)?.loaded = Some(Loading {
                    machine: machine.clone(),
                    station: *station,
                    by: actor.clone(),
                    at_ms,
                });
            }
            ToolingEvent::Unloaded { assembly } => {
                self.assembly_mut(assembly)?.loaded = None;
            }
            ToolingEvent::LifeSet {
                serial,
                minutes,
                count,
                reason,
            } => self.serial_mut(serial)?.life.push(LifeLimit {
                minutes: *minutes,
                count: *count,
                reason: reason.clone(),
                by: actor.clone(),
                at_ms,
            }),
            ToolingEvent::UseRecorded {
                serial,
                minutes,
                count,
                note,
            } => self.serial_mut(serial)?.uses.push(Use {
                minutes: *minutes,
                count: *count,
                note: note.clone(),
                by: actor.clone(),
                at_ms,
            }),
            ToolingEvent::StatusSet {
                serial,
                status,
                reason,
            } => self.serial_mut(serial)?.statuses.push(StatusChange {
                status: *status,
                reason: reason.clone(),
                by: actor.clone(),
                at_ms,
            }),
            ToolingEvent::CuttingDataRecorded { cutter, spec } => self
                .cutting_data
                .entry(cutter.clone())
                .or_default()
                .push(CuttingDataRecord {
                    spec: spec.clone(),
                    by: actor.clone(),
                    at_ms,
                }),
        }
        Ok(())
    }
}
