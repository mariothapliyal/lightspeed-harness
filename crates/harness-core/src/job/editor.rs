//! The job editor's hub side. A person fills in a draft in the Mac app; the
//! hub describes the form for it (sections, fields, choices, units and
//! wording), reads every value, says what is wrong against the field it is
//! wrong in, and composes the job file. Recording sends exactly those bytes
//! through `job.import`, so there is one way in. See
//! `docs/22-job-editor.md`.
//!
//! The machine profile, spindle limits, controller and spindle nose are
//! never typed: the hub offers the machine setups of job versions already
//! imported for the chosen shop machine.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use harness_kinematics::{ProfilePoint, ToolSegment};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::reads::quantity_text;
use super::records::{JobVersion, VersionIndex};
use super::{check_import, sections_order_unsaid, CamEngine, JobFile, GRID_CAP, JOB_FILE_FORMAT};
use super::{MAX_JOB_FILE_BYTES, MAX_LIBRARY_TOOLS};
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{
    CutterId, Digest, JobId, MaterialForcesId, PartId, SetupId, TenantId, ToolAssemblyId,
};
use crate::result::ToolResult;
use crate::shop::MachineProfile;
use crate::state::TenantState;
use crate::tooling::engine::runs_to_a_point;

use super::setup;
use super::stock::StockShape;

/// The `format` word of a job editor draft.
pub const DRAFT_FORMAT: &str = "lightspeed-job-draft-1";
/// The most fixtures a draft may hold.
pub const MAX_DRAFT_FIXTURES: usize = 32;
/// The most operations a draft may hold.
pub const MAX_DRAFT_OPERATIONS: usize = 64;
/// The most rows (holes or structural sections) one draft item may hold.
pub const MAX_DRAFT_ROWS: usize = 2000;
/// The largest draft file `lsh` reads. A draft holds every value as text, so
/// it is larger than the job file it makes; this leaves room for a draft at
/// every limit above, and the job file it composes is held to
/// `MAX_JOB_FILE_BYTES` as a problem on the draft.
pub const MAX_DRAFT_BYTES: usize = 8 * 1024 * 1024;
/// A toggle's value in a draft when on.
pub const TOGGLE_ON: &str = "true";
/// A toggle's value in a draft when off.
pub const TOGGLE_OFF: &str = "false";
const REFINE_LABEL: &str = "Refine the grid near the finished part";
const LEFTOVER_LABEL: &str = "Report stock left outside the outer box";
const CONTACT_LABEL: &str = "The stock may touch it";
/// The refusal when a draft that is not ready is recorded.
pub const NOT_READY: &str = "The draft is not ready to record, so nothing was recorded.";
/// What to do about it.
pub const NOT_READY_HINT: &str =
    "Fix each problem shown against its field, then record the job again.";

/// What a person typed and chose, as text. The hub reads every value; the
/// app checks nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub format: String,
    /// The stored version a "New version" draft was filled from. The hub
    /// reads it again on every answer to say what the new version leaves
    /// out; it changes nothing in the job file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<DraftSource>,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    #[serde(default)]
    pub fixtures: Vec<DraftItem>,
    #[serde(default)]
    pub tools: Vec<DraftItem>,
    #[serde(default)]
    pub operations: Vec<DraftItem>,
}

/// A stored job version, named by its job and version digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftSource {
    pub job: JobId,
    pub version: Digest,
}

/// One fixture, tool or operation of a draft. `rows` are a tool's structural
/// sections or a drill operation's holes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftItem {
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Vec<String>>,
}

/// The values a new job starts with: the ones almost every job types the
/// same. The work offset at the origin with its X and Z directions along
/// the machine's, and the stock's lower corner at the origin. Nothing that
/// depends on the part, the stock or the machine is filled.
pub const NEW_JOB_VALUES: [(&str, &str); 12] = [
    ("origin_x", "0"),
    ("origin_y", "0"),
    ("origin_z", "0"),
    ("x_axis_x", "1"),
    ("x_axis_y", "0"),
    ("x_axis_z", "0"),
    ("z_axis_x", "0"),
    ("z_axis_y", "0"),
    ("z_axis_z", "1"),
    ("corner_x", "0"),
    ("corner_y", "0"),
    ("corner_z", "0"),
];

impl Draft {
    /// An empty draft: nothing typed.
    pub fn empty() -> Self {
        Self {
            format: DRAFT_FORMAT.to_owned(),
            ..Self::default()
        }
    }

    /// The draft a new job starts from: empty but for [`NEW_JOB_VALUES`].
    /// A new version starts from its stored version instead, never this.
    pub fn new_job() -> Self {
        let mut draft = Self::empty();
        draft.values = NEW_JOB_VALUES
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        draft
    }
}

/// Where a compile problem sits in the manifest, as the checker found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProblemPlace {
    Job,
    Setup,
    WorkOffset,
    Home,
    Stock,
    Subdivisions,
    Material,
    Fixture(String),
    Tool(String),
    Operations,
    /// An operation by its id, and the manifest field the problem names, if any.
    Operation {
        id: String,
        field: Option<String>,
    },
}

/// The first problem compile finds in a resolved manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestProblem {
    pub text: String,
    pub place: ProblemPlace,
}

/// What the manifest check found: its first problem, and whether it planned
/// the toolpaths (it does not for a job too large to plan quickly).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestChecked {
    pub problem: Option<ManifestProblem>,
    pub planned: bool,
}

/// Compiles a resolved manifest as a run's first stage does and, when it is
/// small enough, plans it as the second does, and gives its first problem.
/// `lsh` gives the hub one; it records nothing.
pub trait ManifestCheck: Send + Sync {
    fn check(&self, resolved: &[u8]) -> Result<ManifestChecked>;
}

/// A job version already imported, read by the hub for the setups and
/// cutting data it offers and for "New version".
#[derive(Clone, Debug)]
pub struct StoredVersion {
    pub job: JobId,
    /// 1 for the first version of its job.
    pub number: usize,
    pub version: Digest,
    pub file: JobFile,
    /// The whole job file as JSON.
    pub whole: Value,
    pub manifest: Value,
}

impl StoredVersion {
    pub fn read(job: JobId, number: usize, version: Digest, bytes: &[u8]) -> Result<Self> {
        if bytes.len() > super::MAX_JOB_FILE_BYTES {
            return Err(Error::invalid(
                "job file",
                format!(
                    "it is {} bytes, more than the {} byte limit",
                    bytes.len(),
                    super::MAX_JOB_FILE_BYTES
                ),
            ));
        }
        let whole: Value = serde_json::from_slice(bytes)
            .map_err(|error| Error::invalid("job file", format!("it is not JSON: {error}")))?;
        let file = JobFile::from_value(whole.clone(), Some(bytes))?;
        // The manifest JobFile::parse read: the wrapper's, or the whole file
        // when it is a bare manifest.
        let manifest = match whole.get("format") {
            Some(_) => whole.get("manifest").cloned().unwrap_or(Value::Null),
            None => whole.clone(),
        };
        Ok(Self {
            job,
            number,
            version,
            file,
            whole,
            manifest,
        })
    }

    /// The digests the import records, so that later answers need not open
    /// the file to compare it.
    pub fn index(&self) -> Result<VersionIndex> {
        Ok(VersionIndex {
            meaning: meaning(&self.whole)?,
            setup: setup_of(self)?.map(|(_, digest, _)| digest),
            forces: forces_of(self)?.map(|(digest, _)| digest),
        })
    }
}

/// One job version as the log has it, before its file is opened.
struct Entry<'a> {
    job: &'a JobId,
    number: usize,
    record: &'a JobVersion,
}

/// Reads one stored job version: its job, its number and its file's digest.
pub type OpenVersion<'a> = dyn Fn(&JobId, usize, &Digest) -> Result<Arc<StoredVersion>> + 'a;

/// The tenant's job versions. Each stored file is opened only when an answer
/// needs what only the file holds, so an answer does not slow down with
/// every version ever imported, and a damaged old file stops no draft.
pub struct Versions<'a> {
    state: &'a TenantState,
    open: &'a OpenVersion<'a>,
    /// Why each file that an answer needed could not be read.
    unreadable: RefCell<BTreeMap<VersionRef, String>>,
}

impl<'a> Versions<'a> {
    pub fn new(state: &'a TenantState, open: &'a OpenVersion<'a>) -> Self {
        Self {
            state,
            open,
            unreadable: RefCell::default(),
        }
    }

    /// Every version, by job and oldest first. A job file imported again is
    /// listed once, at its last place.
    fn entries(&self) -> Vec<Entry<'a>> {
        let mut out = Vec::new();
        for (job, record) in &self.state.jobs.jobs {
            let last: BTreeMap<&Digest, usize> = record
                .versions
                .iter()
                .enumerate()
                .map(|(at, version)| (&version.version, at))
                .collect();
            for (at, version) in record.versions.iter().enumerate() {
                if last.get(&version.version) == Some(&at) {
                    out.push(Entry {
                        job,
                        number: at + 1,
                        record: version,
                    });
                }
            }
        }
        out
    }

    /// The version's file, or none when it cannot be read, which the answer
    /// then says in a note.
    fn read(&self, entry: &Entry) -> Option<Arc<StoredVersion>> {
        match (self.open)(entry.job, entry.number, &entry.record.version) {
            Ok(found) => Some(found),
            Err(error) => {
                self.unreadable
                    .borrow_mut()
                    .insert((entry.job.clone(), entry.number), error.to_string());
                None
            }
        }
    }

    /// The place of the version of `job` whose file is `version`.
    fn find(&self, job: &JobId, version: &Digest) -> Result<VersionRef> {
        self.state
            .jobs
            .jobs
            .get(job)
            .and_then(|record| record.number(version))
            .map(|number| (job.clone(), number))
            .ok_or_else(|| Error::not_found("job version", version))
    }

    /// The version of `job` whose file is `version`, to fill a draft from.
    pub fn named(&self, job: &JobId, version: &Digest) -> Result<Arc<StoredVersion>> {
        let (_, number) = self.find(job, version)?;
        (self.open)(job, number, version).map_err(|error| {
            Error::invalid(
                "job version",
                format!("version {number} of job {job} cannot be read: {error}"),
            )
        })
    }

    /// A version by its place, or none when it cannot be read.
    fn at(&self, (job, number): &VersionRef) -> Option<Arc<StoredVersion>> {
        let record = self.state.jobs.jobs.get(job)?;
        let version = record.versions.get(number.checked_sub(1)?)?;
        self.read(&Entry {
            job,
            number: *number,
            record: version,
        })
    }

    /// The number of `job`'s latest version, when a file of digest
    /// `meaning` means the same as it.
    fn same_as_latest(&self, job: &JobId, meaning_of_draft: &Digest) -> Result<Option<usize>> {
        let Some(record) = self.state.jobs.jobs.get(job) else {
            return Ok(None);
        };
        let number = record.versions.len();
        let Some(latest) = record.latest() else {
            return Ok(None);
        };
        let meaning = match &latest.index {
            Some(index) => index.meaning.clone(),
            None => match self.at(&(job.clone(), number)) {
                Some(stored) => meaning(&stored.whole)?,
                None => return Ok(None),
            },
        };
        Ok((&meaning == meaning_of_draft).then_some(number))
    }

    /// A note for each file an answer needed and could not read.
    fn notes(&self) -> Vec<String> {
        self.unreadable
            .borrow()
            .iter()
            .map(|((job, number), why)| {
                format!("Version {number} of job {job} cannot be read, so a machine setup or force data that only it carries is not offered: {why}.")
            })
            .collect()
    }
}

/// What the editor reads besides the draft.
pub struct EditorEnv<'a> {
    pub tenant: &'a TenantId,
    pub state: &'a TenantState,
    /// The shop's records, when a shop is set.
    pub shop: Option<&'a TenantState>,
    /// The shop's declared machines, by name.
    pub machines: Vec<MachineProfile>,
    /// Every job version of the tenant, oldest job first.
    pub versions: &'a Versions<'a>,
    pub cam: &'a dyn CamEngine,
    pub check: Option<&'a dyn ManifestCheck>,
    /// Reads a stored artifact of this tenant: the geometry inspection's
    /// report, for the part size the gate checks.
    pub artifact: &'a dyn Fn(&Digest) -> Result<Vec<u8>>,
}

/// One problem, placed against a section, an item of a list section and a field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub section: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub text: String,
}

impl Finding {
    /// A problem of a whole section, against no item and no field.
    pub(super) fn general(section: &'static str, text: impl Into<String>) -> Self {
        Self::on(section, None, None, text)
    }

    pub(super) fn on(
        section: &'static str,
        item: Option<usize>,
        field: Option<&str>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            section,
            item,
            field: field.map(str::to_owned),
            text: text.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Fields the hub describes

#[derive(Clone, Debug, Serialize)]
pub(super) struct Choice {
    value: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

impl Choice {
    pub(super) fn value(&self) -> &str {
        &self.value
    }

    pub(super) fn title(&self) -> &str {
        &self.title
    }
}

pub(super) fn choice(
    value: impl Into<String>,
    title: impl Into<String>,
    detail: Option<String>,
) -> Choice {
    Choice {
        value: value.into(),
        title: title.into(),
        detail,
    }
}

/// A value the hub reads for a field left blank, and where it comes from.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Fill {
    value: String,
    from: String,
    /// On a choice field, the words for the empty choice while the field is
    /// blank, so a pop-up shows the choice the hub reads without listing it
    /// twice under one title.
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    /// When the person typed another number: what they typed against the fill.
    #[serde(skip_serializing_if = "Option::is_none")]
    typed_over: Option<String>,
    /// The words of the button that clears the typed text, so the fill is read.
    #[serde(rename = "use", skip_serializing_if = "Option::is_none")]
    use_text: Option<String>,
}

/// A sheet the app opens on top of the form from a field, as the hub names
/// it, with the hub's words for its button, and the values the sheet opens
/// with.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Action {
    kind: &'static str,
    title: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cutter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    material: Option<String>,
}

impl Action {
    pub(super) fn new(kind: &'static str, title: &'static str, machine: Option<String>) -> Self {
        Self {
            kind,
            title,
            machine,
            cutter: None,
            material: None,
        }
    }

    fn cutter(mut self, cutter: Option<String>) -> Self {
        self.cutter = cutter;
        self
    }

    fn material(mut self, material: Option<String>) -> Self {
        self.material = material;
        self
    }
}

/// What the app writes into an item's draft values when the person types
/// into, or clears, one of the fields named in `keys`: under that field's
/// stamp key, the item's value of `from` as it is in the draft at that
/// moment, or `none` when that value is blank. The app copies; it decides
/// nothing.
#[derive(Clone, Debug, Serialize)]
struct Stamp {
    from: &'static str,
    none: &'static str,
    /// Each stamped field, by key, and the key its stamp is written under.
    keys: BTreeMap<&'static str, String>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Field {
    key: String,
    label: String,
    /// text, number, integer, choice or toggle.
    kind: &'static str,
    required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    row: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unit: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    choices: Option<Vec<Choice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    help: Option<String>,
    /// A toggle's values when on and off, as the draft holds them.
    #[serde(skip_serializing_if = "Option::is_none")]
    on: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    off: Option<&'static str>,
    /// The value the hub reads while the draft's value is blank.
    #[serde(skip_serializing_if = "Option::is_none")]
    fill: Option<Fill>,
    /// Facts the app shows beside the field, as label and value.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    facts: Vec<Fact>,
    /// A sheet the app may open on top of the form from this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<Action>,
}

impl Field {
    fn new(key: &str, label: &str, kind: &'static str) -> Self {
        Self {
            key: key.to_owned(),
            label: label.to_owned(),
            kind,
            required: true,
            row: None,
            unit: None,
            choices: None,
            help: None,
            on: None,
            off: None,
            fill: None,
            facts: Vec::new(),
            action: None,
        }
    }

    pub(super) fn text(key: &str, label: &str) -> Self {
        Self::new(key, label, "text")
    }

    pub(super) fn number(key: &str, label: &str, unit: &'static str) -> Self {
        let mut field = Self::new(key, label, "number");
        if !unit.is_empty() {
            field.unit = Some(unit);
        }
        field
    }

    pub(super) fn integer(key: &str, label: &str) -> Self {
        Self::new(key, label, "integer")
    }

    pub(super) fn choice(key: &str, label: &str, choices: Vec<Choice>) -> Self {
        let mut field = Self::new(key, label, "choice");
        field.choices = Some(choices);
        field
    }

    fn toggle(key: &str, label: &str) -> Self {
        let mut field = Self::new(key, label, "toggle");
        field.required = false;
        field.on = Some(TOGGLE_ON);
        field.off = Some(TOGGLE_OFF);
        field
    }

    pub(super) fn row(mut self, row: &str) -> Self {
        self.row = Some(row.to_owned());
        self
    }

    pub(super) fn optional(mut self) -> Self {
        self.required = false;
        self
    }

    pub(super) fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// The value the hub reads while the field is blank, and where it comes from.
    pub(super) fn fill(mut self, value: impl Into<String>, from: impl Into<String>) -> Self {
        let value = value.into();
        let title = self
            .choices
            .iter()
            .flatten()
            .find(|choice| choice.value == value)
            .map(|choice| format!("Filled: {}", choice.title));
        self.fill = Some(Fill {
            value,
            from: from.into(),
            title,
            typed_over: None,
            use_text: None,
        });
        self
    }

    /// Not a value the hub fills in: what holds while nothing is said. `words`
    /// stand for the empty choice.
    fn unsaid(self, value: &str, words: &str, from: &str) -> Self {
        let mut field = self.fill(value, from);
        if let Some(fill) = &mut field.fill {
            fill.title = Some(words.to_owned());
        }
        field
    }

    /// The note on a filled field the person typed another number into.
    fn typed_over(mut self, typed_over: String, use_text: String) -> Self {
        if let Some(fill) = &mut self.fill {
            fill.typed_over = Some(typed_over);
            fill.use_text = Some(use_text);
        }
        self
    }

    pub(super) fn facts(mut self, facts: Vec<Fact>) -> Self {
        self.facts = facts;
        self
    }

    pub(super) fn action(mut self, action: Action) -> Self {
        self.action = Some(action);
        self
    }
}

/// The axes of a point, in order; a point of N axes takes the first N.
const AXES: [&str; 3] = ["x", "y", "z"];

/// One number field per axis on one row, keyed `{prefix}_x` and so on and
/// labelled X, Y and Z.
fn axes(prefix: &str, row: &str, unit: &'static str, count: usize) -> Vec<Field> {
    AXES.iter()
        .take(count)
        .map(|axis| Field::number(&format!("{prefix}_{axis}"), &axis.to_uppercase(), unit).row(row))
        .collect()
}

/// Three fields X, Y and Z on one row.
fn xyz(prefix: &str, row: &str, unit: &'static str) -> Vec<Field> {
    axes(prefix, row, unit, 3)
}

/// Two fields X and Y on one row.
fn xy(prefix: &str, row: &str) -> Vec<Field> {
    axes(prefix, row, "mm", 2)
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Column {
    pub(super) key: &'static str,
    pub(super) label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) unit: Option<&'static str>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Rows {
    pub(super) key: &'static str,
    pub(super) title: &'static str,
    pub(super) add_title: &'static str,
    pub(super) columns: Vec<Column>,
    pub(super) max: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) help: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Fact {
    label: String,
    value: String,
}

pub(super) fn fact(label: impl Into<String>, value: impl Into<String>) -> Fact {
    Fact {
        label: label.into(),
        value: value.into(),
    }
}

#[derive(Clone, Debug, Serialize)]
struct Item {
    title: String,
    fields: Vec<Field>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rows: Option<Rows>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stamp: Option<Stamp>,
}

#[derive(Clone, Debug, Serialize)]
struct ListForm {
    add_title: &'static str,
    remove_title: &'static str,
    max: usize,
    empty: &'static str,
    items: Vec<Item>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Section {
    key: &'static str,
    title: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) note: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) facts: Vec<Fact>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) fields: Vec<Field>,
    #[serde(skip_serializing_if = "Option::is_none")]
    list: Option<ListForm>,
    /// Rows of the section itself, not of an item, such as a setup's spindle
    /// nose outline. The draft holds them under the rows' key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) rows: Option<Rows>,
}

impl Section {
    pub(super) fn new(key: &'static str, title: &'static str) -> Self {
        Self {
            key,
            title,
            note: None,
            facts: Vec::new(),
            fields: Vec::new(),
            list: None,
            rows: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Reading values

/// A label as it reads inside a sentence: "Spindle speed" becomes
/// "spindle speed"; "X" stays "X".
fn in_sentence(label: &str) -> String {
    let mut chars = label.chars();
    match (chars.next(), chars.next()) {
        (Some(first), Some(second)) if second.is_lowercase() => {
            let mut out: String = first.to_lowercase().collect();
            out.push(second);
            out.extend(chars);
            out
        }
        _ => label.to_owned(),
    }
}

/// Reads one section or item's values and records each problem against its field.
pub(super) struct Reader<'a> {
    values: &'a BTreeMap<String, String>,
    section: &'static str,
    item: Option<usize>,
    findings: &'a mut Vec<Finding>,
    pub(super) ok: bool,
}

impl<'a> Reader<'a> {
    pub(super) fn new(
        values: &'a BTreeMap<String, String>,
        section: &'static str,
        item: Option<usize>,
        findings: &'a mut Vec<Finding>,
    ) -> Self {
        Self {
            values,
            section,
            item,
            findings,
            ok: true,
        }
    }

    pub(super) fn problem(&mut self, field: Option<&str>, text: String) {
        self.ok = false;
        self.findings
            .push(Finding::on(self.section, self.item, field, text));
    }

    pub(super) fn raw(&self, key: &str) -> Option<&str> {
        entered(self.values, key)
    }

    pub(super) fn text(&mut self, key: &str, label: &str) -> Option<String> {
        match self.raw(key) {
            Some(text) => Some(text.to_owned()),
            None => {
                self.problem(Some(key), format!("Enter the {}.", in_sentence(label)));
                None
            }
        }
    }

    pub(super) fn choice(&mut self, key: &str, label: &str, allowed: &[Choice]) -> Option<String> {
        let Some(text) = self.raw(key).map(str::to_owned) else {
            self.problem(Some(key), format!("Choose the {}.", in_sentence(label)));
            return None;
        };
        if allowed.iter().any(|choice| choice.value == text) {
            Some(text)
        } else {
            self.problem(
                Some(key),
                format!(
                    "\"{text}\" is not one of the choices for the {}. Choose one from the list.",
                    in_sentence(label)
                ),
            );
            None
        }
    }

    /// A choice, or, when there is nothing to choose from, `none_text` as
    /// the field's problem.
    pub(super) fn choice_or(
        &mut self,
        key: &str,
        label: &str,
        allowed: &[Choice],
        none_text: &str,
    ) -> Option<String> {
        if allowed.is_empty() {
            self.problem(Some(key), none_text.to_owned());
            None
        } else {
            self.choice(key, label, allowed)
        }
    }

    fn parse_number(&mut self, key: &str, label: &str, text: &str) -> Option<f64> {
        match typed_number(text) {
            Some(value) => Some(value),
            None => {
                self.problem(
                    Some(key),
                    format!(
                        "The {} reads \"{text}\", which is not a number. Type digits, a point and a minus sign only.",
                        in_sentence(label)
                    ),
                );
                None
            }
        }
    }

    pub(super) fn number(&mut self, key: &str, label: &str) -> Option<f64> {
        match self.raw(key).map(str::to_owned) {
            Some(text) => self.parse_number(key, label, &text),
            None => {
                self.problem(Some(key), format!("Enter the {}.", in_sentence(label)));
                None
            }
        }
    }

    /// `Some(None)` when left blank, `None` when it does not read.
    pub(super) fn optional_number(&mut self, key: &str, label: &str) -> Option<Option<f64>> {
        match self.raw(key).map(str::to_owned) {
            Some(text) => self.parse_number(key, label, &text).map(Some),
            None => Some(None),
        }
    }

    pub(super) fn integer(&mut self, key: &str, label: &str, min: u32, max: u32) -> Option<u32> {
        let Some(text) = self.raw(key).map(str::to_owned) else {
            self.problem(Some(key), format!("Enter the {}.", in_sentence(label)));
            return None;
        };
        match text.parse::<u32>() {
            Ok(value) if (min..=max).contains(&value) => Some(value),
            Ok(_) => {
                self.problem(
                    Some(key),
                    format!("The {} must be from {min} to {max}.", in_sentence(label)),
                );
                None
            }
            Err(_) => {
                self.problem(
                    Some(key),
                    format!(
                        "The {} reads \"{text}\", which is not a whole number.",
                        in_sentence(label)
                    ),
                );
                None
            }
        }
    }

    /// A toggle: blank or `false` is off, `true` is on, and anything else is
    /// a problem on its field, read as off.
    fn toggle(&mut self, key: &str, label: &str) -> bool {
        self.said(key, label).unwrap_or(false)
    }

    /// What a person said under a key that takes yes or no: none while it is
    /// blank, which is not the same as no.
    fn said(&mut self, key: &str, label: &str) -> Option<bool> {
        match self.raw(key).map(str::to_owned) {
            None => None,
            Some(text) if text == TOGGLE_ON => Some(true),
            Some(text) if text == TOGGLE_OFF => Some(false),
            Some(text) => {
                self.problem(
                    Some(key),
                    format!(
                        "\"{text}\" is not a value for \"{label}\": it is {TOGGLE_ON} or {TOGGLE_OFF}."
                    ),
                );
                None
            }
        }
    }

    /// A point of N axes. Every axis is read, so each one left blank or
    /// mistyped is its own problem.
    fn point<const N: usize>(&mut self, prefix: &str, row: &str) -> Option<[f64; N]> {
        let mut out = [0.0; N];
        let mut ok = true;
        for (slot, axis) in out.iter_mut().zip(AXES) {
            match self.number(
                &format!("{prefix}_{axis}"),
                &format!("{row} {}", axis.to_uppercase()),
            ) {
                Some(value) => *slot = value,
                None => ok = false,
            }
        }
        ok.then_some(out)
    }

    pub(super) fn xyz(&mut self, prefix: &str, row: &str) -> Option<[f64; 3]> {
        self.point(prefix, row)
    }

    fn xy(&mut self, prefix: &str, row: &str) -> Option<[f64; 2]> {
        self.point(prefix, row)
    }
}

/// A typed number: finite, with -0 read as 0. None when the text is not one.
/// What was typed under `key`, trimmed; blank reads as nothing typed.
/// Puts a problem in `findings` for each value under a key none of
/// `fields` has. A mistyped key was dropped without a word, and the record
/// made without what the person meant. A key in `idle` is a field that only
/// another choice shows; those with a value are returned, since the app
/// keeps what was typed when a choice changes.
fn unknown_keys<'v>(
    values: &'v BTreeMap<String, String>,
    known: &BTreeSet<&str>,
    idle: &BTreeSet<&str>,
    (section, item): (&'static str, Option<usize>),
    findings: &mut Vec<Finding>,
) -> Vec<&'v str> {
    let mut unused = Vec::new();
    for key in values.keys() {
        let Some(value) = entered(values, key) else {
            continue;
        };
        if known.contains(key.as_str()) {
            continue;
        }
        if idle.contains(key.as_str()) {
            unused.push(key.as_str());
            continue;
        }
        findings.push(Finding::on(
            section,
            item,
            None,
            format!("No field here is named \"{key}\", so its value \"{value}\" would be left out. Correct the name or remove it."),
        ));
    }
    unused
}

/// [`unknown_keys`] for a draft whose sections are all fields of its own
/// `values`; the problem goes on the first section.
pub(super) fn unknown_section_keys(
    values: &BTreeMap<String, String>,
    sections: &[Section],
    findings: &mut Vec<Finding>,
) {
    let Some(first) = sections.first() else {
        return;
    };
    let known = sections
        .iter()
        .flat_map(|section| &section.fields)
        .map(|field| field.key.as_str())
        .collect();
    unknown_keys(
        values,
        &known,
        &BTreeSet::new(),
        (first.key, None),
        findings,
    );
}

/// Checks every key of a job draft against the form the answer shows, and
/// gives a note for each value a choice made unused.
fn draft_keys(draft: &Draft, sections: &[Section], findings: &mut Vec<Finding>) -> Vec<String> {
    let mut notes = Vec::new();
    let known = sections
        .iter()
        .flat_map(|section| &section.fields)
        .map(|field| field.key.as_str())
        .collect();
    let refinement = BTreeSet::from(["band", "max_cell"]);
    let unused = unknown_keys(&draft.values, &known, &refinement, ("job", None), findings);
    if !unused.is_empty() {
        notes.push(format!(
            "Stock and grid: {} not used, because {REFINE_LABEL} is off.",
            is_or_are(&unused)
        ));
    }
    // Every field an operation of any kind has.
    let of_any_kind: Vec<Field> = STRATEGIES
        .iter()
        .flat_map(|(kind, _)| operation_fields(Some(kind), &[]).0)
        .collect();
    let of_any_kind: BTreeSet<&str> = of_any_kind.iter().map(|f| f.key.as_str()).collect();
    for section in sections {
        let items = match section.key {
            "fixtures" => &draft.fixtures,
            "tools" => &draft.tools,
            "operations" => &draft.operations,
            _ => continue,
        };
        let forms = section.list.iter().flat_map(|list| &list.items);
        for (index, (item, form)) in items.iter().zip(forms).enumerate() {
            let mut known: BTreeSet<&str> = form.fields.iter().map(|f| f.key.as_str()).collect();
            if let Some(stamp) = &form.stamp {
                known.extend(stamp.keys.values().map(String::as_str));
            }
            let idle = match section.key {
                "operations" => &of_any_kind,
                // Shown only when the tool library does not say; the tools
                // section says what decides instead.
                "tools" => &BTreeSet::from(["centre_cutting"]),
                _ => &BTreeSet::new(),
            };
            let unused = unknown_keys(
                &item.values,
                &known,
                idle,
                (section.key, Some(index)),
                findings,
            );
            // Before a kind is chosen, its fields are not shown yet.
            if section.key == "operations"
                && !unused.is_empty()
                && entered(&item.values, "kind").is_some()
            {
                notes.push(format!(
                    "{}: {} not used. Another kind of operation has it.",
                    form.title,
                    is_or_are(&unused)
                ));
            }
        }
    }
    notes
}

/// "peck_depth is" or "peck_depth and retract are".
fn is_or_are(keys: &[&str]) -> String {
    match keys {
        [one] => format!("{one} is"),
        _ => format!("{} are", keys.join(" and ")),
    }
}

pub(super) fn entered<'v>(values: &'v BTreeMap<String, String>, key: &str) -> Option<&'v str> {
    values
        .get(key)
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
}

pub(super) fn typed_number(text: &str) -> Option<f64> {
    text.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .map(positive_zero)
}

/// -0 as 0, so no number the editor writes carries a sign on zero.
fn positive_zero(value: f64) -> f64 {
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

fn choices(list: &[(&str, &str)]) -> Vec<Choice> {
    list.iter()
        .map(|(value, title)| choice(*value, *title, None))
        .collect()
}

/// The number of digits after the point in a number's shortest form.
fn fraction_digits(value: f64) -> usize {
    format!("{value}")
        .split_once('.')
        .map_or(0, |(_, fraction)| fraction.len())
}

/// `a + b` worked in decimals, as a person adds the numbers typed: 12.7 - 12
/// is 0.7, not the 0.6999999999999993 binary arithmetic gives. The result is
/// rounded to the digits its operands carry, which is exact for a sum.
fn decimal_sum(a: f64, b: f64) -> f64 {
    let digits = fraction_digits(a).max(fraction_digits(b));
    let sum = a + b;
    positive_zero(format!("{sum:.digits$}").parse::<f64>().unwrap_or(sum))
}

/// `a - b` worked in decimals.
fn decimal_difference(a: f64, b: f64) -> f64 {
    decimal_sum(a, -b)
}

/// A JSON value with every number read as a binary64 float, so that 35 and
/// 35.0 are the same number when two job files are compared for content.
pub(super) fn numbers_as_floats(value: &Value) -> Value {
    match value {
        Value::Number(number) => number
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| value.clone(), Value::Number),
        Value::Array(items) => Value::Array(items.iter().map(numbers_as_floats).collect()),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, item)| (key.clone(), numbers_as_floats(item)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The digest of a job file's meaning: its content whatever its spacing, key
/// order or the spelling of its numbers.
fn meaning(whole: &Value) -> Result<Digest> {
    canonical::digest(&numbers_as_floats(whole))
}

fn mm_text(value: f64) -> String {
    quantity_text(value, "mm")
}

fn number_text(value: &Value) -> String {
    value.as_f64().map(|v| format!("{v}")).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// What the hub offers

/// A stored version by its job and its number in that job.
type VersionRef = (JobId, usize);

/// Where a machine setup the editor offers comes from.
#[derive(Clone, Debug)]
enum SetupSource {
    /// A setup declared in the shop.
    Declared {
        id: SetupId,
        title: String,
        by: String,
        at_ms: u64,
        current: bool,
        /// Each axis by its place, name and span, for the travel check.
        spans: Vec<(usize, &'static str, f64)>,
    },
    /// The setup of a job version already imported.
    Imported(VersionRef),
}

/// A machine setup: the machine profile, spindle limits, controller and
/// spindle nose, declared in the shop or of a job version already imported
/// for a shop machine. `value` holds the six parts a job file carries, with
/// the keys `setup_of` reads them under, so `compose` treats both alike.
#[derive(Clone, Debug)]
struct Setup {
    /// The choice's value: `shop:<setup id>` for a declared setup, the
    /// digest of its content for an imported one.
    key: String,
    machine: String,
    value: Value,
    /// `value` with every number as a float: two setups mean the same when
    /// these are equal.
    meaning: Value,
    source: SetupSource,
    /// For an imported setup that means the same as a declared one of the
    /// same machine: the declared setup's id. It is offered only to a draft
    /// that already names it, so declaring its twin does not turn a choice
    /// made earlier into a problem.
    twin: Option<String>,
}

/// The prefix of a declared record's choice value; no digest starts with it.
const DECLARED_PREFIX: &str = "shop:";

/// The setup a stored version declares, when it names a shop machine and a
/// spindle nose, with the digest of its value.
fn setup_of(version: &StoredVersion) -> Result<Option<(String, Digest, Value)>> {
    let Some((machine, value)) = setup_value_of(version) else {
        return Ok(None);
    };
    let id = canonical::digest(&value)?;
    Ok(Some((machine, id, value)))
}

/// The cutting force data a stored version carries, with its digest.
fn forces_of(version: &StoredVersion) -> Result<Option<(Digest, Value)>> {
    version
        .manifest
        .get("material_cutting")
        .filter(|v| !v.is_null())
        .map(|value| Ok((canonical::digest(value)?, value.clone())))
        .transpose()
}

/// The machine and setup value a stored version declares, when it names a
/// shop machine and a spindle nose.
fn setup_value_of(version: &StoredVersion) -> Option<(String, Value)> {
    let machine = version.file.machine.as_ref()?;
    let nose = version
        .whole
        .get("spindle_nose_mm")
        .filter(|v| !v.is_null())?;
    let m = &version.manifest;
    let mut dialect = m.get("dialect").cloned().unwrap_or(Value::Null);
    if let Value::Object(object) = &mut dialect {
        object.remove("work_coordinate_code");
    }
    let value = json!({
        "machine_profile_id": m.get("machine_profile_id"),
        "machine_profile_version": m.get("machine_profile_version"),
        "machine_profile": m.get("machine_profile"),
        "spindle_limits": m.get("spindle_limits"),
        "dialect": dialect,
        "spindle_nose_mm": nose,
    });
    Some((machine.clone(), value))
}

/// What the stored versions offer: the value `pick` takes from each version,
/// by its digest, each one once, from the first version that has it. With
/// `by_machine`, once for each shop machine. `indexed` is the same digest
/// from the version's index: a file is opened only for a value not seen yet,
/// or when the version has no index.
fn offered<T>(
    env: &EditorEnv,
    by_machine: bool,
    indexed: impl Fn(&VersionIndex) -> Option<&Digest>,
    pick: impl Fn(&StoredVersion) -> Result<Option<(Digest, T)>>,
) -> Result<Vec<(Digest, T, VersionRef)>> {
    let mut seen: BTreeSet<(Option<&str>, Digest)> = BTreeSet::new();
    let mut out = Vec::new();
    for entry in env.versions.entries() {
        let machine = entry.record.machine.as_deref().filter(|_| by_machine);
        if let Some(index) = &entry.record.index {
            let new = indexed(index).is_some_and(|id| !seen.contains(&(machine, id.clone())));
            if !new {
                continue;
            }
        }
        let Some(stored) = env.versions.read(&entry) else {
            continue;
        };
        if let Some((id, value)) = pick(&stored)? {
            if seen.insert((machine, id.clone())) {
                out.push((id, value, (entry.job.clone(), entry.number)));
            }
        }
    }
    Ok(out)
}

/// The setups the editor offers: first those declared in the shop, then
/// those of job versions already imported. An imported one that means the
/// same as a declared one of the same machine names that one as its twin,
/// and is offered only to a draft that names it already.
fn setups(env: &EditorEnv) -> Result<Vec<Setup>> {
    let mut out = declared_setups(env)?;
    let offered = offered(
        env,
        true,
        |index| index.setup.as_ref(),
        |version| Ok(setup_of(version)?.map(|(machine, id, value)| (id, (machine, value)))),
    )?;
    for (id, (machine, value), from) in offered {
        let meaning = numbers_as_floats(&value);
        let twin = declared_like(&out, &machine, &meaning).and_then(declared_setup_id);
        out.push(Setup {
            key: id.as_str().to_owned(),
            machine,
            value,
            meaning,
            source: SetupSource::Imported(from),
            twin,
        });
    }
    Ok(out)
}

/// The setups declared in the shop, in the order of their ids.
fn declared_setups(env: &EditorEnv) -> Result<Vec<Setup>> {
    let mut out = Vec::new();
    if let Some(shop) = env.shop {
        for (id, record) in &shop.jobs.setups {
            let value = record.spec.job_value()?;
            out.push(Setup {
                key: format!("{DECLARED_PREFIX}{id}"),
                machine: record.machine.clone(),
                meaning: numbers_as_floats(&value),
                value,
                source: SetupSource::Declared {
                    id: id.clone(),
                    title: setup::title(id, &record.spec),
                    by: record.by.to_string(),
                    at_ms: record.at_ms,
                    current: record.current(&shop.machine_profiles),
                    spans: setup::spans(&record.spec),
                },
                twin: None,
            });
        }
    }
    Ok(out)
}

/// The declared setup of a machine whose meaning is `meaning`, if any.
fn declared_like<'s>(setups: &'s [Setup], machine: &str, meaning: &Value) -> Option<&'s Setup> {
    setups.iter().find(|s| {
        matches!(s.source, SetupSource::Declared { .. })
            && s.machine == machine
            && &s.meaning == meaning
    })
}

/// A declared setup's id, as a twin names it.
fn declared_setup_id(setup: &Setup) -> Option<String> {
    match &setup.source {
        SetupSource::Declared { id, .. } => Some(id.to_string()),
        SetupSource::Imported(_) => None,
    }
}

fn setup_title(value: &Value) -> String {
    let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or("");
    let dialect = |key: &str| {
        value
            .get("dialect")
            .and_then(|d| d.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    format!(
        "{} version {}, {} post {}",
        text("machine_profile_id"),
        text("machine_profile_version"),
        dialect("dialect_id"),
        dialect("post_version")
    )
}

fn setup_facts(value: &Value) -> Vec<Fact> {
    let mut facts = vec![fact("Machine profile", setup_title(value))];
    if let Some(axes) = value
        .get("machine_profile")
        .and_then(|p| p.get("linear"))
        .and_then(Value::as_array)
    {
        let text: Vec<String> = axes
            .iter()
            .map(|axis| {
                let name = axis.get("name").and_then(Value::as_str).unwrap_or("?");
                let travel = axis.get("travel_mm");
                let min = travel.and_then(|t| t.get("min")).and_then(Value::as_f64);
                let max = travel.and_then(|t| t.get("max")).and_then(Value::as_f64);
                match (min, max) {
                    (Some(min), Some(max)) => format!("{name} {min} to {max} mm"),
                    _ => name.to_owned(),
                }
            })
            .collect();
        facts.push(fact("Linear axes", text.join(", ")));
    }
    let rotary = value
        .get("machine_profile")
        .and_then(|p| p.get("rotary"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    facts.push(fact(
        "Rotary axes",
        if rotary == 0 {
            "None".to_owned()
        } else {
            rotary.to_string()
        },
    ));
    if let Some(limits) = value.get("spindle_limits") {
        let n = |key: &str| limits.get(key).map(number_text).unwrap_or_default();
        facts.push(fact(
            "Spindle",
            format!(
                "{} to {} rpm, {} kW, {} N·m",
                n("min_rpm"),
                n("max_rpm"),
                n("max_power_kw"),
                n("max_torque_nm")
            ),
        ));
    }
    if let Some(points) = value.get("spindle_nose_mm").and_then(Value::as_array) {
        facts.push(fact(
            "Spindle nose",
            format!("{} points from the gauge line", points.len()),
        ));
    }
    if let Some(dialect) = value.get("dialect") {
        let n = |key: &str| dialect.get(key).map(number_text).unwrap_or_default();
        facts.push(fact(
            "Decimals",
            format!(
                "linear {}, rotary {}, feed {}, spindle {}",
                n("linear_decimals"),
                n("rotary_decimals"),
                n("feed_decimals"),
                n("spindle_decimals")
            ),
        ));
        let comp = dialect
            .get("use_tool_length_comp")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        facts.push(fact(
            "Tool length compensation",
            if comp {
                "Used"
            } else {
                "Not used: the job may use one tool only"
            },
        ));
        facts.push(fact(
            "Rapid moves",
            if dialect.get("rapid_motion").and_then(Value::as_str) == Some("interpolated") {
                "Straight line: the axes start and stop together"
            } else {
                super::setup::RAPID_MOVES
            },
        ));
        facts.push(fact(
            "Safe retract height",
            match dialect
                .get("safe_retract_machine_z_mm")
                .and_then(Value::as_f64)
            {
                Some(z) => format!("machine Z {} mm (G53 G49 G00 Z)", word(z)),
                None => "Not declared, so compile refuses the job: declare a new setup with it"
                    .to_owned(),
            },
        ));
    }
    facts
}

/// Where the cutting force data of a material the editor offers comes from.
#[derive(Clone, Debug)]
enum MaterialSource {
    /// Force data declared in the shop.
    Declared {
        id: MaterialForcesId,
        by: String,
        at_ms: u64,
    },
    /// The `material_cutting` of a job version already imported.
    Imported(VersionRef),
}

/// The cutting force data of a material: declared in the shop, or as a job
/// version already imported carries it. `value` is the job file's
/// `material_cutting`, so `compose` treats both alike.
#[derive(Clone, Debug)]
struct Material {
    /// The choice's value: `shop:<force data id>` for declared force data,
    /// the digest of its content for an imported one.
    key: String,
    value: Value,
    /// `value` with every number as a float: two records mean the same
    /// when these are equal.
    meaning: Value,
    source: MaterialSource,
    /// For imported force data that means the same as declared force data:
    /// the declared record's id. Offered only to a draft that names it.
    twin: Option<String>,
}

impl Material {
    fn name(&self) -> &str {
        self.value.get("name").and_then(Value::as_str).unwrap_or("")
    }
}

/// The force data the editor may offer: first that declared in the shop,
/// then that of job versions already imported. Imported force data that
/// means the same as declared force data names it as its twin, and is
/// offered only to a draft that names it already.
fn materials(env: &EditorEnv) -> Result<Vec<Material>> {
    let mut out = declared_materials(env);
    let offered = offered(env, false, |index| index.forces.as_ref(), forces_of)?;
    for (id, value, from) in offered {
        let meaning = numbers_as_floats(&value);
        let twin = declared_material_like(&out, &meaning).and_then(|m| match &m.source {
            MaterialSource::Declared { id, .. } => Some(id.to_string()),
            MaterialSource::Imported(_) => None,
        });
        out.push(Material {
            key: id.as_str().to_owned(),
            value,
            meaning,
            source: MaterialSource::Imported(from),
            twin,
        });
    }
    Ok(out)
}

/// The force data declared in the shop, in the order of their ids.
fn declared_materials(env: &EditorEnv) -> Vec<Material> {
    let mut out = Vec::new();
    if let Some(shop) = env.shop {
        for (id, record) in &shop.jobs.material_forces {
            let value = record.spec.job_value();
            out.push(Material {
                key: format!("{DECLARED_PREFIX}{id}"),
                meaning: numbers_as_floats(&value),
                value,
                source: MaterialSource::Declared {
                    id: id.clone(),
                    by: record.by.to_string(),
                    at_ms: record.at_ms,
                },
                twin: None,
            });
        }
    }
    out
}

/// The declared force data whose meaning is `meaning`, if any.
fn declared_material_like<'m>(materials: &'m [Material], meaning: &Value) -> Option<&'m Material> {
    materials
        .iter()
        .find(|m| matches!(m.source, MaterialSource::Declared { .. }) && &m.meaning == meaning)
}

fn material_title(value: &Value) -> String {
    let name = value.get("name").and_then(Value::as_str).unwrap_or("?");
    let n = |key: &str| value.get(key).map(number_text).unwrap_or_default();
    format!(
        "{name}: kc1.1 {} N/mm², mc {}, radial ratio {}",
        n("kc1_1_n_mm2"),
        n("kienzle_mc"),
        n("radial_to_tangential_ratio")
    )
}

const NO_MATERIAL: &str = "none";

const WORK_COORDINATES: [(&str, &str); 6] = [
    ("G54", "G54"),
    ("G55", "G55"),
    ("G56", "G56"),
    ("G57", "G57"),
    ("G58", "G58"),
    ("G59", "G59"),
];

const SOURCES: [(&str, &str, &str); 3] = [
    (
        "maker_data",
        "Maker's data",
        "from the maker's catalogue or table for this cutter",
    ),
    (
        "measured_trial",
        "Measured trial",
        "cut and checked on this machine",
    ),
    (
        "inferred",
        "Inferred",
        "your own or a worked figure, not a trial on this machine or the maker's table",
    ),
];

/// Where cutting numbers or force data come from, each with the hub's words
/// for what it means.
pub(super) fn source_choices() -> Vec<Choice> {
    SOURCES
        .iter()
        .map(|(value, title, detail)| choice(*value, *title, Some((*detail).to_owned())))
        .collect()
}

const STRATEGIES: [(&str, &str); 4] = [
    ("face", "Face"),
    ("pocket_rect", "Rectangular pocket"),
    ("contour_rect", "Rectangular contour"),
    ("drill", "Drill"),
];

const DIRECTIONS: [(&str, &str); 2] = [("climb", "Climb"), ("conventional", "Conventional")];

const RETRACTS: [(&str, &str); 2] = [
    (
        "rapid",
        "Rapid (G00), only for a cutter of one radius with no diameter tolerance",
    ),
    ("feed", "At a feed (G01)"),
];

const BASE_FRAMES: [(&str, &str); 4] = [
    ("part", "Part"),
    ("machine", "Machine"),
    ("table_linear", "Table (moves with the linear axes)"),
    ("head_linear", "Head (moves with the linear axes)"),
];

/// The frames a fixture may be declared in, for a setup's rotary axes.
fn frames(setup: Option<&Setup>) -> Vec<Choice> {
    let mut out = choices(&BASE_FRAMES);
    if let Some(rotary) = setup
        .and_then(|s| s.value.get("machine_profile"))
        .and_then(|p| p.get("rotary"))
        .and_then(Value::as_array)
    {
        for (index, axis) in rotary.iter().enumerate() {
            let name = axis.get("name").and_then(Value::as_str).unwrap_or("?");
            let side = axis.get("side").and_then(Value::as_str).unwrap_or("");
            let kind = if side == "head" {
                "head_rotary"
            } else {
                "table_rotary"
            };
            out.push(choice(
                format!("{kind}:{index}"),
                format!("Rotary axis {name} ({side})"),
                None,
            ));
        }
    }
    out
}

fn frame_value(frame: &str) -> Value {
    match frame.split_once(':') {
        Some((kind, index)) => json!({"kind": kind, "index": index.parse::<u64>().unwrap_or(0)}),
        None => json!({"kind": frame}),
    }
}

fn frame_word(frame: &Value) -> String {
    let kind = frame.get("kind").and_then(Value::as_str).unwrap_or("");
    match frame.get("index").and_then(Value::as_u64) {
        Some(index) => format!("{kind}:{index}"),
        None => kind.to_owned(),
    }
}

// ---------------------------------------------------------------------------
// The sections

struct JobPart {
    job: JobId,
    revision: Digest,
    existing: Option<usize>,
}

fn job_section(
    env: &EditorEnv,
    draft: &Draft,
    findings: &mut Vec<Finding>,
) -> (Section, Option<JobPart>) {
    let mut section = Section::new("job", "Job");
    section.note = Some(
        "A new job id makes a new job. The id of a job already recorded makes a new version of it."
            .to_owned(),
    );
    let mut reader = Reader::new(&draft.values, "job", None, findings);
    let job = reader
        .text("job_id", "Job id")
        .and_then(|text| match JobId::parse(&text) {
            Ok(job) => Some(job),
            Err(error) => {
                reader.problem(
                    Some("job_id"),
                    format!("The job id {text} cannot be used: {error}."),
                );
                None
            }
        });
    let parts: Vec<(&PartId, &crate::state::Part)> = env
        .state
        .parts
        .iter()
        .filter(|(_, part)| !part.revisions.is_empty())
        .collect();
    let existing = job.as_ref().and_then(|job| {
        env.state
            .jobs
            .jobs
            .get(job)
            .map(|record| (record.part.clone(), record.versions.len()))
    });
    let part_choices: Vec<Choice> = parts
        .iter()
        .map(|(id, part)| {
            choice(
                id.as_str(),
                format!("{} ({id})", part.name),
                Some(match part.revisions.len() {
                    1 => "1 revision".to_owned(),
                    n => format!("{n} revisions"),
                }),
            )
        })
        .collect();
    let part = reader.choice("part", "Part", &part_choices);
    let mut revision_choices = Vec::new();
    if let Some(part) = part
        .as_deref()
        .and_then(|p| parts.iter().find(|(id, _)| id.as_str() == p))
    {
        let count = part.1.revisions.len();
        for (index, revision) in part.1.revisions.iter().enumerate().rev() {
            let material = env
                .state
                .revisions
                .get(revision)
                .and_then(|content| content.material.clone());
            let title = if index + 1 == count {
                format!("Revision {} of {count} (latest)", index + 1)
            } else {
                format!("Revision {} of {count}", index + 1)
            };
            let detail = match material {
                Some(material) => format!("{}…, {material}", revision.short()),
                None => format!("{}…", revision.short()),
            };
            revision_choices.push(choice(revision.as_str(), title, Some(detail)));
        }
    }
    let revision = if part.is_some() {
        reader.choice("revision", "Revision", &revision_choices)
    } else {
        None
    };
    let revision = revision.and_then(|text| Digest::parse(&text).ok());
    if let (Some((job_part, _)), Some(part)) = (&existing, &part) {
        if job_part.as_str() != part {
            reader.problem(
                Some("part"),
                format!(
                    "Job {} is for part {job_part}. Choose that part, or give a new job id.",
                    job.as_ref().map(JobId::as_str).unwrap_or("")
                ),
            );
        }
    }
    section.facts.push(match (&job, &existing) {
        (Some(job), Some((_, versions))) => {
            fact("Records", format!("Version {} of job {job}", versions + 1))
        }
        (Some(job), None) => fact("Records", format!("A new job, {job}")),
        _ => fact("Records", "A new job once the id is entered"),
    });
    section.fields = vec![
        Field::text("job_id", "Job id").help("a to z, 0 to 9, - and _, up to 64 characters"),
        Field::choice("part", "Part", part_choices),
        match revision
            .as_ref()
            .and_then(|revision| env.state.superseded_text(revision))
        {
            Some(text) => Field::choice("revision", "Revision", revision_choices).help(text),
            None => Field::choice("revision", "Revision", revision_choices),
        },
    ];
    let ok = reader.ok;
    let result = match (ok, job, revision) {
        (true, Some(job), Some(revision)) => Some(JobPart {
            job,
            revision,
            existing: existing.map(|(_, n)| n),
        }),
        _ => None,
    };
    (section, result)
}

/// The qualification key's profile and post the engine gives `stored`'s
/// manifest as it is, and with `chosen`'s setup in place of its own: the
/// same function compile and the gate use, so the digest is compile's own.
fn keys_of(
    env: &EditorEnv,
    stored: &StoredVersion,
    chosen: &Value,
) -> Option<(super::ProfileIdentity, super::ProfileIdentity)> {
    let mut swapped = stored.manifest.clone();
    let object = swapped.as_object_mut()?;
    for key in [
        "machine_profile_id",
        "machine_profile_version",
        "machine_profile",
        "spindle_limits",
    ] {
        object.insert(key.to_owned(), chosen.get(key)?.clone());
    }
    let mut dialect = chosen.get("dialect")?.clone();
    if let (Some(dialect), Some(code)) = (
        dialect.as_object_mut(),
        stored
            .manifest
            .get("dialect")
            .and_then(|d| d.get("work_coordinate_code")),
    ) {
        dialect.insert("work_coordinate_code".to_owned(), code.clone());
    }
    object.insert("dialect".to_owned(), dialect);
    let bytes = |value: &Value| serde_json::to_vec(value).ok();
    let theirs = env.cam.profile(&bytes(&stored.manifest)?).ok()?;
    let ours = env.cam.profile(&bytes(&swapped)?).ok()?;
    Some((theirs, ours))
}

/// The note on a declared setup whose profile id and version a job version
/// imported for the same machine uses with other values, in the profile, the
/// spindle limits, the controller settings or the spindle nose outline. The
/// declare rule cannot see other tenants, so the editor says it. The
/// qualification key holds all of these, so the steps are counted apart; only
/// the words name both the same. Values that differ only in how they are
/// written, such as a missing `pole_cone_deg` against `null`, give the same
/// key, and nothing is said.
fn imported_clash(env: &EditorEnv, setups: &[Setup], chosen: &Setup) -> Option<String> {
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let (id, version) = (
        text(&chosen.value, "machine_profile_id"),
        text(&chosen.value, "machine_profile_version"),
    );
    // Every setup an imported version carries is in the list, each once.
    setups.iter().find_map(|setup| {
        let SetupSource::Imported(from) = &setup.source else {
            return None;
        };
        if setup.machine != chosen.machine
            || text(&setup.value, "machine_profile_id") != id
            || text(&setup.value, "machine_profile_version") != version
            || setup.meaning == chosen.meaning
        {
            return None;
        }
        let stored = env.versions.at(from)?;
        let (theirs, ours) = keys_of(env, &stored, &chosen.value)?;
        let same = theirs == ours
            && setup.meaning.get("spindle_nose_mm") == chosen.meaning.get("spindle_nose_mm");
        (!same).then(|| {
            format!(
                "Version {} of job {} uses profile {id} version {version} with other values. Their qualification steps are counted apart, but the gate and the qualification words name both the same.",
                stored.number, stored.job
            )
        })
    })
}

fn machine_section<'s>(
    env: &EditorEnv,
    draft: &Draft,
    setups: &'s [Setup],
    findings: &mut Vec<Finding>,
) -> Result<(Section, Option<(String, &'s Setup)>)> {
    let mut section = Section::new("machine", "Machine and controller");
    section.note = Some("The machine profile, spindle limits, controller and spindle nose are not typed here. The hub offers the setups declared for the chosen shop machine, and those of job versions already imported.".to_owned());
    let mut reader = Reader::new(&draft.values, "machine", None, findings);
    let machine_choices: Vec<Choice> = env
        .machines
        .iter()
        .map(|m| {
            let [x, y, z] = m.travel_mm;
            choice(
                m.name.clone(),
                m.name.clone(),
                Some(format!(
                    "Travel {} by {} by {}; takes {}",
                    mm_text(x),
                    mm_text(y),
                    mm_text(z),
                    m.materials.iter().cloned().collect::<Vec<_>>().join(", ")
                )),
            )
        })
        .collect();
    if env.shop.is_none() {
        reader.problem(None, super::NO_SHOP.to_owned());
    }
    let machine = reader.choice("machine", "Shop machine", &machine_choices);
    let named = reader.raw("setup").map(str::to_owned);
    let offered: Vec<&Setup> = setups
        .iter()
        .filter(|s| Some(&s.machine) == machine.as_ref())
        .filter(|s| s.twin.is_none() || named.as_deref() == Some(s.key.as_str()))
        .collect();
    let setup_choices: Vec<Choice> = offered
        .iter()
        .map(|s| match &s.source {
            SetupSource::Declared {
                title,
                by,
                at_ms,
                current,
                ..
            } => {
                let mut detail = format!(
                    "Declared by {by} on {}",
                    crate::study::rfc3339(*at_ms).get(..10).unwrap_or("")
                );
                if !current {
                    detail.push_str(&format!(
                        ". Declared against an earlier record of {}",
                        s.machine
                    ));
                }
                choice(s.key.clone(), title.clone(), Some(detail))
            }
            SetupSource::Imported(from) => {
                let mut detail = format!("As in version {} of job {}", from.1, from.0);
                if let Some(twin) = &s.twin {
                    detail.push_str(&format!(", the same as declared setup {twin}"));
                }
                choice(s.key.clone(), setup_title(&s.value), Some(detail))
            }
        })
        .collect();
    let mut setup = None;
    let mut help = None;
    if let Some(name) = &machine {
        if offered.is_empty() {
            reader.problem(
                Some("setup"),
                format!("No machine setup is declared for {name}, and no job version imported for it declares one. Declare one with Declare setup… under this field."),
            );
        } else if let Some(key) = reader.choice("setup", "Machine setup", &setup_choices) {
            setup = offered.iter().copied().find(|s| s.key == key);
        }
    }
    if let Some(chosen) = setup {
        section.facts = setup_facts(&chosen.value);
        if let SetupSource::Declared { spans, .. } = &chosen.source {
            // Declared setups only: an imported one was accepted by import,
            // and the gate checks its travel after a run.
            let profile = chosen
                .value
                .get("machine_profile_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            if let Some(shop_machine) = env.machines.iter().find(|m| m.name == chosen.machine) {
                for (name, span, travel) in setup::over_travel(spans, shop_machine) {
                    reader.problem(
                        Some("setup"),
                        format!(
                            "Axis {name} of profile {profile} spans {}, longer than the machine's {name} travel of {}.",
                            quantity_text(span, "mm"),
                            quantity_text(travel, "mm")
                        ),
                    );
                }
            }
            help = imported_clash(env, setups, chosen);
        }
    }
    let setup_field = Field::choice("setup", "Machine setup", setup_choices).action(Action::new(
        "declare_setup",
        "Declare setup…",
        machine.clone(),
    ));
    section.fields = vec![
        Field::choice("machine", "Shop machine", machine_choices),
        match help {
            Some(help) => setup_field.help(help),
            None => setup_field,
        },
    ];
    let result = match (reader.ok, machine, setup) {
        (true, Some(machine), Some(setup)) => Some((machine, setup)),
        _ => None,
    };
    Ok((section, result))
}

struct WorkOffset {
    code: String,
    origin: [f64; 3],
    x_axis: [f64; 3],
    z_axis: [f64; 3],
    home: [f64; 3],
}

fn work_offset_section(
    draft: &Draft,
    findings: &mut Vec<Finding>,
) -> (Section, Option<WorkOffset>) {
    let mut section = Section::new("work_offset", "Work offset");
    section.note = Some("Where the part's coordinates sit on the machine, as the person at the machine sets them. Directions are in part coordinates.".to_owned());
    section.facts.push(fact(
        "Tool axis",
        "+Z (0, 0, 1), the only axis the engine plans for",
    ));
    section.facts.push(fact(
        "Directions",
        "X (1, 0, 0) and Z (0, 0, 1), the machine's own: the post shifts the work zero and cannot turn it",
    ));
    let mut reader = Reader::new(&draft.values, "work_offset", None, findings);
    let codes = choices(&WORK_COORDINATES);
    let code = reader.choice("work_coordinate_code", "Work coordinate", &codes);
    let origin = reader.xyz("origin", "Origin");
    let x_axis = reader.xyz("x_axis", "X direction");
    let z_axis = reader.xyz("z_axis", "Z direction");
    let home = reader.xyz("home", "Home position");
    let mut fields = vec![Field::choice(
        "work_coordinate_code",
        "Work coordinate",
        codes,
    )];
    let mut origin_fields = xyz("origin", "Origin", "mm");
    if let Some(last) = origin_fields.pop() {
        origin_fields
            .push(last.help("In machine positions, the same frame as the setup's travel."));
    }
    fields.extend(origin_fields);
    fields.extend(xyz("x_axis", "X direction", ""));
    fields.extend(xyz("z_axis", "Z direction", ""));
    fields.extend(xyz("home", "Home position", "mm"));
    section.fields = fields;
    let result = match (reader.ok, code, origin, x_axis, z_axis, home) {
        (true, Some(code), Some(origin), Some(x_axis), Some(z_axis), Some(home)) => {
            Some(WorkOffset {
                code,
                origin,
                x_axis,
                z_axis,
                home,
            })
        }
        _ => None,
    };
    (section, result)
}

struct Stock {
    record: String,
    inner: [[f64; 3]; 2],
    outer: [[f64; 3]; 2],
    divisions: [u32; 3],
    refinement: Option<[f64; 2]>,
    subdivisions: u32,
    material: Option<Value>,
}

fn stock_section(
    env: &EditorEnv,
    draft: &Draft,
    materials: &[Material],
    findings: &mut Vec<Finding>,
) -> (Section, Option<Stock>) {
    let mut section = Section::new("stock", "Stock and grid");
    section.note = Some("The blank is a stock record of the shop. Its size comes from the record; place its lower corner in part coordinates.".to_owned());
    let mut reader = Reader::new(&draft.values, "stock", None, findings);
    let records: Vec<(String, &super::StockRecord)> = env
        .shop
        .map(|shop| {
            shop.jobs
                .stock
                .iter()
                .map(|(id, record)| (id.as_str().to_owned(), record))
                .collect()
        })
        .unwrap_or_default();
    let stock_choices: Vec<Choice> = records
        .iter()
        .map(|(id, record)| {
            choice(
                id.clone(),
                id.clone(),
                Some(format!(
                    "{}, {}",
                    record.spec.material,
                    record.spec.shape.text()
                )),
            )
        })
        .collect();
    let chosen = reader.choice_or(
        "stock",
        "Stock",
        &stock_choices,
        "No stock record is declared in the shop. Declare one with Declare stock… under this field.",
    );
    let mut size = None;
    if let Some((id, record)) = chosen
        .as_ref()
        .and_then(|c| records.iter().find(|(id, _)| id == c))
    {
        section
            .facts
            .push(fact("Material", record.spec.material.clone()));
        section.facts.push(fact("Size", record.spec.shape.text()));
        match &record.spec.shape {
            StockShape::Box { size_mm: [x, y, z] } => size = Some([x.get(), y.get(), z.get()]),
            StockShape::RoundBar { .. } => reader.problem(
                Some("stock"),
                format!(
                    "Stock {id} is a round bar. The editor places box stock only; choose a box."
                ),
            ),
        }
    }
    let corner = reader.xyz("corner", "Lower corner");
    let margin = reader.number("inner_margin", "Inner margin");
    if margin.is_some_and(|m| m < 0.0) {
        reader.problem(
            Some("inner_margin"),
            "The inner margin cannot be below 0.".to_owned(),
        );
    }
    let dx = reader.integer("divisions_x", "Grid divisions X", 1, u32::MAX);
    let dy = reader.integer("divisions_y", "Grid divisions Y", 1, u32::MAX);
    let dz = reader.integer("divisions_z", "Grid divisions Z", 1, u32::MAX);
    if let (Some(x), Some(y), Some(z)) = (dx, dy, dz) {
        let cells = u64::from(x)
            .saturating_mul(u64::from(y))
            .saturating_mul(u64::from(z));
        if cells > GRID_CAP {
            reader.problem(
                Some("divisions_x"),
                format!("The stock grid has {cells} cells ({x} by {y} by {z} divisions), over the cap of {GRID_CAP} a run allows. Coarsen the divisions."),
            );
        }
    }
    let refine = reader.toggle("refine", REFINE_LABEL);
    let refinement = if refine {
        let band = reader.number("band", "Refinement band");
        let cell = reader.number("max_cell", "Largest refined cell");
        band.zip(cell).map(|(b, c)| Some([b, c]))
    } else {
        Some(None)
    };
    let subdivisions = reader.integer(
        "verification_subdivisions",
        "Verification subdivisions",
        1,
        1024,
    );
    // The force data of the stock's material only, since the release gate
    // compares the two names; every record while no stock is chosen.
    let stock_material = chosen
        .as_ref()
        .and_then(|c| records.iter().find(|(id, _)| id == c))
        .map(|(_, record)| record.spec.material.clone());
    let fits = |m: &Material| stock_material.as_deref().is_none_or(|s| m.name() == s);
    let named = reader.raw("material").map(str::to_owned);
    let shown = |m: &Material| m.twin.is_none() || named.as_deref() == Some(m.key.as_str());
    let material_choices: Vec<Choice> = std::iter::once(choice(
        NO_MATERIAL,
        "Not declared: cutting forces, power and torque are not checked",
        None,
    ))
    .chain(materials.iter().filter(|m| fits(m) && shown(m)).map(|m| {
        let detail = match (&m.source, &m.twin) {
            (MaterialSource::Declared { id, by, at_ms }, _) => format!(
                "Force data {id}, declared by {by} on {}",
                crate::study::rfc3339(*at_ms).get(..10).unwrap_or("")
            ),
            (MaterialSource::Imported(from), None) => {
                format!("As in version {} of job {}", from.1, from.0)
            }
            (MaterialSource::Imported(from), Some(twin)) => format!(
                "As in version {} of job {}, the same as declared force data {twin}",
                from.1, from.0
            ),
        };
        choice(m.key.clone(), material_title(&m.value), Some(detail))
    }))
    .collect();
    let unfit = reader.raw("material").and_then(|key| {
        materials
            .iter()
            .find(|m| m.key == key && !fits(m))
            .map(|m| m.name().to_owned())
    });
    let material = match (unfit, &stock_material) {
        (Some(name), Some(stock)) => {
            reader.problem(
                Some("material"),
                format!("Its name, {name}, is not the stock record's material, {stock}; the release gate compares them. Choose force data of {stock}, or declare it with Declare force data… under this field."),
            );
            None
        }
        _ => reader
            .choice(
                "material",
                "Cutting data of the material",
                &material_choices,
            )
            .map(|key| {
                materials
                    .iter()
                    .find(|m| m.key == key)
                    .map(|m| m.value.clone())
            }),
    };
    let mut fields = vec![
        Field::choice("stock", "Stock", stock_choices).action(Action::new(
            "declare_stock",
            "Declare stock…",
            None,
        )),
    ];
    fields.extend(xyz("corner", "Lower corner", "mm"));
    fields.push(
        Field::number("inner_margin", "Inner margin", "mm")
            .help("How much smaller than its size the blank may be on every face. 0 for a blank cut exactly to size."),
    );
    for axis in ["x", "y", "z"] {
        fields.push(
            Field::integer(&format!("divisions_{axis}"), &axis.to_uppercase())
                .row("Grid divisions"),
        );
    }
    fields.push(Field::toggle("refine", REFINE_LABEL));
    if refine {
        fields.push(Field::number("band", "Band", "mm").row("Refinement"));
        fields.push(Field::number("max_cell", "Largest cell", "mm").row("Refinement"));
    }
    fields.push(
        Field::integer("verification_subdivisions", "Verification subdivisions")
            .help("1 to 1024. Each move is sampled this many times in verification."),
    );
    fields.push(
        Field::choice(
            "material",
            "Cutting data of the material",
            material_choices,
        )
        .help("The material's cutting force data, for the force, power and torque checks. Not declared turns those checks off.")
        .action(
            Action::new(
                "declare_material_forces",
                "Declare force data…",
                None,
            )
            .material(stock_material.clone()),
        ),
    );
    section.fields = fields;
    let result = match (
        reader.ok,
        chosen,
        size,
        corner,
        margin,
        dx,
        dy,
        dz,
        refinement,
        subdivisions,
        material,
    ) {
        (
            true,
            Some(record),
            Some(size),
            Some(c),
            Some(m),
            Some(x),
            Some(y),
            Some(z),
            Some(refinement),
            Some(subdivisions),
            Some(material),
        ) => {
            // Worked in decimals, so the boxes hold the numbers a person
            // would write and no binary round-off.
            let upper = [0, 1, 2].map(|a| decimal_sum(c[a], size[a]));
            let outer = [c, upper];
            let inner = [
                [0, 1, 2].map(|a| decimal_sum(c[a], m)),
                [0, 1, 2].map(|a| decimal_difference(upper[a], m)),
            ];
            Some(Stock {
                record,
                inner,
                outer,
                divisions: [x, y, z],
                refinement,
                subdivisions,
                material,
            })
        }
        _ => None,
    };
    (section, result)
}

struct Target {
    inner: [[f64; 3]; 2],
    outer: [[f64; 3]; 2],
    check_leftover: bool,
}

fn target_section(draft: &Draft, findings: &mut Vec<Finding>) -> (Section, Option<Target>) {
    let mut section = Section::new("target", "Finished part envelope");
    section.note = Some("The protected box must not be touched by any tool. Stock left outside the outer box at the end is reported as leftover when that is checked, so on each size it may be at most 0.1 mm larger than the inspected part.".to_owned());
    let mut reader = Reader::new(&draft.values, "target", None, findings);
    let inner_min = reader.xyz("inner_min", "Protected box lower corner");
    let inner_max = reader.xyz("inner_max", "Protected box upper corner");
    let outer_min = reader.xyz("outer_min", "Outer box lower corner");
    let outer_max = reader.xyz("outer_max", "Outer box upper corner");
    let check_leftover = reader.toggle("check_leftover", LEFTOVER_LABEL);
    let mut fields = Vec::new();
    fields.extend(xyz("inner_min", "Protected box lower corner", "mm"));
    fields.extend(xyz("inner_max", "Protected box upper corner", "mm"));
    fields.extend(xyz("outer_min", "Outer box lower corner", "mm"));
    fields.extend(xyz("outer_max", "Outer box upper corner", "mm"));
    fields.push(Field::toggle("check_leftover", LEFTOVER_LABEL));
    section.fields = fields;
    let result = match (reader.ok, inner_min, inner_max, outer_min, outer_max) {
        (true, Some(a), Some(b), Some(c), Some(d)) => Some(Target {
            inner: [a, b],
            outer: [c, d],
            check_leftover,
        }),
        _ => None,
    };
    (section, result)
}

/// The gate's part size check on the draft's envelope (page 21, decision
/// 29): when the part's latest geometry inspection passed and the part does
/// not fit, the gate's own sentence is placed on the Finished part envelope
/// section, so the person learns it before the job runs. Nothing is said
/// when there is no size to compare; the gate says why.
fn part_size_finding(env: &EditorEnv, job: &JobPart, target: &Target, findings: &mut Vec<Finding>) {
    use crate::hub::{inspected_size, InspectedSize};
    let inspection = env
        .state
        .counted_inspection(&job.revision)
        .map(|(_, found)| found);
    let InspectedSize::Size(part) = inspected_size(inspection, env.artifact) else {
        return;
    };
    if let Err(text) = super::stock::part_size_agreement(part, target.inner, target.outer) {
        findings.push(Finding::general(
            "target",
            format!("{text} Correct the envelope here, or choose the right revision of the part."),
        ));
    }
}

struct Fixture {
    record: String,
    frame: String,
    min: [f64; 3],
    max: [f64; 3],
    allow_stock_contact: bool,
}

fn fixtures_section(
    env: &EditorEnv,
    draft: &Draft,
    setup: Option<&Setup>,
    findings: &mut Vec<Finding>,
) -> (Section, Option<Vec<Fixture>>) {
    let mut section = Section::new("fixtures", "Fixtures");
    section.note = Some("Each fixture is a fixture record of the shop, with the box it fills in its frame. A job may have none.".to_owned());
    let records: Vec<(String, &super::FixtureRecord)> = env
        .shop
        .map(|shop| {
            shop.jobs
                .fixtures
                .iter()
                .map(|(id, record)| (id.as_str().to_owned(), record))
                .collect()
        })
        .unwrap_or_default();
    let record_choices: Vec<Choice> = records
        .iter()
        .map(|(id, record)| {
            choice(
                id.clone(),
                id.clone(),
                Some(format!(
                    "{}: {}",
                    record.spec.kind.title(),
                    record.spec.description
                )),
            )
        })
        .collect();
    let frame_choices = frames(setup);
    let mut items = Vec::new();
    let mut out = Vec::new();
    let mut ok = true;
    let mut seen = BTreeMap::new();
    for (index, item) in draft.fixtures.iter().enumerate() {
        let mut reader = Reader::new(&item.values, "fixtures", Some(index), findings);
        let record = reader.choice_or(
            "record",
            "Fixture record",
            &record_choices,
            "No fixture record is declared in the shop. Declare one with Declare fixture… under this field.",
        );
        let title = match &record {
            Some(record) => format!("Fixture {}: {record}", index + 1),
            None => format!("Fixture {}", index + 1),
        };
        if let Some(record) = &record {
            if let Some(first) = seen.insert(record.clone(), index) {
                reader.problem(
                    Some("record"),
                    format!(
                        "Fixture {record} is already fixture {}. Name each fixture once.",
                        first + 1
                    ),
                );
            }
        }
        let frame = reader.choice("frame", "Frame", &frame_choices);
        let min = reader.xyz("min", "Lower corner");
        let max = reader.xyz("max", "Upper corner");
        let allow = reader.toggle("allow_stock_contact", CONTACT_LABEL);
        ok &= reader.ok;
        if let (Some(record), Some(frame), Some(min), Some(max)) = (record, frame, min, max) {
            out.push(Fixture {
                record,
                frame,
                min,
                max,
                allow_stock_contact: allow,
            });
        }
        let mut fields =
            vec![
                Field::choice("record", "Fixture record", record_choices.clone())
                    .action(Action::new("declare_fixture", "Declare fixture…", None)),
                Field::choice("frame", "Frame", frame_choices.clone()),
            ];
        fields.extend(xyz("min", "Lower corner", "mm"));
        fields.extend(xyz("max", "Upper corner", "mm"));
        fields.push(Field::toggle("allow_stock_contact", CONTACT_LABEL));
        items.push(Item {
            title,
            fields,
            rows: None,
            stamp: None,
        });
    }
    section.list = Some(ListForm {
        add_title: "Add a fixture",
        remove_title: "Remove this fixture",
        max: MAX_DRAFT_FIXTURES,
        empty: "No fixtures. Add each piece of workholding the tool could reach.",
        items,
    });
    (section, ok.then_some(out))
}

/// A tool's assembly and its station when it reads as a number, as typed.
type ToolName = (String, Option<u32>);

struct Tool {
    assembly: String,
    station: u32,
    sections: Vec<[f64; 4]>,
    /// What the person says, where the tool library does not. None when they
    /// say nothing: the plan then goes by the shape of the cutter's end.
    centre_cutting: Option<bool>,
}

const CENTRE_LABEL: &str = "Cuts at its centre";
const CENTRE_HELP: &str = "The tool library does not say. The maker does: a cutter whose edges stop short of its centre breaks when it is sent straight down into metal, as a pocket starts.";

/// The question whether a cutter cuts at its centre, with what holds while
/// nobody says. `to_a_point` is whether its edges run to a point on its axis.
fn centre_field(to_a_point: bool) -> Field {
    let field = Field::choice(
        "centre_cutting",
        CENTRE_LABEL,
        choices(&[
            (TOGGLE_ON, "Yes: it may go straight down into metal"),
            (TOGGLE_OFF, "No: it is never sent straight down into metal"),
        ]),
    )
    .optional()
    .help(CENTRE_HELP);
    if to_a_point {
        field.unsaid(
            TOGGLE_ON,
            "Not said: it may go straight down into metal",
            "Its edges run to a point on its axis, as a drill's do. Choose No if the maker says it cannot be plunged.",
        )
    } else {
        field.unsaid(
            TOGGLE_OFF,
            "Not said: it is not sent straight down into metal",
            "Its edges do not run to a point on its axis. Choose Yes only when the maker says it can be plunged.",
        )
    }
}

const SECTION_COLUMNS: [(&str, &str, Option<&str>); 4] = [
    ("length", "Length", Some("mm")),
    ("diameter", "Diameter", Some("mm")),
    ("youngs_modulus", "Young's modulus", Some("GPa")),
    ("poissons_ratio", "Poisson's ratio", None),
];

fn nose_of(setup: &Setup) -> Option<ToolSegment> {
    let points = setup.value.get("spindle_nose_mm")?.as_array()?;
    let profile = points
        .iter()
        .map(|p| {
            Some(ProfilePoint {
                z_mm: p.get("z_mm")?.as_f64()?,
                radius_mm: p.get("radius_mm")?.as_f64()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(ToolSegment { profile })
}

fn read_rows(
    item: &DraftItem,
    section: &'static str,
    index: usize,
    what: &str,
    columns: &[&str],
    findings: &mut Vec<Finding>,
) -> Option<Vec<Vec<f64>>> {
    let mut ok = true;
    let mut out = Vec::new();
    if item.rows.len() > MAX_DRAFT_ROWS {
        findings.push(Finding::on(
            section,
            Some(index),
            Some("rows"),
            format!(
                "There are {} {what}s; at most {MAX_DRAFT_ROWS} are allowed.",
                item.rows.len()
            ),
        ));
        return None;
    }
    for (row_index, row) in item.rows.iter().enumerate() {
        let mut values = Vec::new();
        for (column, label) in columns.iter().enumerate() {
            let text = row.get(column).map(|t| t.trim()).unwrap_or("");
            match typed_number(text) {
                Some(value) => values.push(value),
                None => {
                    ok = false;
                    findings.push(Finding::on(
                        section,
                        Some(index),
                        Some("rows"),
                        if text.is_empty() {
                            format!("Enter the {label} of {what} {}.", row_index + 1)
                        } else {
                            format!(
                                "The {label} of {what} {} reads \"{text}\", which is not a number.",
                                row_index + 1
                            )
                        },
                    ));
                }
            }
        }
        out.push(values);
    }
    ok.then_some(out)
}

/// The tools section, the tools when every one reads, and each tool's
/// assembly and station as typed for the operations' tool choices: a tool
/// with problems is still offered. `notes` takes a line for what a tool says
/// that the tool library decides.
fn tools_section(
    env: &EditorEnv,
    draft: &Draft,
    setup: Option<&Setup>,
    findings: &mut Vec<Finding>,
    notes: &mut Vec<String>,
) -> (Section, Option<Vec<Tool>>, Vec<ToolName>) {
    let mut section = Section::new("tools", "Tools");
    section.note = Some("Each tool is an assembly of the shop's tool library, on the station the job expects. Structural sections are needed only for a deflection limit.".to_owned());
    let assemblies: Vec<(String, String)> = env
        .shop
        .map(|shop| {
            shop.tooling
                .assemblies
                .iter()
                .filter(|(_, record)| record.dismantled.is_none())
                .map(|(id, record)| {
                    let cutter = shop.tooling.cutters.get(&record.spec.cutter);
                    let detail = match cutter {
                        Some(cutter) => format!(
                            "{} {}, {} flutes, in holder {}",
                            cutter.spec.kind.as_str(),
                            mm_text(cutter.spec.diameter_mm.get()),
                            cutter.spec.flutes,
                            record.spec.holder
                        ),
                        None => format!("cutter {}", record.spec.cutter),
                    };
                    let loaded = match &record.loaded {
                        Some(loading) => {
                            format!("; in {} station {} now", loading.machine, loading.station)
                        }
                        None => String::new(),
                    };
                    let centre = match cutter.and_then(|c| c.spec.centre_cutting) {
                        Some(true) => "; cuts at its centre",
                        Some(false) => "; does not cut at its centre",
                        None => "",
                    };
                    (id.as_str().to_owned(), format!("{detail}{centre}{loaded}"))
                })
                .collect()
        })
        .unwrap_or_default();
    let assembly_choices: Vec<Choice> = assemblies
        .iter()
        .map(|(id, detail)| choice(id.clone(), id.clone(), Some(detail.clone())))
        .collect();
    let nose = setup.and_then(nose_of);
    let mut items = Vec::new();
    let mut out = Vec::new();
    let mut ok = true;
    let mut seen_assembly = BTreeMap::new();
    let mut seen_station = BTreeMap::new();
    let mut names = Vec::new();
    let labels: Vec<&str> = SECTION_COLUMNS.iter().map(|(_, label, _)| *label).collect();
    if draft.tools.len() > MAX_LIBRARY_TOOLS {
        ok = false;
        findings.push(Finding::general(
            "tools",
            format!(
                "There are {} tools; at most {MAX_LIBRARY_TOOLS} are allowed.",
                draft.tools.len()
            ),
        ));
    }
    if draft.tools.is_empty() {
        ok = false;
        findings.push(Finding::general("tools", "Add at least one tool."));
    }
    for (index, item) in draft.tools.iter().enumerate() {
        if let Some(assembly) = item
            .values
            .get("assembly")
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
        {
            let station = item
                .values
                .get("station")
                .and_then(|s| s.trim().parse().ok());
            names.push((assembly.to_owned(), station));
        }
        let mut reader = Reader::new(&item.values, "tools", Some(index), findings);
        let assembly = reader.choice("assembly", "Tool assembly", &assembly_choices);
        let station = reader.integer("station", "Station", 1, u32::MAX);
        if let Some(assembly) = &assembly {
            if let Some(first) = seen_assembly.insert(assembly.clone(), index) {
                reader.problem(
                    Some("assembly"),
                    format!(
                        "Assembly {assembly} is already tool {}. Name each assembly once.",
                        first + 1
                    ),
                );
            }
        }
        if let Some(station) = station {
            if let Some(first) = seen_station.insert(station, index) {
                reader.problem(
                    Some("station"),
                    format!("Station {station} is already used by tool {}. Give each tool its own station.", first + 1),
                );
            }
        }
        if let (Some(assembly), Some(shop)) = (&assembly, env.shop) {
            // The choices are the shop's assemblies that are not dismantled,
            // so what is left to refuse is a tool the engine cannot build,
            // such as one whose latest measurement is out of tolerance.
            if let (Ok(id), Some(nose)) = (ToolAssemblyId::parse(assembly), &nose) {
                if let Err(error) = shop.tooling.engine_tool(&id, nose) {
                    reader.problem(Some("assembly"), sentence(&error));
                }
            }
        }
        let cutter = assembly
            .as_ref()
            .zip(env.shop)
            .and_then(|(assembly, shop)| {
                let id = ToolAssemblyId::parse(assembly).ok()?;
                let record = shop.tooling.assembly(&id).ok()?;
                shop.tooling.cutter(&record.spec.cutter).ok()
            })
            .map(|cutter| &cutter.spec);
        // Asked only when the tool library does not know.
        let asked = cutter.filter(|spec| !spec.kind.is_drill() && spec.centre_cutting.is_none());
        let centre_cutting = asked.and_then(|_| reader.said("centre_cutting", CENTRE_LABEL));
        ok &= reader.ok;
        let rows = read_rows(item, "tools", index, "section", &labels, findings);
        ok &= rows.is_some();
        if let (Some(assembly), Some(station), Some(rows)) = (assembly.clone(), station, rows) {
            out.push(Tool {
                assembly,
                station,
                sections: rows.into_iter().map(|r| [r[0], r[1], r[2], r[3]]).collect(),
                centre_cutting,
            });
        }
        let title = match (&assembly, station) {
            (Some(assembly), Some(station)) => format!("Tool {}: T{station} {assembly}", index + 1),
            _ => format!("Tool {}", index + 1),
        };
        let mut fields = vec![
            Field::choice("assembly", "Tool assembly", assembly_choices.clone()),
            Field::integer("station", "Station")
                .help("The tool number the program calls, and the station it must be loaded in"),
        ];
        if let Some(spec) = asked {
            fields.push(centre_field(runs_to_a_point(spec)));
        } else if let Some(spec) =
            cutter.filter(|_| entered(&item.values, "centre_cutting").is_some())
        {
            // The app keeps what was said for another tool, and a stored job
            // may say what the library says too.
            notes.push(format!(
                "{title}: what is said here about cutting at its centre is not used. {}",
                match spec.centre_cutting {
                    None => format!("A {} always does.", spec.kind.as_str().replace('_', " ")),
                    Some(does) => format!(
                        "The record of its cutter in the tool library decides, and says that it {}.",
                        if does { "does" } else { "does not" }
                    ),
                }
            ));
        }
        items.push(Item {
            title,
            fields,
            rows: Some(Rows {
                key: "sections",
                title: "Structural sections",
                add_title: "Add a section",
                columns: SECTION_COLUMNS
                    .iter()
                    .map(|(key, label, unit)| Column {
                        key,
                        label,
                        unit: *unit,
                    })
                    .collect(),
                max: MAX_DRAFT_ROWS,
                help: Some("From the tip up to the holder face, so the lengths add up to the stick-out. Needed only when an operation sets a deflection limit."),
            }),
            stamp: None,
        });
    }
    section.list = Some(ListForm {
        add_title: "Add a tool",
        remove_title: "Remove this tool",
        max: MAX_LIBRARY_TOOLS,
        empty: "No tools. Add each tool assembly the operations use.",
        items,
    });
    (section, ok.then_some(out), names)
}

/// An error as a sentence for people.
fn sentence(error: &Error) -> String {
    let mut out = super::capitalised(&error.to_string());
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}

struct Operation {
    id: String,
    tool: String,
    source: String,
    rpm: f64,
    feed: f64,
    plunge: f64,
    deflection: Option<f64>,
    heights: [f64; 3],
    strategy: Value,
}

/// The rows of a rectangle's corners: a pocket's, or a contour's boss.
fn corner_labels(pocket: bool) -> (&'static str, &'static str) {
    if pocket {
        ("Pocket lower corner", "Pocket upper corner")
    } else {
        ("Boss lower corner", "Boss upper corner")
    }
}

fn operation_fields(kind: Option<&str>, tool_choices: &[Choice]) -> (Vec<Field>, Option<Rows>) {
    let mut fields = vec![
        Field::text("id", "Operation id").help("a to z, A to Z, 0 to 9, -, _ and ., up to 64 characters"),
        Field::choice("tool", "Tool", tool_choices.to_vec()),
        Field::choice("kind", "Strategy", choices(&STRATEGIES)),
        Field::choice("source", "Cutting data from", source_choices()),
        Field::number("spindle_rpm", "Spindle speed", "rpm").row("Cutting"),
        Field::number("feed", "Feed", "mm/min").row("Cutting"),
        Field::number("plunge_feed", "Plunge feed", "mm/min").row("Cutting"),
        Field::number("max_deflection", "Deflection limit", "mm")
            .optional()
            .help("Leave blank to not check deflection. A limit needs the tool's structural sections and the material's cutting data."),
        Field::number("top_z", "Top", "mm").row("Heights"),
        Field::number("retract_z", "Retract", "mm").row("Heights"),
        Field::number("clearance_z", "Clearance", "mm").row("Heights"),
    ];
    let mut rows = None;
    match kind {
        Some("face") => {
            fields.extend(xy("min", "Area lower corner"));
            fields.extend(xy("max", "Area upper corner"));
            fields.push(Field::number("bottom_z", "Bottom", "mm").row("Depth"));
            fields.push(Field::number("max_stepdown", "Step-down", "mm").row("Depth"));
            fields.push(Field::number("stepover", "Step-over", "mm").row("Passes"));
            fields.push(Field::number("overhang", "Overhang", "mm").row("Passes"));
        }
        Some("pocket_rect") | Some("contour_rect") => {
            let (low, high) = corner_labels(kind == Some("pocket_rect"));
            fields.extend(xy("min", low));
            fields.extend(xy("max", high));
            fields.push(Field::number("bottom_z", "Bottom", "mm").row("Depth"));
            fields.push(Field::number("max_stepdown", "Step-down", "mm").row("Depth"));
            fields.push(Field::number("stepover", "Step-over", "mm").row("Passes"));
            if kind == Some("contour_rect") {
                fields.push(Field::integer("passes", "Radial passes").row("Passes"));
            }
            fields.push(Field::number("radial_stock", "Radial", "mm").row("Stock to leave"));
            fields.push(Field::number("axial_stock", "Axial", "mm").row("Stock to leave"));
            fields.push(Field::choice(
                "direction",
                "Direction",
                choices(&DIRECTIONS),
            ));
        }
        Some("drill") => {
            fields.push(Field::number("bottom_z", "Bottom", "mm").row("Depth"));
            fields.push(
                Field::number("peck_depth", "Peck depth", "mm")
                    .row("Depth")
                    .optional()
                    .help("Leave blank to drill in one pass"),
            );
            fields.push(Field::choice("retract", "Retract", choices(&RETRACTS)));
            fields.push(
                Field::number("retract_feed", "Retract feed", "mm/min")
                    .optional()
                    .help("Needed for a retract at a feed"),
            );
            rows = Some(Rows {
                key: "holes",
                title: "Holes",
                add_title: "Add a hole",
                columns: vec![
                    Column {
                        key: "x",
                        label: "X",
                        unit: Some("mm"),
                    },
                    Column {
                        key: "y",
                        label: "Y",
                        unit: Some("mm"),
                    },
                ],
                max: MAX_DRAFT_ROWS,
                help: Some("Hole centres in part coordinates, in the order they are drilled"),
            });
        }
        _ => {}
    }
    (fields, rows)
}

fn strategy(kind: &str, reader: &mut Reader, item: &DraftItem, index: usize) -> Option<Value> {
    match kind {
        "face" => {
            let min = reader.xy("min", "Area lower corner");
            let max = reader.xy("max", "Area upper corner");
            let bottom = reader.number("bottom_z", "Bottom");
            let stepdown = reader.number("max_stepdown", "Step-down");
            let stepover = reader.number("stepover", "Step-over");
            let overhang = reader.number("overhang", "Overhang");
            Some(json!({
                "kind": "face",
                "min_xy_mm": min?,
                "max_xy_mm": max?,
                "bottom_z_mm": bottom?,
                "max_stepdown_mm": stepdown?,
                "stepover_mm": stepover?,
                "overhang_mm": overhang?,
            }))
        }
        "pocket_rect" | "contour_rect" => {
            let pocket = kind == "pocket_rect";
            let (low, high) = corner_labels(pocket);
            let min = reader.xy("min", low);
            let max = reader.xy("max", high);
            let bottom = reader.number("bottom_z", "Bottom");
            let stepdown = reader.number("max_stepdown", "Step-down");
            let stepover = reader.number("stepover", "Step-over");
            let passes = if pocket {
                Some(0)
            } else {
                reader.integer("passes", "Radial passes", 1, 1024)
            };
            let radial = reader.number("radial_stock", "Radial stock to leave");
            let axial = reader.number("axial_stock", "Axial stock to leave");
            let direction = reader.choice("direction", "Direction", &choices(&DIRECTIONS));
            let (min, max, bottom, stepdown, stepover, passes, radial, axial, direction) = (
                min?, max?, bottom?, stepdown?, stepover?, passes?, radial?, axial?, direction?,
            );
            Some(if pocket {
                json!({
                    "kind": "pocket_rect",
                    "min_xy_mm": min,
                    "max_xy_mm": max,
                    "bottom_z_mm": bottom,
                    "max_stepdown_mm": stepdown,
                    "stepover_mm": stepover,
                    "radial_stock_to_leave_mm": radial,
                    "axial_stock_to_leave_mm": axial,
                    "direction": direction,
                })
            } else {
                json!({
                    "kind": "contour_rect",
                    "boss_min_xy_mm": min,
                    "boss_max_xy_mm": max,
                    "bottom_z_mm": bottom,
                    "max_stepdown_mm": stepdown,
                    "radial_offset_passes": passes,
                    "stepover_mm": stepover,
                    "radial_stock_to_leave_mm": radial,
                    "axial_stock_to_leave_mm": axial,
                    "direction": direction,
                })
            })
        }
        "drill" => {
            let bottom = reader.number("bottom_z", "Bottom");
            let peck = reader.optional_number("peck_depth", "Peck depth");
            let retract = reader.choice("retract", "Retract", &choices(&RETRACTS));
            let retract = match retract.as_deref() {
                Some("feed") => reader
                    .number("retract_feed", "Retract feed")
                    .map(|feed| json!({"mode": "feed", "feed_mm_min": feed})),
                Some(_) => Some(json!({"mode": "rapid"})),
                None => None,
            };
            let holes = read_rows(
                item,
                "operations",
                index,
                "hole",
                &["X", "Y"],
                reader.findings,
            );
            if holes.is_none() {
                reader.ok = false;
            }
            if holes.as_ref().is_some_and(Vec::is_empty) {
                reader.problem(Some("rows"), "Add at least one hole.".to_owned());
            }
            let mut strategy = json!({
                "kind": "drill",
                "holes_xy_mm": holes?,
                "bottom_z_mm": bottom?,
                "retract": retract?,
            });
            if let (Some(Some(peck)), Value::Object(object)) = (peck, &mut strategy) {
                object.insert("peck_depth_mm".to_owned(), json!(peck));
            }
            peck?;
            Some(strategy)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Cutting numbers from the tool library

/// The cutting number fields the tool library fills, and that a stamp marks
/// as typed for a cutter.
const NUMBER_KEYS: [&str; 5] = [
    "spindle_rpm",
    "feed",
    "plunge_feed",
    "max_stepdown",
    "stepover",
];
/// The numbers one cutting data entry gives one source for.
const SPEED_KEYS: [&str; 3] = ["spindle_rpm", "feed", "plunge_feed"];
/// The strategies that have a step-down and a step-over.
const STEPPED: [&str; 3] = ["face", "pocket_rect", "contour_rect"];
/// The end of the draft value that says which tool one cutting number was
/// typed for: `spindle_rpm_typed_for` holds the operation's tool (its
/// assembly) when the spindle speed was last typed.
const TYPED_FOR: &str = "_typed_for";
/// The stamp written for a number typed while the operation had no tool.
/// No assembly id can be this: ids are lowercase letters, digits, - and _.
const NO_TOOL_STAMP: &str = "(none)";

/// The draft key that holds which tool a cutting number was typed for.
fn typed_for_key(field: &str) -> String {
    format!("{field}{TYPED_FOR}")
}

/// Which cutter a typed number was typed for, as its stamp says.
enum TypedFor {
    Cutter(String),
    /// A tool the shop's library does not hold, by the stamp's text.
    UnknownTool(String),
    /// Typed while the operation had no tool.
    NoTool,
}

impl TypedFor {
    /// The problem on a typed number when the operation's cutter is now
    /// `now`, or none when it was typed for that cutter.
    fn problem(&self, now: &CutterId) -> Option<String> {
        let start = match self {
            Self::Cutter(cutter) if cutter == now.as_str() => return None,
            Self::Cutter(cutter) => format!("This number was typed for cutter {cutter}"),
            Self::UnknownTool(tool) => format!(
                "This number was typed for tool {tool}, which the shop's tool library does not hold"
            ),
            Self::NoTool => "This number was typed before a tool was chosen".to_owned(),
        };
        Some(format!(
            "{start}; the tool is now {now}. Type it again or clear it to use the tool library."
        ))
    }
}
const CUTTING_DATA: &str = "cutting_data";
const NO_CUTTING_DATA: &str = "none";
const FIRST_CHOICE: &str = "The hub's first choice: measured data before simulated before declared, data for this machine before data for any machine, the newest first";

/// What an operation's cutting data is looked up by. Read from the draft's
/// chosen values, whatever other problems the draft has, so a blank field
/// elsewhere does not take the numbers away.
struct Lookup<'a> {
    tooling: Option<&'a crate::tooling::ToolingState>,
    material: Option<String>,
    machine: Option<String>,
    /// For a new version: the cutter of each stored operation, by its id.
    stored_cutters: BTreeMap<String, String>,
}

fn cutter_of(tooling: &crate::tooling::ToolingState, assembly: &str) -> Option<CutterId> {
    let id = ToolAssemblyId::parse(assembly).ok()?;
    tooling.assemblies.get(&id).map(|a| a.spec.cutter.clone())
}

fn lookup<'a>(env: &EditorEnv<'a>, draft: &Draft) -> Lookup<'a> {
    let raw = |key: &str| entered(&draft.values, key);
    let tooling = env.shop.map(|shop| &shop.tooling);
    let material = raw("stock")
        .and_then(|id| crate::ids::StockId::parse(id).ok())
        .and_then(|id| env.shop.and_then(|shop| shop.jobs.stock.get(&id)))
        .map(|record| record.spec.material.clone());
    let machine = raw("machine")
        .filter(|name| env.machines.iter().any(|m| m.name == *name))
        .map(str::to_owned);
    let mut stored_cutters = BTreeMap::new();
    if let (Some(from), Some(tooling)) = (&draft.from, tooling) {
        let source = env.versions.find(&from.job, &from.version).ok();
        if let Some(source) = source.and_then(|place| env.versions.at(&place)) {
            for op in source
                .manifest
                .get("operations")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let text = |key: &str| op.get(key).and_then(Value::as_str);
                if let (Some(id), Some(cutter)) = (
                    text("id"),
                    text("tool_record_id").and_then(|tool| cutter_of(tooling, tool)),
                ) {
                    stored_cutters.insert(id.to_owned(), cutter.as_str().to_owned());
                }
            }
        }
    }
    Lookup {
        tooling,
        material,
        machine,
        stored_cutters,
    }
}

/// A number as the hub writes it in words.
pub(super) fn word(value: f64) -> String {
    format!("{value}")
}

fn machine_words(machine: Option<&str>) -> String {
    match machine {
        Some(machine) => format!("on {machine}"),
        None => "on any machine".to_owned(),
    }
}

/// An entry's numbers in words, as its choice's title.
fn entry_title(spec: &crate::tooling::CuttingDataSpec) -> String {
    let truth = super::capitalised(spec.truth.as_str());
    let mut out = format!(
        "{truth}: {} rpm, feed {}, plunge {} mm/min",
        word(spec.spindle_rpm.get()),
        word(spec.feed_mm_min.get()),
        word(spec.plunge_mm_min.get())
    );
    let mut steps = Vec::new();
    if let Some(down) = spec.stepdown_mm {
        steps.push(format!("step-down {}", word(down.get())));
    }
    if let Some(over) = spec.stepover_mm {
        steps.push(format!("step-over {}", word(over.get())));
    }
    if !steps.is_empty() {
        out.push_str(&format!(", {} mm", steps.join(", ")));
    }
    out
}

/// Which cutter, material and machine an entry is for, where it came from,
/// and who recorded it when.
fn entry_words(cutter: &CutterId, entry: &crate::tooling::CuttingDataRecord) -> String {
    format!(
        "{cutter} in {} {}, {}, recorded {} by {}",
        entry.spec.material,
        machine_words(entry.spec.machine.as_deref()),
        entry.spec.source,
        crate::study::rfc3339(entry.at_ms).get(..10).unwrap_or(""),
        entry.by
    )
}

/// The job file's source for an entry, and the words that say why
/// (decision 17 of docs/22): only data measured on this machine is a
/// measured trial, and a person's declared figure is never maker's data.
fn entry_source(
    entry: &crate::tooling::CuttingDataRecord,
    machine: &str,
) -> (&'static str, String) {
    use crate::tooling::DataTruth;
    match (entry.spec.truth, &entry.spec.machine) {
        (DataTruth::Measured, Some(_)) => (
            "measured_trial",
            format!("Tool library: measured on {machine}, so it is a measured trial"),
        ),
        (DataTruth::Measured, None) => (
            "inferred",
            format!("Tool library: measured, but not on {machine}, so it is given as inferred"),
        ),
        (DataTruth::Simulated, _) => (
            "inferred",
            "Tool library: simulated, so it is given as inferred".to_owned(),
        ),
        (DataTruth::Declared, _) => (
            "inferred",
            "Tool library: declared by a person or from a catalogue, so it is given as inferred, not as maker's data".to_owned(),
        ),
    }
}

/// One operation's cutting data: the `cutting_data` field, the fills it
/// gives (by key: value and where it comes from), and a problem with the
/// entry chosen.
struct OpCutting {
    field: Field,
    fills: Vec<(&'static str, String, String)>,
    problem: Option<String>,
}

/// Every entry of the tool library by its digest, for an entry chosen by
/// hand that no longer fits.
fn entry_by_digest<'t>(
    tooling: &'t crate::tooling::ToolingState,
    digest: &str,
) -> Result<Option<(&'t CutterId, &'t crate::tooling::CuttingDataRecord)>> {
    for (cutter, entries) in &tooling.cutting_data {
        for entry in entries {
            if canonical::digest(entry)?.as_str() == digest {
                return Ok(Some((cutter, entry)));
            }
        }
    }
    Ok(None)
}

fn op_cutting(
    lookup: &Lookup,
    cutter: Option<&CutterId>,
    kind: Option<&str>,
    chosen: Option<&str>,
) -> Result<OpCutting> {
    let none = choice(NO_CUTTING_DATA, "None: type the numbers", None);
    let mut out = OpCutting {
        field: Field::choice(CUTTING_DATA, "Cutting data", vec![none.clone()]).optional(),
        fills: Vec::new(),
        problem: None,
    };
    // Without the cutter, the material and the machine nothing is looked
    // up, and an entry chosen by hand cannot fit.
    let unresolved = |mut out: OpCutting| -> Result<OpCutting> {
        out.field = out.field.help("Choose the tool, the stock and the shop machine first: cutting data is looked up by cutter, material and machine.");
        if let Some(digest) = chosen.filter(|c| *c != NO_CUTTING_DATA) {
            out.problem = Some(not_fitting(lookup.tooling, digest, None)?);
        }
        Ok(out)
    };
    let (Some(tooling), Some(cutter)) = (lookup.tooling, cutter) else {
        return unresolved(out);
    };
    out.field = out.field.action(
        Action::new(
            "record_cutting_data",
            "Record cutting data…",
            lookup.machine.clone(),
        )
        .cutter(Some(cutter.as_str().to_owned()))
        .material(lookup.material.clone()),
    );
    let (Some(material), Some(machine)) = (&lookup.material, &lookup.machine) else {
        return unresolved(out);
    };
    let mut entries = tooling.cutting_data_for(cutter, Some(material), Some(machine));
    // Newest first already; a stable sort keeps that within each kind.
    entries.sort_by_key(|e| (std::cmp::Reverse(e.spec.truth), e.spec.machine.is_none()));
    let keyed = entries
        .into_iter()
        .map(|entry| Ok((canonical::digest(entry)?.as_str().to_owned(), entry)))
        .collect::<Result<Vec<_>>>()?;
    let mut choices: Vec<Choice> = keyed
        .iter()
        .map(|(digest, entry)| {
            choice(
                digest.clone(),
                entry_title(&entry.spec),
                Some(entry_words(cutter, entry).replacen(", ", " · ", 2)),
            )
        })
        .collect();
    choices.push(none);
    let mut field = Field::choice(CUTTING_DATA, "Cutting data", choices).optional();
    field.action = out.field.action.take();
    if keyed.is_empty() {
        let mut others: Vec<String> = Vec::new();
        for entry in tooling.cutting_data_for(cutter, None, None) {
            let text = format!(
                "{cutter} in {} {}",
                entry.spec.material,
                machine_words(entry.spec.machine.as_deref())
            );
            if !others.contains(&text) {
                others.push(text);
            }
        }
        let mut help = format!("The tool library has no cutting data for cutter {cutter} in {material} on {machine} or on any machine.");
        if !others.is_empty() {
            help.push_str(&format!(" It has data for {}.", others.join("; ")));
        }
        help.push_str(
            " Record it with Record cutting data… under this field, or type the numbers.",
        );
        field = field.help(help);
    } else {
        field = field
            .fill(keyed[0].0.clone(), FIRST_CHOICE)
            .help(format!("From the tool library, for cutter {cutter} in {material} on {machine}. Choose None to type every number."));
    }
    out.field = field;
    let entry = match chosen {
        None => keyed.first().map(|(_, entry)| *entry),
        Some(NO_CUTTING_DATA) => None,
        Some(digest) => match keyed.iter().find(|(d, _)| d == digest) {
            Some((_, entry)) => Some(*entry),
            None => {
                out.problem = Some(not_fitting(
                    Some(tooling),
                    digest,
                    Some((cutter, material, machine)),
                )?);
                None
            }
        },
    };
    if let Some(entry) = entry {
        let from = format!(
            "Tool library: {}, {}",
            entry.spec.truth.as_str(),
            entry_words(cutter, entry)
        );
        let spec = &entry.spec;
        let mut numbers = vec![
            ("spindle_rpm", spec.spindle_rpm),
            ("feed", spec.feed_mm_min),
            ("plunge_feed", spec.plunge_mm_min),
        ];
        if kind.is_some_and(|k| STEPPED.contains(&k)) {
            numbers.extend(
                [
                    ("max_stepdown", spec.stepdown_mm),
                    ("stepover", spec.stepover_mm),
                ]
                .into_iter()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
            );
        }
        for (key, value) in numbers {
            out.fills.push((key, word(value.get()), from.clone()));
        }
        let (source, words) = entry_source(entry, machine);
        out.fills.push(("source", source.to_owned(), words));
    }
    Ok(out)
}

/// The problem with an entry chosen by hand that no longer fits.
fn not_fitting(
    tooling: Option<&crate::tooling::ToolingState>,
    digest: &str,
    now: Option<(&CutterId, &str, &str)>,
) -> Result<String> {
    let found = match tooling {
        Some(tooling) => entry_by_digest(tooling, digest)?,
        None => None,
    };
    Ok(match (found, now) {
        (Some((cutter, entry)), Some((now_cutter, material, machine))) => format!(
            "The cutting data chosen is for cutter {cutter} in {} {}, not for this operation's cutter {now_cutter} in {material} on {machine}. Choose again, or leave it blank for the hub's first choice.",
            entry.spec.material,
            machine_words(entry.spec.machine.as_deref())
        ),
        (Some((cutter, entry)), None) => format!(
            "The cutting data chosen is for cutter {cutter} in {} {}. Choose the tool, the stock and the shop machine, then choose again, or leave it blank.",
            entry.spec.material,
            machine_words(entry.spec.machine.as_deref())
        ),
        (None, _) => format!(
            "\"{digest}\" is not one of the choices for the cutting data. Choose one from the list."
        ),
    })
}

fn operations_section(
    draft: &Draft,
    tools: &[ToolName],
    lookup: &Lookup,
    findings: &mut Vec<Finding>,
) -> Result<(Section, Option<Vec<Operation>>)> {
    let mut section = Section::new("operations", "Operations");
    section.note = Some("In the order they run. Each names one of the job's tools, its strategy and its cutting numbers; the engine checks them against the spindle and the tool when the draft is checked. Cutting numbers left blank are filled from the tool library's cutting data for the tool's cutter, the stock's material and the machine.".to_owned());
    let tool_choices: Vec<Choice> = tools
        .iter()
        .map(|(assembly, station)| {
            let title = match station {
                Some(station) => format!("T{station} {assembly}"),
                None => assembly.clone(),
            };
            choice(assembly.clone(), title, None)
        })
        .collect();
    let mut items = Vec::new();
    let mut out = Vec::new();
    let mut ok = true;
    let mut seen = BTreeMap::new();
    if draft.operations.is_empty() {
        ok = false;
        findings.push(Finding::general(
            "operations",
            "Add at least one operation.",
        ));
    }
    let sources = source_choices();
    for (index, item) in draft.operations.iter().enumerate() {
        let raw = |key: &str| entered(&item.values, key);
        let cutter = raw("tool")
            .filter(|tool| tool_choices.iter().any(|c| c.value == *tool))
            .and_then(|tool| lookup.tooling.and_then(|t| cutter_of(t, tool)));
        let kind_raw = raw("kind").filter(|k| STRATEGIES.iter().any(|(v, _)| v == k));
        let cutting = op_cutting(lookup, cutter.as_ref(), kind_raw, raw(CUTTING_DATA))?;
        // Which cutter each typed number was typed for: the tool its stamp
        // names, else the stored operation of a new version, else the
        // cutter in place now. Each number is read on its own, so typing
        // one number again does not vouch for the others.
        let stored_cutter = raw("id").and_then(|id| lookup.stored_cutters.get(id).cloned());
        let moved: BTreeMap<&str, String> = match &cutter {
            Some(now) => NUMBER_KEYS
                .iter()
                .filter(|key| raw(key).is_some())
                .filter_map(|key| {
                    let typed_for = match raw(&typed_for_key(key)) {
                        Some(NO_TOOL_STAMP) => Some(TypedFor::NoTool),
                        Some(tool) => Some(match lookup.tooling.and_then(|t| cutter_of(t, tool)) {
                            Some(cutter) => TypedFor::Cutter(cutter.as_str().to_owned()),
                            None => TypedFor::UnknownTool(tool.to_owned()),
                        }),
                        None => stored_cutter.clone().map(TypedFor::Cutter),
                    };
                    typed_for
                        .and_then(|typed| typed.problem(now))
                        .map(|problem| (*key, problem))
                })
                .collect(),
            None => BTreeMap::new(),
        };
        let mut typed_over = BTreeMap::new();
        let mut speeds_typed_over = false;
        for (key, value, _) in &cutting.fills {
            if !NUMBER_KEYS.contains(key) {
                continue;
            }
            let typed = raw(key).and_then(typed_number);
            let fill = typed_number(value);
            if let (Some(typed), Some(fill)) = (typed, fill) {
                if typed != fill {
                    speeds_typed_over |= SPEED_KEYS.contains(key);
                    if !moved.contains_key(key) {
                        typed_over.insert(
                            *key,
                            (
                                format!(
                                    "You typed {}; the tool library gives {value}.",
                                    word(typed)
                                ),
                                format!("Use {value}"),
                            ),
                        );
                    }
                }
            }
        }
        // One entry gives one source for the speed and feeds; typing over
        // any of them leaves the source to the person.
        let fills: Vec<&(&str, String, String)> = cutting
            .fills
            .iter()
            .filter(|(key, _, _)| !(*key == "source" && speeds_typed_over))
            .collect();
        let fill_values: BTreeMap<String, String> = fills
            .iter()
            .map(|(key, value, _)| ((*key).to_owned(), value.clone()))
            .collect();
        let values = with_fills(&item.values, &fill_values);
        let mut reader = Reader::new(&values, "operations", Some(index), findings);
        let id = reader.text("id", "Operation id");
        if let Some(id) = &id {
            if let Some(first) = seen.insert(id.clone(), index) {
                reader.problem(
                    Some("id"),
                    format!(
                        "Operation {} is already named {id}. Give each operation its own id.",
                        first + 1
                    ),
                );
            }
        }
        let tool = reader.choice_or(
            "tool",
            "Tool",
            &tool_choices,
            "Add a tool to the job first.",
        );
        let kind = reader.choice("kind", "Strategy", &choices(&STRATEGIES));
        if let Some(problem) = &cutting.problem {
            reader.problem(Some(CUTTING_DATA), problem.clone());
        }
        let stepped = kind_raw.is_some_and(|k| STEPPED.contains(&k));
        for (key, problem) in &moved {
            if SPEED_KEYS.contains(key) || stepped {
                reader.problem(Some(key), problem.clone());
            }
        }
        let source = if raw("source").is_none() && speeds_typed_over {
            reader.problem(
                Some("source"),
                "You typed over the tool library's numbers, so choose where these numbers come from."
                    .to_owned(),
            );
            None
        } else {
            reader.choice("source", "Cutting data from", &sources)
        };
        let rpm = reader.number("spindle_rpm", "Spindle speed");
        let feed = reader.number("feed", "Feed");
        let plunge = reader.number("plunge_feed", "Plunge feed");
        let deflection = reader.optional_number("max_deflection", "Deflection limit");
        let top = reader.number("top_z", "Top height");
        let retract = reader.number("retract_z", "Retract height");
        let clearance = reader.number("clearance_z", "Clearance height");
        let strategy = kind
            .as_deref()
            .and_then(|kind| strategy(kind, &mut reader, item, index));
        ok &= reader.ok;
        if let (
            true,
            Some(id),
            Some(tool),
            Some(source),
            Some(rpm),
            Some(feed),
            Some(plunge),
            Some(deflection),
            Some(top),
            Some(retract),
            Some(clearance),
            Some(strategy),
        ) = (
            reader.ok,
            id.clone(),
            tool,
            source,
            rpm,
            feed,
            plunge,
            deflection,
            top,
            retract,
            clearance,
            strategy,
        ) {
            out.push(Operation {
                id,
                tool,
                source,
                rpm,
                feed,
                plunge,
                deflection,
                heights: [clearance, retract, top],
                strategy,
            });
        }
        let (fields, rows) = operation_fields(kind.as_deref(), &tool_choices);
        let mut with_cutting = Vec::with_capacity(fields.len() + 1);
        let mut cutting_field = Some(cutting.field);
        for field in fields {
            let key = field.key.clone();
            let field = match fills.iter().find(|(k, _, _)| *k == key) {
                Some((_, value, from)) => {
                    let filled = field.fill(value.clone(), from.clone());
                    match typed_over.remove(key.as_str()) {
                        Some((note, use_text)) => filled.typed_over(note, use_text),
                        None => filled,
                    }
                }
                None => field,
            };
            with_cutting.push(field);
            if key == "kind" {
                with_cutting.extend(cutting_field.take());
            }
        }
        let kind_title = STRATEGIES
            .iter()
            .find(|(value, _)| Some(*value) == kind.as_deref())
            .map(|(_, title)| *title);
        let title = match (&id, kind_title) {
            (Some(id), Some(kind)) => {
                format!("Operation {}: {id}, {}", index + 1, in_sentence(kind))
            }
            (Some(id), None) => format!("Operation {}: {id}", index + 1),
            _ => format!("Operation {}", index + 1),
        };
        items.push(Item {
            title,
            fields: with_cutting,
            rows,
            stamp: Some(Stamp {
                from: "tool",
                none: NO_TOOL_STAMP,
                keys: NUMBER_KEYS
                    .iter()
                    .map(|key| (*key, typed_for_key(key)))
                    .collect(),
            }),
        });
    }
    section.list = Some(ListForm {
        add_title: "Add an operation",
        remove_title: "Remove this operation",
        max: MAX_DRAFT_OPERATIONS,
        empty: "No operations. Add the first one.",
        items,
    });
    Ok((section, ok.then_some(out)))
}

/// The values a draft item is read with: what was typed, and each fill
/// where it is blank.
pub(super) fn with_fills(
    values: &BTreeMap<String, String>,
    fills: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = values.clone();
    for (key, fill) in fills {
        if out.get(key).is_none_or(|v| v.trim().is_empty()) {
            out.insert(key.clone(), fill.clone());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The job file

#[allow(clippy::too_many_arguments)]
fn compose(
    tenant: &TenantId,
    job: &JobPart,
    machine: &str,
    setup: &Setup,
    offset: &WorkOffset,
    stock: &Stock,
    target: &Target,
    fixtures: &[Fixture],
    tools: &[Tool],
    operations: &[Operation],
) -> Result<(Vec<u8>, Value)> {
    let mut dialect = setup.value.get("dialect").cloned().unwrap_or(Value::Null);
    if let Value::Object(object) = &mut dialect {
        object.insert("work_coordinate_code".to_owned(), json!(offset.code));
    }
    let mut stock_value = json!({
        "record_id": stock.record,
        "shape": {"kind": "box", "inner": stock.inner, "outer": stock.outer},
        "divisions": stock.divisions,
    });
    if let (Some([band, cell]), Value::Object(object)) = (stock.refinement, &mut stock_value) {
        object.insert(
            "refinement".to_owned(),
            json!({"band_mm": band, "max_cell_mm": cell}),
        );
    }
    let fixtures: Vec<Value> = fixtures
        .iter()
        .map(|f| {
            json!({
                "record_id": f.record,
                "frame": frame_value(&f.frame),
                "min_mm": f.min,
                "max_mm": f.max,
                "allow_stock_contact": f.allow_stock_contact,
            })
        })
        .collect();
    let operations: Vec<Value> = operations
        .iter()
        .map(|op| {
            let mut cutting = json!({
                "source": op.source,
                "spindle_rpm": op.rpm,
                "feed_mm_min": op.feed,
                "plunge_feed_mm_min": op.plunge,
            });
            if let (Some(limit), Value::Object(object)) = (op.deflection, &mut cutting) {
                object.insert("max_deflection_mm".to_owned(), json!(limit));
            }
            json!({
                "id": op.id,
                "tool_record_id": op.tool,
                "cutting": cutting,
                "heights": {"clearance_z_mm": op.heights[0], "retract_z_mm": op.heights[1], "top_z_mm": op.heights[2]},
                "strategy": op.strategy,
            })
        })
        .collect();
    let mut manifest = json!({
        "tenant": tenant,
        "job_id": job.job,
        "revision": job.revision,
        "machine_profile_id": setup.value.get("machine_profile_id"),
        "machine_profile_version": setup.value.get("machine_profile_version"),
        "machine_profile": setup.value.get("machine_profile"),
        "spindle_limits": setup.value.get("spindle_limits"),
        "dialect": dialect,
        "work_offset": {"origin_mm": offset.origin, "x_axis": offset.x_axis, "z_axis": offset.z_axis},
        "stock": stock_value,
        "target": {"inner": target.inner, "outer": target.outer, "check_leftover": target.check_leftover},
        "fixtures": fixtures,
        "tools": [],
        "home_position_part_mm": offset.home,
        "tool_axis_part": [0.0, 0.0, 1.0],
        "verification_subdivisions": stock.subdivisions,
        "operations": operations,
    });
    if let (Some(material), Value::Object(object)) = (&stock.material, &mut manifest) {
        object.insert("material_cutting".to_owned(), material.clone());
    }
    let library: Vec<Value> = tools
        .iter()
        .map(|tool| {
            let mut value = json!({"assembly": tool.assembly, "station": tool.station});
            if let (Some(said), Value::Object(object)) = (tool.centre_cutting, &mut value) {
                object.insert("centre_cutting".to_owned(), json!(said));
            }
            if !tool.sections.is_empty() {
                if let Value::Object(object) = &mut value {
                    object.insert(
                        "structural_sections".to_owned(),
                        tool.sections
                            .iter()
                            .map(|[l, d, e, p]| {
                                json!({"length_mm": l, "diameter_mm": d, "youngs_modulus_gpa": e, "poissons_ratio": p})
                            })
                            .collect(),
                    );
                    // The order matters only when there is one.
                    if tool.sections.len() > 1 {
                        object.insert("structural_sections_from".to_owned(), json!("tip"));
                    }
                }
            }
            value
        })
        .collect();
    let file = json!({
        "format": JOB_FILE_FORMAT,
        "machine": machine,
        "spindle_nose_mm": setup.value.get("spindle_nose_mm"),
        "library_tools": library,
        "manifest": manifest,
    });
    Ok((canonical::to_bytes(&file)?, file))
}

/// The section rows a new version takes from a stored tool, or why it takes
/// none. Rows the form took from the gauge line down must not be read again
/// as running from the tip up, so a list that does not say which it is has to
/// be entered again.
fn carried_sections(
    tool: &super::LibraryToolSpec,
) -> std::result::Result<Vec<Vec<String>>, String> {
    let sections = &tool.structural_sections;
    if sections_order_unsaid(sections, tool.structural_sections_from) {
        let listed: Vec<String> = sections
            .iter()
            .map(|section| {
                format!(
                    "{} long and {} across",
                    mm_text(section.length_mm.get()),
                    mm_text(section.diameter_mm.get())
                )
            })
            .collect();
        return Err(format!(
            "the structural sections of {} do not say which end they start from: the form used to ask for them from the gauge line down, and the check read them from the tip up. They are left out here. Enter them again from the tip up to the holder face. That version lists {}.",
            tool.assembly,
            listed.join(", then ")
        ));
    }
    Ok(sections
        .iter()
        .map(|section| {
            [
                section.length_mm,
                section.diameter_mm,
                section.youngs_modulus_gpa,
                section.poissons_ratio,
            ]
            .map(|number| format!("{}", number.get()))
            .to_vec()
        })
        .collect())
}

/// Where an import refusal belongs, by what it names.
fn import_section(error: &Error) -> &'static str {
    let what = match error {
        Error::Invalid { what, .. } | Error::NotFound { what, .. } => *what,
        _ => "",
    };
    match what {
        "machine profile" | "spindle nose" => "machine",
        "tool assembly" | "library tools" | "cutter" | "holder" | "cutter serial" | "station" => {
            "tools"
        }
        "stock id" => "stock",
        "fixture id" => "fixtures",
        _ => "job",
    }
}

/// The draft key an operation's manifest field is shown against.
fn operation_key(field: &str) -> &'static str {
    match field {
        "spindle_rpm" => "spindle_rpm",
        "plunge_feed_mm_min" => "plunge_feed",
        "retract_feed_mm_min" => "retract_feed",
        "feed_mm_min" => "feed",
        "max_deflection_mm" => "max_deflection",
        "heights" | "top_z_mm" | "retract_z_mm" | "clearance_z_mm" => "top_z",
        "bottom_z_mm" => "bottom_z",
        "max_stepdown_mm" => "max_stepdown",
        "stepover_mm" => "stepover",
        "overhang_mm" => "overhang",
        "min_xy_mm" | "boss_min_xy_mm" | "max_xy_mm" | "boss_max_xy_mm" => "min_x",
        "radial_offset_passes" => "passes",
        "stock_to_leave" | "radial_stock_to_leave_mm" => "radial_stock",
        "axial_stock_to_leave_mm" => "axial_stock",
        "peck_depth_mm" => "peck_depth",
        "retract" => "retract",
        "holes" => "rows",
        "tool_record_id" => "tool",
        "id" => "id",
        _ => "kind",
    }
}

fn place_problem(problem: ManifestProblem, draft: &Draft, findings: &mut Vec<Finding>) {
    let find = |list: &[DraftItem], key: &str, value: &str| {
        list.iter()
            .position(|item| item.values.get(key).map(|v| v.trim()) == Some(value))
    };
    let (section, item, field) = match &problem.place {
        ProblemPlace::Job => ("job", None, None),
        ProblemPlace::Setup => ("machine", None, Some("setup")),
        ProblemPlace::WorkOffset => ("work_offset", None, None),
        ProblemPlace::Home => ("work_offset", None, Some("home_z")),
        ProblemPlace::Stock => ("stock", None, None),
        ProblemPlace::Subdivisions => ("stock", None, Some("verification_subdivisions")),
        ProblemPlace::Material => ("stock", None, Some("material")),
        ProblemPlace::Fixture(id) => ("fixtures", find(&draft.fixtures, "record", id), None),
        ProblemPlace::Tool(id) => ("tools", find(&draft.tools, "assembly", id), None),
        ProblemPlace::Operations => ("operations", None, None),
        ProblemPlace::Operation { id, field } => {
            let item = find(&draft.operations, "id", id);
            (
                "operations",
                item,
                item.and(field.as_deref().map(operation_key)),
            )
        }
    };
    findings.push(Finding::on(section, item, field, problem.text));
}

/// Runs the import's own checks on a composed job file and, when the hub
/// has one, the compile check, putting each problem in `findings`. Gives the
/// job file when the import accepts it, whether the check passed, and
/// whether it planned the toolpaths.
fn check_composed(
    env: &EditorEnv,
    draft: &Draft,
    bytes: Vec<u8>,
    file: &Value,
    findings: &mut Vec<Finding>,
) -> Result<(Option<Vec<u8>>, Option<bool>, bool)> {
    if bytes.len() > MAX_JOB_FILE_BYTES {
        findings.push(Finding::general("job", format!("The job file would be {} bytes, more than the {MAX_JOB_FILE_BYTES} byte limit. Use fewer holes or operations.", bytes.len())));
        return Ok((None, None, false));
    }
    let checked = match check_import(env.cam, env.tenant, env.state, env.shop, &bytes) {
        Ok(Some(checked)) => checked,
        // The composed file always names a shop machine, so this is a hub
        // with no shop; the machine section has said so already.
        Ok(None) => {
            findings.push(Finding::general("machine", super::NO_SHOP));
            return Ok((None, None, false));
        }
        Err(error) => {
            findings.push(Finding::general(import_section(&error), sentence(&error)));
            return Ok((None, None, false));
        }
    };
    let content = meaning(file)?;
    // Compared with the job's latest version only: a draft that is an
    // earlier one again is how a person goes back to it.
    let job = JobId::parse(&checked.summary.job_id)?;
    if let Some(number) = env.versions.same_as_latest(&job, &content)? {
        findings.push(Finding::general(
            "job",
            format!(
                "This is the same job file as version {number} of job {job}: nothing has changed."
            ),
        ));
    }
    let (compiled, planned) = match env.check {
        Some(check) => {
            let answer = check.check(&checked.resolved)?;
            let compiled = answer.problem.is_none();
            if let Some(problem) = answer.problem {
                place_problem(problem, draft, findings);
            }
            (Some(compiled), answer.planned)
        }
        None => (None, false),
    };
    Ok((Some(bytes), compiled, planned))
}

/// The editor's answer for a draft: the form, every problem against its
/// field, and, when nothing is wrong, the job file that recording sends to
/// `job.import`.
pub fn answer(env: &EditorEnv, draft: &Draft) -> Result<ToolResult> {
    answer_with(env, draft, None)
}

/// The answer for a draft filled from a stored version, for "New version":
/// its notes are the ones filling it gave.
pub fn answer_for_version(env: &EditorEnv, source: &StoredVersion) -> Result<ToolResult> {
    let (draft, notes) = draft_from(env, source)?;
    answer_with(env, &draft, Some(headed_notes(env, source, notes)))
}

/// `notes` are a new version's notes when the caller has them already;
/// otherwise they are read from the version the draft names.
fn answer_with(env: &EditorEnv, draft: &Draft, notes: Option<Vec<String>>) -> Result<ToolResult> {
    if draft.format != DRAFT_FORMAT {
        return Err(Error::invalid(
            "job draft",
            format!(
                "its format is {:?}, and only {DRAFT_FORMAT} is read",
                draft.format
            ),
        ));
    }
    if draft.fixtures.len() > MAX_DRAFT_FIXTURES {
        return Err(Error::invalid(
            "job draft",
            format!(
                "it has {} fixtures; at most {MAX_DRAFT_FIXTURES} are allowed",
                draft.fixtures.len()
            ),
        ));
    }
    if draft.operations.len() > MAX_DRAFT_OPERATIONS {
        return Err(Error::invalid(
            "job draft",
            format!(
                "it has {} operations; at most {MAX_DRAFT_OPERATIONS} are allowed",
                draft.operations.len()
            ),
        ));
    }
    let mut notes = match (notes, &draft.from) {
        (Some(notes), _) => notes,
        (None, Some(from)) => source_notes(env, from)?,
        (None, None) => Vec::new(),
    };
    let setups = setups(env)?;
    let materials = materials(env)?;
    let mut findings = Vec::new();
    let (job_form, job) = job_section(env, draft, &mut findings);
    let (machine_form, machine) = machine_section(env, draft, &setups, &mut findings)?;
    let setup = machine.as_ref().map(|(_, setup)| *setup);
    let (offset_form, offset) = work_offset_section(draft, &mut findings);
    let (stock_form, stock) = stock_section(env, draft, &materials, &mut findings);
    let (target_form, target) = target_section(draft, &mut findings);
    if let (Some(job), Some(target)) = (&job, &target) {
        part_size_finding(env, job, target, &mut findings);
    }
    let (fixtures_form, fixtures) = fixtures_section(env, draft, setup, &mut findings);
    let (tools_form, tools, tool_names) =
        tools_section(env, draft, setup, &mut findings, &mut notes);
    let lookup = lookup(env, draft);
    let (operations_form, operations) =
        operations_section(draft, &tool_names, &lookup, &mut findings)?;
    let sections = vec![
        job_form,
        machine_form,
        offset_form,
        stock_form,
        target_form,
        fixtures_form,
        tools_form,
        operations_form,
    ];
    notes.extend(draft_keys(draft, &sections, &mut findings));
    notes.extend(env.versions.notes());
    // The field says it too; a caller that reads only the notes and problems
    // is told as well.
    notes.extend(
        job.as_ref()
            .and_then(|job| env.state.superseded_text(&job.revision)),
    );

    let mut job_file = None;
    let mut compiled = None;
    let mut planned = false;
    if let (
        Some(job),
        Some((machine, setup)),
        Some(offset),
        Some(stock),
        Some(target),
        Some(fixtures),
        Some(tools),
        Some(operations),
    ) = (
        &job,
        &machine,
        &offset,
        &stock,
        &target,
        &fixtures,
        &tools,
        &operations,
    ) {
        if findings.is_empty() {
            let (bytes, file) = compose(
                env.tenant, job, machine, setup, offset, stock, target, fixtures, tools, operations,
            )?;
            (job_file, compiled, planned) =
                check_composed(env, draft, bytes, &file, &mut findings)?;
        }
    }
    let ready = findings.is_empty() && job_file.is_some();
    let job_file = job_file.filter(|_| ready);
    let job_word = job.as_ref().map(|j| j.job.to_string());
    let record_title = match &job {
        Some(JobPart {
            job,
            existing: Some(n),
            ..
        }) => format!("Record version {} of job {job}", n + 1),
        Some(JobPart { job, .. }) => format!("Record job {job}"),
        None => "Record the job".to_owned(),
    };
    let problems = findings.len();
    let ready_text = if ready {
        match compiled {
            Some(true) if planned => "Ready to record. The hub composed the job file, ran the import's checks on it, compiled it and planned its toolpaths within the machine's travel as a run does. Collisions with the stock and fixtures are checked when the job runs.".to_owned(),
            Some(true) => "Ready to record. The hub composed the job file, ran the import's checks on it and compiled it as a run's first stage does. The job is too large to plan here, so travel and collisions are checked when the job runs.".to_owned(),
            _ => "Ready to record. The hub composed the job file and ran the import's checks on it. This hub cannot compile it, so compile problems show only when the job runs.".to_owned(),
        }
    } else if problems == 1 {
        "1 problem to fix before the job can be recorded.".to_owned()
    } else {
        format!("{problems} problems to fix before the job can be recorded.")
    };
    let summary = match &job_word {
        Some(job) => format!("Draft of job {job}: {ready_text}"),
        None => format!("New job draft: {ready_text}"),
    };
    let version = job_file.as_ref().map(|b| Digest::of(b));
    let job_text = job_file
        .map(String::from_utf8)
        .transpose()
        .map_err(|_| Error::invalid("job file", "it is not UTF-8"))?;
    let title = match &draft.from {
        Some(from) => format!("New version of job {}", from.job),
        None => "New job".to_owned(),
    };
    let words = json!({
        "title": title,
        "optional": "optional",
        "choose": "Choose…",
        "waiting": "Waiting for the hub to read this item.",
        "checking": "Asking the hub about the draft as it is now…",
    });
    Ok(ToolResult::success(summary)
        .meta("words", words)
        .meta("draft", serde_json::to_value(draft)?)
        .meta("sections", serde_json::to_value(&sections)?)
        .meta("findings", serde_json::to_value(&findings)?)
        .meta("notes", notes)
        .meta("ready", ready)
        .meta("ready_text", ready_text)
        .meta("compiled", compiled)
        .meta("planned", planned)
        .meta("record_title", record_title)
        .meta("job", job_word)
        .meta("version", version.map(|d| d.as_str().to_owned()))
        .meta("job_file", job_text))
}

// ---------------------------------------------------------------------------
// New version: a draft filled from a stored version

fn put(values: &mut BTreeMap<String, String>, key: &str, value: impl Into<String>) {
    values.insert(key.to_owned(), value.into());
}

/// A point's first `count` axes, each under `{prefix}_x` and so on.
fn put_axes(
    values: &mut BTreeMap<String, String>,
    prefix: &str,
    value: Option<&Value>,
    count: usize,
) {
    for (index, axis) in AXES.iter().take(count).enumerate() {
        if let Some(v) = value.and_then(|v| v.get(index)) {
            put(values, &format!("{prefix}_{axis}"), number_text(v));
        }
    }
}

fn put_xyz(values: &mut BTreeMap<String, String>, prefix: &str, value: Option<&Value>) {
    put_axes(values, prefix, value, 3);
}

fn put_xy(values: &mut BTreeMap<String, String>, prefix: &str, value: Option<&Value>) {
    put_axes(values, prefix, value, 2);
}

fn put_number(values: &mut BTreeMap<String, String>, key: &str, value: Option<&Value>) {
    if let Some(v) = value.filter(|v| !v.is_null()) {
        put(values, key, number_text(v));
    }
}

/// The notes for a draft filled from a stored version: which version, and
/// what the editor could not carry over. Read again on every answer, so they
/// stay in front of the person until the draft is recorded.
fn source_notes(env: &EditorEnv, from: &DraftSource) -> Result<Vec<String>> {
    let place = env.versions.find(&from.job, &from.version)?;
    // One that cannot be read is a note of its own; the draft goes on.
    let Some(source) = env.versions.at(&place) else {
        return Ok(Vec::new());
    };
    let (_, notes) = draft_from(env, &source)?;
    Ok(headed_notes(env, &source, notes))
}

/// What filling from a stored version could not carry over, after the line
/// that names the version.
fn headed_notes(env: &EditorEnv, source: &StoredVersion, mut notes: Vec<String>) -> Vec<String> {
    notes.insert(
        0,
        format!(
            "Filled from version {} of job {}. {}Change what the next version changes, then record it.",
            source.number,
            source.job,
            newer_text(env, source).unwrap_or_default()
        ),
    );
    notes
}

/// Which versions of the job were recorded after `source`, and by whom, for a
/// draft filled from `source`: recorded as it is, it puts back what they
/// changed. It is not refused, since that is how a person goes back.
fn newer_text(env: &EditorEnv, source: &StoredVersion) -> Option<String> {
    let versions = &env.state.jobs.jobs.get(&source.job)?.versions;
    let last = versions.len();
    let by = &versions.last().filter(|_| last > source.number)?.by;
    Some(if last == source.number + 1 {
        format!(
            "Version {last} was recorded since, by {by}; what it changed is not filled in here. "
        )
    } else {
        format!(
            "Versions {} to {last} were recorded since, the last by {by}; what they changed is not filled in here. ",
            source.number + 1
        )
    })
}

/// A draft filled from a stored version, and what the editor could not carry
/// over, worded for people.
pub fn draft_from(env: &EditorEnv, source: &StoredVersion) -> Result<(Draft, Vec<String>)> {
    let mut draft = Draft::empty();
    draft.from = Some(DraftSource {
        job: source.job.clone(),
        version: source.version.clone(),
    });
    let mut notes = Vec::new();
    let m = &source.manifest;
    let v = &mut draft.values;
    put(v, "job_id", source.job.as_str());
    if let Some(revision) = m.get("revision").and_then(Value::as_str) {
        if let Some(content) = Digest::parse(revision)
            .ok()
            .and_then(|d| env.state.revisions.get(&d))
        {
            put(v, "part", content.part.as_str());
        }
        put(v, "revision", revision);
    }
    match &source.file.machine {
        Some(machine) => put(v, "machine", machine.clone()),
        None => notes.push("This version is a bare manifest: it names no shop machine. Choose the machine and its setup.".to_owned()),
    }
    if let Some((machine, id, value)) = setup_of(source)? {
        let declared = declared_setups(env)?;
        match declared_like(&declared, &machine, &numbers_as_floats(&value)) {
            Some(declared) => {
                put(v, "setup", declared.key.clone());
                if let SetupSource::Declared { id, .. } = &declared.source {
                    notes.push(format!(
                        "The setup of version {} is the same as declared setup {id}, so that one is chosen.",
                        source.number
                    ));
                }
            }
            None => put(v, "setup", id.as_str()),
        }
    }
    let dialect = m.get("dialect");
    if let Some(code) = dialect
        .and_then(|d| d.get("work_coordinate_code"))
        .and_then(Value::as_str)
    {
        put(v, "work_coordinate_code", code);
    }
    let offset = m.get("work_offset");
    put_xyz(v, "origin", offset.and_then(|o| o.get("origin_mm")));
    put_xyz(v, "x_axis", offset.and_then(|o| o.get("x_axis")));
    put_xyz(v, "z_axis", offset.and_then(|o| o.get("z_axis")));
    put_xyz(v, "home", m.get("home_position_part_mm"));
    let stock = m.get("stock");
    if let Some(record) = stock
        .and_then(|s| s.get("record_id"))
        .and_then(Value::as_str)
    {
        put(v, "stock", record);
    }
    let shape = stock.and_then(|s| s.get("shape"));
    if shape.and_then(|s| s.get("kind")).and_then(Value::as_str) == Some("box") {
        let corner = |which: &str, at: usize| -> Option<[f64; 3]> {
            let point = shape?.get(which)?.get(at)?;
            Some([
                point.get(0)?.as_f64()?,
                point.get(1)?.as_f64()?,
                point.get(2)?.as_f64()?,
            ])
        };
        put_xyz(
            v,
            "corner",
            shape.and_then(|s| s.get("outer")).and_then(|o| o.get(0)),
        );
        if let (Some(o0), Some(o1), Some(i0), Some(i1)) = (
            corner("outer", 0),
            corner("outer", 1),
            corner("inner", 0),
            corner("inner", 1),
        ) {
            let margin = decimal_difference(i0[0], o0[0]);
            let uniform = (0..3).all(|a| {
                (decimal_difference(i0[a], o0[a]) - margin).abs() < 1e-9
                    && (decimal_difference(o1[a], i1[a]) - margin).abs() < 1e-9
            });
            if uniform {
                put(v, "inner_margin", format!("{margin}"));
            } else {
                notes.push("The stock's inner box in this version is not the outer box less one margin on every face. Enter the inner margin.".to_owned());
            }
            let record = stock
                .and_then(|s| s.get("record_id"))
                .and_then(Value::as_str)
                .and_then(|id| crate::ids::StockId::parse(id).ok())
                .and_then(|id| env.shop.and_then(|shop| shop.jobs.stock.get(&id)));
            if let Some(StockShape::Box { size_mm }) = record.map(|r| &r.spec.shape) {
                let size = [0, 1, 2].map(|a| decimal_difference(o1[a], o0[a]));
                if (0..3).any(|a| (size[a] - size_mm[a].get()).abs() > 1e-9) {
                    notes.push(format!(
                        "The stock in this version is {} by {} by {} mm; its record is {}. The new version takes the record's size.",
                        size[0], size[1], size[2], record.map(|r| r.spec.shape.text()).unwrap_or_default()
                    ));
                }
            }
        }
    } else if shape.is_some() {
        notes.push(
            "This version's stock is a round bar. The editor places box stock only; choose a box."
                .to_owned(),
        );
    }
    if let Some(divisions) = stock.and_then(|s| s.get("divisions")) {
        for (index, axis) in ["x", "y", "z"].iter().enumerate() {
            put_number(v, &format!("divisions_{axis}"), divisions.get(index));
        }
    }
    match stock
        .and_then(|s| s.get("refinement"))
        .filter(|r| !r.is_null())
    {
        Some(refinement) => {
            put(v, "refine", TOGGLE_ON);
            put_number(v, "band", refinement.get("band_mm"));
            put_number(v, "max_cell", refinement.get("max_cell_mm"));
        }
        None => put(v, "refine", TOGGLE_OFF),
    }
    put_number(
        v,
        "verification_subdivisions",
        m.get("verification_subdivisions"),
    );
    match m.get("material_cutting").filter(|v| !v.is_null()) {
        Some(material) => {
            let declared = declared_materials(env);
            match declared_material_like(&declared, &numbers_as_floats(material)) {
                Some(Material {
                    key,
                    source: MaterialSource::Declared { id, .. },
                    ..
                }) => {
                    put(v, "material", key.clone());
                    notes.push(format!(
                        "The cutting data of the material in version {} is the same as declared force data {id}, so that one is chosen.",
                        source.number
                    ));
                }
                _ => put(v, "material", canonical::digest(material)?.as_str()),
            }
        }
        None => put(v, "material", NO_MATERIAL),
    }
    let target = m.get("target");
    let corner = |which: &str, at: usize| target.and_then(|t| t.get(which)).and_then(|b| b.get(at));
    put_xyz(v, "inner_min", corner("inner", 0));
    put_xyz(v, "inner_max", corner("inner", 1));
    put_xyz(v, "outer_min", corner("outer", 0));
    put_xyz(v, "outer_max", corner("outer", 1));
    let leftover = target
        .and_then(|t| t.get("check_leftover"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    put(
        v,
        "check_leftover",
        if leftover { TOGGLE_ON } else { TOGGLE_OFF },
    );
    for fixture in m
        .get("fixtures")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let mut item = DraftItem::default();
        let iv = &mut item.values;
        if let Some(id) = fixture.get("record_id").and_then(Value::as_str) {
            put(iv, "record", id);
        }
        if let Some(frame) = fixture.get("frame") {
            put(iv, "frame", frame_word(frame));
        }
        put_xyz(iv, "min", fixture.get("min_mm"));
        put_xyz(iv, "max", fixture.get("max_mm"));
        let allow = fixture
            .get("allow_stock_contact")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        put(
            iv,
            "allow_stock_contact",
            if allow { TOGGLE_ON } else { TOGGLE_OFF },
        );
        draft.fixtures.push(item);
    }
    if m.get("allowed_body_contacts")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        notes.push("This version allows contact between fixtures. The editor does not carry that over: the new version allows none.".to_owned());
    }
    if m.get("rotary_workpieces")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        notes.push(
            "This version declares rotary workpieces. The editor does not carry them over."
                .to_owned(),
        );
    }
    for tool in &source.file.library_tools {
        let mut item = DraftItem::default();
        put(&mut item.values, "assembly", tool.assembly.as_str());
        put(&mut item.values, "station", tool.station.to_string());
        if let Some(said) = tool.centre_cutting {
            put(
                &mut item.values,
                "centre_cutting",
                if said { TOGGLE_ON } else { TOGGLE_OFF },
            );
        }
        match carried_sections(tool) {
            Ok(rows) => item.rows = rows,
            Err(left_out) => notes.push(format!("In version {}, {left_out}", source.number)),
        }
        draft.tools.push(item);
    }
    for typed in m
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = typed
            .get("record_id")
            .and_then(Value::as_str)
            .unwrap_or("?");
        notes.push(format!("Tool {id} is typed in this version, not taken from the tool library. The editor offers library tools only, so it is left out; operations that use it need another tool."));
    }
    for op in m
        .get("operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let mut item = DraftItem::default();
        let iv = &mut item.values;
        let text = |key: &str| op.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        put(iv, "id", text("id"));
        put(iv, "tool", text("tool_record_id"));
        let cutting = op.get("cutting");
        if let Some(source) = cutting
            .and_then(|c| c.get("source"))
            .and_then(Value::as_str)
        {
            put(iv, "source", source);
        }
        put_number(
            iv,
            "spindle_rpm",
            cutting.and_then(|c| c.get("spindle_rpm")),
        );
        put_number(iv, "feed", cutting.and_then(|c| c.get("feed_mm_min")));
        put_number(
            iv,
            "plunge_feed",
            cutting.and_then(|c| c.get("plunge_feed_mm_min")),
        );
        put_number(
            iv,
            "max_deflection",
            cutting.and_then(|c| c.get("max_deflection_mm")),
        );
        let heights = op.get("heights");
        put_number(iv, "top_z", heights.and_then(|h| h.get("top_z_mm")));
        put_number(iv, "retract_z", heights.and_then(|h| h.get("retract_z_mm")));
        put_number(
            iv,
            "clearance_z",
            heights.and_then(|h| h.get("clearance_z_mm")),
        );
        let s = op.get("strategy");
        let get = |key: &str| s.and_then(|s| s.get(key));
        let kind = get("kind").and_then(Value::as_str).unwrap_or("");
        put(iv, "kind", kind);
        match kind {
            "face" => {
                put_xy(iv, "min", get("min_xy_mm"));
                put_xy(iv, "max", get("max_xy_mm"));
                put_number(iv, "overhang", get("overhang_mm"));
            }
            "pocket_rect" => {
                put_xy(iv, "min", get("min_xy_mm"));
                put_xy(iv, "max", get("max_xy_mm"));
            }
            "contour_rect" => {
                put_xy(iv, "min", get("boss_min_xy_mm"));
                put_xy(iv, "max", get("boss_max_xy_mm"));
                put_number(iv, "passes", get("radial_offset_passes"));
            }
            _ => {}
        }
        put_number(iv, "bottom_z", get("bottom_z_mm"));
        put_number(iv, "max_stepdown", get("max_stepdown_mm"));
        put_number(iv, "stepover", get("stepover_mm"));
        put_number(iv, "radial_stock", get("radial_stock_to_leave_mm"));
        put_number(iv, "axial_stock", get("axial_stock_to_leave_mm"));
        if let Some(direction) = get("direction").and_then(Value::as_str) {
            put(iv, "direction", direction);
        }
        if kind == "drill" {
            put_number(iv, "peck_depth", get("peck_depth_mm"));
            let retract = get("retract");
            if let Some(mode) = retract.and_then(|r| r.get("mode")).and_then(Value::as_str) {
                put(iv, "retract", mode);
            }
            put_number(
                iv,
                "retract_feed",
                retract.and_then(|r| r.get("feed_mm_min")),
            );
            for hole in get("holes_xy_mm")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                item.rows.push(vec![
                    hole.get(0).map(number_text).unwrap_or_default(),
                    hole.get(1).map(number_text).unwrap_or_default(),
                ]);
            }
        }
        draft.operations.push(item);
    }
    Ok((draft, notes))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Versions stored before the order was fixed: import refuses to make one
    /// now, so the reading of them is tested here.
    #[test]
    fn stored_sections_are_carried_over_only_when_they_say_which_end_they_start_from() {
        let tool = |from: Value, lengths: &[(f64, f64)]| -> super::super::LibraryToolSpec {
            let sections: Vec<Value> = lengths
                .iter()
                .map(|(length, diameter)| {
                    json!({"length_mm": length, "diameter_mm": diameter,
                           "youngs_modulus_gpa": 600.0, "poissons_ratio": 0.22})
                })
                .collect();
            let mut spec = json!({"assembly": "em10-a", "station": 1,
                                  "structural_sections": sections});
            if !from.is_null() {
                spec["structural_sections_from"] = from;
            }
            serde_json::from_value(spec).unwrap()
        };
        let two = [(16.0, 8.0), (19.0, 10.0)];
        let left_out = carried_sections(&tool(Value::Null, &two)).unwrap_err();
        assert!(
            left_out.contains("do not say which end they start from"),
            "{left_out}"
        );
        assert!(
            left_out
                .ends_with("lists 16 mm long and 8 mm across, then 19 mm long and 10 mm across."),
            "{left_out}"
        );
        // One that says, one with a single section, and one that reads the
        // same from both ends.
        let row = |length: &str, diameter: &str| {
            [length, diameter, "600", "0.22"]
                .map(str::to_owned)
                .to_vec()
        };
        assert_eq!(
            carried_sections(&tool(json!("tip"), &two)).unwrap(),
            [row("16", "8"), row("19", "10")]
        );
        assert_eq!(
            carried_sections(&tool(Value::Null, &[(35.0, 8.0)])).unwrap(),
            [row("35", "8")]
        );
        let even = [(10.0, 8.0), (15.0, 9.0), (10.0, 8.0)];
        assert_eq!(
            carried_sections(&tool(Value::Null, &even)).unwrap().len(),
            3
        );
    }
}
