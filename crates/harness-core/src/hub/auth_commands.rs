//! Hub execution for append-only gateway credentials and ephemeral trial tokens.

use serde_json::json;

use super::{Context, Hub, Plan, Role};
use crate::auth::{
    compute_token_id, random_hex, validate_client_name, AuthCommand, AuthEvent, AuthRole,
    IssuedToken, TokenRecord,
};
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{ActorId, Digest, TenantId};
use crate::result::ToolResult;
use crate::state::{statement, TenantState};

fn refused(summary: impl Into<String>, hint: &str) -> Plan {
    Plan::new(ToolResult::refusal(summary, hint))
}

impl Hub {
    /// Looks up a bearer token hash against the shop tenant's append-only auth
    /// state (hot-reloading incrementally via `TailRead::Delta`). Returns `None`
    /// if no shop tenant is configured, the token does not exist, is expired,
    /// or has been revoked.
    pub fn authenticate_token(&self, token_hash: &Digest) -> Result<Option<TokenRecord>> {
        let Some(shop) = self.shop.as_ref() else {
            return Ok(None);
        };
        let now_ms = self.clock.now_ms();
        {
            let slot = self.slot(shop)?;
            let mut cached = Self::lock(&slot)?;
            let state = self.loaded(&mut cached, shop)?;
            if let Some(record) = state.auth.authenticate(token_hash, now_ms) {
                return Ok(Some(record.clone()));
            }
        }
        self.trial_tokens.find(shop, token_hash, now_ms)
    }

    /// Generates a new cryptographically random bearer token, records its
    /// SHA-256 hash in the shop tenant's event log, and returns the secret once.
    pub fn issue_gateway_token(
        &self,
        staff_actor: ActorId,
        target_tenant: TenantId,
        target_actor: ActorId,
        role: AuthRole,
        client_name: Option<String>,
        expires_at_ms: Option<u64>,
    ) -> Result<IssuedToken> {
        let shop = self
            .shop
            .as_ref()
            .ok_or_else(|| {
                Error::invalid("auth", "a shop tenant must be configured to issue tokens")
            })?
            .clone();
        if target_tenant == shop {
            return Err(Error::invalid(
                "auth",
                "a gateway credential cannot target the shop tenant",
            ));
        }
        let secret = format!("lsh_live_{}", random_hex(32)?);
        let token_hash = Digest::of(secret.as_bytes());
        let ctx = Context {
            tenant: shop,
            actor: staff_actor,
            role: Role::Staff,
            run: None,
        };
        let result = self.execute(
            &ctx,
            super::Command::Auth(AuthCommand::IssueToken {
                token_hash,
                tenant: target_tenant.clone(),
                actor: target_actor.clone(),
                role,
                trial: false,
                client_name,
                expires_at_ms,
            }),
        );
        if !result.ok {
            return Err(Error::invalid("auth", result.summary));
        }
        let token_id = result
            .metadata
            .get("token_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::invalid("auth", "missing token_id in issue response"))
            .and_then(Digest::parse)?;
        Ok(IssuedToken {
            access_token: secret,
            token_id,
            tenant: target_tenant,
            actor: target_actor,
            role,
            trial: false,
            expires_at_ms,
        })
    }

    /// Self-registers a fresh, isolated, `$0`-mandate customer trial tenant and
    /// mints an expiring bearer token for proprietary `POST /v1/tokens/trial`.
    pub fn issue_trial_token(
        &self,
        client_name: Option<String>,
        ttl_ms: u64,
    ) -> Result<IssuedToken> {
        let shop = self.shop.as_ref().ok_or_else(|| {
            Error::invalid(
                "auth",
                "a shop tenant must be configured for trial registration",
            )
        })?;
        let clean_name = validate_client_name(client_name.as_deref())?;
        let ttl = crate::auth::clamp_trial_ttl_ms(ttl_ms);
        let tenant_suffix = random_hex(8)?;
        let tenant = TenantId::parse(&format!("trial-{tenant_suffix}"))?;
        let actor = ActorId::parse("agent")?;
        let secret = format!("lsh_trial_{}", random_hex(32)?);
        let token_hash = Digest::of(secret.as_bytes());
        let now_ms = self.clock.now_ms();
        let expires_at_ms = now_ms
            .checked_add(ttl)
            .ok_or_else(|| Error::invalid("auth", "trial expiry overflowed"))?;
        let token_id = compute_token_id(&token_hash, &tenant, &actor, AuthRole::Customer, now_ms)?;
        let record = TokenRecord {
            token_id: token_id.clone(),
            token_hash,
            tenant: tenant.clone(),
            actor: actor.clone(),
            role: AuthRole::Customer,
            trial: true,
            client_name: clean_name,
            issued_by: ActorId::parse("trial-registrar")?,
            issued_at_ms: now_ms,
            expires_at_ms: Some(expires_at_ms),
            revoked_at_ms: None,
            revoked_by: None,
            revoked_reason: None,
        };
        self.trial_tokens.insert(shop, &record, now_ms)?;
        Ok(IssuedToken {
            access_token: secret,
            token_id,
            tenant,
            actor,
            role: AuthRole::Customer,
            trial: true,
            expires_at_ms: Some(expires_at_ms),
        })
    }

    pub(super) fn revoke_gateway_token(
        &self,
        context: &Context,
        token_id: Digest,
        reason: String,
    ) -> Result<ToolResult> {
        statement("revocation reason", &reason)?;
        let is_shop_credential = {
            let slot = self.slot(&context.tenant)?;
            let mut cached = Self::lock(&slot)?;
            self.loaded(&mut cached, &context.tenant)?
                .auth
                .tokens
                .contains_key(&token_id)
        };
        // Trials are kept outside the log, so there is no entry to sign: the
        // person signs what they revoke, to show it is them.
        if !is_shop_credential && self.trial_tokens.holds(&context.tenant, &token_id)? {
            self.prove(
                context,
                &json!({ "revoke_trial_token": token_id, "reason": reason }),
                format!("Revoke trial token {}.", token_id.short()),
            )?;
        }
        if !is_shop_credential
            && self.trial_tokens.revoke(
                &context.tenant,
                &token_id,
                &context.actor,
                &reason,
                self.clock.now_ms(),
            )?
        {
            return Ok(revoked_result(&token_id, &reason));
        }
        self.run_planned(
            context,
            super::Command::Auth(AuthCommand::RevokeToken { token_id, reason }),
            false,
        )
    }

    pub(super) fn plan_auth(
        &self,
        context: &Context,
        state: &TenantState,
        command: AuthCommand,
        now_ms: u64,
        via_gateway: bool,
    ) -> Result<Plan> {
        if context.role != Role::Staff || via_gateway {
            return Ok(refused(
                "Credential management is restricted to authorised staff on the hub.",
                "Run lsh auth directly on the hub as staff.",
            ));
        }
        let Some(shop) = self.shop.as_ref() else {
            return Ok(refused(
                "No shop tenant is configured.",
                "Pass --shop <tenant> before managing gateway credentials.",
            ));
        };
        if &context.tenant != shop {
            return Ok(refused(
                format!(
                    "Gateway credentials live in the shop tenant ({shop}), not {}.",
                    context.tenant
                ),
                "Run lsh --tenant <shop> --shop <shop> auth ...",
            ));
        }
        match command {
            AuthCommand::IssueToken {
                token_hash,
                tenant,
                actor,
                role,
                trial,
                client_name,
                expires_at_ms,
            } => {
                if &tenant == shop {
                    return Ok(refused(
                        "A gateway credential cannot target the shop tenant.",
                        "Issue the token for a customer or staff working tenant instead.",
                    ));
                }
                if trial {
                    return Ok(refused(
                        "Trials are not issued through the permanent credential log.",
                        "Use proprietary trial onboarding on a server that enables it.",
                    ));
                }
                let clean_name = validate_client_name(client_name.as_deref())?;
                if let Some(exp) = expires_at_ms {
                    if exp <= now_ms {
                        return Ok(refused(
                            "Token expiry must be in the future.",
                            "Choose an expires_at_ms timestamp after the current time.",
                        ));
                    }
                }
                let token_id = compute_token_id(&token_hash, &tenant, &actor, role, now_ms)?;
                let event = AuthEvent::TokenIssued {
                    token_id: token_id.clone(),
                    token_hash,
                    tenant: tenant.clone(),
                    actor: actor.clone(),
                    role,
                    trial,
                    client_name: clean_name,
                    expires_at_ms,
                };
                state.auth.check(&event)?;
                let result = ToolResult::success(format!(
                    "Issued {} credential {token_id} for {tenant}/{actor}.",
                    role.as_str()
                ))
                .meta("token_id", token_id.as_str())
                .meta("tenant", tenant.as_str())
                .meta("actor", actor.as_str())
                .meta("role", role.as_str())
                .meta("trial", trial)
                .meta("expires_at_ms", expires_at_ms);
                Ok(Plan::new(result).event(EventKind::Auth { record: event }))
            }
            AuthCommand::RevokeToken { token_id, reason } => {
                statement("revocation reason", &reason)?;
                let event = AuthEvent::TokenRevoked {
                    token_id: token_id.clone(),
                    reason: reason.clone(),
                };
                state.auth.check(&event)?;
                let result = revoked_result(&token_id, &reason);
                Ok(Plan::new(result).event(EventKind::Auth { record: event }))
            }
            AuthCommand::ListTokens {
                tenant,
                active_only,
            } => {
                let trials = self.trial_tokens.list(shop, now_ms)?;
                let rows: Vec<_> = state
                    .auth
                    .tokens
                    .values()
                    .chain(trials.iter())
                    .filter(|t| tenant.as_ref().is_none_or(|want| &t.tenant == want))
                    .filter(|t| !active_only || t.is_active(now_ms))
                    .map(|t| t.summary(now_ms))
                    .collect();
                let result = ToolResult::success(format!("Found {} credential(s).", rows.len()))
                    .meta("tokens", rows)
                    .meta("as_of_ms", now_ms);
                Ok(Plan::new(result))
            }
        }
    }
}

fn revoked_result(id: &Digest, reason: &str) -> ToolResult {
    ToolResult::success(format!("Revoked credential {id}."))
        .meta("token_id", id.as_str())
        .meta("reason", reason)
}
