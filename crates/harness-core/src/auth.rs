//! Append-only, hub-backed gateway credentials with expiry and revocation.
//!
//! Only SHA-256 token hashes are stored in the shop tenant's event log; raw
//! bearer secrets are never persisted to disk. Supports zero-downtime live
//! token issuance/revocation and ephemeral `$0`-mandate trial tenants for
//! OAuth 2.1 Dynamic Client Registration (`POST /oauth/register`).

use std::collections::BTreeMap;
use std::io::Read;

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, TenantId};
use crate::state::MAX_STATEMENT_LEN;

pub const COMMAND_KINDS: &[&str] = &["auth.issue_token", "auth.revoke_token", "auth.list_tokens"];
/// Default TTL for self-registered OAuth 2.1 trial tokens (24 hours).
pub const DEFAULT_TRIAL_TTL_MS: u64 = 24 * 60 * 60 * 1000;
/// Minimum permitted TTL for self-registered trial tokens (60 seconds).
pub const MIN_TRIAL_TTL_MS: u64 = 60_000;
/// Maximum permitted TTL for self-registered trial tokens (30 days).
pub const MAX_TRIAL_TTL_MS: u64 = 30 * 86_400_000;
/// Maximum number of simultaneously active trial tokens per shop tenant.
pub const MAX_ACTIVE_TRIAL_TOKENS: usize = 10_000;

const MAX_TOKENS: usize = 50_000;
const MAX_CLIENT_NAME_LEN: usize = 128;

/// Clamps a trial TTL into `[MIN_TRIAL_TTL_MS, MAX_TRIAL_TTL_MS]`.
pub fn clamp_trial_ttl_ms(ttl_ms: u64) -> u64 {
    ttl_ms.clamp(MIN_TRIAL_TTL_MS, MAX_TRIAL_TTL_MS)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthRole {
    Customer,
    Staff,
}

impl AuthRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Customer => "customer",
            Self::Staff => "staff",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "customer" => Ok(Self::Customer),
            "staff" => Ok(Self::Staff),
            _ => Err(Error::invalid("auth role", "expected customer or staff")),
        }
    }
}

/// Non-secret metadata for a hub-issued gateway bearer token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenRecord {
    pub token_id: Digest,
    pub token_hash: Digest,
    pub tenant: TenantId,
    pub actor: ActorId,
    pub role: AuthRole,
    pub trial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    pub issued_by: ActorId,
    pub issued_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_by: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_reason: Option<String>,
}

impl TokenRecord {
    pub fn is_active(&self, now_ms: u64) -> bool {
        self.revoked_at_ms.is_none() && self.expires_at_ms.is_none_or(|exp| now_ms < exp)
    }

    /// Public/staff-safe summary without even the token hash.
    pub fn summary(&self, now_ms: u64) -> serde_json::Value {
        let status = if self.revoked_at_ms.is_some() {
            "revoked"
        } else if self.expires_at_ms.is_some_and(|exp| now_ms >= exp) {
            "expired"
        } else {
            "active"
        };
        serde_json::json!({
            "token_id": self.token_id,
            "tenant": self.tenant,
            "actor": self.actor,
            "role": self.role,
            "trial": self.trial,
            "client_name": self.client_name,
            "status": status,
            "issued_by": self.issued_by,
            "issued_at_ms": self.issued_at_ms,
            "expires_at_ms": self.expires_at_ms,
            "revoked_at_ms": self.revoked_at_ms,
            "revoked_by": self.revoked_by,
            "revoked_reason": self.revoked_reason,
        })
    }
}

/// Returned once on token issuance (the only place the raw bearer secret appears).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuedToken {
    pub access_token: String,
    pub token_id: Digest,
    pub tenant: TenantId,
    pub actor: ActorId,
    pub role: AuthRole,
    pub trial: bool,
    pub expires_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthEvent {
    TokenIssued {
        token_id: Digest,
        token_hash: Digest,
        tenant: TenantId,
        actor: ActorId,
        role: AuthRole,
        #[serde(default)]
        trial: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at_ms: Option<u64>,
    },
    TokenRevoked {
        token_id: Digest,
        reason: String,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum AuthCommand {
    IssueToken {
        token_hash: Digest,
        tenant: TenantId,
        actor: ActorId,
        role: AuthRole,
        trial: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at_ms: Option<u64>,
    },
    RevokeToken {
        token_id: Digest,
        reason: String,
    },
    ListTokens {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tenant: Option<TenantId>,
        #[serde(default)]
        active_only: bool,
    },
}

impl AuthCommand {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::IssueToken { .. } => "auth.issue_token",
            Self::RevokeToken { .. } => "auth.revoke_token",
            Self::ListTokens { .. } => "auth.list_tokens",
        }
    }

    pub fn is_read_only(&self) -> bool {
        matches!(self, Self::ListTokens { .. })
    }
}

/// Validates an optional OAuth/client display name.
pub fn validate_client_name(name: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = name else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if crate::rules::over(trimmed.len(), MAX_CLIENT_NAME_LEN)
        || trimmed.chars().any(|c| c.is_control() && c != ' ')
    {
        return Err(Error::invalid(
            "client_name",
            format!("must be at most {MAX_CLIENT_NAME_LEN} printable characters"),
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

/// Reads `n_bytes` from the OS CSPRNG (`/dev/urandom`) and returns lowercase hex.
pub fn random_hex(n_bytes: usize) -> Result<String> {
    let mut buf = vec![0_u8; n_bytes];
    let mut file = std::fs::File::open("/dev/urandom")
        .map_err(|e| Error::invalid("random source", format!("cannot open /dev/urandom: {e}")))?;
    file.read_exact(&mut buf)
        .map_err(|e| Error::invalid("random source", format!("cannot read /dev/urandom: {e}")))?;
    let mut out = String::with_capacity(n_bytes * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

/// Computes a deterministic, non-secret `token_id` from issuance metadata.
pub fn compute_token_id(
    token_hash: &Digest,
    tenant: &TenantId,
    actor: &ActorId,
    role: AuthRole,
    issued_at_ms: u64,
) -> Result<Digest> {
    canonical::digest(&serde_json::json!({
        "kind": "lightspeed-token-id-1",
        "token_hash": token_hash,
        "tenant": tenant,
        "actor": actor,
        "role": role,
        "issued_at_ms": issued_at_ms,
    }))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthState {
    pub tokens: BTreeMap<Digest, TokenRecord>,
    #[serde(skip)]
    pub by_hash: BTreeMap<Digest, Digest>,
}

impl AuthState {
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    pub fn authenticate(&self, token_hash: &Digest, now_ms: u64) -> Option<&TokenRecord> {
        if let Some(token_id) = self.by_hash.get(token_hash) {
            let record = self.tokens.get(token_id)?;
            return record.is_active(now_ms).then_some(record);
        }
        // Fallback when deserialized directly without replay.
        self.tokens
            .values()
            .find(|r| &r.token_hash == token_hash && r.is_active(now_ms))
    }

    pub fn active_trial_count(&self, now_ms: u64) -> usize {
        self.tokens
            .values()
            .filter(|r| r.trial && r.is_active(now_ms))
            .count()
    }

    pub fn check(&self, record: &AuthEvent) -> Result<()> {
        match record {
            AuthEvent::TokenIssued {
                token_id,
                token_hash,
                role,
                trial,
                client_name,
                ..
            } => {
                if *trial && *role != AuthRole::Customer {
                    return Err(Error::invalid(
                        "auth event",
                        "trial tokens must have customer role",
                    ));
                }
                if !*trial {
                    let non_trial_count = self.tokens.values().filter(|r| !r.trial).count();
                    if crate::rules::over(non_trial_count + 1, MAX_TOKENS) {
                        return Err(Error::invalid(
                            "auth event",
                            "operator token store reached its maximum size",
                        ));
                    }
                }
                if self.tokens.contains_key(token_id) || self.by_hash.contains_key(token_hash) {
                    return Err(Error::invalid(
                        "auth event",
                        "token id or hash is already issued",
                    ));
                }
                validate_client_name(client_name.as_deref())?;
                Ok(())
            }
            AuthEvent::TokenRevoked { token_id, reason } => {
                let Some(existing) = self.tokens.get(token_id) else {
                    return Err(Error::not_found("token", token_id));
                };
                if existing.revoked_at_ms.is_some() {
                    return Err(Error::invalid(
                        "auth event",
                        format!("token {token_id} is already revoked"),
                    ));
                }
                if crate::rules::bad_text(reason, MAX_STATEMENT_LEN) {
                    return Err(Error::invalid(
                        "revocation reason",
                        "provide a non-empty revocation reason",
                    ));
                }
                Ok(())
            }
        }
    }

    pub fn apply(&mut self, record: &AuthEvent, actor: &ActorId, at_ms: u64) -> Result<()> {
        self.check(record)?;
        match record {
            AuthEvent::TokenIssued {
                token_id,
                token_hash,
                tenant,
                actor: token_actor,
                role,
                trial,
                client_name,
                expires_at_ms,
            } => {
                self.by_hash.insert(token_hash.clone(), token_id.clone());
                self.tokens.insert(
                    token_id.clone(),
                    TokenRecord {
                        token_id: token_id.clone(),
                        token_hash: token_hash.clone(),
                        tenant: tenant.clone(),
                        actor: token_actor.clone(),
                        role: *role,
                        trial: *trial,
                        client_name: client_name.clone(),
                        issued_by: actor.clone(),
                        issued_at_ms: at_ms,
                        expires_at_ms: *expires_at_ms,
                        revoked_at_ms: None,
                        revoked_by: None,
                        revoked_reason: None,
                    },
                );
            }
            AuthEvent::TokenRevoked { token_id, reason } => {
                if let Some(tok) = self.tokens.get_mut(token_id) {
                    tok.revoked_at_ms = Some(at_ms);
                    tok.revoked_by = Some(actor.clone());
                    tok.revoked_reason = Some(reason.clone());
                }
            }
        }
        Ok(())
    }
}
