//! Authentication (personal loopback mode, hashed static tokens, OIDC JWT via a pinned JWKS,
//! project-scoped service principals) and per-project role authorization. Authorization is
//! checked on every entity access.
//!
//! Credentials that rotate (the tokens file and the pinned JWKS) are re-read on SIGHUP and
//! when their modification time changes; a file that fails to parse leaves the previous
//! credentials in force. Service-principal tokens are checked against the metadata store on
//! every request, so a revocation takes effect at once on every replica.
use crate::problem::Problem;
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::RwLock;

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
    /// Unix time in seconds after which the token is refused (like a JWT `exp`).
    #[serde(default)]
    pub expires_at: Option<u64>,
}

/// JWT algorithms accepted from the pinned JWKS when a key does not name its own `alg`.
/// Symmetric (HS*) algorithms are never accepted: the JWKS is public.
pub const DEFAULT_OIDC_ALGORITHMS: &[&str] = &[
    "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384", "EdDSA",
];

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OidcConfig {
    pub issuer: String,
    pub audience: String,
    /// Path to a pinned JWKS file (keys are not fetched at request time).
    pub jwks_file: String,
    #[serde(default = "sub")]
    pub principal_claim: String,
    /// Allowed signature algorithms (default: RS*, PS*, ES256, ES384, EdDSA).
    #[serde(default)]
    pub algorithms: Option<Vec<String>>,
}

fn sub() -> String {
    "sub".into()
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuthConfig {
    #[serde(default)]
    pub tokens: Vec<TokenEntry>,
    /// File of hashed tokens, one `principal:sha256hex[:operator][:exp=UNIXSECONDS]` per line
    /// (or comma-separated; `#` starts a comment). Re-read on SIGHUP and when it changes.
    #[serde(default)]
    pub tokens_file: Option<String>,
    #[serde(default)]
    pub oidc: Option<OidcConfig>,
}

/// Parse `principal:sha256hex[:operator][:exp=UNIXSECONDS]` entries (comma or newline separated).
pub fn parse_token_list(text: &str) -> Result<Vec<TokenEntry>, String> {
    let mut out = vec![];
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        for item in line.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let parts: Vec<&str> = item.split(':').collect();
            if parts.len() < 2
                || parts[0].is_empty()
                || parts[1].len() != 64
                || !parts[1].bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(
                    "expected principal:sha256hex[:operator][:exp=UNIXSECONDS] entries".into(),
                );
            }
            let mut e = TokenEntry {
                principal: parts[0].to_string(),
                sha256: parts[1].to_ascii_lowercase(),
                operator: false,
                expires_at: None,
            };
            for extra in &parts[2..] {
                if *extra == "operator" {
                    e.operator = true;
                } else if let Some(v) = extra.strip_prefix("exp=") {
                    e.expires_at = Some(v.parse().map_err(|_| {
                        format!("token of {}: exp must be Unix seconds", e.principal)
                    })?);
                } else {
                    return Err(format!(
                        "token of {}: unknown option '{extra}'",
                        e.principal
                    ));
                }
            }
            out.push(e);
        }
    }
    Ok(out)
}

struct Inner {
    tokens: Vec<TokenEntry>,
    oidc: Option<(OidcConfig, jsonwebtoken::jwk::JwkSet)>,
    /// Modification times of the tokens file and the JWKS when they were last loaded.
    stamps: (Option<std::time::SystemTime>, Option<std::time::SystemTime>),
}

pub struct Authenticator {
    pub personal: bool,
    cfg: AuthConfig,
    inner: RwLock<Inner>,
}

pub fn token_hash(t: &str) -> String {
    hex::encode(Sha256::digest(t.as_bytes()))
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn mtime(path: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Load and check a pinned JWKS: symmetric (`oct`) keys are refused, since a JWKS is public
/// and an HMAC key in it would let anyone mint tokens.
pub fn load_jwks(path: &str) -> Result<jsonwebtoken::jwk::JwkSet, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let set: jsonwebtoken::jwk::JwkSet =
        serde_json::from_str(&text).map_err(|e| format!("jwks {path}: {e}"))?;
    if set.keys.is_empty() {
        return Err(format!("jwks {path}: no keys"));
    }
    for k in &set.keys {
        if matches!(
            k.algorithm,
            jsonwebtoken::jwk::AlgorithmParameters::OctetKey(_)
        ) {
            return Err(format!(
                "jwks {path}: symmetric (oct) keys are not accepted in a pinned JWKS"
            ));
        }
    }
    Ok(set)
}

fn now_secs() -> u64 {
    crate::db::now_ms() / 1000
}

tokio::task_local! {
    /// The service principal the request's bearer token resolved to (set by [`service_tokens`]).
    static SERVICE: Option<Principal>;
}

/// Prefix of service-principal tokens: `clsp_<id>_<secret>`.
pub const SERVICE_TOKEN_PREFIX: &str = "clsp_";

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(str::trim)
}

impl Authenticator {
    pub fn new(personal: bool, cfg: AuthConfig) -> Result<Self, String> {
        let inner = Self::load(&cfg)?;
        Ok(Authenticator {
            personal,
            cfg,
            inner: RwLock::new(inner),
        })
    }

    fn load(cfg: &AuthConfig) -> Result<Inner, String> {
        let mut tokens = cfg.tokens.clone();
        let mut stamps = (None, None);
        if let Some(f) = &cfg.tokens_file {
            stamps.0 = mtime(f);
            let text = std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?;
            tokens.extend(parse_token_list(&text).map_err(|e| format!("{f}: {e}"))?);
        }
        let oidc = match &cfg.oidc {
            Some(o) => {
                stamps.1 = mtime(&o.jwks_file);
                for a in o.algorithms.iter().flatten() {
                    if !DEFAULT_OIDC_ALGORITHMS.contains(&a.as_str()) {
                        return Err(format!(
                            "auth.oidc.algorithms: '{a}' is not an accepted asymmetric algorithm"
                        ));
                    }
                }
                Some((o.clone(), load_jwks(&o.jwks_file)?))
            }
            None => None,
        };
        Ok(Inner {
            tokens,
            oidc,
            stamps,
        })
    }

    /// Re-read the tokens file and the JWKS. On error the previous credentials stay in force.
    pub fn reload(&self) -> Result<(), String> {
        let fresh = Self::load(&self.cfg)?;
        if let Ok(mut g) = self.inner.write() {
            *g = fresh;
        }
        Ok(())
    }

    /// Reload when the tokens file or the JWKS changed on disk; true if reloaded.
    pub fn reload_if_changed(&self) -> Result<bool, String> {
        let now = (
            self.cfg.tokens_file.as_deref().and_then(mtime),
            self.cfg.oidc.as_ref().and_then(|o| mtime(&o.jwks_file)),
        );
        let changed = self.inner.read().map(|g| g.stamps != now).unwrap_or(false);
        if changed {
            self.reload()?;
        }
        Ok(changed)
    }

    pub fn authenticate(&self, headers: &HeaderMap) -> Result<Principal, Problem> {
        let Some(tok) = bearer(headers) else {
            if self.personal {
                return Ok(Principal {
                    id: "local".into(),
                    local: true,
                    operator: true,
                });
            }
            return Err(Problem::unauthenticated());
        };
        if tok.starts_with(SERVICE_TOKEN_PREFIX) {
            // Resolved (against the store) by the `service_tokens` middleware; without it the
            // token is refused.
            return SERVICE
                .try_with(|s| s.clone())
                .ok()
                .flatten()
                .ok_or_else(Problem::unauthenticated);
        }
        let inner = self.inner.read().map_err(|_| Problem::unauthenticated())?;
        let h = token_hash(tok);
        if let Some(t) = inner
            .tokens
            .iter()
            .find(|t| ct_eq(t.sha256.as_bytes(), h.as_bytes()))
        {
            if t.expires_at.is_some_and(|e| now_secs() >= e) {
                return Err(Problem::unauthenticated());
            }
            return Ok(Principal {
                id: t.principal.clone(),
                local: false,
                operator: t.operator,
            });
        }
        if let Some((cfg, set)) = &inner.oidc {
            return verify_jwt(cfg, set, tok);
        }
        Err(Problem::unauthenticated())
    }
}

/// Validate an OIDC access token against the pinned JWKS: the key is chosen by `kid`
/// (required when the set holds more than one key), the algorithm must be the key's own
/// `alg` or in the allowlist (never taken on trust from the token header), and `exp`, `nbf`,
/// `iss` and `aud` are checked.
fn verify_jwt(
    cfg: &OidcConfig,
    set: &jsonwebtoken::jwk::JwkSet,
    tok: &str,
) -> Result<Principal, Problem> {
    let header = jsonwebtoken::decode_header(tok).map_err(|_| Problem::unauthenticated())?;
    let jwk = match &header.kid {
        Some(k) => set.find(k),
        None if set.keys.len() == 1 => set.keys.first(),
        None => None,
    }
    .ok_or_else(Problem::unauthenticated)?;
    let alg_name = format!("{:?}", header.alg);
    let allowed = match jwk.common.key_algorithm {
        Some(ka) => format!("{ka:?}") == alg_name,
        None => match &cfg.algorithms {
            Some(list) => list.contains(&alg_name),
            None => DEFAULT_OIDC_ALGORITHMS.contains(&alg_name.as_str()),
        },
    };
    if !allowed || !DEFAULT_OIDC_ALGORITHMS.contains(&alg_name.as_str()) {
        return Err(Problem::unauthenticated());
    }
    let key = jsonwebtoken::DecodingKey::from_jwk(jwk).map_err(|_| Problem::unauthenticated())?;
    let mut v = jsonwebtoken::Validation::new(header.alg);
    v.algorithms = vec![header.alg];
    v.validate_nbf = true;
    v.set_required_spec_claims(&["exp", "iss", "aud"]);
    v.set_issuer(&[cfg.issuer.as_str()]);
    v.set_audience(&[cfg.audience.as_str()]);
    let data =
        jsonwebtoken::decode::<Value>(tok, &key, &v).map_err(|_| Problem::unauthenticated())?;
    let id = data
        .claims
        .get(&cfg.principal_claim)
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(Problem::unauthenticated)?;
    Ok(Principal {
        id: format!("oidc:{id}"),
        local: false,
        operator: false,
    })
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

// ------------------------------------------------------------------ service principals

use crate::state::St;
use axum::body::Bytes;
use axum::extract::{Path, Query, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// Longest lifetime of a service-principal token (and the default: 30 days).
pub const SERVICE_TOKEN_MAX_TTL_SECS: u64 = 90 * 24 * 3600;
pub const SERVICE_TOKEN_DEFAULT_TTL_SECS: u64 = 30 * 24 * 3600;

fn principal_of(id: &str) -> String {
    format!("svc:{id}")
}

/// Resolve a `clsp_` bearer token against the store: the principal must exist, be neither
/// revoked nor expired, and still be a member of its project. Anything else is 401 here,
/// before any handler runs.
async fn resolve_service_token(st: &St, tok: &str) -> Option<Principal> {
    let rest = tok.strip_prefix(SERVICE_TOKEN_PREFIX)?;
    let (suffix, _) = rest.split_once('_')?;
    let id = format!("svp_{suffix}");
    let sp = st.db.get("service_principal", &id).await.ok()??;
    let want = sp["tokenSha256"].as_str()?;
    if !ct_eq(want.as_bytes(), token_hash(tok).as_bytes()) {
        return None;
    }
    if sp.get("revokedAt").is_some_and(|x| !x.is_null()) {
        return None;
    }
    if sp["expiresAt"]
        .as_u64()
        .is_none_or(|e| crate::db::now_ms() >= e)
    {
        return None;
    }
    let pid = sp["projectId"].as_str()?;
    let proj = st.db.get("project", pid).await.ok()??;
    let who = principal_of(&id);
    proj["members"].get(&who)?;
    Some(Principal {
        id: who,
        local: false,
        operator: false,
    })
}

/// Middleware: authenticate service-principal tokens against the metadata store.
pub async fn service_tokens(State(st): State<St>, req: Request, next: Next) -> Response {
    let sp = match bearer(req.headers()) {
        Some(t) if t.starts_with(SERVICE_TOKEN_PREFIX) => {
            match resolve_service_token(&st, t).await {
                Some(p) => Some(p),
                None => return Problem::unauthenticated().into_response(),
            }
        }
        _ => None,
    };
    SERVICE.scope(sp, next.run(req)).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewServicePrincipal {
    /// A label for people (1..100 characters), e.g. the CI pipeline it serves.
    name: String,
    /// Service (default), Developer or Operator; roles that approve or manage cannot be
    /// given to a service principal.
    #[serde(default)]
    role: Option<String>,
    /// Token lifetime in seconds (default 30 days, at most 90 days).
    #[serde(default)]
    ttl_seconds: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RotateServicePrincipal {
    /// Lifetime of the new token in seconds (default 30 days, at most 90 days).
    #[serde(default)]
    ttl_seconds: Option<u64>,
}

fn ttl_ms(ttl: Option<u64>) -> Result<u64, Problem> {
    let t = ttl.unwrap_or(SERVICE_TOKEN_DEFAULT_TTL_SECS);
    if t == 0 || t > SERVICE_TOKEN_MAX_TTL_SECS {
        return Err(Problem::invalid(format!(
            "ttlSeconds must be 1..{SERVICE_TOKEN_MAX_TTL_SECS}"
        )));
    }
    Ok(t * 1000)
}

fn new_token(id: &str) -> String {
    let secret = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    format!(
        "{SERVICE_TOKEN_PREFIX}{}_{secret}",
        id.strip_prefix("svp_").unwrap_or(id)
    )
}

/// The stored document without its token hash.
fn sp_view(v: &Value) -> Value {
    let mut s = v.clone();
    if let Some(o) = s.as_object_mut() {
        o.remove("tokenSha256");
    }
    s
}

/// `POST /v1/projects/{id}/service-principals`: an Owner or Admin creates a project-scoped,
/// short-lived service credential. The token is shown once.
pub async fn create_service_principal(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    raw: Bytes,
) -> Result<Response, Problem> {
    let p = crate::api::who(&st, &h)?;
    crate::api::project_with(&st, &p, &pid, Perm::Manage).await?;
    let b: NewServicePrincipal = crate::api::body(&raw)?;
    if b.name.trim().is_empty() || b.name.len() > 100 {
        return Err(Problem::invalid("name must be 1..100 characters"));
    }
    let role = b.role.clone().unwrap_or_else(|| "Service".into());
    if !["Service", "Developer", "Operator"].contains(&role.as_str()) {
        return Err(Problem::invalid(
            "a service principal may be a Service, Developer or Operator (never a role that approves or manages)",
        ));
    }
    let ttl = ttl_ms(b.ttl_seconds)?;
    let id = crate::db::new_id("svp");
    let token = new_token(&id);
    let now = crate::db::now_ms();
    let doc = json!({"id": id, "projectId": pid, "name": b.name, "role": role, "principal": principal_of(&id),
                     "tokenSha256": token_hash(&token), "createdAt": now, "createdBy": p.id, "expiresAt": now + ttl,
                     "revokedAt": null});
    st.db
        .put("service_principal", &id, &pid, &doc)
        .await
        .map_err(Problem::internal)?;
    let member = principal_of(&id);
    let r = role.clone();
    st.db
        .update("project", &pid, move |proj| {
            proj["members"][&member] = json!(r);
            true
        })
        .await
        .map_err(Problem::internal)?;
    st.audit(
        &pid,
        &p,
        "service_principal.create",
        &id,
        json!({"role": role, "expiresAt": doc["expiresAt"]}),
    )
    .await?;
    let mut out = sp_view(&doc);
    out["token"] = json!(token);
    Ok(crate::api::created(out))
}

/// `GET /v1/projects/{id}/service-principals`
pub async fn list_service_principals(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<crate::api::Page>,
) -> Result<axum::Json<Value>, Problem> {
    let p = crate::api::who(&st, &h)?;
    crate::api::project_with(&st, &p, &pid, Perm::Manage).await?;
    crate::api::page(&st, "service_principal", Some(&pid), &q, |_| true, sp_view).await
}

async fn managed_sp(st: &St, p: &Principal, id: &str) -> Result<Value, Problem> {
    let sp = crate::api::load(st, "service_principal", id).await?;
    crate::api::project_with(st, p, sp["projectId"].as_str().unwrap_or(""), Perm::Manage).await?;
    Ok(sp)
}

/// `POST /v1/service-principals/{id}/rotate`: issue a new token; the old one stops working
/// at once. A revoked principal cannot be rotated back to life.
pub async fn rotate_service_principal(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> Result<axum::Json<Value>, Problem> {
    let p = crate::api::who(&st, &h)?;
    let sp = managed_sp(&st, &p, &id).await?;
    let b: RotateServicePrincipal = if raw.is_empty() {
        RotateServicePrincipal::default()
    } else {
        crate::api::body(&raw)?
    };
    let ttl = ttl_ms(b.ttl_seconds)?;
    let token = new_token(&id);
    let hash = token_hash(&token);
    let now = crate::db::now_ms();
    let doc = st
        .db
        .update("service_principal", &id, |d| {
            if d.get("revokedAt").is_some_and(|x| !x.is_null()) {
                return false;
            }
            d["tokenSha256"] = json!(hash);
            d["rotatedAt"] = now.into();
            d["expiresAt"] = (now + ttl).into();
            true
        })
        .await
        .map_err(Problem::internal)?
        .ok_or_else(|| Problem::conflict("the service principal is revoked"))?;
    let pid = sp["projectId"].as_str().unwrap_or("").to_string();
    st.audit(
        &pid,
        &p,
        "service_principal.rotate",
        &id,
        json!({"expiresAt": doc["expiresAt"]}),
    )
    .await?;
    let mut out = sp_view(&doc);
    out["token"] = json!(token);
    Ok(axum::Json(out))
}

/// `POST /v1/service-principals/{id}/revoke`: the token is refused from the next request on,
/// on every replica, and the principal leaves the project.
pub async fn revoke_service_principal(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<axum::Json<Value>, Problem> {
    let p = crate::api::who(&st, &h)?;
    let sp = managed_sp(&st, &p, &id).await?;
    let now = crate::db::now_ms();
    let who = p.id.clone();
    let doc = st
        .db
        .update("service_principal", &id, |d| {
            if d.get("revokedAt").is_some_and(|x| !x.is_null()) {
                return false;
            }
            d["revokedAt"] = now.into();
            d["revokedBy"] = json!(who);
            true
        })
        .await
        .map_err(Problem::internal)?;
    let pid = sp["projectId"].as_str().unwrap_or("").to_string();
    let member = principal_of(&id);
    st.db
        .update("project", &pid, move |proj| {
            proj["members"]
                .as_object_mut()
                .is_some_and(|m| m.remove(&member).is_some())
        })
        .await
        .map_err(Problem::internal)?;
    let doc = match doc {
        Some(d) => {
            st.audit(&pid, &p, "service_principal.revoke", &id, json!({}))
                .await?;
            d
        }
        None => sp, // idempotent: already revoked
    };
    Ok(axum::Json(sp_view(&doc)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_lists_parse_options_and_reject_garbage() {
        let h = "a".repeat(64);
        let l = parse_token_list(&format!(
            "# ci tokens\nci:{h}:exp=1767225600\nops:{h}:operator, dev:{h}\n"
        ))
        .unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].expires_at, Some(1_767_225_600));
        assert!(l[1].operator && !l[2].operator);
        assert!(parse_token_list("x:short").is_err());
        assert!(parse_token_list(&format!("x:{h}:admin")).is_err());
        assert!(parse_token_list(&format!("x:{h}:exp=soon")).is_err());
    }

    #[test]
    fn static_tokens_expire() {
        let t = "s3cret-token";
        let a = Authenticator::new(
            false,
            AuthConfig {
                tokens: vec![
                    TokenEntry {
                        sha256: token_hash(t),
                        principal: "old".into(),
                        operator: false,
                        expires_at: Some(now_secs() - 1),
                    },
                    TokenEntry {
                        sha256: token_hash("fresh"),
                        principal: "new".into(),
                        operator: false,
                        expires_at: Some(now_secs() + 3600),
                    },
                ],
                ..Default::default()
            },
        )
        .unwrap();
        let mut h = HeaderMap::new();
        h.insert("authorization", format!("Bearer {t}").parse().unwrap());
        assert!(a.authenticate(&h).is_err());
        h.insert("authorization", "Bearer fresh".parse().unwrap());
        assert_eq!(a.authenticate(&h).unwrap().id, "new");
        // A service token is refused unless the middleware resolved it.
        h.insert("authorization", "Bearer clsp_x_y".parse().unwrap());
        assert!(a.authenticate(&h).is_err());
    }

    #[test]
    fn pinned_jwks_refuses_symmetric_keys() {
        let d =
            std::env::temp_dir().join(format!("cl-jwks-{}.json", uuid::Uuid::new_v4().simple()));
        std::fs::write(&d, r#"{"keys":[{"kty":"oct","k":"c2VjcmV0","kid":"h"}]}"#).unwrap();
        let err = load_jwks(&d.to_string_lossy()).unwrap_err();
        assert!(err.contains("symmetric"), "{err}");
        std::fs::remove_file(&d).unwrap();
    }
}
