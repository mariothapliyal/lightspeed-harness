//! Signed acts (decision 0004): the key commands, and asking a person for
//! their signature.
//!
//! The hub works out everything an act would write before it asks, so the
//! person signs exactly that and is told what it is. It never asks while it
//! holds a lock: a person takes seconds, and agents go on writing meanwhile.
//! What others write in between does not spoil the signature as long as the
//! act would still write the same; if it would not, the person is asked
//! again.

use serde_json::json;

use super::{CachedTenant, Context, Hub, Plan, Role};
use crate::canonical;
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{ActorId, Digest, TenantId};
use crate::person_key::{
    self, signing_message, BatchSignature, LogPoint, PersonKeyEvent, MAX_ENTRIES_WHILE_SIGNING,
};
use crate::result::ToolResult;
use crate::state::TenantState;

/// How often a person is asked again because what they would sign changed.
pub(super) const ASKS: usize = 4;

/// How long after its person was asked a signed act may still be written. A
/// signature that was made and not used cannot be kept for later.
const MAX_SIGNING_MS: u64 = 15 * 60 * 1000;

/// What a person is asked to sign.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigningRequest {
    pub tenant: TenantId,
    pub actor: ActorId,
    /// What the act does, in the words of its result.
    pub summary: String,
    /// The kinds of the entries it writes.
    pub writes: Vec<String>,
    /// The bytes to sign with ECDSA over P-256 and SHA-256.
    pub message: Vec<u8>,
}

/// A signature, and the key it was made with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeySignature {
    /// The SEC1 P-256 public key, in hex.
    pub public_key: String,
    /// The DER signature, in hex.
    pub signature: String,
}

/// Signs acts for the person who runs the hub's commands: a key file, or a
/// Mac's Secure Enclave. Asked only when the hub needs a signature, never
/// while it holds a lock.
pub trait PersonSigner: Send + Sync {
    fn sign(&self, request: &SigningRequest) -> Result<KeySignature>;
}

/// A signature the person gave, the time their act was planned at, and the
/// time they were asked.
#[derive(Clone, Debug)]
pub(super) struct Given {
    pub(super) at_ms: u64,
    asked_at_ms: u64,
    batch: BatchSignature,
}

/// An act that waits for its person's signature.
pub(super) struct Unsigned {
    at_ms: u64,
    after: LogPoint,
    entries: Vec<Digest>,
    /// The keys that may sign it, with their public keys.
    signers: Vec<(Digest, String)>,
    request: SigningRequest,
}

/// One try at an act.
pub(super) enum Try {
    Done(ToolResult),
    /// Nothing was written: ask, then try again with the signature.
    Ask(Box<Unsigned>),
}

impl Hub {
    /// Signs acts with `signer` when the hub needs a signature. For the
    /// commands of one person on their own machine; a server has none.
    pub fn with_person_signer(mut self, signer: Box<dyn PersonSigner>) -> Self {
        self.signer = Some(signer);
        self
    }

    /// Runs `attempt` until it is done, asking the person for a signature
    /// each time it says one is needed. The attempt holds no lock when it
    /// returns.
    ///
    /// An attempt with a signature works at the time the person signed at.
    /// If others wrote meanwhile it may be refused for that alone, so it is
    /// planned afresh, at the time it is now. The person is asked again only
    /// when that act is another one, or their signature came too late. A
    /// failure that is not about the act, such as a disk that is full, is
    /// theirs to know at once: the act may even have been written.
    pub(super) fn signing(
        &self,
        mut attempt: impl FnMut(Option<&Given>) -> Result<Try>,
    ) -> Result<ToolResult> {
        let mut answer = attempt(None)?;
        for _ in 0..ASKS {
            let unsigned = match answer {
                Try::Ask(unsigned) => unsigned,
                Try::Done(result) => return Ok(result),
            };
            let given = self.ask(*unsigned)?;
            let refused = match attempt(Some(&given)) {
                Ok(Try::Done(result)) if result.ok => return Ok(result),
                Ok(Try::Done(result)) => Some(Ok(result)),
                Ok(Try::Ask(_)) => None,
                Err(error @ Error::Invalid { .. }) => Some(Err(error)),
                Err(error) => return Err(error),
            };
            answer = attempt(None)?;
            if let (Some(refused), Try::Ask(again)) = (refused, &answer) {
                if again.entries == given.batch.entries {
                    return refused;
                }
            }
        }
        match answer {
            Try::Ask(_) => Ok(ToolResult::refusal(
                "What you were signing kept changing while you signed, because others were writing in this tenant. Nothing was written.",
                "Run it again. If agents are working on the same records, let them finish first.",
            )),
            Try::Done(result) => Ok(result),
        }
    }

    /// `None` when `plan` may be written as it stands: its actor does not
    /// sign, or `given` covers exactly what it writes. Otherwise what the
    /// person is to sign.
    pub(super) fn unsigned(
        &self,
        context: &Context,
        entry: (&TenantState, &Digest),
        at_ms: u64,
        plan: &Plan,
        given: Option<&Given>,
    ) -> Result<Option<Box<Unsigned>>> {
        let (state, head) = entry;
        let keys = &state.person_keys;
        let Some(signers) = plan
            .kinds
            .first()
            .and_then(|kind| keys.signers(&context.actor, Some(kind), &state.products.sourcing))
        else {
            return Ok(None);
        };
        if signers.is_empty() || self.signer.is_none() {
            return Err(person_key::unsigned(
                &context.actor,
                &context.tenant,
                !signers.is_empty(),
            ));
        }
        let entries = plan
            .kinds
            .iter()
            .map(canonical::digest)
            .collect::<Result<Vec<_>>>()?;
        if given.is_some_and(|given| {
            given.at_ms == at_ms
                && self.clock.now_ms().saturating_sub(given.asked_at_ms) <= MAX_SIGNING_MS
                && given.batch.entries == entries
                && keys.usable(&context.actor, &given.batch.after, &state.heads)
        }) {
            return Ok(None);
        }
        // Everything but the signature is checked before the person is asked:
        // nobody signs what would then be refused.
        let mut trial = state.clone();
        for kind in &plan.kinds {
            TenantState::check_limits(kind)?;
            let seq = trial.seq + 1;
            trial.apply_entry(kind, &context.actor, at_ms, context.run.as_ref(), seq)?;
        }
        self.log.check_size(&plan.kinds)?;
        self.check_named_files(&context.tenant, &plan.kinds, &plan.brings())?;
        let after = LogPoint {
            seq: state.seq,
            digest: head.clone(),
        };
        let message = signing_message(
            &context.tenant,
            &context.actor,
            context.run.as_ref(),
            at_ms,
            &after,
            &entries,
        )?;
        let writes = plan
            .kinds
            .iter()
            .map(EventKind::name)
            .collect::<Result<_>>()?;
        Ok(Some(Box::new(Unsigned {
            at_ms,
            after,
            entries,
            signers,
            request: SigningRequest {
                tenant: context.tenant.clone(),
                actor: context.actor.clone(),
                summary: plan.result.summary.clone(),
                writes,
                message,
            },
        })))
    }

    /// Asks the person, and checks what they give before anything uses it.
    fn ask(&self, unsigned: Unsigned) -> Result<Given> {
        let Unsigned {
            at_ms,
            after,
            entries,
            signers,
            request,
        } = unsigned;
        let signer = self.signer.as_deref().ok_or_else(|| {
            person_key::unsigned(&request.actor, &request.tenant, !signers.is_empty())
        })?;
        let asked_at_ms = self.clock.now_ms();
        let KeySignature {
            public_key,
            signature,
        } = signer.sign(&request)?;
        let (public_key, key) = person_key::read_public_key(&public_key)?;
        if !signers.iter().any(|(known, _)| *known == key) {
            return Err(Error::invalid(
                "signature",
                format!(
                    "is made with key {}, which is not a key of {}'s in tenant {}",
                    key.short(),
                    request.actor,
                    request.tenant
                ),
            ));
        }
        person_key::verify(&public_key, &request.message, &signature)?;
        Ok(Given {
            at_ms,
            asked_at_ms,
            batch: BatchSignature {
                key,
                after,
                entries,
                signature,
            },
        })
    }

    /// Refuses an act in the name of a person who signs when it could not be
    /// signed here, before a worker or an engine does the work in vain.
    pub(super) fn can_sign(&self, context: &Context, state: &TenantState) -> Result<()> {
        let keys = &state.person_keys;
        if !keys.must_sign(&context.actor, &state.products.sourcing) {
            return Ok(());
        }
        let has_key = !keys.of(&context.actor).is_empty();
        if has_key && self.signer.is_some() {
            return Ok(());
        }
        Err(person_key::unsigned(
            &context.actor,
            &context.tenant,
            has_key,
        ))
    }

    /// Asks a person who signs to sign `what`, for an act that writes no
    /// entry. Anyone else passes.
    pub(super) fn prove<T: serde::Serialize>(
        &self,
        context: &Context,
        what: &T,
        summary: String,
    ) -> Result<()> {
        let (state, head) = self.snapshot(&context.tenant)?;
        self.can_sign(context, &state)?;
        let Some(signers) =
            state
                .person_keys
                .signers(&context.actor, None, &state.products.sourcing)
        else {
            return Ok(());
        };
        let at_ms = self.clock.now_ms();
        let after = LogPoint {
            seq: state.seq,
            digest: head,
        };
        let entries = vec![canonical::digest(what)?];
        let message = signing_message(
            &context.tenant,
            &context.actor,
            context.run.as_ref(),
            at_ms,
            &after,
            &entries,
        )?;
        self.ask(Unsigned {
            at_ms,
            after,
            entries,
            signers,
            request: SigningRequest {
                tenant: context.tenant.clone(),
                actor: context.actor.clone(),
                summary,
                writes: Vec::new(),
                message,
            },
        })
        .map(|_| ())
    }

    /// The signature to store with what `plan` writes, now that the locks
    /// are held. `given` was checked against the plan in [`Hub::unsigned`];
    /// every entry is checked again as it is applied.
    pub(super) fn signature<'a>(
        &self,
        entry: &CachedTenant,
        context: &Context,
        plan: &Plan,
        given: Option<&'a Given>,
    ) -> Result<Option<&'a BatchSignature>> {
        let state = &entry.state;
        let signs = state
            .person_keys
            .signers(&context.actor, plan.kinds.first(), &state.products.sourcing)
            .is_some();
        Ok(given.filter(|_| signs).map(|given| &given.batch))
    }
}

fn staff_only() -> Plan {
    Plan::new(ToolResult::refusal(
        "Signing keys are a staff matter.",
        "Run it with lsh on the hub as the person.",
    ))
}

/// What `person.register_key` is given.
pub(super) struct Register {
    pub(super) person: Option<ActorId>,
    pub(super) public_key: String,
    pub(super) recovery_key: Option<String>,
    pub(super) alone: bool,
}

pub(super) fn plan_register(
    context: &Context,
    state: &TenantState,
    register: Register,
) -> Result<Plan> {
    if context.role != Role::Staff {
        return Ok(staff_only());
    }
    let person = register.person.unwrap_or_else(|| context.actor.clone());
    let keys = &state.person_keys;
    let mut records = Vec::new();
    for public_key in std::iter::once(&register.public_key).chain(&register.recovery_key) {
        let (public_key, key) = person_key::read_public_key(public_key)?;
        records.push(PersonKeyEvent::Registered {
            person: person.clone(),
            key,
            public_key,
        });
    }
    let sourcing = &state.products.sourcing;
    let held: usize = keys
        .current
        .iter()
        .filter(|(owner, _)| sourcing.is_declared(owner))
        .map(|(_, keys)| keys.len())
        .sum();
    if held + records.len() < 2 && !register.alone {
        return Ok(Plan::new(ToolResult::refusal(
            format!(
                "Not registered: this would be the only key that can sign in tenant {}. If it is lost, or the Mac that holds it is, nobody could approve, release or change the policy here again.",
                context.tenant
            ),
            "Give a second key kept somewhere else with --recovery-key (lsh person new-key makes one), or --no-recovery to go ahead with one key.",
        )));
    }
    let first = !keys.signing();
    let named: Vec<&str> = records
        .iter()
        .filter_map(|record| match record {
            PersonKeyEvent::Registered { key, .. } => Some(key.short()),
            PersonKeyEvent::Revoked { .. } => None,
        })
        .collect();
    let summary = match named.as_slice() {
        [key, recovery] => {
            format!("Registered key {key} and recovery key {recovery} for {person}.")
        }
        _ => format!("Registered key {} for {person}.", named.join(", ")),
    };
    let mut result = ToolResult::success(summary)
        .meta("person", person.as_str())
        .next("Sign with lsh --sign-key, or with Touch ID in the Mac app.");
    if let Some(PersonKeyEvent::Registered { key, .. }) = records.first() {
        result = result.meta("key", key.as_str());
    }
    if let Some(PersonKeyEvent::Registered { key, .. }) = records.get(1) {
        result = result.meta("recovery_key", key.as_str());
    }
    if first {
        result.findings.push(format!(
            "From now on nothing is written in tenant {} in the name of an approver without their signature.",
            context.tenant
        ));
        let others: Vec<&str> = sourcing
            .policy
            .iter()
            .flat_map(|policy| &policy.approvers)
            .filter(|approver| **approver != person)
            .map(ActorId::as_str)
            .collect();
        if !others.is_empty() {
            result.findings.push(format!(
                "{} cannot act here until {person} admits their key: lsh person register-key --person NAME --public-key HEX.",
                others.join(", ")
            ));
        }
    }
    if held + records.len() < 2 {
        result.findings.push(
            "This is the only key that can sign here. If it is lost, nobody can approve, release or change the policy in this tenant again.".to_owned(),
        );
    }
    let mut plan = Plan::new(result);
    for record in records {
        plan.kinds.push(EventKind::PersonKey { record });
    }
    Ok(plan)
}

pub(super) fn plan_revoke(
    context: &Context,
    state: &TenantState,
    person: ActorId,
    key: Digest,
) -> Result<Plan> {
    if context.role != Role::Staff {
        return Ok(staff_only());
    }
    let left = state.person_keys.of(&person).len().saturating_sub(1);
    let record = PersonKeyEvent::Revoked {
        person: person.clone(),
        key: key.clone(),
    };
    state.person_keys.check(&record)?;
    let mut result = ToolResult::success(format!("Revoked {person}'s key {}.", key.short()))
        .meta("person", person.as_str())
        .meta("key", key.as_str())
        .meta("keys_left", left);
    if left == 0 {
        result = result.next(format!(
            "Nothing can be written in {person}'s name until an approver who has a key admits a new one: lsh person register-key --person {person} --public-key HEX."
        ));
    }
    Ok(Plan::new(result).event(EventKind::PersonKey { record }))
}

pub(super) fn plan_list(state: &TenantState) -> Plan {
    let keys = &state.person_keys;
    let listed: Vec<_> = keys
        .current
        .iter()
        .flat_map(|(person, held)| held.iter().map(move |key| (person, key)))
        .map(|(person, key)| {
            json!({
                "person": person,
                "key": key.key,
                "public_key": key.public_key,
                "registered_seq": key.registered_seq,
                "registered_by": key.registered_by,
            })
        })
        .collect();
    let people = keys.current.len();
    let mut result = ToolResult::success(if keys.signing() {
        format!(
            "{} {} with a signing key.",
            people,
            if people == 1 { "person" } else { "people" }
        )
    } else {
        "No signing key was ever registered here, so acts are not signed.".to_owned()
    })
    .meta("signing", keys.signing())
    .meta("keys", json!(listed))
    .meta("entries_while_signing", MAX_ENTRIES_WHILE_SIGNING)
    .meta("seq", state.seq);
    let without: Vec<&str> = state
        .products
        .sourcing
        .policy
        .iter()
        .flat_map(|policy| &policy.approvers)
        .filter(|approver| keys.of(approver).is_empty())
        .map(ActorId::as_str)
        .collect();
    if keys.signing() && !without.is_empty() {
        result.findings.push(format!(
            "Approvers with no key, in whose name nothing can be written: {}.",
            without.join(", ")
        ));
    }
    if listed_count(keys) == 1 {
        result.findings.push(
            "One key signs here. If it is lost, nobody can approve anything again: register a second.".to_owned(),
        );
    }
    Plan::new(result)
}

fn listed_count(keys: &person_key::PersonKeys) -> usize {
    keys.current.values().map(Vec::len).sum()
}
