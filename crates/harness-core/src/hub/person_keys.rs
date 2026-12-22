//! Signed acts (decision 0004): a declared approver registers a key, and
//! from then on every entry written in their name carries their signature
//! over the command and the newest entry they saw.
//!
//! The caller gives the signature with [`Hub::execute_signed`]. It is held
//! for the one command on this thread, and `commit_plan` checks it against
//! the tenant's keys before it writes anything.

use std::cell::RefCell;

use serde_json::json;

use super::{Command, Context, Hub, Plan, Role};
use crate::canonical;
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{ActorId, Digest, TenantId};
use crate::person_key::{self, ActSignature, PersonKeyEvent};
use crate::result::ToolResult;
use crate::state::TenantState;

/// A person's signature over a command, as the caller gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    /// The newest entry of the tenant's log when the person signed.
    pub seq: u64,
    /// ECDSA over P-256 with SHA-256, DER encoded, in hex.
    pub signature: String,
}

/// What a person signs for one command: the bytes, and the entry they name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigningRequest {
    pub message: Vec<u8>,
    pub seq: u64,
    pub command: Digest,
}

struct Pending {
    tenant: TenantId,
    actor: ActorId,
    command: Digest,
    signed: Signed,
}

thread_local! {
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

/// Clears the held signature when the command ends, however it ends.
struct Held;

impl Drop for Held {
    fn drop(&mut self) {
        PENDING.with(|pending| pending.borrow_mut().take());
    }
}

impl Hub {
    /// Runs one command with a person's signature (decision 0004). Without
    /// one it is [`Hub::execute`]; a person with a registered key needs one
    /// for anything the command writes in their name.
    pub fn execute_signed(
        &self,
        context: &Context,
        command: Command,
        signed: Option<Signed>,
    ) -> ToolResult {
        let Some(signed) = signed else {
            return self.execute(context, command);
        };
        let digest = match canonical::digest(&command) {
            Ok(digest) => digest,
            Err(error) => return super::refusal(&error),
        };
        PENDING.with(|pending| {
            *pending.borrow_mut() = Some(Pending {
                tenant: context.tenant.clone(),
                actor: context.actor.clone(),
                command: digest,
                signed,
            });
        });
        let _held = Held;
        self.execute(context, command)
    }

    /// What `context.actor` signs to run `command` now: the command's
    /// digest and the tenant's newest entry. Changes nothing.
    pub fn signing_request(&self, context: &Context, command: &Command) -> Result<SigningRequest> {
        let command = canonical::digest(command)?;
        let seq = self.state(&context.tenant)?.seq;
        let message = person_key::signing_message(&context.tenant, &context.actor, &command, seq)?;
        Ok(SigningRequest {
            message,
            seq,
            command,
        })
    }
}

/// The signature `commit_plan` stores with entries written by `actor` in
/// `tenant`, from the one the caller gave, checked to name `state`'s
/// newest entry. `None` when the caller gave none for this tenant and
/// actor; the entries' own check then refuses a person with a key.
pub(super) fn held_signature(
    tenant: &TenantId,
    actor: &ActorId,
    state: &TenantState,
    first: Option<&EventKind>,
) -> Result<Option<ActSignature>> {
    PENDING.with(|pending| {
        let pending = pending.borrow();
        let Some(held) = pending
            .as_ref()
            .filter(|held| &held.tenant == tenant && &held.actor == actor)
        else {
            return Ok(None);
        };
        if held.signed.seq != state.seq {
            return Err(Error::invalid(
                "signature",
                format!(
                    "was made when the log was at entry {}, and it is now at entry {}; sign the command again",
                    held.signed.seq, state.seq
                ),
            ));
        }
        let key = person_key::signing_key(&state.person_keys, actor, first).ok_or_else(|| {
            Error::invalid(
                "signature",
                format!("{actor} has no key registered in tenant {tenant}, so their acts are not signed"),
            )
        })?;
        Ok(Some(ActSignature {
            key,
            command: held.command.clone(),
            seq: held.signed.seq,
            signature: held.signed.signature.clone(),
        }))
    })
}

fn staff_only() -> Plan {
    Plan::new(ToolResult::refusal(
        "Signing keys are a staff matter.",
        "Run it with lsh on the hub as the person.",
    ))
}

pub(super) fn plan_register(
    context: &Context,
    state: &TenantState,
    public_key: &str,
) -> Result<Plan> {
    if context.role != Role::Staff {
        return Ok(staff_only());
    }
    let (public_key, key) = person_key::read_public_key(public_key)?;
    let person = &context.actor;
    let replaces = state
        .person_keys
        .of(person)
        .map(|current| current.key.clone());
    let summary = match &replaces {
        Some(old) => format!(
            "Registered key {} for {person}, in place of key {}.",
            key.short(),
            old.short()
        ),
        None => format!("Registered key {} for {person}.", key.short()),
    };
    let mut result = ToolResult::success(summary)
        .meta("person", person.as_str())
        .meta("key", key.as_str())
        .meta("replaces", json!(replaces))
        .next("Sign each command with lsh --sign-key, or with Touch ID in the Mac app.");
    result.findings.push(format!(
        "From now on every act in {person}'s name in tenant {} must be signed with this key.",
        context.tenant
    ));
    Ok(Plan::new(result).event(EventKind::PersonKey {
        record: PersonKeyEvent::Registered {
            person: person.clone(),
            key,
            public_key,
        },
    }))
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
    let record = PersonKeyEvent::Revoked {
        person: person.clone(),
        key: key.clone(),
    };
    state.person_keys.check(&record)?;
    let result = ToolResult::success(format!("Revoked {person}'s key {}.", key.short()))
        .meta("person", person.as_str())
        .meta("key", key.as_str())
        .next(format!(
            "{person} registers a new key with person.register_key before acting as a named person again."
        ));
    Ok(Plan::new(result).event(EventKind::PersonKey { record }))
}

pub(super) fn plan_list(state: &TenantState) -> Plan {
    let keys = &state.person_keys;
    let listed: Vec<_> = keys
        .current
        .iter()
        .map(|(person, key)| {
            json!({
                "person": person,
                "key": key.key,
                "public_key": key.public_key,
                "registered_seq": key.registered_seq,
            })
        })
        .collect();
    let mut result = ToolResult::success(format!(
        "{} {} with a signing key.",
        listed.len(),
        if listed.len() == 1 {
            "person"
        } else {
            "people"
        }
    ))
    .meta("keys", json!(listed))
    .meta("seq", state.seq);
    let sourcing = &state.products.sourcing;
    if let Some(policy) = &sourcing.policy {
        let unkeyed: Vec<_> = policy
            .approvers
            .iter()
            .filter(|approver| keys.of(approver).is_none())
            .collect();
        if !keys.current.is_empty() && !unkeyed.is_empty() {
            result.findings.push(format!(
                "Approvers with no key cannot act as named people while others sign: {}.",
                unkeyed
                    .iter()
                    .map(|actor| actor.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    Plan::new(result)
}
