//! Design studies: many candidates for one question, ranked by the hub.
//!
//! A study fixes the requirements every candidate must meet, the measures to
//! rank by and a budget. Each candidate is checked and measured by the hub
//! when it is added; the caller supplies no score. A candidate that fails a
//! fixed requirement, or has a measure that is not known, is kept on record
//! and not ranked. A concluded study has a review packet that says what is
//! not proven before it says anything else. See
//! `docs/19-product-development.md`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, ProductId, StudyId};
use crate::product::{ProductEvent, ProductState};
use crate::result::ToolResult;
use crate::sourcing::{ex_incl_text, BuildCost, Env};
use crate::state::{nonblank, TenantState, MAX_STATEMENT_LEN};
use crate::verification::{Method, Outcome, ResultContent, Signed, VerificationEvent};

/// Maximum number of measures a study ranks by.
pub const MAX_MEASURES: usize = 8;
/// Maximum number of candidates a study's budget may allow.
pub const MAX_CANDIDATES: u32 = 10_000;

/// The most candidates and finalists one conclusion entry lists, well inside
/// the size of a log entry. A longer conclusion names its lists by digest.
const MAX_LISTED: usize = 1_000;

/// How the lines of a candidate are judged a second time. A candidate is
/// judged once, so that a ranking compares figures that do not move.
const JUDGE_AGAIN: &str = "record them as a new revision with product.revise, naming the latest revision as its parent, and add that";

/// The digest of a conclusion's three lists.
fn lists_digest(lists: &(Vec<Digest>, Vec<Digest>, Vec<Digest>)) -> Result<Digest> {
    crate::canonical::digest(lists)
}
const MINUTE_MS: u64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Better {
    Lower,
    Higher,
}

/// Something the hub can compute for a product revision from its records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "measure", rename_all = "snake_case")]
pub enum MeasureKind {
    /// The complete cost to buy at a build quantity, in NZD cents ex GST.
    CostAt { build_quantity: u32 },
    /// The longest stated lead time in days, when every line states one.
    LeadTimeAt { build_quantity: u32 },
    /// The mass in milligrams from the latest assembly check.
    Mass,
    /// The number of different items, through all sub-assemblies.
    DistinctItems,
}

impl MeasureKind {
    pub fn name(&self) -> String {
        match self {
            Self::CostAt { build_quantity } => format!("cost_at_{build_quantity}_cents_ex_gst"),
            Self::LeadTimeAt { build_quantity } => format!("lead_time_at_{build_quantity}_days"),
            Self::Mass => "mass_mg".to_owned(),
            Self::DistinctItems => "distinct_items".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasureSpec {
    #[serde(flatten)]
    pub kind: MeasureKind,
    pub better: Better,
}

/// What a study may use. There is no default: a study without one cannot be written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub max_candidates: u32,
    /// The study takes no candidate after this long from its opening.
    pub wall_minutes: u32,
    /// A limit on worker time, summed from what callers report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_worker_seconds: Option<u64>,
    /// A limit on model spend, summed from what callers report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_model_cents: Option<u64>,
}

/// What a candidate cost to produce, as the caller reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spend {
    #[serde(default)]
    pub worker_seconds: u64,
    #[serde(default)]
    pub model_cents: u64,
}

/// What a caller reports a candidate cost, as a command carries it: `None` is
/// a figure the caller left out. The hub turns it into the stored [`Spend`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Reported {
    pub worker_seconds: Option<u64>,
    pub model_cents: Option<u64>,
}

impl Reported {
    /// A study that states a worker-time or model-spend budget needs that
    /// figure: a left-out figure would count as zero and the budget would never
    /// be reached. A figure the study has no budget for may be left out (zero).
    fn spend(self, study: &StudyId, budget: &Budget) -> Result<Spend> {
        let figure = |given: Option<u64>, limit: Option<u64>, what: &str, flag: &str| {
            match (given, limit) {
                (Some(value), _) => Ok(value),
                (None, None) => Ok(0),
                (None, Some(_)) => Err(Error::invalid(
                    "study budget",
                    format!("study {study} has a {what} budget, so report the {what} this candidate used (--{}, or {flag} through the gateway)", flag.replace('_', "-")),
                )),
            }
        };
        Ok(Spend {
            worker_seconds: figure(
                self.worker_seconds,
                budget.max_worker_seconds,
                "worker time",
                "worker_seconds",
            )?,
            model_cents: figure(
                self.model_cents,
                budget.max_model_cents,
                "model spend",
                "model_cents",
            )?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudyContent {
    pub product: ProductId,
    /// What is being decided.
    pub question: String,
    /// Confirmed requirements with a hub check. Every candidate must pass each one.
    pub fixed: Vec<Digest>,
    /// What to rank by, most important first.
    pub measures: Vec<MeasureSpec>,
    pub budget: Budget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gate {
    pub requirement: Digest,
    pub outcome: Outcome,
    pub finding: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasureValue {
    pub name: String,
    /// `None` when the hub could not compute it.
    pub value: Option<u64>,
    pub note: Option<String>,
}

/// What the hub found when a candidate was added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evaluation {
    pub gates: Vec<Gate>,
    pub measures: Vec<MeasureValue>,
    /// Every gate passed and every measure is known.
    pub ranked: bool,
    /// Why it is not ranked.
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub revision: Digest,
    pub evaluation: Evaluation,
    /// Reported by the caller, not observed by the hub.
    pub spend: Spend,
    pub note: Option<String>,
    pub added: Signed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conclusion {
    /// Ranked candidates, best first by the measures in their declared order.
    pub ranking: Vec<Digest>,
    /// Ranked candidates that no other candidate beats on every measure.
    pub finalists: Vec<Digest>,
    /// Candidates that failed a gate or have a measure that is not known.
    pub unranked: Vec<Digest>,
    /// The stored review packet.
    pub packet: Digest,
    pub concluded: Signed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudyRecord {
    pub content: StudyContent,
    pub opened: Signed,
    pub candidates: Vec<Candidate>,
    pub conclusion: Option<Conclusion>,
    /// The finalist a named person chose.
    pub choice: Option<(Digest, Signed)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "study_event", rename_all = "snake_case")]
pub enum StudyEvent {
    Opened {
        study: StudyId,
        content: StudyContent,
    },
    CandidateAdded {
        study: StudyId,
        revision: Digest,
        evaluation: Evaluation,
        spend: Spend,
        note: Option<String>,
    },
    Concluded {
        study: StudyId,
        ranking: Vec<Digest>,
        finalists: Vec<Digest>,
        unranked: Vec<Digest>,
        packet: Digest,
        /// The digest of the three lists, which are then left empty here,
        /// when they are too long for one entry. The recorded evaluations
        /// give them again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lists: Option<Digest>,
    },
    Chosen {
        study: StudyId,
        revision: Digest,
    },
}

impl StudyEvent {
    pub fn artifact(&self) -> Option<&Digest> {
        match self {
            Self::Concluded { packet, .. } => Some(packet),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum StudyCommand {
    Open {
        study: StudyId,
        content: StudyContent,
    },
    /// Adds a product revision as a candidate. The hub checks and measures it.
    AddCandidate {
        study: StudyId,
        revision: Digest,
        spend: Reported,
        note: Option<String>,
    },
    /// Closes the study: the hub ranks the candidates and writes the review packet.
    Conclude {
        study: StudyId,
    },
    /// A named person picks one of the finalists.
    Choose {
        study: StudyId,
        revision: Digest,
    },
    Show {
        study: StudyId,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudyState {
    pub studies: BTreeMap<StudyId, StudyRecord>,
}

/// Ranks candidates from what was recorded when each was added.
///
/// Returns the ranked candidates best first, the ones no other beats on
/// every measure, and the ones that are not ranked.
pub fn rank(
    measures: &[MeasureSpec],
    candidates: &[Candidate],
) -> (Vec<Digest>, Vec<Digest>, Vec<Digest>) {
    let key = |candidate: &Candidate| -> Option<Vec<i128>> {
        if !candidate.evaluation.ranked {
            return None;
        }
        measures
            .iter()
            .zip(&candidate.evaluation.measures)
            .map(|(spec, measure)| {
                let value = i128::from(measure.value?);
                Some(match spec.better {
                    Better::Lower => value,
                    Better::Higher => -value,
                })
            })
            .collect()
    };
    let mut ranked: Vec<(Vec<i128>, &Digest)> = Vec::new();
    let mut unranked = Vec::new();
    for candidate in candidates {
        match key(candidate) {
            Some(key) if key.len() == measures.len() => ranked.push((key, &candidate.revision)),
            _ => unranked.push(candidate.revision.clone()),
        }
    }
    ranked.sort();
    let beats = |other: &[i128], mine: &[i128]| {
        other.iter().zip(mine).all(|(a, b)| a <= b) && other.iter().zip(mine).any(|(a, b)| a < b)
    };
    // Anything that beats a candidate sorts before it, and beating is
    // transitive, so a candidate beaten by anyone is beaten by a finalist
    // found before it.
    let mut finalists: Vec<&(Vec<i128>, &Digest)> = Vec::new();
    for entry in &ranked {
        if !finalists
            .iter()
            .any(|finalist| beats(&finalist.0, &entry.0))
        {
            finalists.push(entry);
        }
    }
    let finalists = finalists
        .into_iter()
        .map(|(_, revision)| (*revision).clone())
        .collect();
    let ranking = ranked
        .iter()
        .map(|(_, revision)| (*revision).clone())
        .collect();
    (ranking, finalists, unranked)
}

/// The sum of what callers reported for a study's candidates, or `None`
/// when it is too large to hold.
fn spent(candidates: &[Candidate], pick: fn(&Spend) -> u64) -> Option<u64> {
    candidates.iter().try_fold(0u64, |total, candidate| {
        total.checked_add(pick(&candidate.spend))
    })
}

/// Milliseconds since the Unix epoch as a UTC date and time,
/// "2026-11-30 00:53:20 UTC". Days to a civil date by Howard Hinnant's
/// algorithm, for the proleptic Gregorian calendar.
fn utc_text(at_ms: u64) -> String {
    let (year, month, day, hour, minute, second) = civil_utc(at_ms);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// Milliseconds since the Unix epoch in RFC 3339 form, to the millisecond:
/// "2026-11-30T00:53:20.000Z".
pub(crate) fn rfc3339(at_ms: u64) -> String {
    let (year, month, day, hour, minute, second) = civil_utc(at_ms);
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        at_ms % 1000
    )
}

/// Year, month, day, hour, minute and second of a UTC time in milliseconds
/// since the Unix epoch.
fn civil_utc(at_ms: u64) -> (u64, u64, u64, u64, u64, u64) {
    let seconds = at_ms / 1000;
    let (days, second_of_day) = (seconds / 86_400, seconds % 86_400);
    // Shifted to start on 0000-03-01, so a leap day ends its year.
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (
        year,
        month,
        day,
        second_of_day / 3600,
        second_of_day % 3600 / 60,
        second_of_day % 60,
    )
}

/// Puts a record's text into the review packet as plain words on one line:
/// line breaks become spaces and Markdown punctuation is escaped, so text a
/// caller recorded cannot add a heading, a table row, a bullet or a link.
/// Every record string the packet shows goes through this.
fn cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => out.push(' '),
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '#' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

impl StudyState {
    pub fn is_empty(&self) -> bool {
        self.studies.is_empty()
    }

    fn study(&self, study: &StudyId) -> Result<&StudyRecord> {
        self.studies
            .get(study)
            .ok_or_else(|| Error::not_found("study", study))
    }

    fn open(&self, study: &StudyId) -> Result<&StudyRecord> {
        let record = self.study(study)?;
        if record.conclusion.is_some() {
            return Err(Error::invalid(
                "study",
                format!("{study} is concluded and takes no more candidates; open a new study to continue"),
            ));
        }
        Ok(record)
    }

    /// Checks that `record` is allowed, before it is written and on replay.
    pub fn check(
        &self,
        record: &StudyEvent,
        products: &ProductState,
        artifacts: &BTreeMap<Digest, crate::state::ArtifactInfo>,
    ) -> Result<()> {
        match record {
            StudyEvent::Opened { study, content } => {
                if self.studies.contains_key(study) {
                    return Err(Error::invalid(
                        "study id",
                        format!("study {study} already exists"),
                    ));
                }
                products.product(&content.product)?;
                if crate::rules::bad_text(&content.question, MAX_STATEMENT_LEN) {
                    return Err(Error::invalid("study question", "it is empty or too long"));
                }
                let names: BTreeSet<String> = content
                    .measures
                    .iter()
                    .map(|spec| spec.kind.name())
                    .collect();
                if content.measures.is_empty()
                    || crate::rules::over(content.measures.len(), MAX_MEASURES)
                    || names.len() != content.measures.len()
                {
                    return Err(Error::invalid(
                        "study measures",
                        format!("give 1 to {MAX_MEASURES} different measures to rank by"),
                    ));
                }
                let zero_quantity = content.measures.iter().any(|spec| {
                    matches!(
                        spec.kind,
                        MeasureKind::CostAt { build_quantity: 0 }
                            | MeasureKind::LeadTimeAt { build_quantity: 0 }
                    )
                });
                if zero_quantity {
                    return Err(Error::invalid("study measures", "a build quantity is zero"));
                }
                let budget = &content.budget;
                if budget.max_candidates == 0
                    || crate::rules::over(budget.max_candidates as usize, MAX_CANDIDATES as usize)
                    || budget.wall_minutes == 0
                {
                    return Err(Error::invalid(
                        "study budget",
                        format!("allow 1 to {MAX_CANDIDATES} candidates and at least one minute"),
                    ));
                }
                let distinct: BTreeSet<&Digest> = content.fixed.iter().collect();
                if distinct.len() != content.fixed.len() {
                    return Err(Error::invalid("fixed requirements", "one is named twice"));
                }
                for requirement in &content.fixed {
                    let found = products
                        .verification
                        .requirements
                        .get(requirement)
                        .ok_or_else(|| Error::not_found("product requirement", requirement))?;
                    let usable = found.content.product == content.product
                        && found.content.check.is_some()
                        && found.confirmed.is_some()
                        && found.withdrawn.is_none();
                    if !usable {
                        return Err(Error::invalid(
                            "fixed requirements",
                            format!("{requirement} must be a confirmed requirement of this product with a check the hub runs"),
                        ));
                    }
                }
                Ok(())
            }
            StudyEvent::CandidateAdded {
                study,
                revision,
                spend,
                evaluation,
                note,
            } => {
                if let Some(note) = note {
                    nonblank("candidate note", note)?;
                }
                let found = self.open(study)?;
                products.revision_of(revision, &found.content.product, "candidate")?;
                if found
                    .candidates
                    .iter()
                    .any(|candidate| &candidate.revision == revision)
                {
                    return Err(Error::invalid(
                        "candidate",
                        format!("{revision} is already a candidate of study {study}, judged by what was known when it was added; to judge the same lines again, {JUDGE_AGAIN}"),
                    ));
                }
                Self::check_evaluation(&found.content, revision, evaluation, products)?;
                Self::within_budget(study, found, spend)
            }
            StudyEvent::Concluded {
                study,
                ranking,
                finalists,
                unranked,
                packet,
                lists,
            } => {
                let found = self.open(study)?;
                if found.candidates.is_empty() {
                    return Err(Error::invalid(
                        "study",
                        format!("{study} has no candidates to rank"),
                    ));
                }
                let computed = rank(&found.content.measures, &found.candidates);
                let same = match lists {
                    None => {
                        (&computed.0, &computed.1, &computed.2) == (ranking, finalists, unranked)
                    }
                    Some(lists) => {
                        ranking.is_empty()
                            && finalists.is_empty()
                            && unranked.is_empty()
                            && lists == &lists_digest(&computed)?
                    }
                };
                if !same {
                    return Err(Error::invalid(
                        "study conclusion",
                        "it is not what the recorded evaluations give",
                    ));
                }
                if !artifacts.contains_key(packet) {
                    return Err(Error::not_found("review packet", packet));
                }
                Ok(())
            }
            StudyEvent::Chosen { study, revision } => {
                let found = self.study(study)?;
                let conclusion = found.conclusion.as_ref().ok_or_else(|| {
                    Error::invalid("study", format!("{study} is not concluded yet"))
                })?;
                if found.choice.is_some() {
                    return Err(Error::invalid(
                        "study",
                        format!("a candidate of {study} is already chosen"),
                    ));
                }
                if !conclusion.finalists.contains(revision) {
                    return Err(Error::invalid(
                        "choice",
                        format!("{revision} is not one of the finalists of study {study}"),
                    ));
                }
                Ok(())
            }
        }
    }

    /// Checks the shape of an evaluation the hub would write: one gate per
    /// fixed requirement in order, each the latest hub result for it on this
    /// revision (recorded just before, by the same command); the study's
    /// measures in order; and ranked exactly when nothing is wrong. Measure
    /// values themselves cannot be computed again on replay.
    fn check_evaluation(
        content: &StudyContent,
        revision: &Digest,
        evaluation: &Evaluation,
        products: &ProductState,
    ) -> Result<()> {
        let refuse = |why: &str| Err(Error::invalid("candidate", why.to_owned()));
        let covers = evaluation.gates.len() == content.fixed.len()
            && evaluation
                .gates
                .iter()
                .zip(&content.fixed)
                .all(|(gate, fixed)| &gate.requirement == fixed);
        if !covers {
            return refuse("its gates are not the study's fixed requirements in order");
        }
        let names = evaluation.measures.len() == content.measures.len()
            && evaluation
                .measures
                .iter()
                .zip(&content.measures)
                .all(|(measure, spec)| measure.name == spec.kind.name());
        if !names {
            return refuse("its evaluation does not cover the study's measures in order");
        }
        let sound = evaluation
            .gates
            .iter()
            .all(|gate| gate.outcome == Outcome::Passed)
            && evaluation
                .measures
                .iter()
                .all(|measure| measure.value.is_some());
        if evaluation.ranked != evaluation.reasons.is_empty() || (evaluation.ranked && !sound) {
            return refuse(
                "it is ranked only when every gate passed, every measure is known and no reason is given against it",
            );
        }
        for gate in &evaluation.gates {
            let latest = products
                .verification
                .latest_result(&gate.requirement, revision);
            let recorded = latest.is_some_and(|result| {
                result.content.by_hub
                    && result.content.outcome == gate.outcome
                    && result.content.finding == gate.finding
            });
            if !recorded {
                return refuse(&format!(
                    "its gate for fixed requirement {} is not the hub result recorded for it on this revision",
                    gate.requirement
                ));
            }
        }
        Ok(())
    }

    /// Checks a study event against the time it is recorded, before it is
    /// written and on replay: a candidate after the study's time is refused.
    pub(crate) fn check_at(&self, record: &StudyEvent, at_ms: u64) -> Result<()> {
        if let StudyEvent::CandidateAdded { study, .. } = record {
            let found = self.study(study)?;
            Self::within_time(study, found, at_ms)?;
        }
        Ok(())
    }

    /// Refuses a candidate after the study's wall time.
    fn within_time(study: &StudyId, found: &StudyRecord, now_ms: u64) -> Result<()> {
        let wall = u64::from(found.content.budget.wall_minutes) * MINUTE_MS;
        if now_ms >= found.opened.at_ms.saturating_add(wall) {
            return Err(Error::invalid(
                "study budget",
                format!(
                    "the {} minute(s) of study {study} are spent; conclude it",
                    found.content.budget.wall_minutes
                ),
            ));
        }
        Ok(())
    }

    /// Refuses a candidate the budget has no room for.
    fn within_budget(study: &StudyId, found: &StudyRecord, spend: &Spend) -> Result<()> {
        let budget = &found.content.budget;
        if found.candidates.len() >= budget.max_candidates as usize {
            return Err(Error::invalid(
                "study budget",
                format!(
                    "the budget of {} candidate(s) for study {study} is spent; conclude it",
                    budget.max_candidates
                ),
            ));
        }
        // Reported figures are caller-supplied: a total too large to hold is refused.
        let used = |pick: fn(&Spend) -> u64, what: &str| -> Result<u64> {
            spent(&found.candidates, pick)
                .and_then(|total| total.checked_add(pick(spend)))
                .ok_or_else(|| {
                    Error::invalid(
                        "study budget",
                        format!("the reported {what} of study {study} would be too large to add up; report the real figure"),
                    )
                })
        };
        type Pick = fn(&Spend) -> u64;
        let figures: [(Option<u64>, Pick, &str); 2] = [
            (
                budget.max_worker_seconds,
                |s| s.worker_seconds,
                "worker time",
            ),
            (budget.max_model_cents, |s| s.model_cents, "model spend"),
        ];
        for (limit, pick, what) in figures {
            if let Some(limit) = limit {
                if used(pick, what)? > limit {
                    return Err(Error::invalid(
                        "study budget",
                        format!(
                            "this candidate would take study {study} over its {what}; conclude it"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn apply(&mut self, record: &StudyEvent, actor: &ActorId, at_ms: u64) {
        let signed = || Signed {
            by: actor.clone(),
            at_ms,
        };
        match record {
            StudyEvent::Opened { study, content } => {
                self.studies.insert(
                    study.clone(),
                    StudyRecord {
                        content: content.clone(),
                        opened: signed(),
                        candidates: Vec::new(),
                        conclusion: None,
                        choice: None,
                    },
                );
            }
            StudyEvent::CandidateAdded {
                study,
                revision,
                evaluation,
                spend,
                note,
            } => {
                if let Some(found) = self.studies.get_mut(study) {
                    found.candidates.push(Candidate {
                        revision: revision.clone(),
                        evaluation: evaluation.clone(),
                        spend: *spend,
                        note: note.clone(),
                        added: signed(),
                    });
                }
            }
            StudyEvent::Concluded {
                study,
                ranking,
                finalists,
                unranked,
                packet,
                lists,
            } => {
                if let Some(found) = self.studies.get_mut(study) {
                    let (ranking, finalists, unranked) = if lists.is_some() {
                        rank(&found.content.measures, &found.candidates)
                    } else {
                        (ranking.clone(), finalists.clone(), unranked.clone())
                    };
                    found.conclusion = Some(Conclusion {
                        ranking,
                        finalists,
                        unranked,
                        packet: packet.clone(),
                        concluded: signed(),
                    });
                }
            }
            StudyEvent::Chosen { study, revision } => {
                if let Some(found) = self.studies.get_mut(study) {
                    found.choice = Some((revision.clone(), signed()));
                }
            }
        }
    }
}

impl ProductState {
    /// One measure of a product revision, or why it is not known.
    fn measure(
        &self,
        kind: &MeasureKind,
        revision: &Digest,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<std::result::Result<u64, String>> {
        let costed = |build: u32| -> std::result::Result<BuildCost, String> {
            self.sourcing
                .cost_at(revision, build, self, tenant, env)
                .map(|(build, _)| build)
                .map_err(|error| error.to_string())
        };
        Ok(match kind {
            MeasureKind::CostAt { build_quantity } => costed(*build_quantity).and_then(|build| {
                if build.complete {
                    Ok(build.priced_to_buy.ex_gst_cents)
                } else {
                    Err(
                        "the cost is incomplete: a line has no price, an estimate or a stale offer"
                            .to_owned(),
                    )
                }
            }),
            MeasureKind::LeadTimeAt { build_quantity } => {
                // As the lead-time check decides: a stale offer's lead time
                // is not used.
                costed(*build_quantity).and_then(|build| {
                    let unstated = build.lead_not_stated.len();
                    let stale = build.stale_lines;
                    match build.longest_stated_days {
                        _ if stale > 0 => Err(format!(
                            "{stale} line(s) use a stale offer, so the lead time is not known; record current offers"
                        )),
                        Some(days) if unstated == 0 => Ok(u64::from(days)),
                        _ => Err(format!("{unstated} line(s) state no lead time")),
                    }
                })
            }
            MeasureKind::Mass => {
                let product = &self.revision(revision)?.product;
                match (
                    self.assembly.latest(revision),
                    self.assembly.out_of_date(revision, product),
                ) {
                    (None, _) => Err("no assembly check is recorded for this revision".to_owned()),
                    // As the mass check decides: an out-of-date check decides nothing.
                    (_, Some(why)) => Err(format!("{why}; run assembly.check again")),
                    (Some(record), None) => record
                        .content
                        .mass_mg
                        .ok_or_else(|| "the assembly check could not weigh every line".to_owned()),
                }
            }
            MeasureKind::DistinctItems => {
                let items: BTreeSet<_> = self
                    .flatten(revision)?
                    .into_iter()
                    .map(|(item, _, _)| item)
                    .collect();
                Ok(items.len() as u64)
            }
        })
    }

    /// Runs a study's gates and measures on one product revision.
    fn evaluate(
        &self,
        content: &StudyContent,
        revision: &Digest,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Evaluation, Vec<VerificationEvent>)> {
        let under = self.assumptions_under(revision);
        let resting: Vec<Digest> = under.iter().map(|(digest, _)| (*digest).clone()).collect();
        let mut reasons = Vec::new();
        if under.iter().any(|(_, record)| record.is_rejected()) {
            reasons.push("it rests on an assumption that was answered differently".to_owned());
        }
        let mut gates = Vec::new();
        let mut results = Vec::new();
        for requirement in &content.fixed {
            let Some(check) = self
                .verification
                .requirements
                .get(requirement)
                .and_then(|record| record.content.check.as_ref())
            else {
                continue;
            };
            let (outcome, finding, bound) = self.run_check(check, revision, tenant, env)?;
            if outcome != Outcome::Passed {
                reasons.push(
                    format!(
                        "fixed requirement {} {outcome:?}: {finding}",
                        requirement.short()
                    )
                    .to_lowercase(),
                );
            }
            gates.push(Gate {
                requirement: requirement.clone(),
                outcome,
                finding: finding.clone(),
            });
            results.push(VerificationEvent::ResultRecorded {
                content: ResultContent::by_hub(
                    requirement.clone(),
                    revision.clone(),
                    check,
                    (outcome, finding, bound),
                    resting.clone(),
                ),
            });
        }
        let mut measures = Vec::new();
        for spec in &content.measures {
            let name = spec.kind.name();
            match self.measure(&spec.kind, revision, tenant, env)? {
                Ok(value) => measures.push(MeasureValue {
                    name,
                    value: Some(value),
                    note: None,
                }),
                Err(why) => {
                    reasons.push(format!("measure {name} is not known: {why}"));
                    measures.push(MeasureValue {
                        name,
                        value: None,
                        note: Some(why),
                    });
                }
            }
        }
        Ok((
            Evaluation {
                gates,
                measures,
                ranked: reasons.is_empty(),
                reasons,
            },
            results,
        ))
    }

    /// Works out what a study command will record, what it replies, and the
    /// review packet to store when it concludes a study.
    pub fn plan_study(
        &self,
        command: StudyCommand,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Vec<ProductEvent>, ToolResult, Option<Vec<u8>>)> {
        let event = |record| ProductEvent::Study { record };
        match command {
            StudyCommand::Open { study, content } => {
                let result = ToolResult::success(format!(
                    "Opened study {study}: up to {} candidate(s) within {} minute(s), ranked by {} measure(s), with {} fixed requirement(s).",
                    content.budget.max_candidates,
                    content.budget.wall_minutes,
                    content.measures.len(),
                    content.fixed.len()
                ))
                .meta("study", study.as_str())
                .next("Add product revisions as candidates with study.add_candidate.");
                Ok((
                    vec![event(StudyEvent::Opened { study, content })],
                    result,
                    None,
                ))
            }
            StudyCommand::AddCandidate {
                study,
                revision,
                spend,
                note,
            } => {
                let found = self.studies.open(&study)?;
                let spend = spend.spend(&study, &found.content.budget)?;
                StudyState::within_budget(&study, found, &spend)?;
                StudyState::within_time(&study, found, env.now_ms)?;
                if let Some(withdrawn) = found.content.fixed.iter().find(|requirement| {
                    self.verification
                        .requirements
                        .get(*requirement)
                        .is_some_and(|record| record.withdrawn.is_some())
                }) {
                    return Err(Error::invalid(
                        "study",
                        format!("study {study} has a fixed requirement {withdrawn} that was withdrawn, so no candidate can be judged against it; conclude this study and open a new one"),
                    ));
                }
                let (evaluation, results) =
                    self.evaluate(&found.content, &revision, tenant, env)?;
                let mut result = ToolResult::success(format!(
                    "Added candidate {} to study {study}: {}.",
                    revision.short(),
                    if evaluation.ranked {
                        "it will be ranked"
                    } else {
                        "it is kept on record and not ranked"
                    }
                ))
                .meta("study", study.as_str())
                .meta("product_revision", revision.as_str())
                .meta("ranked", evaluation.ranked)
                .meta("evaluation", serde_json::to_value(&evaluation)?)
                .meta("candidates", found.candidates.len() + 1)
                .meta(
                    "candidates_left",
                    found.content.budget.max_candidates as usize - found.candidates.len() - 1,
                );
                result.findings.clone_from(&evaluation.reasons);
                if !evaluation.ranked {
                    result = result.next(format!(
                        "Once that is put right, such as a price recorded, these lines can be judged again: {JUDGE_AGAIN}."
                    ));
                }
                let mut events: Vec<ProductEvent> = results
                    .into_iter()
                    .map(|record| ProductEvent::Verification { record })
                    .collect();
                events.push(event(StudyEvent::CandidateAdded {
                    study,
                    revision,
                    evaluation,
                    spend,
                    note,
                }));
                Ok((events, result, None))
            }
            StudyCommand::Conclude { study } => {
                let found = self.studies.open(&study)?;
                let (ranking, finalists, unranked) =
                    rank(&found.content.measures, &found.candidates);
                let packet = self.review_packet(
                    &study,
                    found,
                    (&ranking, &finalists, &unranked),
                    tenant,
                    env,
                )?;
                let digest = Digest::of(packet.as_bytes());
                let result = ToolResult::success(format!(
                    "Concluded study {study}: {} ranked, {} finalist(s), {} not ranked. The review packet says what is not proven first.",
                    ranking.len(),
                    finalists.len(),
                    unranked.len()
                ))
                .artifact(digest.clone())
                .meta("study", study.as_str())
                .meta("ranking", json!(ranking))
                .meta("finalists", json!(finalists))
                .meta("unranked", json!(unranked))
                .meta("packet", digest.as_str())
                .meta("text", packet.clone())
                .next("A named person reads the packet and picks a finalist with study.choose.");
                let mut all = (ranking, finalists, unranked);
                let long = all.0.len() + all.1.len() + all.2.len() > MAX_LISTED;
                let lists = long.then(|| lists_digest(&all)).transpose()?;
                if long {
                    all = Default::default();
                }
                Ok((
                    vec![event(StudyEvent::Concluded {
                        study,
                        ranking: all.0,
                        finalists: all.1,
                        unranked: all.2,
                        packet: digest,
                        lists,
                    })],
                    result,
                    Some(packet.into_bytes()),
                ))
            }
            StudyCommand::Choose { study, revision } => {
                let found = self.studies.study(&study)?;
                let mut result = ToolResult::success(format!(
                    "Chose candidate {} of study {study}.",
                    revision.short()
                ))
                .meta("study", study.as_str())
                .meta("product_revision", revision.as_str());
                if self.only_variants_since(found, &revision) {
                    result = result.next(format!(
                        "Go on from it: the parent of the next revision of product {} is {revision}.",
                        found.content.product
                    ));
                } else {
                    result.findings.push(format!(
                        "Product {} was revised since outside this study, so it goes on from its latest revision, not from the chosen one.",
                        found.content.product
                    ));
                }
                Ok((
                    vec![event(StudyEvent::Chosen { study, revision })],
                    result,
                    None,
                ))
            }
            StudyCommand::Show { study } => {
                let found = self.studies.study(&study)?;
                let (ranking, finalists, unranked) =
                    rank(&found.content.measures, &found.candidates);
                Ok((
                    Vec::new(),
                    ToolResult::success(format!(
                        "Study {study} is {}: {} candidate(s), {} ranked, {} finalist(s).",
                        if found.conclusion.is_some() {
                            "concluded"
                        } else {
                            "open"
                        },
                        found.candidates.len(),
                        ranking.len(),
                        finalists.len()
                    ))
                    .meta("study", study.as_str())
                    .meta("record", serde_json::to_value(found)?)
                    .meta("ranking", json!(ranking))
                    .meta("finalists", json!(finalists))
                    .meta("unranked", json!(unranked))
                    .meta(
                        "budget_used",
                        json!({
                            "candidates": found.candidates.len(),
                            "minutes": env.now_ms.saturating_sub(found.opened.at_ms) / MINUTE_MS,
                            // Not known (null) when the reported figures are too large to add up.
                            "reported_worker_seconds": spent(&found.candidates, |s| s.worker_seconds),
                            "reported_model_cents": spent(&found.candidates, |s| s.model_cents),
                        }),
                    ),
                    None,
                ))
            }
        }
    }

    /// The review packet: what is not proven first, then the finalists.
    fn review_packet(
        &self,
        study: &StudyId,
        found: &StudyRecord,
        (ranking, finalists, unranked): (&[Digest], &[Digest], &[Digest]),
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<String> {
        let content = &found.content;
        let by_revision: BTreeMap<&Digest, &Candidate> = found
            .candidates
            .iter()
            .map(|candidate| (&candidate.revision, candidate))
            .collect();
        // A cost measure in dollars, ex GST with incl GST alongside at the
        // policy's rate; any other measure as its number.
        let rate = self
            .sourcing
            .policy()
            .map_or(0, |policy| policy.gst_basis_points);
        let shown = |kind: &MeasureKind, value: Option<u64>| match (kind, value) {
            (_, None) => "not known".to_owned(),
            (MeasureKind::CostAt { .. }, Some(cents)) => ex_incl_text(cents, rate),
            (_, Some(value)) => value.to_string(),
        };
        let mut not_proven = vec![
            "Every figure here is computed from records. A cost comes from supplier offers and shop quotes, not from money paid.".to_owned(),
            "Reported worker time and model spend are what callers stated; the hub did not observe them.".to_owned(),
            "No renders are included: the harness does not draw assemblies yet.".to_owned(),
            "The packet is not compared with an earlier baseline: maturity gates do not feed the packet yet.".to_owned(),
        ];
        let mut sections = String::new();
        // By question and answer: two assumptions may ask one question and
        // assume different answers.
        let mut questions: BTreeSet<(String, String)> = BTreeSet::new();
        for revision in finalists {
            let label = revision.short();
            // Measures were computed when the candidate was added; say when,
            // and flag any that the records no longer give.
            if let Some(candidate) = by_revision.get(revision) {
                not_proven.push(format!(
                    "Candidate {label}: its figures were computed when it was added, at {} ({} ms Unix time).",
                    utc_text(candidate.added.at_ms),
                    candidate.added.at_ms
                ));
                for (spec, measure) in content.measures.iter().zip(&candidate.evaluation.measures) {
                    let now = self.measure(&spec.kind, revision, tenant, env)?;
                    let was = shown(&spec.kind, measure.value);
                    match now {
                        Ok(value) if Some(value) == measure.value => {}
                        Ok(value) => not_proven.push(format!(
                            "Candidate {label}: {} was {was} when it was added; computed now it is {}.",
                            measure.name,
                            shown(&spec.kind, Some(value))
                        )),
                        Err(why) => not_proven.push(format!(
                            "Candidate {label}: {} was {was} when it was added; it cannot be computed now: {}",
                            measure.name,
                            cell(&why)
                        )),
                    }
                }
            }
            let matrix = self.matrix_rows(revision, env)?;
            sections.push_str(&format!("\n### Candidate {label}\n\n| Requirement | Method | State | Finding |\n|---|---|---|---|\n"));
            let mut by_analysis = 0;
            for row in &matrix.rows {
                let state = row.state;
                let statement = &row.record.content.statement;
                sections.push_str(&format!(
                    "| {} | {} | {state} | {} |\n",
                    cell(statement),
                    row.record.content.method.map_or("none", Method::as_str),
                    cell(&row.reason)
                ));
                match state {
                    "verified_by_measurement" => {}
                    "verified_by_analysis" => by_analysis += 1,
                    _ => not_proven.push(format!(
                        "Candidate {label}: requirement \"{}\" is {state}.",
                        cell(statement)
                    )),
                }
            }
            if by_analysis > 0 {
                not_proven.push(format!(
                    "Candidate {label}: {by_analysis} requirement(s) are verified by analysis only. Nothing was measured."
                ));
            }
            if matrix.rows.is_empty() {
                sections.push_str("| (the product has no confirmed requirement) | | | |\n");
                not_proven.push(format!("Candidate {label}: the product has no confirmed requirement, so nothing is verified."));
            }
            // An assumption answered differently since the candidate was
            // added: its frozen figures and its rank rest on what was assumed.
            for digest in &matrix.rejected {
                if let Some(rejected) = self.verification.assumptions.get(*digest) {
                    not_proven.push(format!(
                        "Candidate {label} rests on an assumption that was answered differently: {} Assumed: {} Answered: {}",
                        cell(&rejected.content.question),
                        cell(&rejected.content.assumed),
                        cell(
                            rejected
                                .answer
                                .as_ref()
                                .and_then(|answer| answer.answer.as_deref())
                                .unwrap_or("(no text)")
                        )
                    ));
                }
            }
            for (_, open) in &matrix.open {
                let question = cell(&open.content.question);
                not_proven.push(format!(
                    "Candidate {label} rests on an open assumption: {question}"
                ));
                questions.insert((question, cell(&open.content.assumed)));
            }
            let mut builds = self
                .builds
                .builds
                .values()
                .filter(|build| &build.product_revision == revision);
            if builds.clone().all(|build| build.finished.is_none()) {
                not_proven.push(if builds.next().is_some() {
                    format!("Candidate {label}: a build was started but not finished, so no unit has been built.")
                } else {
                    format!("Candidate {label}: no unit has been built.")
                });
            }
            match self.assembly.latest(revision) {
                None => not_proven.push(format!("Candidate {label}: no assembly check was run, so fit and clashes are not checked.")),
                Some(record) => {
                    // As the prototype gate reports it: out of date once the
                    // product's interfaces changed after the check.
                    if let Some(why) = self.assembly.out_of_date(revision, &content.product) {
                        not_proven.push(format!("Candidate {label}: the assembly check is out of date: {why}; run assembly.check again."));
                    }
                    for check in record.content.checks.iter().filter(|check| check.outcome != Outcome::Passed) {
                        not_proven.push(format!("Candidate {label}: assembly check {} is {:?}: {}", cell(&check.check), check.outcome, cell(&check.finding)));
                    }
                }
            }
        }
        if finalists.is_empty() {
            not_proven.insert(
                0,
                "No candidate could be ranked, so this study answers nothing.".to_owned(),
            );
        }

        let mut out = format!(
            "# Review packet: study {study}\n\n**Question:** {}\n\n",
            cell(&content.question)
        );
        out.push_str(&format!(
            "Product `{}`. {} candidate(s) of a budget of {}: {} ranked, {} finalist(s), {} not ranked. Opened by {}.\n",
            content.product,
            found.candidates.len(),
            content.budget.max_candidates,
            ranking.len(),
            finalists.len(),
            unranked.len(),
            found.opened.by
        ));
        out.push_str("\n## What is not proven\n\n");
        for line in &not_proven {
            out.push_str(&format!("- {line}\n"));
        }
        out.push_str("\n## Finalists\n\nThe candidates that no other candidate beats on every measure.\n\n| Candidate |");
        for spec in &content.measures {
            out.push_str(&format!(
                " {} ({}) |",
                spec.kind.name(),
                if spec.better == Better::Lower {
                    "lower is better"
                } else {
                    "higher is better"
                }
            ));
        }
        out.push_str(" Note |\n|---|");
        out.push_str(&"---|".repeat(content.measures.len() + 1));
        out.push('\n');
        for revision in finalists {
            let Some(candidate) = by_revision.get(revision) else {
                continue;
            };
            out.push_str(&format!("| `{}` |", revision.short()));
            for (spec, measure) in content.measures.iter().zip(&candidate.evaluation.measures) {
                out.push_str(&format!(" {} |", shown(&spec.kind, measure.value)));
            }
            out.push_str(&format!(
                " {} |\n",
                cell(candidate.note.as_deref().unwrap_or_default())
            ));
        }
        out.push_str("\n## Verification of each finalist\n");
        out.push_str(&sections);
        out.push_str("\n## Open questions and assumptions\n\n");
        if questions.is_empty() {
            out.push_str("None are recorded for the finalists.\n");
        }
        for (question, assumed) in &questions {
            // Fixed words lead, so record text never starts a list item.
            out.push_str(&format!("- Question: {question} Assumed: {assumed}\n"));
        }
        out.push_str("\n## Not ranked\n\nKept on record so the same dead end is not explored again.\n\n| Candidate | Why |\n|---|---|\n");
        for revision in unranked.iter().take(50) {
            let why = by_revision
                .get(revision)
                .map_or(String::new(), |candidate| {
                    candidate.evaluation.reasons.join("; ")
                });
            out.push_str(&format!("| `{}` | {} |\n", revision.short(), cell(&why)));
        }
        if unranked.len() > 50 {
            out.push_str(&format!(
                "\nAnd {} more; `study.show` lists them all.\n",
                unranked.len() - 50
            ));
        }
        out.push_str("\n## Ranking\n\nBest first, by the measures in their declared order.\n\n");
        for (place, revision) in ranking.iter().enumerate() {
            out.push_str(&format!("{}. `{}`\n", place + 1, revision.short()));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::utc_text;

    #[test]
    fn utc_text_gives_the_civil_date_and_time() {
        assert_eq!(utc_text(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc_text(1_796_000_000_000), "2026-11-30 00:53:20 UTC");
        assert_eq!(utc_text(951_868_799_999), "2000-02-29 23:59:59 UTC");
        assert_eq!(utc_text(4_102_444_800_000), "2100-01-01 00:00:00 UTC");
    }

    #[test]
    fn rfc3339_gives_the_time_to_the_millisecond() {
        assert_eq!(super::rfc3339(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            super::rfc3339(1_796_000_000_123),
            "2026-11-30T00:53:20.123Z"
        );
        assert_eq!(super::rfc3339(951_868_799_999), "2000-02-29T23:59:59.999Z");
    }
}
