//! Material force data: the cutting force coefficients of one material
//! (kc1.1, mc, the radial ratio and the edge force) that a job's force,
//! power and torque checks need, declared once in the shop so the first job
//! on a material does not have to be imported to carry them.
//!
//! A record of the shop tenant, declared by `job.declare_material_forces`
//! and never changed: a change is a new id. The hub's form
//! (`job.material_form`) sends every field, unit, limit and word. The job
//! editor offers the records whose material is the chosen stock's material,
//! and writes the record into the job file's `material_cutting` exactly as
//! an imported job carries it, with the material as its `name`. See
//! `docs/22-job-editor.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::editor::{
    choice, fact, numbers_as_floats, source_choices, unknown_section_keys, word, Action, Choice,
    Fact, Field, Reader, Section,
};
use super::stock::StockRecord;
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, MaterialForcesId, StockId, TenantId};
use crate::research::Number;
use crate::result::ToolResult;
use crate::state::{TenantState, MAX_STATEMENT_LEN};

/// The `format` word of a force data draft.
pub const FORCES_DRAFT_FORMAT: &str = "lightspeed-material-forces-draft-1";
/// The largest force data draft `lsh` reads.
pub const MAX_FORCES_DRAFT_BYTES: usize = 64 * 1024;
/// The refusal when a draft that is not ready is declared.
pub const NOT_READY: &str = "The force data is not ready to declare, so nothing was declared.";
/// What to do about it.
pub const NOT_READY_HINT: &str =
    "Fix each problem shown against its field, then declare the force data again.";
/// The words of the Library tab's force data panel with no record.
pub const NO_FORCES_TEXT: &str = "No material force data is declared. A job's force, power and torque checks need the force data of its stock's material.";

// The hub's ranges, checked on write only: they catch typing mistakes, and
// are not facts about any material.
const MAX_KC: f64 = 10_000.0;
const MAX_RATIO: f64 = 10.0;
const MAX_EDGE: f64 = 1000.0;

/// Where force data came from, as a job file's `material_cutting.source` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForceSource {
    MakerData,
    MeasuredTrial,
    Inferred,
}

impl ForceSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MakerData => "maker_data",
            Self::MeasuredTrial => "measured_trial",
            Self::Inferred => "inferred",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Self::MakerData, Self::MeasuredTrial, Self::Inferred]
            .into_iter()
            .find(|source| source.as_str() == text)
    }
}

/// A material's cutting force coefficients.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialForcesSpec {
    /// The material, as the shop's stock records name it. The release gate
    /// compares it with the stock record's material as text.
    pub material: String,
    pub source: ForceSource,
    /// Where the numbers come from, in words.
    pub reference: String,
    pub kc1_1_n_mm2: Number,
    pub kienzle_mc: Number,
    pub radial_to_tangential_ratio: Number,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_force_n_per_mm: Option<Number>,
}

impl MaterialForcesSpec {
    /// The job file's `material_cutting`, as an imported job carries it.
    pub fn job_value(&self) -> Value {
        let mut value = json!({
            "name": self.material,
            "source": self.source.as_str(),
            "kc1_1_n_mm2": self.kc1_1_n_mm2.get(),
            "kienzle_mc": self.kienzle_mc.get(),
            "radial_to_tangential_ratio": self.radial_to_tangential_ratio.get(),
        });
        if let (Some(edge), Value::Object(object)) = (self.edge_force_n_per_mm, &mut value) {
            object.insert("edge_force_n_per_mm".to_owned(), json!(edge.get()));
        }
        value
    }

    /// The job value with every number read as a float.
    pub fn meaning(&self) -> Value {
        numbers_as_floats(&self.job_value())
    }
}

/// Declared force data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialForcesRecord {
    pub digest: Digest,
    pub spec: MaterialForcesSpec,
    pub by: ActorId,
    pub at_ms: u64,
}

/// One problem of force data, against a field of the form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForcesProblem {
    pub field: &'static str,
    pub text: String,
}

fn problem(field: &'static str, text: impl Into<String>) -> ForcesProblem {
    ForcesProblem {
        field,
        text: text.into(),
    }
}

/// The first problem as the refusal of a declare.
pub fn refusal(problems: Vec<ForcesProblem>) -> Result<()> {
    match problems.into_iter().next() {
        Some(found) => Err(Error::invalid("material force data", found.text)),
        None => Ok(()),
    }
}

/// The rules compile holds `material_cutting` to, and what a record must
/// say. Checked on write and on replay. A test holds them to
/// `JobManifest::compile`.
pub fn structural(spec: &MaterialForcesSpec) -> Vec<ForcesProblem> {
    let mut out = Vec::new();
    if spec.material.trim().is_empty() {
        out.push(problem("material", "Choose the material."));
    } else if spec.material.len() > crate::state::MAX_FIELD_LEN {
        out.push(problem(
            "material",
            format!(
                "The material is longer than {} characters.",
                crate::state::MAX_FIELD_LEN
            ),
        ));
    }
    if spec.reference.trim().is_empty() {
        out.push(problem("reference", "Say where the numbers come from."));
    } else if spec.reference.len() > MAX_STATEMENT_LEN {
        out.push(problem(
            "reference",
            format!("Where the numbers come from is longer than {MAX_STATEMENT_LEN} characters."),
        ));
    }
    if spec.kc1_1_n_mm2.get() <= 0.0 {
        out.push(problem("kc1_1_n_mm2", "kc1.1 must be more than 0."));
    }
    let mc = spec.kienzle_mc.get();
    if !(0.0..1.0).contains(&mc) {
        out.push(problem(
            "kienzle_mc",
            format!("mc reads {}; it must be from 0 to less than 1.", word(mc)),
        ));
    }
    if spec.radial_to_tangential_ratio.get() < 0.0 {
        out.push(problem(
            "radial_to_tangential_ratio",
            "The radial ratio cannot be below 0.",
        ));
    }
    if spec.edge_force_n_per_mm.is_some_and(|e| e.get() < 0.0) {
        out.push(problem(
            "edge_force_n_per_mm",
            "The edge force cannot be below 0.",
        ));
    }
    out
}

/// The hub's ranges, on write only.
pub fn ranges(spec: &MaterialForcesSpec) -> Vec<ForcesProblem> {
    let mut out = Vec::new();
    if spec.kc1_1_n_mm2.get() > MAX_KC {
        out.push(problem(
            "kc1_1_n_mm2",
            format!("kc1.1 must be at most {} N/mm².", word(MAX_KC)),
        ));
    }
    if spec.radial_to_tangential_ratio.get() > MAX_RATIO {
        out.push(problem(
            "radial_to_tangential_ratio",
            format!("The radial ratio must be at most {}.", word(MAX_RATIO)),
        ));
    }
    if spec.edge_force_n_per_mm.is_some_and(|e| e.get() > MAX_EDGE) {
        out.push(problem(
            "edge_force_n_per_mm",
            format!("The edge force must be at most {} N/mm.", word(MAX_EDGE)),
        ));
    }
    out
}

/// The materials of the shop's stock records, each once, in order.
pub fn stock_materials(stock: &BTreeMap<StockId, StockRecord>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for record in stock.values() {
        if !out.contains(&record.spec.material) {
            out.push(record.spec.material.clone());
        }
    }
    out
}

/// Force data must be for a material a stock record names: the gate
/// compares the two as text. Checked on write and on replay.
pub fn stock_problem(
    stock: &BTreeMap<StockId, StockRecord>,
    spec: &MaterialForcesSpec,
) -> Option<ForcesProblem> {
    if spec.material.trim().is_empty()
        || stock
            .values()
            .any(|record| record.spec.material == spec.material)
    {
        return None;
    }
    Some(problem(
        "material",
        format!(
            "No stock record of the shop is {}. Declare a stock record of the material first, with Declare stock… under this field.",
            spec.material
        ),
    ))
}

/// Every check a declare runs, in order: the structural rules, the hub's
/// ranges, then the stock check. The form and `job.declare_material_forces`
/// both read them from here.
pub fn write_checks(
    spec: &MaterialForcesSpec,
    stock: &BTreeMap<StockId, StockRecord>,
) -> Vec<ForcesProblem> {
    let mut problems = structural(spec);
    problems.extend(ranges(spec));
    problems.extend(stock_problem(stock, spec));
    problems
}

/// Checks a declaration against the shop's records and the replay-safe
/// rules, as `JobState::check` does on write and on replay.
pub fn check_record(
    forces: &BTreeMap<MaterialForcesId, MaterialForcesRecord>,
    stock: &BTreeMap<StockId, StockRecord>,
    id: &MaterialForcesId,
    digest: &Digest,
    spec: &MaterialForcesSpec,
) -> Result<()> {
    if forces.contains_key(id) {
        return Err(Error::invalid(
            "force data id",
            format!("force data {id} is already declared; changed force data needs a new id"),
        ));
    }
    if &canonical::digest(spec)? != digest {
        return Err(Error::invalid(
            "material force data",
            "its digest is not the hash of its specification",
        ));
    }
    refusal(structural(spec))?;
    refusal(stock_problem(stock, spec).into_iter().collect())
}

// ---------------------------------------------------------------------------
// The form

/// What a person typed and chose in the force data form, as text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForcesDraft {
    pub format: String,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
}

impl ForcesDraft {
    pub fn empty() -> Self {
        Self {
            format: FORCES_DRAFT_FORMAT.to_owned(),
            ..Self::default()
        }
    }
}

/// What the form reads besides the draft.
pub struct ForcesEnv<'a> {
    pub tenant: &'a TenantId,
    pub shop_tenant: Option<&'a TenantId>,
    /// The shop's state, when a shop is set.
    pub shop: Option<&'a TenantState>,
}

const LABEL_ID: &str = "Force data id";
const LABEL_MATERIAL: &str = "Material";
const LABEL_SOURCE: &str = "Source of the numbers";
const LABEL_REFERENCE: &str = "Reference";
const LABEL_KC: &str = "kc1.1";
const LABEL_MC: &str = "mc";
const LABEL_RATIO: &str = "Radial ratio";
const LABEL_EDGE: &str = "Edge force";

fn number_of(reader: &mut Reader, key: &str, value: f64) -> Option<Number> {
    match Number::new(value) {
        Ok(number) => Some(number),
        Err(error) => {
            reader.problem(Some(key), format!("This number cannot be used: {error}."));
            None
        }
    }
}

/// The form's answer for a force data draft: the form, every problem
/// against its field, and, when nothing is wrong, the arguments of
/// `job.declare_material_forces`.
pub fn answer(env: &ForcesEnv, draft: &ForcesDraft) -> Result<ToolResult> {
    if draft.format != FORCES_DRAFT_FORMAT {
        return Err(Error::invalid(
            "force data draft",
            format!(
                "its format is {:?}, and only {FORCES_DRAFT_FORMAT} is read",
                draft.format
            ),
        ));
    }
    let empty_forces = BTreeMap::new();
    let empty_stock = BTreeMap::new();
    let forces = env
        .shop
        .map_or(&empty_forces, |shop| &shop.jobs.material_forces);
    let stock = env.shop.map_or(&empty_stock, |shop| &shop.jobs.stock);
    let mut findings = Vec::new();
    let mut section = Section::new("forces", "Material force data");
    section.note = Some("The cutting force coefficients of one material, for the force, power and torque checks of a job's operations. Declared once and never changed: a change is a new id.".to_owned());
    let mut reader = Reader::new(&draft.values, "forces", None, &mut findings);
    match env.shop_tenant {
        None => reader.problem(
            None,
            "No shop is set, so force data cannot be declared. Set the shop tenant in the app's Settings.".to_owned(),
        ),
        Some(shop) if shop != env.tenant => reader.problem(
            None,
            format!(
                "Force data is declared in the shop tenant, {shop}, not in {}.",
                env.tenant
            ),
        ),
        Some(_) => {}
    }
    let id =
        reader
            .text("forces", LABEL_ID)
            .and_then(|text| match MaterialForcesId::parse(&text) {
                Ok(id) if forces.contains_key(&id) => {
                    reader.problem(
                        Some("forces"),
                        format!(
                        "Force data {id} is already declared; changed force data needs a new id."
                    ),
                    );
                    None
                }
                Ok(id) => Some(id),
                Err(_) => {
                    reader.problem(
                        Some("forces"),
                        "The force data id must be 1 to 64 characters from a-z, 0-9, '-' and '_'."
                            .to_owned(),
                    );
                    None
                }
            });
    let material_choices: Vec<Choice> = stock_materials(stock)
        .into_iter()
        .map(|material| {
            let ids: Vec<&str> = stock
                .iter()
                .filter(|(_, record)| record.spec.material == material)
                .map(|(id, _)| id.as_str())
                .collect();
            let detail = format!("Stock {}", ids.join(", "));
            choice(material.clone(), material, Some(detail))
        })
        .collect();
    let material = reader.choice_or(
        "material",
        LABEL_MATERIAL,
        &material_choices,
        "No stock record is declared in the shop. Declare a stock record of the material first, with Declare stock… under this field.",
    );
    let sources = source_choices();
    let source = reader
        .choice("source", LABEL_SOURCE, &sources)
        .and_then(|text| ForceSource::parse(&text));
    let reference = reader.text("reference", LABEL_REFERENCE);
    let kc = reader.number("kc1_1_n_mm2", LABEL_KC);
    let mc = reader.number("kienzle_mc", LABEL_MC);
    let ratio = reader.number("radial_to_tangential_ratio", LABEL_RATIO);
    let edge = reader.optional_number("edge_force_n_per_mm", LABEL_EDGE);
    let kc = kc.and_then(|v| number_of(&mut reader, "kc1_1_n_mm2", v));
    let mc = mc.and_then(|v| number_of(&mut reader, "kienzle_mc", v));
    let ratio = ratio.and_then(|v| number_of(&mut reader, "radial_to_tangential_ratio", v));
    let edge = match edge {
        Some(Some(v)) => number_of(&mut reader, "edge_force_n_per_mm", v).map(Some),
        Some(None) => Some(None),
        None => None,
    };
    let mut built = None;
    if let (
        Some(material),
        Some(source),
        Some(reference),
        Some(kc),
        Some(mc),
        Some(ratio),
        Some(edge),
    ) = (material, source, reference, kc, mc, ratio, edge)
    {
        let spec = MaterialForcesSpec {
            material,
            source,
            reference,
            kc1_1_n_mm2: kc,
            kienzle_mc: mc,
            radial_to_tangential_ratio: ratio,
            edge_force_n_per_mm: edge,
        };
        for found in write_checks(&spec, stock) {
            reader.problem(Some(found.field), found.text);
        }
        built = Some(spec);
    }
    section.fields = vec![
        Field::text("forces", LABEL_ID).help("a to z, 0 to 9, - and _, up to 64 characters"),
        Field::choice("material", LABEL_MATERIAL, material_choices)
            .help("The materials of the shop's stock records. The release gate compares this name with the stock record's material, as text.")
            .action(Action::new("declare_stock", "Declare stock…", None)),
        Field::choice("source", LABEL_SOURCE, sources),
        Field::text("reference", LABEL_REFERENCE)
            .help("Where the numbers come from, in words: a maker's table, a trial, a calculation."),
        Field::number("kc1_1_n_mm2", LABEL_KC, "N/mm²")
            .row("Kienzle")
            .help(format!("The specific cutting force at a chip 1 mm thick and 1 mm wide. More than 0, at most {} N/mm².", word(MAX_KC))),
        Field::number("kienzle_mc", LABEL_MC, "")
            .row("Kienzle")
            .help("How the specific force falls as the chip thickens. From 0 to less than 1."),
        Field::number("radial_to_tangential_ratio", LABEL_RATIO, "")
            .help(format!("The radial force as a share of the tangential force. From 0 to {}.", word(MAX_RATIO))),
        Field::number("edge_force_n_per_mm", LABEL_EDGE, "N/mm")
            .optional()
            .help(format!("The rubbing force per mm of edge in contact. From 0 to {} N/mm. Leave blank for none.", word(MAX_EDGE))),
    ];
    let sections = vec![section];
    unknown_section_keys(&draft.values, &sections, &mut findings);
    let declare = match (&id, &built) {
        (Some(id), Some(spec)) if findings.is_empty() => Some(json!({"forces": id, "spec": spec})),
        _ => None,
    };
    let ready = declare.is_some();
    let ready_text = if ready {
        format!(
            "Ready to declare. The job editor offers it for stock of {} once it is declared.",
            built.as_ref().map_or("", |s| s.material.as_str())
        )
    } else if findings.len() == 1 {
        "1 problem to fix before the force data can be declared.".to_owned()
    } else {
        format!(
            "{} problems to fix before the force data can be declared.",
            findings.len()
        )
    };
    let record_title = match &id {
        Some(id) => format!("Declare force data {id}"),
        None => "Declare the force data".to_owned(),
    };
    let summary = match &id {
        Some(id) => format!("Force data {id}: {ready_text}"),
        None => format!("New material force data: {ready_text}"),
    };
    let words = json!({
        "title": "Declare material force data",
        "optional": "optional",
        "choose": "Choose…",
        "waiting": "Waiting for the hub to read this item.",
        "checking": "Asking the hub about the force data as it is now…",
    });
    Ok(ToolResult::success(summary)
        .meta("words", words)
        .meta("draft", serde_json::to_value(draft)?)
        .meta("sections", serde_json::to_value(&sections)?)
        .meta("findings", serde_json::to_value(&findings)?)
        .meta("notes", Vec::<String>::new())
        .meta("ready", ready)
        .meta("ready_text", ready_text)
        .meta("record_title", record_title)
        .meta("declare", declare))
}

// ---------------------------------------------------------------------------
// Reads

/// The record's title: its id, material and numbers.
pub fn title(id: &MaterialForcesId, spec: &MaterialForcesSpec) -> String {
    format!("{id}: {}", numbers_text(spec))
}

/// The material and its numbers in words.
pub fn numbers_text(spec: &MaterialForcesSpec) -> String {
    let mut out = format!(
        "{}: kc1.1 {} N/mm², mc {}, radial ratio {}",
        spec.material,
        word(spec.kc1_1_n_mm2.get()),
        word(spec.kienzle_mc.get()),
        word(spec.radial_to_tangential_ratio.get())
    );
    if let Some(edge) = spec.edge_force_n_per_mm {
        out.push_str(&format!(", edge force {} N/mm", word(edge.get())));
    }
    out
}

fn source_title(source: ForceSource) -> String {
    source_choices()
        .into_iter()
        .find(|c| c.value() == source.as_str())
        .map(|c| c.title().to_owned())
        .unwrap_or_default()
}

/// The facts a person reads about a record.
pub(super) fn facts(spec: &MaterialForcesSpec) -> Vec<Fact> {
    vec![
        fact("Material", spec.material.clone()),
        fact("Source", source_title(spec.source)),
        fact("Reference", spec.reference.clone()),
        fact(
            "Kienzle",
            format!(
                "kc1.1 {} N/mm², mc {}",
                word(spec.kc1_1_n_mm2.get()),
                word(spec.kienzle_mc.get())
            ),
        ),
        fact("Radial ratio", word(spec.radial_to_tangential_ratio.get())),
        fact(
            "Edge force",
            match spec.edge_force_n_per_mm {
                Some(edge) => format!("{} N/mm", word(edge.get())),
                None => "None".to_owned(),
            },
        ),
    ]
}

impl MaterialForcesRecord {
    /// The record as `job.shop_records` lists it.
    pub fn view(&self, id: &MaterialForcesId) -> Result<Value> {
        Ok(json!({
            "forces": id,
            "digest": self.digest,
            "material": self.spec.material,
            "title": title(id, &self.spec),
            "facts": serde_json::to_value(facts(&self.spec))?,
            "by": self.by,
            "at_ms": self.at_ms,
        }))
    }
}
