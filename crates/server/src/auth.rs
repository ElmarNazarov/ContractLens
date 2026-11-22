//! Authentication (personal loopback mode, hashed static tokens, OIDC JWT via a pinned JWKS)
//! and per-project role authorization. Authorization is checked on every entity access.
use crate::problem::Problem;
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Role {
    Owner,
    Admin,
    Reviewer,
    Developer,
    Operator,
    Service,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        Some(match s {
            "Owner" => Role::Owner,
            "Admin" => Role::Admin,
            "Reviewer" => Role::Reviewer,
            "Developer" => Role::Developer,
            "Operator" => Role::Operator,
            "Service" => Role::Service,
            _ => return None,
        })
    }
}

/// What an action needs; roles map to permissions here only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Perm {
    /// Read project data (Operator is *not* an automatic data reader).
    Read,
    /// Create schemas, mappings, jobs.
    Write,
    /// Approve semantics (freeze mapping versions, accept loss policies).
    Approve,
    /// Manage members.
    Manage,
    /// Operate jobs (cancel) without reading payloads.
    Operate,
}

pub fn allows(role: Role, p: Perm) -> bool {
    use Role::*;
    match p {
        Perm::Read => matches!(role, Owner | Admin | Reviewer | Developer | Service),
        Perm::Write => matches!(role, Owner | Admin | Developer | Service),
        Perm::Approve => matches!(role, Owner | Admin | Reviewer),
        Perm::Manage => matches!(role, Owner | Admin),
        Perm::Operate => matches!(role, Owner | Admin | Developer | Operator | Service),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Principal {
    pub id: String,
    /// Personal mode: the single local user owns everything.
    pub local: bool,
    /// Instance operators may list worker pools and toolchains (not project data).
    pub operator: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TokenEntry {
    /// SHA-256 hex of the token (tokens themselves are never stored).
    pub sha256: String,
    pub principal: String,
    #[serde(default)]
    pub operator: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OidcConfig {
    pub issuer: String,
    pub audience: String,
    /// Path to a pinned JWKS file (keys are not fetched at request time).
    pub jwks_file: String,
    #[serde(default = "sub")]
    pub principal_claim: String,
}

fn sub() -> String {
    "sub".into()
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuthConfig {
    #[serde(default)]
    pub tokens: Vec<TokenEntry>,
    #[serde(default)]
    pub oidc: Option<OidcConfig>,
}

pub struct Authenticator {
    pub personal: bool,
    tokens: Vec<TokenEntry>,
    oidc: Option<(OidcConfig, jsonwebtoken::jwk::JwkSet)>,
}

pub fn token_hash(t: &str) -> String {
    hex::encode(Sha256::digest(t.as_bytes()))
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Authenticator {
    pub fn new(personal: bool, cfg: AuthConfig) -> Result<Self, String> {
        let oidc = match cfg.oidc {
            Some(o) => {
                let text = std::fs::read_to_string(&o.jwks_file)
                    .map_err(|e| format!("{}: {e}", o.jwks_file))?;
                let set: jsonwebtoken::jwk::JwkSet =
                    serde_json::from_str(&text).map_err(|e| format!("jwks: {e}"))?;
                Some((o, set))
            }
            None => None,
        };
        Ok(Authenticator {
            personal,
            tokens: cfg.tokens,
            oidc,
        })
    }

    pub fn authenticate(&self, headers: &HeaderMap) -> Result<Principal, Problem> {
        let bearer = headers
            .get("authorization")
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.strip_prefix("Bearer "))
            .map(str::trim);
        let Some(tok) = bearer else {
            if self.personal {
                return Ok(Principal {
                    id: "local".into(),
                    local: true,
                    operator: true,
                });
            }
            return Err(Problem::unauthenticated());
        };
        let h = token_hash(tok);
        if let Some(t) = self
            .tokens
            .iter()
            .find(|t| ct_eq(t.sha256.as_bytes(), h.as_bytes()))
        {
            return Ok(Principal {
                id: t.principal.clone(),
                local: false,
                operator: t.operator,
            });
        }
        if let Some((cfg, set)) = &self.oidc {
            let header =
                jsonwebtoken::decode_header(tok).map_err(|_| Problem::unauthenticated())?;
            let jwk = match &header.kid {
                Some(k) => set.find(k),
                None => set.keys.first(),
            }
            .ok_or_else(Problem::unauthenticated)?;
            let key =
                jsonwebtoken::DecodingKey::from_jwk(jwk).map_err(|_| Problem::unauthenticated())?;
            let mut v = jsonwebtoken::Validation::new(header.alg);
            v.set_issuer(&[cfg.issuer.as_str()]);
            v.set_audience(&[cfg.audience.as_str()]);
            let data = jsonwebtoken::decode::<serde_json::Value>(tok, &key, &v)
                .map_err(|_| Problem::unauthenticated())?;
            let id = data
                .claims
                .get(&cfg.principal_claim)
                .and_then(|x| x.as_str())
                .ok_or_else(Problem::unauthenticated)?;
            return Ok(Principal {
                id: format!("oidc:{id}"),
                local: false,
                operator: false,
            });
        }
        Err(Problem::unauthenticated())
    }
}

/// The caller's role in a project document (`members: {principal: role}`).
pub fn role_in(project: &serde_json::Value, p: &Principal) -> Option<Role> {
    if p.local {
        return Some(Role::Owner);
    }
    project
        .get("members")
        .and_then(|m| m.get(&p.id))
        .and_then(|r| r.as_str())
        .and_then(Role::parse)
}

/// 404 for non-members (no existence oracle), 403 for members lacking the permission.
pub fn require(project: &serde_json::Value, p: &Principal, perm: Perm) -> Result<Role, Problem> {
    match role_in(project, p) {
        None => Err(Problem::not_found()),
        Some(r) if allows(r, perm) => Ok(r),
        Some(r) => Err(Problem::denied(format!(
            "role {r:?} may not perform this action"
        ))),
    }
}
