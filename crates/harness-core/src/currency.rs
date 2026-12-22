//! Whether evidence still counts.
//!
//! One rule, used by every gate, matrix, study, view and hint: evidence
//! counts only while nothing it rests on has changed, failed or been
//! answered against it since. What it rests on is its revision, the product
//! revisions nested in it, their assumptions, the part's requirements, the
//! build it was measured on, and the check, report, offers and quotes it
//! read. See "When evidence stops counting" in
//! `docs/19-product-development.md`.

use std::collections::{BTreeMap, BTreeSet};

use crate::canonical;
use crate::error::Result;
use crate::evidence::EvidenceContent;
use crate::ids::{Digest, PartId};
use crate::product::{Item, ProductState};
use crate::sourcing::Env;
use crate::state::TenantState;
use crate::verification::{AssumptionRecord, Bound, Check, Outcome, ResultContent, ResultRecord};

/// What a result is judged against.
#[derive(Clone, Copy)]
pub(crate) enum Against<'a> {
    /// Everything, with prices at this clock and with these quotes.
    Now(&'a Env<'a>),
    /// Everything but prices. A level that was passed is judged so again:
    /// each gate judges prices itself, so an offer that has aged since does
    /// not take a level back. It needs no clock, so replay gives the same.
    Records,
    /// The first gate rules, for entries recorded before gate rules were
    /// numbered: with no clock (an acceptance) only the assumptions a result
    /// names; with one (a pass) also what a hub check read.
    First(Option<&'a Env<'a>>),
}

/// Why a requirement's latest result no longer counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stale {
    /// It rests on an assumption that was answered differently.
    RestsOnRejected,
    /// What it was worked out from or measured on changed: each cause, and
    /// what to do.
    Superseded {
        causes: Vec<String>,
        remedy: &'static str,
    },
}

/// What to do about a hub result whose assembly check is itself out of date:
/// the check would only read the same assembly check again.
const RECHECK_ASSEMBLY: &str = "run assembly.check, then verification.check";
const RUN_CHECKS: &str = "run verification.check again";
const MEASURE_AGAIN: &str = "measure the unit as it is now and record the result";

impl Stale {
    /// What a reader is told about a stale result: each cause and what to
    /// do, then the result's own finding when it was not a pass, since that
    /// may name a remedy that running the check again would not.
    pub(crate) fn reason(&self, result: &ResultContent) -> String {
        match self {
            Self::RestsOnRejected => {
                "the result rests on an assumption that was answered differently".to_owned()
            }
            Self::Superseded { causes, remedy } => {
                let what = if result.by_hub {
                    "what the check used has changed"
                } else {
                    "what was measured has changed"
                };
                let mut reason = format!("{what}: {}; {remedy}", causes.join("; "));
                if result.outcome != Outcome::Passed {
                    reason.push_str(&format!(". The stale result said: {}", result.finding));
                }
                reason
            }
        }
    }
}

/// What a part requirements check judged: each requirement of the part, with
/// whether it was confirmed and the feature it named, and the open questions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartDemands {
    requirements: BTreeMap<Digest, (bool, Option<String>)>,
    open_questions: BTreeSet<Digest>,
}

impl TenantState {
    fn part_demands(&self, part: &PartId) -> PartDemands {
        PartDemands {
            requirements: self
                .requirements_of(part)
                .map(|(id, record)| {
                    (
                        id.clone(),
                        (record.confirmed_by.is_some(), record.feature.clone()),
                    )
                })
                .collect(),
            open_questions: self
                .open_questions(part)
                .map(|(id, _)| id.clone())
                .collect(),
        }
    }

    /// Keeps what a part requirements check just recorded was judged
    /// against. Worked out while the log is read, so it is known for checks
    /// of any age and nothing more is stored.
    pub(crate) fn note_requirements_check(&mut self, evidence: &Digest, content: &EvidenceContent) {
        if content.check != crate::hub::REQUIREMENTS_CHECK {
            return;
        }
        if let Some(part) = self.revisions.get(&content.revision).map(|r| &r.part) {
            let demands = self.part_demands(part);
            self.requirements_judged.insert(evidence.clone(), demands);
        }
    }

    /// What changed since a part requirements check was recorded: the part's
    /// requirements, its open questions, or the inspection it read. Empty
    /// while the check still counts.
    pub(crate) fn requirements_check_changes(
        &self,
        evidence: &Digest,
        content: &EvidenceContent,
    ) -> Vec<String> {
        let mut causes = Vec::new();
        let (Some(judged), Some(revision)) = (
            self.requirements_judged.get(evidence),
            self.revisions.get(&content.revision),
        ) else {
            return vec!["what it was judged against is not known".to_owned()];
        };
        let now = self.part_demands(&revision.part);
        for (id, demand) in &now.requirements {
            match judged.requirements.get(id) {
                None => causes.push(format!("requirement {} was added", id.short())),
                Some(was) if was != demand => {
                    causes.push(format!("requirement {} was confirmed", id.short()));
                }
                Some(_) => {}
            }
        }
        for id in judged.requirements.keys() {
            if !now.requirements.contains_key(id) {
                causes.push(format!("requirement {} was withdrawn", id.short()));
            }
        }
        for id in now.open_questions.difference(&judged.open_questions) {
            causes.push(format!("question {} was raised", id.short()));
        }
        for id in judged.open_questions.difference(&now.open_questions) {
            causes.push(format!("question {} was answered", id.short()));
        }
        if self
            .counted_inspection(&content.revision)
            .is_some_and(|(_, inspection)| content.inputs.first() != Some(&inspection.report))
        {
            causes.push("another geometry inspection counts now than the one it read".to_owned());
        }
        causes
    }
}

impl ProductState {
    /// `root` and every product revision nested in it, each once, `root` first.
    pub(crate) fn nested_revisions<'a>(&'a self, root: &'a Digest) -> Vec<&'a Digest> {
        let mut seen = BTreeSet::from([root]);
        let mut found = vec![root];
        let mut next = 0;
        while let Some(current) = found.get(next).copied() {
            next += 1;
            let lines = self
                .revisions
                .get(current)
                .map_or(&[][..], |content| content.lines.as_slice());
            for line in lines {
                if let Item::ProductRevision(child) = &line.item {
                    if seen.insert(child) {
                        found.push(child);
                    }
                }
            }
        }
        found
    }

    /// `revision` and every revision it replaced, newest first.
    pub(crate) fn lineage(&self, revision: &Digest) -> Vec<Digest> {
        let mut chain = Vec::new();
        let mut current = Some(revision.clone());
        while let Some(digest) = current {
            current = self
                .revisions
                .get(&digest)
                .and_then(|content| content.parent.clone());
            chain.push(digest);
        }
        chain
    }

    /// Assumptions recorded on a product revision itself, or on a revision it
    /// replaced; not those of its sub-assemblies. An assumption answered
    /// differently stops at the first revision recorded after the answer.
    pub(crate) fn own_assumptions(&self, revision: &Digest) -> Vec<(&Digest, &AssumptionRecord)> {
        let chain = self.lineage(revision);
        self.verification
            .assumptions
            .iter()
            .filter(|(_, record)| chain.iter().any(|digest| record.rests.contains(digest)))
            .filter(|(_, record)| {
                let Some(then) = record
                    .answer
                    .as_ref()
                    .filter(|answer| !answer.confirmed)
                    .and_then(|answer| answer.revisions_then)
                else {
                    return true;
                };
                self.products
                    .get(&record.content.product)
                    .and_then(|product| {
                        product.revisions.iter().position(|known| known == revision)
                    })
                    .is_some_and(|position| position < then)
            })
            .collect()
    }

    /// Assumptions a product revision rests on: its own, and those of every
    /// sub-assembly nested in it. In digest order, each once.
    pub(crate) fn assumptions_under(&self, revision: &Digest) -> Vec<(&Digest, &AssumptionRecord)> {
        if self.verification.assumptions.is_empty() {
            return Vec::new();
        }
        self.nested_revisions(revision)
            .into_iter()
            .flat_map(|nested| self.own_assumptions(nested))
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .collect()
    }

    /// Open assumptions that `results` name and `under` does not hold: what
    /// a counted result rests on though its revision was not recorded so.
    pub(crate) fn open_in_results<'a>(
        &'a self,
        results: impl IntoIterator<Item = &'a ResultContent>,
        under: &[(&Digest, &AssumptionRecord)],
    ) -> Vec<(&'a Digest, &'a AssumptionRecord)> {
        results
            .into_iter()
            .flat_map(|result| &result.assumptions)
            .filter(|named| !under.iter().any(|(held, _)| held == named))
            .filter_map(|named| self.verification.assumptions.get_key_value(named))
            .filter(|(_, record)| record.is_open())
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .collect()
    }

    /// Whether the assembly check a result read is the latest one of
    /// `revision`. A result that read no check is current only while there is
    /// none.
    fn read_latest_assembly_check(&self, revision: &Digest, bound: &Bound) -> Result<bool> {
        let latest = self.assembly.latest(revision);
        Ok(latest
            .map(|record| canonical::digest(&record.content))
            .transpose()?
            == bound.assembly_check)
    }

    /// Whether an assembly check of `revision` is recorded, and was judged
    /// against interfaces that have changed since.
    fn assembly_out_of_date(&self, revision: &Digest) -> bool {
        self.assembly.latest(revision).is_some()
            && !self
                .revisions
                .get(revision)
                .is_some_and(|content| self.assembly.is_current(revision, &content.product))
    }

    /// Why a requirement's latest result no longer counts, tested in this
    /// order: it rests on an assumption answered differently, a hub check
    /// read what is no longer current, or the unit it was measured on was
    /// changed since.
    pub(crate) fn result_stale(
        &self,
        check: Option<&Check>,
        record: &ResultRecord,
        against: Against<'_>,
    ) -> Result<Option<Stale>> {
        let result = &record.content;
        let revision = &result.product_revision;
        let rests_on_rejected = result.assumptions.iter().any(|assumption| {
            self.verification
                .assumptions
                .get(assumption)
                .is_some_and(AssumptionRecord::is_rejected)
        });
        if rests_on_rejected {
            return Ok(Some(Stale::RestsOnRejected));
        }
        if !result.by_hub {
            let causes = match against {
                Against::First(_) => Vec::new(),
                Against::Now(_) | Against::Records => self.substituted_since(record),
            };
            return Ok((!causes.is_empty()).then_some(Stale::Superseded {
                causes,
                remedy: MEASURE_AGAIN,
            }));
        }
        let causes = match against {
            Against::Now(env) | Against::First(Some(env)) => {
                self.bound_changes(check, revision, &result.bound, env)?
            }
            Against::Records => self.read_changes(check, revision, &result.bound)?,
            Against::First(None) => Vec::new(),
        };
        let reads_assembly = matches!(
            check,
            Some(Check::NoInterference | Check::InterfacesMatch | Check::MassAtMost { .. })
        );
        let remedy = if reads_assembly && self.assembly_out_of_date(revision) {
            RECHECK_ASSEMBLY
        } else {
            RUN_CHECKS
        };
        Ok((!causes.is_empty()).then_some(Stale::Superseded { causes, remedy }))
    }

    /// The lines of the built unit a result names that were substituted
    /// after it was recorded: the unit measured is not the unit built.
    fn substituted_since(&self, result: &ResultRecord) -> Vec<String> {
        let Some((id, build)) = result
            .content
            .build
            .as_ref()
            .and_then(|build| self.builds.builds.get_key_value(build))
        else {
            return Vec::new();
        };
        build
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| {
                line.substitution
                    .as_ref()
                    .is_some_and(|substitution| substitution.at_ms > result.recorded.at_ms)
            })
            .map(|(index, _)| {
                format!("line {index} of build {id} was substituted after it was measured")
            })
            .collect()
    }

    /// What a hub result was computed from that is no longer current:
    /// everything `read_changes` and `sourcing_changes` list.
    fn bound_changes(
        &self,
        check: Option<&Check>,
        revision: &Digest,
        bound: &Bound,
        env: &Env<'_>,
    ) -> Result<Vec<String>> {
        let mut causes = self.read_changes(check, revision, bound)?;
        causes.extend(self.sourcing_changes(bound, env)?);
        causes.extend(self.pick_changes(check, revision, bound, env));
        Ok(causes)
    }

    /// Whether the roll-up, run again now for a cost or lead-time check's
    /// revision and quantity, would use other offers or quotes than the
    /// result's bound. A result whose bound names no policy came from a
    /// roll-up that failed; it changed only if the roll-up now succeeds.
    pub(crate) fn pick_changes(
        &self,
        check: Option<&Check>,
        revision: &Digest,
        bound: &Bound,
        env: &Env<'_>,
    ) -> Vec<String> {
        let (Some(Check::CostAtMost { build_quantity, .. })
        | Some(Check::LeadTimeAtMost { build_quantity, .. })) = check
        else {
            return Vec::new();
        };
        let now = self.sourcing.picks_at(revision, *build_quantity, self, env);
        let same = match (&bound.sourcing_policy, now) {
            (Some(_), Ok((offers, quotes))) => {
                offers == bound.offers.iter().cloned().collect::<BTreeSet<_>>()
                    && quotes == bound.quotes.iter().cloned().collect::<BTreeSet<_>>()
            }
            (Some(_), Err(_)) => false,
            (None, now) => now.is_err(),
        };
        if same {
            Vec::new()
        } else {
            vec!["the cost would now be worked out from other offers or quotes".to_owned()]
        }
    }

    /// Why the record a structural or assembly check result read no longer
    /// stands for `revision`: a newer structural record or assembly check is
    /// recorded, or the product's interfaces changed since the latest
    /// assembly check.
    pub(crate) fn read_changes(
        &self,
        check: Option<&Check>,
        revision: &Digest,
        bound: &Bound,
    ) -> Result<Vec<String>> {
        let mut causes = Vec::new();
        match check {
            Some(
                Check::DeflectionAtMost { feature, .. }
                | Check::FirstFrequencyAtLeast { feature, .. },
            ) => {
                let latest = self
                    .verification
                    .latest_structural(revision, feature)
                    .map(|record| &record.content.report);
                if latest != bound.structural_report.as_ref() {
                    causes.push(format!("a newer structural record for feature \"{feature}\" is recorded than the one the result read"));
                }
            }
            Some(Check::NoInterference | Check::InterfacesMatch | Check::MassAtMost { .. }) => {
                if !self.read_latest_assembly_check(revision, bound)? {
                    causes.push(
                        "a newer assembly check is recorded than the one the result read"
                            .to_owned(),
                    );
                }
                // A check judged against interfaces that have changed since is not current.
                if self.assembly_out_of_date(revision) {
                    causes.push(
                        "the product's interfaces changed after the latest assembly check"
                            .to_owned(),
                    );
                }
            }
            Some(
                Check::CostAtMost { .. }
                | Check::LeadTimeAtMost { .. }
                | Check::DistinctItemsAtMost { .. },
            )
            | None => {}
        }
        Ok(causes)
    }

    /// The offers, quotes and policy a hub check used that are no longer current.
    pub(crate) fn sourcing_changes(&self, bound: &Bound, env: &Env<'_>) -> Result<Vec<String>> {
        let mut causes = Vec::new();
        if let Some(policy) = &bound.sourcing_policy {
            let current = self
                .sourcing
                .policy
                .as_ref()
                .map(crate::sourcing::SourcingPolicy::id)
                .transpose()?;
            if current.as_ref() != Some(policy) {
                causes.push(format!(
                    "the sourcing policy {} it used was replaced",
                    policy.short()
                ));
            }
        }
        for offer in &bound.offers {
            match self.sourcing.offers.get(offer) {
                Some(record) if record.rejected.is_some() => {
                    causes.push(format!("offer {} it used was rejected", offer.short()));
                }
                Some(record) if self.sourcing.is_stale(record, env.now_ms) => {
                    causes.push(format!(
                        "offer {} it used is past its validity period",
                        offer.short()
                    ));
                }
                Some(_) => {}
                None => causes.push(format!("offer {} it used is not recorded", offer.short())),
            }
        }
        for quote in &bound.quotes {
            if !env.valid_quotes.iter().any(|(digest, _)| *digest == quote) {
                causes.push(format!(
                    "quote {} it used is no longer valid",
                    quote.short()
                ));
            }
        }
        Ok(causes)
    }
}
