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
use crate::gate::Judge;
use crate::ids::{Digest, PartId};
use crate::product::{Item, ProductState};
use crate::sourcing::Env;
use crate::state::TenantState;
use crate::verification::{AssumptionRecord, Bound, Check, Outcome, ResultContent, ResultRecord};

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

    /// Whether the assembly check a result read still speaks for `revision`:
    /// it is the latest one or, except under the first rules, the latest says
    /// the same. A result that read no check is current only while there is
    /// none.
    fn read_latest_assembly_check(
        &self,
        revision: &Digest,
        bound: &Bound,
        judge: Judge<'_>,
    ) -> Result<bool> {
        let (Some(latest), Some(read)) = (self.assembly.latest(revision), &bound.assembly_check)
        else {
            return Ok(self.assembly.latest(revision).is_none() && bound.assembly_check.is_none());
        };
        if &canonical::digest(&latest.content)? == read {
            return Ok(true);
        }
        Ok(!judge.first_rules()
            && self
                .assembly
                .recorded_as(revision, read)?
                .is_some_and(|read| read.says_the_same(&latest.content)))
    }

    /// Whether the finding `key` of `revision` is, but for its digest, what
    /// was accepted: an assembly check run again that words it the same, or
    /// a hub check run again on an assembly check that says the same.
    pub(crate) fn accepted_alike(
        &self,
        revision: &Digest,
        key: &str,
        accepted: &Digest,
        now: &Digest,
    ) -> Result<bool> {
        if let Some(name) = key
            .strip_prefix("assembly:")
            .and_then(|rest| rest.strip_suffix(":uncertain"))
        {
            let said = |digest| -> Result<_> {
                let check = self.assembly.recorded_as(revision, digest)?;
                Ok(check.and_then(|check| check.checks.iter().find(|one| one.check == name)))
            };
            let then = said(accepted)?;
            return Ok(then.is_some() && then == said(now)?);
        }
        let mut found = (None, None);
        for record in &self.verification.results {
            let content = &record.content;
            if !content.by_hub
                || &content.product_revision != revision
                || key != crate::gate::not_measured_key(&content.requirement)
            {
                continue;
            }
            let digest = canonical::digest(content)?;
            if &digest == accepted {
                found.0 = Some(content);
            }
            if &digest == now {
                found.1 = Some(content);
            }
        }
        let (Some(then), Some(now)) = found else {
            return Ok(false);
        };
        let read_alike = match (&then.bound.assembly_check, &now.bound.assembly_check) {
            (Some(then), Some(now)) => {
                let check = |digest| self.assembly.recorded_as(revision, digest);
                matches!((check(then)?, check(now)?), (Some(then), Some(now)) if then.says_the_same(now))
            }
            (then, now) => then == now,
        };
        let else_read = |bound: &Bound| Bound {
            assembly_facts: None,
            assembly_check: None,
            ..bound.clone()
        };
        Ok(read_alike
            && else_read(&then.bound) == else_read(&now.bound)
            && (then.outcome, then.truth) == (now.outcome, now.truth))
    }

    /// Why the latest assembly check of `revision` no longer counts, if it
    /// does not.
    fn assembly_out_of_date(&self, revision: &Digest, judge: Judge<'_>) -> Option<&'static str> {
        let product = &self.revisions.get(revision)?.product;
        self.assembly
            .out_of_date_by(revision, product, judge.assembly_rules())
    }

    /// Why a requirement's latest result no longer counts, tested in this
    /// order: it rests on an assumption answered differently, a hub check
    /// read what is no longer current, or the unit it was measured on was
    /// changed since. With no prices to judge by, what a hub check read is
    /// still looked at; the first gate rules then looked at the assumptions
    /// only.
    pub(crate) fn result_stale(
        &self,
        check: Option<&Check>,
        record: &ResultRecord,
        judge: Judge<'_>,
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
            let causes = if judge.first_rules() {
                Vec::new()
            } else {
                self.changed_since(record)
            };
            return Ok((!causes.is_empty()).then_some(Stale::Superseded {
                causes,
                remedy: MEASURE_AGAIN,
            }));
        }
        let mut causes = Vec::new();
        if judge.prices().is_some() || !judge.first_rules() {
            causes.extend(self.read_changes(check, revision, &result.bound, judge)?);
        }
        if let Some(env) = judge.prices() {
            causes.extend(self.sourcing_changes(&result.bound, env)?);
            causes.extend(self.pick_changes(check, revision, &result.bound, env));
        }
        let reads_assembly = matches!(
            check,
            Some(Check::NoInterference | Check::InterfacesMatch | Check::MassAtMost { .. })
        );
        let remedy = if reads_assembly && self.assembly_out_of_date(revision, judge).is_some() {
            RECHECK_ASSEMBLY
        } else {
            RUN_CHECKS
        };
        Ok((!causes.is_empty()).then_some(Stale::Superseded { causes, remedy }))
    }

    /// What was changed in the build a result was measured on after it was
    /// recorded: a line substituted, or a part taken out of a unit. The unit
    /// measured is then not the unit there is. An install corrected as a
    /// wrong record changed nothing.
    fn changed_since(&self, result: &ResultRecord) -> Vec<String> {
        let Some((id, build)) = result
            .content
            .build
            .as_ref()
            .and_then(|build| self.builds.builds.get_key_value(build))
        else {
            return Vec::new();
        };
        let after = |at_ms: u64| at_ms > result.recorded.at_ms;
        let mut causes = Vec::new();
        for (index, line) in build.lines.iter().enumerate() {
            if line
                .substitution
                .as_ref()
                .is_some_and(|substitution| after(substitution.at_ms))
            {
                causes.push(format!(
                    "line {index} of build {id} was substituted after it was measured"
                ));
            }
            for install in &line.installed {
                if install.corrected.as_ref().is_some_and(|correction| {
                    correction.taken_out && after(correction.signed.at_ms)
                }) {
                    causes.push(format!(
                        "what unit {} of build {id} held on line {index}, from lot {}, was taken out after it was measured",
                        install.unit, install.lot
                    ));
                }
            }
        }
        causes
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
        judge: Judge<'_>,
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
                if !self.read_latest_assembly_check(revision, bound, judge)? {
                    causes.push(
                        "a newer assembly check says something else than the one the result read"
                            .to_owned(),
                    );
                }
                // A check judged against interfaces that have changed since is not current.
                if let Some(why) = self.assembly_out_of_date(revision, judge) {
                    causes.push(why.to_owned());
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
