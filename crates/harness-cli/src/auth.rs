//! `lsh auth`: zero-downtime hub-backed gateway credentials (issue, revoke, list).

use clap::Subcommand;
use harness_core::auth::{AuthCommand, AuthRole};
use harness_core::{ActorId, Command, Digest, Error, Hub, TenantId};
use serde_json::{json, Value};

#[derive(Subcommand)]
pub(super) enum Action {
    /// Mint a new cryptographically random bearer token in the shop tenant (secret printed once).
    Issue {
        #[arg(long = "for-tenant")]
        for_tenant: String,
        #[arg(long = "for-actor")]
        for_actor: String,
        /// customer or staff.
        #[arg(long, default_value = "customer")]
        role: String,
        #[arg(long)]
        client_name: Option<String>,
        /// Optional lifetime in hours (omit for non-expiring).
        #[arg(long)]
        ttl_hours: Option<u64>,
    },
    /// Revoke an issued gateway credential immediately (zero server restart).
    Revoke {
        token_id: String,
        #[arg(long)]
        reason: String,
    },
    /// List hub-backed gateway credentials (metadata only; never secrets).
    List {
        #[arg(long = "for-tenant")]
        for_tenant: Option<String>,
        #[arg(long)]
        active_only: bool,
    },
}

pub(super) fn run_issue(
    hub: &Hub,
    staff_actor: ActorId,
    for_tenant: &str,
    for_actor: &str,
    role: &str,
    client_name: Option<String>,
    ttl_hours: Option<u64>,
) -> harness_core::Result<(Value, u8)> {
    let target_tenant = TenantId::parse(for_tenant)?;
    let target_actor = ActorId::parse(for_actor)?;
    let role = AuthRole::parse(role)?;
    let expires_at_ms = match ttl_hours {
        Some(0) => {
            return Err(Error::invalid(
                "ttl_hours",
                "must be a positive number of hours",
            ));
        }
        Some(hours) => {
            let now_ms = hub.now_ms();
            let delta = hours
                .checked_mul(3_600_000)
                .ok_or_else(|| Error::invalid("ttl_hours", "lifetime overflowed"))?;
            Some(
                now_ms
                    .checked_add(delta)
                    .ok_or_else(|| Error::invalid("ttl_hours", "expiry overflowed"))?,
            )
        }
        None => None,
    };
    let issued = hub.issue_gateway_token(
        staff_actor,
        target_tenant,
        target_actor,
        role,
        client_name,
        expires_at_ms,
    )?;
    Ok((
        json!({
            "ok": true,
            "summary": format!("Issued {} token {} for {}/{}. Store access_token now; it is never stored in plaintext.", issued.role.as_str(), issued.token_id, issued.tenant, issued.actor),
            "access_token": issued.access_token,
            "token_id": issued.token_id,
            "tenant": issued.tenant,
            "actor": issued.actor,
            "role": issued.role,
            "expires_at_ms": issued.expires_at_ms,
        }),
        0,
    ))
}

pub(super) fn to_command(action: Action) -> harness_core::Result<Command> {
    let cmd = match action {
        Action::Issue { .. } => {
            return Err(Error::invalid(
                "auth issue",
                "handled directly before command dispatch",
            ));
        }
        Action::Revoke { token_id, reason } => AuthCommand::RevokeToken {
            token_id: Digest::parse(&token_id)?,
            reason,
        },
        Action::List {
            for_tenant,
            active_only,
        } => AuthCommand::ListTokens {
            tenant: for_tenant.as_deref().map(TenantId::parse).transpose()?,
            active_only,
        },
    };
    Ok(Command::Auth(cmd))
}
