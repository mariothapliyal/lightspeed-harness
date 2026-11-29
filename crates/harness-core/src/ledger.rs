//! Versioned workflow procedures in the tenant's run ledger.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::hub::Command;
use crate::ids::{Digest, ProcedureId, StepId};

const MAX_PROCEDURE_STEPS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcedureStep {
    pub id: StepId,
    pub title: String,
    pub expects: Vec<String>,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcedureContent {
    pub name: ProcedureId,
    pub parent: Option<Digest>,
    pub steps: Vec<ProcedureStep>,
}

impl ProcedureContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

#[derive(Clone, Debug)]
pub enum LedgerCommand {
    RegisterProcedure { content: ProcedureContent },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LedgerEvent {
    ProcedureRegistered {
        procedure: Digest,
        content: ProcedureContent,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerState {
    pub procedures: BTreeMap<Digest, ProcedureContent>,
}

impl LedgerState {
    pub(crate) fn is_empty(&self) -> bool {
        self.procedures.is_empty()
    }

    pub(crate) fn check(&self, record: &LedgerEvent) -> Result<()> {
        match record {
            LedgerEvent::ProcedureRegistered { procedure, content } => {
                if &content.id()? != procedure {
                    return Err(Error::invalid(
                        "procedure",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.procedures.contains_key(procedure) {
                    return Err(Error::invalid(
                        "procedure",
                        format!("an identical procedure {procedure} already exists"),
                    ));
                }
                if content.steps.is_empty() {
                    return Err(Error::invalid("procedure", "it names no steps"));
                }
                if content.steps.len() > MAX_PROCEDURE_STEPS {
                    return Err(Error::invalid(
                        "procedure",
                        format!("names more than {MAX_PROCEDURE_STEPS} steps"),
                    ));
                }
                let mut ids = BTreeSet::new();
                for step in &content.steps {
                    if !ids.insert(&step.id) {
                        return Err(Error::invalid(
                            "procedure",
                            format!("duplicate step id {}", step.id),
                        ));
                    }
                    for kind in &step.expects {
                        if !Command::is_known_kind(kind) {
                            return Err(Error::invalid(
                                "procedure",
                                format!("step {} expects unknown command kind {kind:?}", step.id),
                            ));
                        }
                    }
                }
                if let Some(parent) = &content.parent {
                    if !self.procedures.contains_key(parent) {
                        return Err(Error::not_found("parent procedure", parent));
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn apply(&mut self, record: &LedgerEvent) {
        match record {
            LedgerEvent::ProcedureRegistered { procedure, content } => {
                self.procedures.insert(procedure.clone(), content.clone());
            }
        }
    }
}
